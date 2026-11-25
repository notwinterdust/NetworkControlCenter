//! Windows Service Control Manager integration for the privileged helper.
//!
//! `ncc-daemon install` registers the helper as the `NccDaemon` service running
//! as `LocalSystem`; the SCM starts it with the `run` subcommand, which hands
//! control to the service dispatcher below.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::watch;
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

/// The SCM service name. Must match `ncc-platform`'s Windows helper installer.
pub const SERVICE_NAME: &str = "NccDaemon";

const SERVICE_DISPLAY_NAME: &str = "ncc privileged helper";
const SERVICE_DESCRIPTION: &str = "Blocks network access for selected processes.";

/// `%ProgramFiles%\ncc\ncc-daemon.exe`.
pub fn installed_path() -> PathBuf {
    let program_files = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    program_files.join("ncc").join("ncc-daemon.exe")
}

/// Whether the current process runs with an elevated (administrator) token.
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = HANDLE::default();
    // SAFETY: the process pseudo-handle is always valid; `token` is written on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: `elevation` is exactly the buffer size passed for `TokenElevation`.
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size,
            &mut returned,
        )
    };
    // SAFETY: the token handle was opened above and is no longer needed.
    unsafe {
        let _ = CloseHandle(token);
    }
    result.is_ok() && elevation.TokenIsElevated != 0
}

/// Hand control to the SCM dispatcher; returns once the service stops, or an
/// error when the process was not started by the service controller.
pub fn run_dispatcher() -> Result<()> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
        .context("could not start the service dispatcher")?;
    Ok(())
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    if let Err(err) = run_service() {
        tracing::error!(error = %err, "the ncc service stopped with an error");
    }
}

fn run_service() -> Result<()> {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handler = move |control: ServiceControl| match control {
        ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
            let _ = shutdown_tx.send(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let status = service_control_handler::register(SERVICE_NAME, handler)
        .context("could not register the service control handler")?;

    report(
        &status,
        ServiceState::StartPending,
        ServiceControlAccept::empty(),
        Duration::from_secs(10),
    )?;
    report(
        &status,
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        Duration::ZERO,
    )?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not build the tokio runtime")?;
    let outcome = runtime.block_on(crate::serve(None, shutdown_rx));

    let exit_code = match &outcome {
        Ok(()) => ServiceExitCode::NO_ERROR,
        Err(_) => ServiceExitCode::ServiceSpecific(1),
    };
    let _ = status.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code,
        checkpoint: 0,
        wait_hint: Duration::ZERO,
        process_id: None,
    });
    outcome
}

fn report(
    status: &ServiceStatusHandle,
    state: ServiceState,
    controls_accepted: ServiceControlAccept,
    wait_hint: Duration,
) -> Result<()> {
    status
        .set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted,
            exit_code: ServiceExitCode::NO_ERROR,
            checkpoint: 0,
            wait_hint,
            process_id: None,
        })
        .context("could not report the service status")?;
    Ok(())
}

fn service_info() -> ServiceInfo {
    ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: installed_path(),
        launch_arguments: vec![OsString::from("run")],
        dependencies: Vec::new(),
        // `None` means the local `LocalSystem` account.
        account_name: None,
        account_password: None,
    }
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access)
        .context("could not open the service manager; run from an elevated prompt")
}

/// Create the `NccDaemon` service, or update it when it already exists.
pub fn install_service() -> Result<()> {
    let manager = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let info = service_info();
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::QUERY_STATUS;
    let service = match manager.open_service(SERVICE_NAME, access) {
        Ok(service) => {
            service
                .change_config(&info)
                .context("could not update the service configuration")?;
            service
        }
        Err(_) => manager
            .create_service(&info, access)
            .context("could not create the service")?,
    };
    service
        .set_description(SERVICE_DESCRIPTION)
        .context("could not set the service description")?;
    Ok(())
}

/// Start the installed service.
pub fn start_service() -> Result<()> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::START | ServiceAccess::QUERY_STATUS,
        )
        .context("could not open the service")?;
    service
        .start(&[] as &[OsString])
        .context("could not start the service")?;
    Ok(())
}

/// Stop the service if it is installed; a missing service is not an error.
pub fn stop_service() -> Result<()> {
    let manager = match manager(ServiceManagerAccess::CONNECT) {
        Ok(manager) => manager,
        Err(_) => return Ok(()),
    };
    let service = match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::STOP | ServiceAccess::QUERY_STATUS,
    ) {
        Ok(service) => service,
        Err(_) => return Ok(()),
    };
    if let Err(err) = service.stop() {
        tracing::warn!(error = %err, "could not stop the service");
    }
    Ok(())
}

/// Stop and delete the service; a missing service is not an error.
pub fn uninstall_service() -> Result<()> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
    ) {
        Ok(service) => service,
        Err(_) => return Ok(()),
    };
    let _ = service.stop();
    service.delete().context("could not delete the service")?;
    Ok(())
}

/// Copy the running binary to `%ProgramFiles%\ncc\ncc-daemon.exe`.
pub fn copy_self_to_install_path(source: &Path) -> Result<()> {
    let target = installed_path();
    if source == target {
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(source, &target)
        .with_context(|| format!("could not copy {source:?} to {}", target.display()))?;
    Ok(())
}
