//! OS service integration. Linux (systemd) is implemented first.

#[cfg(target_os = "linux")]
pub mod linux_systemd;
