//! Linux helper installation: the daemon runs as a systemd service and is
//! installed, removed and inspected through `pkexec`.

use std::io;
use std::path::PathBuf;
use std::process::Command;

use async_trait::async_trait;
use ncc_core::{AllowedUser, HelperInstaller, HelperStatus, InstallError};

/// Where the helper copies itself to, root-owned.
const INSTALLED_PATH: &str = "/usr/lib/ncc/ncc-daemon";
/// The systemd unit registered by the daemon's `install` subcommand.
const UNIT: &str = "ncc-daemon.service";
/// `pkexec` exit status when the authentication dialog is dismissed.
const PKEXEC_DISMISSED: i32 = 126;

/// Runs the bundled sidecar through `pkexec` so it can register itself as a
/// systemd service.
pub struct LinuxHelperInstaller {
    /// The sidecar binary that performs the install.
    daemon_path: PathBuf,
    /// The root-owned copy it installs to.
    installed_path: PathBuf,
}

impl LinuxHelperInstaller {
    /// Discovers the sidecar: `NCC_DAEMON_BIN`, else a sibling of this binary,
    /// else the already installed copy.
    pub fn new() -> Self {
        let installed_path = PathBuf::from(INSTALLED_PATH);
        let daemon_path = std::env::var_os("NCC_DAEMON_BIN")
            .map(PathBuf::from)
            .or_else(sibling_sidecar)
            .unwrap_or_else(|| installed_path.clone());
        Self {
            daemon_path,
            installed_path,
        }
    }

    fn run_elevated(&self, binary: &PathBuf, args: &[&str]) -> Result<(), InstallError> {
        let status = Command::new("pkexec")
            .arg(binary)
            .args(args)
            .status()
            .map_err(|err| match err.kind() {
                io::ErrorKind::NotFound => InstallError::Failed("pkexec is not installed".to_string()),
                _ => InstallError::Failed(format!("could not run pkexec: {err}")),
            });
        let status = status?;
        if status.success() {
            return Ok(());
        }
        if status.code() == Some(PKEXEC_DISMISSED) {
            return Err(InstallError::Cancelled);
        }
        Err(InstallError::Failed(format!(
            "the helper command exited with {status}"
        )))
    }
}

impl Default for LinuxHelperInstaller {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl HelperInstaller for LinuxHelperInstaller {
    async fn status(&self) -> HelperStatus {
        if !self.installed_path.exists() {
            return HelperStatus::NotInstalled;
        }
        match Command::new("systemctl")
            .args(["is-active", "--quiet", UNIT])
            .status()
        {
            Ok(status) if status.success() => HelperStatus::Running,
            _ => HelperStatus::InstalledStopped,
        }
    }

    async fn install(&self, allowed: AllowedUser) -> Result<(), InstallError> {
        if !self.daemon_path.exists() {
            return Err(InstallError::Failed(format!(
                "the daemon sidecar was not found at {}",
                self.daemon_path.display()
            )));
        }
        self.run_elevated(
            &self.daemon_path,
            &["install", "--allowed", allowed.uid_or_sid.as_str()],
        )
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
        self.run_elevated(&binary, &["uninstall"])
    }
}

/// The sidecar Tauri ships next to the application binary, when present.
fn sibling_sidecar() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("ncc-daemon");
    candidate.exists().then_some(candidate)
}
