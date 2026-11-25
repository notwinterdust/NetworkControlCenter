//! cgroup v2 manipulation: every blocked process is moved into one dedicated
//! cgroup that the nftables ruleset matches on.

use std::io;
use std::path::{Path, PathBuf};

use ncc_core::EnforceError;

/// Name of the cgroup v2 directory the nftables rule points at.
pub const BLOCKED_CGROUP: &str = "ncc-blocked";

/// Owns the cgroup hierarchy paths and the three file operations enforcement needs.
#[derive(Debug, Clone)]
pub struct CgroupManager {
    /// Usually `/sys/fs/cgroup`.
    pub root: PathBuf,
    /// Usually `/sys/fs/cgroup/ncc-blocked`.
    pub blocked_dir: PathBuf,
}

impl CgroupManager {
    pub fn new() -> Self {
        let root = PathBuf::from("/sys/fs/cgroup");
        let blocked_dir = root.join(BLOCKED_CGROUP);
        Self { root, blocked_dir }
    }

    /// cgroup v2 must be mounted, the blocked cgroup must exist and must be empty
    /// of leftovers from a previous (possibly crashed) run.
    pub fn ensure_ready(&self) -> Result<(), EnforceError> {
        if !self.root.join("cgroup.controllers").exists() {
            return Err(EnforceError::Unsupported("cgroup v2 required".to_string()));
        }
        std::fs::create_dir_all(&self.blocked_dir).map_err(|err| {
            EnforceError::Failed(format!("create {}: {err}", self.blocked_dir.display()))
        })?;
        let procs = self.blocked_dir.join("cgroup.procs");
        if !procs.exists() {
            return Err(EnforceError::Failed(format!(
                "{} is not a cgroup v2 directory",
                self.blocked_dir.display()
            )));
        }

        // Send every leftover pid back to the root cgroup; apply() re-acquires the
        // ones that are still desired.
        let leftovers = std::fs::read_to_string(&procs)
            .map_err(|err| EnforceError::Failed(format!("read {}: {err}", procs.display())))?;
        let root_procs = self.root.join("cgroup.procs");
        for pid in leftovers
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if let Err(err) = std::fs::write(&root_procs, pid) {
                tracing::debug!(pid, error = %err, "leftover pid stayed in the blocked cgroup");
            }
        }
        Ok(())
    }

    /// The cgroup the process lived in before we moved it, read from
    /// `/proc/<pid>/cgroup` (v2 lines look like `0::/user.slice/...`).
    pub fn original_cgroup_of(&self, pid: u32) -> io::Result<PathBuf> {
        let content = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
        for line in content.lines() {
            if let Some(relative) = line.strip_prefix("0::") {
                return Ok(self.root.join(relative.trim_start_matches('/')));
            }
        }
        Ok(self.root.clone())
    }

    /// Move the process and all of its threads by writing its pid to `cgroup.procs`.
    pub fn move_pid(&self, pid: u32, dest: &Path) -> io::Result<()> {
        std::fs::write(dest.join("cgroup.procs"), pid.to_string())
    }

    /// Remove the blocked cgroup directory (it must be empty).
    pub fn remove_blocked_dir(&self) -> Result<(), EnforceError> {
        if !self.blocked_dir.exists() {
            return Ok(());
        }
        std::fs::remove_dir(&self.blocked_dir).map_err(|err| {
            EnforceError::Failed(format!("rmdir {}: {err}", self.blocked_dir.display()))
        })
    }
}

impl Default for CgroupManager {
    fn default() -> Self {
        Self::new()
    }
}
