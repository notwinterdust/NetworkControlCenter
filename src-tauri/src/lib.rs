//! ncc Tauri v2 application (UNPRIVILEGED).
//!
//! Startup (see `docs/06-sequences.puml` `seq_app_startup`): init tracing, resolve
//! the [`HostMode`], build the [`EngineClient`], register every command, then let
//! `setup()` start the event bridge.

mod bridge;
mod client;
mod commands;
mod error;
mod state;
mod supervisor;

use std::sync::{Arc, Mutex};

use ncc_core::{DataPaths, EngineConfig, EngineHandle, HelperInstaller, HostMode, Platform};
use tauri::Manager;

use crate::bridge::EventBridge;
use crate::client::inproc::InProcEngineClient;
use crate::client::EngineClient;
use crate::state::{AppState, InertHelperInstaller};
use crate::supervisor::SupervisorHandle;

#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::client::ipc::IpcEngineClient;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::supervisor::ConnectionSupervisor;

/// Environment variable that selects in-process mode in development builds.
#[cfg(all(feature = "inproc", debug_assertions))]
const MODE_ENV: &str = "NCC_MODE";
#[cfg(all(feature = "inproc", debug_assertions))]
const MODE_INPROC: &str = "inproc";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tracing();
    let mode = resolve_mode();

    // Only kept so the in-process engine can be shut down when the window closes.
    let engine_handle: Arc<Mutex<Option<EngineHandle>>> = Arc::new(Mutex::new(None));
    let setup_engine_handle = engine_handle.clone();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::block_processes,
            commands::unblock_processes,
            commands::add_executable_rule,
            commands::remove_rule,
            commands::set_rule_enabled,
            commands::set_global_block,
            commands::confirm_global,
            commands::set_interface,
            commands::update_settings,
            commands::set_global_rate_limit,
            commands::list_interfaces,
            commands::reset_enforcement,
            commands::connection_state,
            commands::helper_status,
            commands::helper_install,
            commands::helper_uninstall,
            commands::app_info,
        ])
        .setup(move |app| {
            let host = build_host(app.handle(), mode, &setup_engine_handle)?;
            app.manage(AppState {
                client: host.client.clone(),
                helper: host.helper,
                supervisor: host.supervisor,
                mode,
            });
            EventBridge::spawn(app.handle().clone(), host.client);
            Ok(())
        });

    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(err) => {
            tracing::error!(error = %err, "failed to build the application");
            return;
        }
    };

    app.run(move |_app, event| {
        if mode == HostMode::InProc && matches!(event, tauri::RunEvent::ExitRequested { .. }) {
            let handle = engine_handle.lock().ok().and_then(|slot| slot.clone());
            if let Some(handle) = handle {
                // cleanup = false: a blocked app must stay blocked (fail-closed).
                if let Err(err) = tauri::async_runtime::block_on(handle.shutdown(false)) {
                    tracing::warn!(error = %err, "engine shutdown failed");
                }
            }
        }
    });
}

/// Everything `setup()` needs to build the [`AppState`] and start the bridge.
struct Host {
    client: Arc<dyn EngineClient>,
    helper: Arc<dyn HelperInstaller>,
    supervisor: SupervisorHandle,
}

fn build_host(
    app: &tauri::AppHandle,
    mode: HostMode,
    engine_handle: &Mutex<Option<EngineHandle>>,
) -> anyhow::Result<Host> {
    match mode {
        HostMode::InProc => build_inproc(app, engine_handle),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        HostMode::Daemon => build_daemon(),
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        HostMode::Daemon => anyhow::bail!("daemon mode is not implemented on this OS yet"),
    }
}

/// Daemon startup: talk to the privileged helper over its local socket and let
/// the connection supervisor own reconnects.
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn build_daemon() -> anyhow::Result<Host> {
    let client = Arc::new(IpcEngineClient::new());
    let helper: Arc<dyn HelperInstaller> = Arc::from(ncc_platform::build_helper());
    let (supervisor, poke_rx) = SupervisorHandle::channel();

    let supervisor_client = client.clone();
    let supervisor_helper = helper.clone();
    tauri::async_runtime::spawn(async move {
        ConnectionSupervisor::new(supervisor_client, supervisor_helper)
            .run(poke_rx)
            .await;
    });

    Ok(Host {
        client,
        helper,
        supervisor,
    })
}

/// InProc startup: `EngineConfig { mode: InProc, own_pid, protected_images: [current_exe],
/// data: app_data_dir }`, then `build_platform()` + `spawn_engine()`.
fn build_inproc(
    app: &tauri::AppHandle,
    engine_handle: &Mutex<Option<EngineHandle>>,
) -> anyhow::Result<Host> {
    let exe = std::env::current_exe()?;
    let cfg = EngineConfig {
        mode: HostMode::InProc,
        own_pid: std::process::id(),
        protected_images: vec![ncc_core::matcher::normalize_path(&exe.to_string_lossy())],
        data: DataPaths::new(app.path().app_data_dir()?),
    };

    let Platform {
        enforcer,
        traffic,
        spawn,
        processes,
        interfaces,
        helper,
        clock,
    } = ncc_platform::build_platform();
    // The engine never consults the helper port; the real installer stays in `AppState`.
    let engine_platform = Platform {
        enforcer,
        traffic,
        spawn,
        processes,
        interfaces,
        helper: Box::new(InertHelperInstaller),
        clock,
    };

    let (handle, _join) =
        tauri::async_runtime::block_on(ncc_core::spawn_engine(cfg, engine_platform))?;
    if let Ok(mut slot) = engine_handle.lock() {
        *slot = Some(handle.clone());
    }

    // The supervisor loop belongs to daemon mode; in-process never starts it.
    let (supervisor, _poke_rx) = SupervisorHandle::channel();

    Ok(Host {
        client: Arc::new(InProcEngineClient::new(handle)),
        helper: Arc::from(helper),
        supervisor,
    })
}

/// Release builds always use the daemon. A development build with the `inproc`
/// feature opts in through `NCC_MODE=inproc` (default: daemon).
fn resolve_mode() -> HostMode {
    #[cfg(all(feature = "inproc", debug_assertions))]
    {
        if std::env::var(MODE_ENV).as_deref() == Ok(MODE_INPROC) {
            return HostMode::InProc;
        }
    }
    HostMode::Daemon
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}
