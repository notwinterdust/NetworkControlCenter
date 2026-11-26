//! ALL OS-specific code, cfg(target_os) gated.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ncc_core::{Clock, Platform};

pub mod common;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
compile_error!("ncc-platform only supports Linux, Windows and macOS");

pub use common::{NullSpawnWatcher, SysinfoInterfaceProvider, SysinfoProcessSource};

/// Wall time for timestamps, `Instant` for monotonic time. The production
/// [`Clock`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl SystemClock {
    pub fn new() -> Self {
        Self
    }
}

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(since_epoch) => since_epoch.as_millis() as i64,
            // A clock set before the epoch: report the negative offset, never panic.
            Err(err) => -(err.duration().as_millis() as i64),
        }
    }

    fn now_instant(&self) -> Instant {
        Instant::now()
    }
}

/// Build only the helper installer, without constructing the other ports.
#[cfg(target_os = "linux")]
pub fn build_helper() -> Box<dyn ncc_core::HelperInstaller> {
    Box::new(linux::LinuxHelperInstaller::new())
}

/// Build only the helper installer, without constructing the other ports.
#[cfg(target_os = "windows")]
pub fn build_helper() -> Box<dyn ncc_core::HelperInstaller> {
    Box::new(windows::WindowsHelperInstaller::new())
}

/// Build the platform bundle for the OS this binary was compiled for.
#[cfg(target_os = "linux")]
pub fn build_platform() -> Platform {
    use linux::{LinuxEnforcer, LinuxHelperInstaller, LinuxPcapSource, ProcConnectorWatcher};

    let traffic_interfaces = Arc::new(SysinfoInterfaceProvider::new());
    let spawn: Box<dyn ncc_core::SpawnWatcher> = match ProcConnectorWatcher::try_new() {
        Some(watcher) => Box::new(watcher),
        None => {
            tracing::warn!(
                "the netlink process connector is unavailable; falling back to the scan loop"
            );
            Box::new(NullSpawnWatcher::new())
        }
    };

    Platform {
        enforcer: Box::new(LinuxEnforcer::new()),
        traffic: Box::new(LinuxPcapSource::new(traffic_interfaces)),
        spawn,
        processes: Box::new(SysinfoProcessSource::new()),
        interfaces: Box::new(SysinfoInterfaceProvider::new()),
        helper: Box::new(LinuxHelperInstaller::new()),
        clock: Arc::new(SystemClock::new()),
    }
}

/// Build the platform bundle for the OS this binary was compiled for.
#[cfg(target_os = "windows")]
pub fn build_platform() -> Platform {
    use windows::{EtwSpawnWatcher, EtwTrafficSource, WindowsEnforcer, WindowsHelperInstaller};

    let traffic_interfaces = Arc::new(SysinfoInterfaceProvider::new());
    Platform {
        enforcer: Box::new(WindowsEnforcer::new()),
        traffic: Box::new(EtwTrafficSource::new(traffic_interfaces)),
        spawn: Box::new(EtwSpawnWatcher::new()),
        processes: Box::new(SysinfoProcessSource::new()),
        interfaces: Box::new(SysinfoInterfaceProvider::new()),
        helper: Box::new(WindowsHelperInstaller::new()),
        clock: Arc::new(SystemClock::new()),
    }
}

/// Build only the helper installer, without constructing the other ports.
#[cfg(target_os = "macos")]
pub fn build_helper() -> Box<dyn ncc_core::HelperInstaller> {
    Box::new(macos_stub::MacosHelperInstaller)
}

/// Build the platform bundle for macOS (process/interface monitoring; enforcement
/// and traffic capture are not yet implemented on macOS).
#[cfg(target_os = "macos")]
pub fn build_platform() -> Platform {
    Platform {
        enforcer: Box::new(macos_stub::MacosEnforcer),
        traffic: Box::new(macos_stub::MacosTrafficSource),
        spawn: Box::new(NullSpawnWatcher::new()),
        processes: Box::new(SysinfoProcessSource::new()),
        interfaces: Box::new(SysinfoInterfaceProvider::new()),
        helper: Box::new(macos_stub::MacosHelperInstaller),
        clock: Arc::new(SystemClock::new()),
    }
}

#[cfg(target_os = "macos")]
mod macos_stub {
    use async_trait::async_trait;
    use ncc_core::{
        AllowedUser, ApplyReport, DesiredState, EnforceError, Enforcer, EnforcerCapabilities,
        HelperInstaller, HelperStatus, InstallError, SourceError, TrafficBatch, TrafficCaps,
        TrafficSource,
    };
    use ncc_types::InterfaceSelection;
    use tokio::sync::mpsc;

    pub struct MacosEnforcer;

    #[async_trait]
    impl Enforcer for MacosEnforcer {
        async fn init(&mut self) -> Result<EnforcerCapabilities, EnforceError> {
            Ok(EnforcerCapabilities::unavailable(
                "enforcement is not yet implemented on macOS",
            ))
        }

        async fn apply(&mut self, _desired: &DesiredState) -> Result<ApplyReport, EnforceError> {
            Ok(ApplyReport::default())
        }

        async fn clear_all(&mut self) -> Result<(), EnforceError> {
            Ok(())
        }

        async fn shutdown(&mut self, _cleanup: bool) {}
    }

    pub struct MacosTrafficSource;

    #[async_trait]
    impl TrafficSource for MacosTrafficSource {
        fn capabilities(&self) -> TrafficCaps {
            TrafficCaps {
                supported: false,
                per_interface: false,
                notes: vec!["per-process traffic capture is not yet implemented on macOS".into()],
            }
        }

        async fn start(
            &mut self,
            _sel: InterfaceSelection,
            _out: mpsc::Sender<TrafficBatch>,
        ) -> Result<(), SourceError> {
            Ok(())
        }

        async fn reconfigure(&mut self, _sel: InterfaceSelection) -> Result<(), SourceError> {
            Ok(())
        }

        async fn stop(&mut self) {}
    }

    pub struct MacosHelperInstaller;

    #[async_trait]
    impl HelperInstaller for MacosHelperInstaller {
        async fn status(&self) -> HelperStatus {
            HelperStatus::NotInstalled
        }

        async fn install(&self, _allowed: AllowedUser) -> Result<(), InstallError> {
            Err(InstallError::Failed(
                "helper installation is not yet implemented on macOS".to_string(),
            ))
        }

        async fn uninstall(&self) -> Result<(), InstallError> {
            Err(InstallError::Failed(
                "helper installation is not yet implemented on macOS".to_string(),
            ))
        }
    }
}
