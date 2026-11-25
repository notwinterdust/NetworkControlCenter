//! Windows helper installation: the daemon runs as an SCM service
//! (`NccDaemon`, LocalSystem) and is installed, removed and inspected by running
//! the sidecar elevated through a UAC prompt.

use std::path::PathBuf;

use async_trait::async_trait;
use ncc_core::{AllowedUser, HelperInstaller, HelperStatus, InstallError};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_MANAGER_CONNECT,
    SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS_PROCESS,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// The SCM service name registered by the daemon's `install` subcommand.
const SERVICE_NAME: &str = "NccDaemon";
/// `SE_ERR_ACCESSDENIED`, the `ShellExecuteW` code when the UAC prompt is dismissed.
const SE_ERR_ACCESSDENIED: isize = 5;

/// Runs the bundled sidecar through a UAC prompt so it can register itself as an
/// SCM service.
pub struct WindowsHelperInstaller {
    /// The sidecar binary that performs the install.
    daemon_path: PathBuf,
    /// The elevated copy it installs to.
    installed_path: PathBuf,
}

impl WindowsHelperInstaller {
    /// Discovers the sidecar: `NCC_DAEMON_BIN`, else a sibling of this binary,
    /// else the already installed copy.
    pub fn new() -> Self {
        let installed_path = installed_daemon_path();
        let daemon_path = std::env::var_os("NCC_DAEMON_BIN")
            .map(PathBuf::from)
            .or_else(sibling_sidecar)
            .unwrap_or_else(|| installed_path.clone());
        Self {
            daemon_path,
            installed_path,
        }
    }
}

impl Default for WindowsHelperInstaller {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl HelperInstaller for WindowsHelperInstaller {
    async fn status(&self) -> HelperStatus {
        if !self.installed_path.exists() {
            return HelperStatus::NotInstalled;
        }
        match service_running() {
            Ok(true) => HelperStatus::Running,
            Ok(false) => HelperStatus::InstalledStopped,
            Err(err) => {
                tracing::debug!(error = %err, "could not query the service state");
                HelperStatus::InstalledStopped
            }
        }
    }

    async fn install(&self, allowed: AllowedUser) -> Result<(), InstallError> {
        if !self.daemon_path.exists() {
            return Err(InstallError::Failed(format!(
                "the daemon sidecar was not found at {}",
                self.daemon_path.display()
            )));
        }
        let args = format!("install --allowed {}", allowed.uid_or_sid);
        shell_execute(&self.daemon_path, Some(&args))
    }

    async fn uninstall(&self) -> Result<(), InstallError> {
        let binary = if self.installed_path.exists() {
            self.installed_path.clone()
        } else {
            self.daemon_path.clone()
        };
        if !binary.exists() {
            // Nothing to remove.
            return Ok(());
        }
        shell_execute(&binary, Some("uninstall"))
    }
}

/// `%ProgramFiles%\ncc\ncc-daemon.exe`.
fn installed_daemon_path() -> PathBuf {
    let program_files = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    program_files.join("ncc").join("ncc-daemon.exe")
}

/// The sidecar Tauri ships next to the application binary, when present.
fn sibling_sidecar() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("ncc-daemon.exe");
    candidate.exists().then_some(candidate)
}

/// Runs `file` elevated with verb `runas`. `ShellExecuteW` does not report the
/// child's exit code, so success means "launched", not "finished".
fn shell_execute(file: &PathBuf, args: Option<&str>) -> Result<(), InstallError> {
    let verb = HSTRING::from("runas");
    let path = HSTRING::from(file.to_string_lossy().as_ref());
    let parameters = args.map(HSTRING::from);
    let rc = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            parameters
                .as_ref()
                .map_or(PCWSTR::null(), |text| PCWSTR(text.as_ptr())),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // A value above 32 is a success pseudo-handle; anything at or below is an error.
    let code = rc.0 as isize;
    if code > 32 {
        return Ok(());
    }
    if code == SE_ERR_ACCESSDENIED {
        return Err(InstallError::Cancelled);
    }
    Err(InstallError::Failed(format!(
        "ShellExecuteW failed (code {code})"
    )))
}

/// Whether the `NccDaemon` service is currently running.
fn service_running() -> Result<bool, InstallError> {
    let scm = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|err| InstallError::Failed(format!("could not open the service manager: {err}")))?;

    let service_name = HSTRING::from(SERVICE_NAME);
    let service = unsafe { OpenServiceW(scm, PCWSTR(service_name.as_ptr()), SERVICE_QUERY_STATUS) };
    let service = match service {
        Ok(handle) => handle,
        Err(_) => {
            // The service is not registered; the SCM handle still needs closing.
            unsafe {
                let _ = CloseServiceHandle(scm);
            }
            return Ok(false);
        }
    };

    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0u32;
    let buffer = unsafe {
        std::slice::from_raw_parts_mut(
            (&mut status as *mut SERVICE_STATUS_PROCESS).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
        )
    };
    let result = unsafe {
        QueryServiceStatusEx(service, SC_STATUS_PROCESS_INFO, Some(buffer), &mut needed)
    };
    unsafe {
        let _ = CloseServiceHandle(service);
        let _ = CloseServiceHandle(scm);
    }
    result.map_err(|err| InstallError::Failed(format!("could not query the service: {err}")))?;
    Ok(status.dwCurrentState == SERVICE_RUNNING)
}
