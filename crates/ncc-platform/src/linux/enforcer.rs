//! The Linux [`Enforcer`]: one cgroup v2 "blocked" cgroup plus the nftables
//! ruleset that drops everything inside it.
//!
//! [`Enforcer`]: ncc_core::Enforcer

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use ncc_core::{
    ApplyReport, DesiredState, EnforceError, Enforcer, EnforcerCapabilities, Granularity,
};
use ncc_types::{ProcessKey, RateLimit};

use super::cgroup::CgroupManager;
use super::nft::NftManager;

/// A `/proc/<pid>` start time must be within this many seconds of the recorded
/// one, otherwise the pid was reused and the entry is skipped.
const IDENTITY_TOLERANCE_SECS: u64 = 2;

/// What `LinuxEnforcer` currently has applied, so `apply` can diff against it.
#[derive(Debug, Default)]
pub struct LinuxApplied {
    /// Blocked key -> the cgroup directory the process came from.
    pub moved: HashMap<ProcessKey, PathBuf>,
    pub global: bool,
    pub rate_limit: RateLimit,
}

/// cgroup v2 + nftables enforcement.
pub struct LinuxEnforcer {
    cgroup: CgroupManager,
    nft: NftManager,
    applied: LinuxApplied,
}

impl LinuxEnforcer {
    pub fn new() -> Self {
        Self {
            cgroup: CgroupManager::new(),
            nft: NftManager::new(),
            applied: LinuxApplied::default(),
        }
    }
}

impl Default for LinuxEnforcer {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Enforcer for LinuxEnforcer {
    async fn init(&mut self) -> Result<EnforcerCapabilities, EnforceError> {
        self.nft.ensure_installed()?;
        self.cgroup.ensure_ready()?;
        // Install the static ruleset (the cgroup drop rule, no global drop) so the
        // first apply only has to toggle what it needs.
        self.nft.set_global(false)?;
        self.applied = LinuxApplied::default();
        Ok(EnforcerCapabilities {
            granularity: Granularity::Pid,
            supported: true,
            prearm_exe_rules: false,
            notes: vec![
                "Linux: new matching processes are caught after exec, tiny leak window".to_string(),
            ],
        })
    }

    async fn apply(&mut self, desired: &DesiredState) -> Result<ApplyReport, EnforceError> {
        let mut report = ApplyReport::default();

        // Drop entries whose process vanished since the last apply; a fresh process
        // that reuses the pid is a different one and must not be trusted.
        self.applied
            .moved
            .retain(|key, _| Path::new(&proc_path(key.pid)).exists());

        if desired.global_block != self.applied.global
            || desired.global_rate_limit != self.applied.rate_limit
        {
            match self
                .nft
                .apply_global(desired.global_block, desired.global_rate_limit)
            {
                Ok(()) => {
                    self.applied.global = desired.global_block;
                    self.applied.rate_limit = desired.global_rate_limit;
                }
                Err(err) => {
                    report.global_ok = false;
                    tracing::warn!(error = %err, "could not update global nftables state");
                }
            }
        }

        // Release everything that is no longer desired.
        let to_release: Vec<(ProcessKey, PathBuf)> = self
            .applied
            .moved
            .iter()
            .filter(|(key, _)| !desired.blocked_pids.contains(key))
            .map(|(key, orig)| (*key, orig.clone()))
            .collect();
        for (key, orig) in to_release {
            let dest = if orig.exists() {
                orig
            } else {
                self.cgroup.root.clone()
            };
            match self.cgroup.move_pid(key.pid, &dest) {
                Ok(()) => {
                    self.applied.moved.remove(&key);
                }
                // Already gone: nothing left to release.
                Err(err) if is_gone(&err) => {
                    self.applied.moved.remove(&key);
                }
                // Keep it so the next apply retries.
                Err(err) => report.failed_pids.push((key, err.to_string())),
            }
        }

        // Acquire everything newly desired.
        let to_block: Vec<ProcessKey> = desired
            .blocked_pids
            .iter()
            .filter(|key| !self.applied.moved.contains_key(key))
            .copied()
            .collect();
        for key in to_block {
            // Guard against PID reuse between the scan and this call.
            if !identity_matches(key) {
                continue;
            }
            let orig = match self.cgroup.original_cgroup_of(key.pid) {
                Ok(path) => path,
                Err(err) if is_gone(&err) => continue,
                Err(err) => {
                    report.failed_pids.push((key, err.to_string()));
                    continue;
                }
            };
            match self.cgroup.move_pid(key.pid, &self.cgroup.blocked_dir) {
                Ok(()) => {
                    self.applied.moved.insert(key, orig);
                }
                Err(err) if is_gone(&err) => {}
                Err(err) => report.failed_pids.push((key, err.to_string())),
            }
        }

        Ok(report)
    }

    async fn clear_all(&mut self) -> Result<(), EnforceError> {
        let report = self.apply(&DesiredState::default()).await?;
        if report.global_ok {
            Ok(())
        } else {
            Err(EnforceError::Failed(
                "the global block could not be lifted".to_string(),
            ))
        }
    }

    async fn shutdown(&mut self, cleanup: bool) {
        if !cleanup {
            // Fail-closed: enforcement stays in place when we are only stopping.
            return;
        }
        if self.apply(&DesiredState::default()).await.is_err() {
            tracing::warn!("could not lift enforcement while shutting down");
        }
        if let Err(err) = self.nft.delete_table() {
            tracing::warn!(error = %err, "could not delete the nft table");
        }
        if let Err(err) = self.cgroup.remove_blocked_dir() {
            tracing::warn!(error = %err, "could not remove the blocked cgroup");
        }
    }
}

fn proc_path(pid: u32) -> String {
    format!("/proc/{pid}")
}

/// `true` when the error means the process (or its cgroup) is already gone, so
/// there is nothing left to do.
fn is_gone(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(libc::ESRCH) | Some(libc::ENOENT))
}

/// Re-read `/proc/<pid>/stat` and compare the start time with the recorded one.
fn identity_matches(key: ProcessKey) -> bool {
    match proc_start_time_secs(key.pid) {
        Some(actual) => actual.abs_diff(key.start_time) <= IDENTITY_TOLERANCE_SECS,
        // Unreadable start time: the process is gone or not ours, so skip it.
        None => false,
    }
}

/// `boot_time + starttime / CLK_TCK`, the same value `sysinfo` reports.
fn proc_start_time_secs(pid: u32) -> Option<u64> {
    let boot_time = procfs::boot_time_secs().ok()?;
    let stat = procfs::process::Process::new(pid as i32).ok()?.stat().ok()?;
    let ticks = procfs::ticks_per_second();
    Some(boot_time + stat.starttime.checked_div(ticks)?)
}
