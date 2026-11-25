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
