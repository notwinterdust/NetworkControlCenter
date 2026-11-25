//! Privileged helper daemon (root / SYSTEM).
//!
//! Subcommands: `run` (systemd entry point), `install`, `uninstall`, `reset`
//! and `version`. The Tauri app only ever runs the unprivileged side.

mod auth;
mod config;
mod server;
mod service;
mod session;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use ncc_core::{
    matcher, DataPaths, EngineConfig, HostMode, JsonFile, LoadOutcome, Platform, RulesFile,
    SCHEMA_VERSION,
};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

use crate::config::{DaemonConfig, CONFIG_PATH, DATA_DIR};
use crate::server::IpcServer;

#[derive(Debug, Parser)]
#[command(name = "ncc-daemon", version, about = "ncc privileged helper")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the daemon (systemd executes this).
    Run {
        /// Override `/etc/ncc/daemon.toml`.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Install or repair the system service.
    Install {
        /// Unix uid allowed to connect. May be repeated.
        #[arg(long = "allowed")]
        allowed: Vec<String>,
    },
    /// Remove the service and its installed binary.
    Uninstall,
    /// Panic button: clear enforcement and disable every rule on disk.
    Reset,
    /// Print the daemon version.
    Version,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Run { config: None }) {
        Command::Run { config } => run(config).await,
        Command::Install { allowed } => install(allowed).await,
        Command::Uninstall => uninstall().await,
        Command::Reset => reset().await,
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    }
}

async fn run(config_path: Option<PathBuf>) -> Result<()> {
    let cfg = match &config_path {
        Some(path) => DaemonConfig::load(path)?,
        None => DaemonConfig::load_default()?,
    };
    init_tracing(&cfg.log_level);

    let current_exe = std::env::current_exe()?;
    let installed = PathBuf::from(service::linux_systemd::INSTALLED_PATH);
    let mut protected = vec![matcher::normalize_path(&current_exe.to_string_lossy())];
    if installed.exists() {
        protected.push(matcher::normalize_path(&installed.to_string_lossy()));
    }
    let engine_cfg = EngineConfig {
        mode: HostMode::Daemon,
        own_pid: std::process::id(),
        protected_images: protected,
        data: DataPaths::new(DATA_DIR),
    };

    let (handle, join) = ncc_core::spawn_engine(engine_cfg, ncc_platform::build_platform()).await?;
    tracing::info!(pid = std::process::id(), "engine started");

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        wait_for_signal().await;
        tracing::info!("shutting down");
        let _ = shutdown_tx.send(true);
    });

    let server = IpcServer::new(handle.clone(), cfg);
    let result = server.run(shutdown_rx).await;
    // Fail-closed: rules stay enforced when the service stops.
    if let Err(err) = handle.shutdown(false).await {
        tracing::warn!(error = %err, "engine shutdown failed");
    }
    let _ = join.await;
    result
}

async fn install(allowed: Vec<String>) -> Result<()> {
    require_root()?;
    let mut cfg = DaemonConfig::load(Path::new(CONFIG_PATH))?;
    if !allowed.is_empty() {
        cfg.allowed_users = allowed;
    }
    init_tracing(&cfg.log_level);

    let current_exe = std::env::current_exe()?;
    std::fs::create_dir_all(
        Path::new(service::linux_systemd::INSTALLED_PATH)
            .parent()
            .context("installed path has no parent")?,
    )?;
    std::fs::create_dir_all(DATA_DIR)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(DATA_DIR, std::fs::Permissions::from_mode(0o700))?;
    }

    service::linux_systemd::stop()?;
    service::linux_systemd::copy_self_to_install_path(&current_exe)?;
    cfg.save(Path::new(CONFIG_PATH))?;
    service::linux_systemd::write_unit()?;
    service::linux_systemd::daemon_reload()?;

    // A stale socket would satisfy the readiness check before the service binds.
    let _ = std::fs::remove_file(&cfg.socket_path);
    service::linux_systemd::enable_start()?;
    wait_for_socket(&cfg.socket_path, Duration::from_secs(10)).await?;
    tracing::info!(path = %cfg.socket_path.display(), "helper installed and running");
    Ok(())
}

async fn uninstall() -> Result<()> {
    require_root()?;
    init_tracing("info");
    service::linux_systemd::stop()?;
    clear_enforcement().await;
    service::linux_systemd::disable()?;
    service::linux_systemd::remove_unit()?;
    service::linux_systemd::daemon_reload()?;

    if let Err(err) = std::fs::remove_file(service::linux_systemd::INSTALLED_PATH) {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %err, "could not remove the installed binary");
        }
    }
    let cfg = DaemonConfig::load_default()?;
    if let Err(err) = std::fs::remove_file(&cfg.socket_path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %err, "could not remove the socket");
        }
    }
    tracing::info!("helper uninstalled");
    Ok(())
}

async fn reset() -> Result<()> {
    require_root()?;
    init_tracing("info");
    service::linux_systemd::stop()?;
    clear_enforcement().await;
    disable_all_rules()?;
    tracing::info!("enforcement cleared and every persisted rule disabled");
    Ok(())
}

/// Remove every object tagged as ours. Used by `uninstall` and `reset`.
async fn clear_enforcement() {
    let Platform { mut enforcer, .. } = ncc_platform::build_platform();
    match tokio::time::timeout(Duration::from_secs(10), enforcer.init()).await {
        Ok(Ok(_caps)) => {
            if let Err(err) = enforcer.clear_all().await {
                tracing::warn!(error = %err, "could not clear enforcement");
            }
        }
        Ok(Err(err)) => tracing::warn!(error = %err, "enforcer is unavailable; nothing to clear"),
        Err(_) => tracing::warn!("enforcer initialisation timed out"),
    }
}

fn disable_all_rules() -> Result<()> {
    let paths = DataPaths::new(DATA_DIR);
    if !paths.rules_file.exists() {
        return Ok(());
    }
    let mut file = JsonFile::<RulesFile>::new(paths.rules_file.clone());
    match file.load() {
        LoadOutcome::Loaded(mut rules) => {
            rules.schema_version = SCHEMA_VERSION;
            for rule in &mut rules.rules {
                rule.enabled = false;
            }
            file.save(&rules)?;
            Ok(())
        }
        LoadOutcome::Missing => Ok(()),
        LoadOutcome::Corrupt => {
            tracing::warn!("rules file was corrupt and has been quarantined");
            Ok(())
        }
        LoadOutcome::TooNew => {
            tracing::warn!("rules file is newer than this daemon; not rewriting it");
            Ok(())
        }
    }
}

fn require_root() -> Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` takes no arguments and has no failure mode.
        let uid = unsafe { libc::geteuid() };
        if uid != 0 {
            bail!("this command must run as root");
        }
    }
    Ok(())
}

async fn wait_for_socket(path: &Path, timeout: Duration) -> Result<()> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if path.exists() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            bail!(
                "the helper did not create {} within {} s; check `journalctl -u {}`",
                path.display(),
                timeout.as_secs(),
                service::linux_systemd::UNIT_NAME
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                match terminate.as_mut() {
                    Some(signal) => {
                        signal.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn init_tracing(level: &str) {
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(level))
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}
