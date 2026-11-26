//! Privileged helper daemon (root / SYSTEM).
//!
//! Subcommands: `run` (systemd / SCM entry point), `install`, `uninstall`,
//! `reset` and `version`. The Tauri app only ever runs the unprivileged side.

mod auth;
mod config;
mod server;
mod service;
mod session;

#[cfg(all(test, unix))]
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

use crate::config::{config_path, data_dir, DaemonConfig};
use crate::server::IpcServer;

#[derive(Debug, Parser)]
#[command(name = "ncc-daemon", version, about = "ncc privileged helper")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the daemon (systemd / the SCM executes this).
    Run {
        /// Override the default config file.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Install or repair the system service.
    Install {
        /// Unix uid (or Windows SID) allowed to connect. May be repeated.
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

async fn run(config: Option<PathBuf>) -> Result<()> {
    #[cfg(unix)]
    {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        tokio::spawn(async move {
            wait_for_signal().await;
            tracing::info!("shutting down");
            let _ = shutdown_tx.send(true);
        });
        serve(config, shutdown_rx).await
    }
    #[cfg(windows)]
    {
        // The SCM only ever invokes this through `StartServiceCtrlDispatcher`, so
        // the config file is resolved from its default location.
        let _ = config;
        service::windows_scm::run_dispatcher()
    }
}

/// Build the engine and serve IPC until `shutdown` flips to `true`. Shared by
/// the Unix signal path and the Windows service control handler.
pub(crate) async fn serve(config: Option<PathBuf>, shutdown: watch::Receiver<bool>) -> Result<()> {
    let cfg = match &config {
        Some(path) => DaemonConfig::load(path)?,
        None => DaemonConfig::load_default()?,
    };
    init_tracing(&cfg.log_level);

    let current_exe = std::env::current_exe()?;
    let installed = service::installed_path();
    let mut protected = vec![matcher::normalize_path(&current_exe.to_string_lossy())];
    if installed.exists() {
        protected.push(matcher::normalize_path(&installed.to_string_lossy()));
    }
    let engine_cfg = EngineConfig {
        mode: HostMode::Daemon,
        own_pid: std::process::id(),
        protected_images: protected,
        data: DataPaths::new(data_dir()),
    };

    let (handle, join) = ncc_core::spawn_engine(engine_cfg, ncc_platform::build_platform()).await?;
    tracing::info!(pid = std::process::id(), "engine started");

    let server = IpcServer::new(handle.clone(), cfg);
    let result = server.run(shutdown).await;
    // Fail-closed: rules stay enforced when the service stops.
    if let Err(err) = handle.shutdown(false).await {
        tracing::warn!(error = %err, "engine shutdown failed");
    }
    let _ = join.await;
    result
}

async fn install(allowed: Vec<String>) -> Result<()> {
    require_privilege()?;
    #[cfg(target_os = "linux")]
    {
        install_linux(allowed).await
    }
    #[cfg(windows)]
    {
        install_windows(allowed).await
    }
    #[cfg(target_os = "macos")]
    {
        let _ = allowed;
        bail!("service installation is not supported on macOS")
    }
}

#[cfg(target_os = "linux")]
async fn install_linux(allowed: Vec<String>) -> Result<()> {
    let mut cfg = DaemonConfig::load(&config_path())?;
    if !allowed.is_empty() {
        cfg.allowed_users = allowed;
    }
    init_tracing(&cfg.log_level);

    let current_exe = std::env::current_exe()?;
    let installed = PathBuf::from(service::linux_systemd::INSTALLED_PATH);
    std::fs::create_dir_all(installed.parent().context("installed path has no parent")?)?;
    std::fs::create_dir_all(data_dir())?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(data_dir(), std::fs::Permissions::from_mode(0o700))?;
    }

    service::linux_systemd::stop()?;
    service::linux_systemd::copy_self_to_install_path(&current_exe)?;
    cfg.save(&config_path())?;
    service::linux_systemd::write_unit()?;
    service::linux_systemd::daemon_reload()?;

    // A stale socket would satisfy the readiness check before the service binds.
    let _ = std::fs::remove_file(&cfg.socket_path);
    service::linux_systemd::enable_start()?;
    wait_for_socket(&cfg.socket_path, Duration::from_secs(10)).await?;
    tracing::info!(path = %cfg.socket_path.display(), "helper installed and running");
    Ok(())
}

#[cfg(windows)]
async fn install_windows(allowed: Vec<String>) -> Result<()> {
    let mut cfg = DaemonConfig::load(&config_path())?;
    if !allowed.is_empty() {
        cfg.allowed_users = allowed;
    }
    init_tracing(&cfg.log_level);

    let current_exe = std::env::current_exe()?;
    let installed = service::windows_scm::installed_path();
    std::fs::create_dir_all(installed.parent().context("installed path has no parent")?)?;
    std::fs::create_dir_all(data_dir())?;

    service::windows_scm::stop_service()?;
    service::windows_scm::copy_self_to_install_path(&current_exe)?;
    cfg.save(&config_path())?;
    service::windows_scm::install_service()?;
    service::windows_scm::start_service()?;
    wait_for_socket(&cfg.socket_path, Duration::from_secs(10)).await?;
    tracing::info!(path = %cfg.socket_path.display(), "helper installed and running");
    Ok(())
}

async fn uninstall() -> Result<()> {
    require_privilege()?;
    init_tracing("info");
    #[cfg(target_os = "linux")]
    {
        service::linux_systemd::stop()?;
        clear_enforcement().await;
        service::linux_systemd::disable()?;
        service::linux_systemd::remove_unit()?;
        service::linux_systemd::daemon_reload()?;

        remove_file_if_exists(Path::new(service::linux_systemd::INSTALLED_PATH), "installed binary");
        let cfg = DaemonConfig::load_default()?;
        remove_file_if_exists(&cfg.socket_path, "socket");
    }
    #[cfg(windows)]
    {
        service::windows_scm::stop_service()?;
        clear_enforcement().await;
        service::windows_scm::uninstall_service()?;
        remove_file_if_exists(&service::windows_scm::installed_path(), "installed binary");
    }
    #[cfg(target_os = "macos")]
    {
        bail!("service installation is not supported on macOS");
    }
    #[allow(unreachable_code)]
    {
        tracing::info!("helper uninstalled");
        Ok(())
    }
}

async fn reset() -> Result<()> {
    require_privilege()?;
    init_tracing("info");
    #[cfg(target_os = "linux")]
    service::linux_systemd::stop()?;
    #[cfg(windows)]
    service::windows_scm::stop_service()?;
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
    let paths = DataPaths::new(data_dir());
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

fn remove_file_if_exists(path: &Path, what: &str) {
    if let Err(err) = std::fs::remove_file(path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %err, path = %path.display(), "could not remove the {what}");
        }
    }
}

fn require_privilege() -> Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` takes no arguments and has no failure mode.
        let uid = unsafe { libc::geteuid() };
        if uid != 0 {
            bail!("this command must run as root");
        }
    }
    #[cfg(windows)]
    {
        if !service::windows_scm::is_elevated() {
            bail!("this command must run from an elevated (administrator) prompt");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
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

#[cfg(windows)]
async fn wait_for_socket(path: &Path, timeout: Duration) -> Result<()> {
    use tokio::net::windows::named_pipe::ClientOptions;

    let name = path.to_string_lossy();
    let pipe = if name.starts_with(r"\\.\pipe\") {
        name.into_owned()
    } else {
        format!(r"\\.\pipe\{name}")
    };
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if ClientOptions::new().open(&pipe).is_ok() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            bail!(
                "the helper did not create {pipe} within {} s; check `Get-Service {}`",
                timeout.as_secs(),
                service::windows_scm::SERVICE_NAME
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[cfg(unix)]
async fn wait_for_signal() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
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

fn init_tracing(level: &str) {
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(level))
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}
