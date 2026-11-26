//! OS service integration. Linux uses systemd, Windows uses the SCM.

#[cfg(target_os = "linux")]
pub mod linux_systemd;

#[cfg(windows)]
pub mod windows_scm;

/// Where `install` places the helper binary. Used to protect our own image.
#[cfg(target_os = "linux")]
pub fn installed_path() -> std::path::PathBuf {
    std::path::PathBuf::from(linux_systemd::INSTALLED_PATH)
}

/// Where `install` places the helper binary. Used to protect our own image.
#[cfg(windows)]
pub fn installed_path() -> std::path::PathBuf {
    windows_scm::installed_path()
}

/// Where `install` places the helper binary on macOS.
#[cfg(target_os = "macos")]
pub fn installed_path() -> std::path::PathBuf {
    std::path::PathBuf::from("/usr/local/bin/ncc-daemon")
}
