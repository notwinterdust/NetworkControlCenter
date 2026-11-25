//! systemd unit registration for the privileged helper.

use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};

pub const UNIT_NAME: &str = "ncc-daemon.service";
pub const UNIT_PATH: &str = "/etc/systemd/system/ncc-daemon.service";
pub const INSTALLED_PATH: &str = "/usr/lib/ncc/ncc-daemon";

pub fn write_unit() -> Result<()> {
    let unit = format!(
        "[Unit]\n\
         Description=ncc privileged helper\n\
         After=network.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={INSTALLED_PATH} run\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         RuntimeDirectory=ncc\n\
         RuntimeDirectoryMode=0755\n\
         StateDirectory=ncc\n\
         StateDirectoryMode=0700\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n"
    );
    std::fs::write(UNIT_PATH, unit).with_context(|| format!("could not write {UNIT_PATH}"))?;
    Ok(())
}

pub fn daemon_reload() -> Result<()> {
    run(&["daemon-reload"])
}

pub fn enable_start() -> Result<()> {
    run(&["enable", UNIT_NAME])?;
    run(&["restart", UNIT_NAME])
}

pub fn stop() -> Result<()> {
    // A service that is not running is not an error.
    let _ = run(&["stop", UNIT_NAME]);
    Ok(())
}

pub fn disable() -> Result<()> {
    let _ = run(&["disable", UNIT_NAME]);
    Ok(())
}

pub fn remove_unit() -> Result<()> {
    match std::fs::remove_file(UNIT_PATH) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("could not remove {UNIT_PATH}")),
    }
}

pub fn copy_self_to_install_path(source: &Path) -> Result<()> {
    if source == Path::new(INSTALLED_PATH) {
        return Ok(());
    }
    if let Some(parent) = Path::new(INSTALLED_PATH).parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(source, INSTALLED_PATH)
        .with_context(|| format!("could not copy {source:?} to {INSTALLED_PATH}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(INSTALLED_PATH, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn run(args: &[&str]) -> Result<()> {
    let output = Command::new("systemctl")
        .args(args)
        .output()
        .context("could not run systemctl")?;
    if output.status.success() {
        return Ok(());
    }
    bail!(
        "systemctl {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    )
}
