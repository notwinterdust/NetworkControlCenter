//! The nftables ruleset that drops traffic of the blocked cgroup.

use std::io::Write;
use std::process::{Command, Stdio};

use ncc_core::EnforceError;
use ncc_types::RateLimit;

use super::cgroup::BLOCKED_CGROUP;

/// Name of the `inet` table we own. Nothing else in this table is touched.
pub const NFT_TABLE: &str = "ncc";

#[derive(Debug, Default, Clone, Copy)]
pub struct NftManager;

impl NftManager {
    pub fn new() -> Self {
        Self
    }

    /// `nft --version` must run, otherwise nftables is not usable on this host.
    pub fn ensure_installed(&self) -> Result<(), EnforceError> {
        match Command::new("nft")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(EnforceError::Unsupported(format!(
                "nftables not installed (nft --version exited with {status})"
            ))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(EnforceError::Unsupported("nftables not installed".to_string()))
            }
            Err(err) => Err(EnforceError::Failed(format!("nft --version: {err}"))),
        }
    }

    /// Install or rewrite the whole ruleset, with or without the global drop rule
    /// and optional global bandwidth limits.
    ///
    /// The whole file is one atomic nftables transaction, so a running ruleset is
    /// never left half-applied.
    pub fn set_global(&self, global: bool) -> Result<(), EnforceError> {
        self.apply_global(global, RateLimit::default())
    }

    /// Install or rewrite the whole ruleset with global block and rate limits.
    pub fn apply_global(&self, global: bool, rate_limit: RateLimit) -> Result<(), EnforceError> {
        self.apply_script(&ruleset_with_limits(global, rate_limit))
    }

    /// Drop the table entirely. A missing table is not an error.
    pub fn delete_table(&self) -> Result<(), EnforceError> {
        let output = Command::new("nft")
            .args(["delete", "table", "inet", NFT_TABLE])
            .output()
            .map_err(|err| EnforceError::Failed(format!("nft delete table: {err}")))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("No such file or directory") {
            return Ok(());
        }
        Err(EnforceError::Failed(format!(
            "nft delete table inet {NFT_TABLE}: {}",
            stderr.trim()
        )))
    }

    fn apply_script(&self, script: &str) -> Result<(), EnforceError> {
        let mut child = Command::new("nft")
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| EnforceError::Failed(format!("spawn nft: {err}")))?;
        {
            let stdin = child
                .stdin
                .as_mut()
                .ok_or_else(|| EnforceError::Failed("nft stdin unavailable".to_string()))?;
            stdin
                .write_all(script.as_bytes())
                .map_err(|err| EnforceError::Failed(format!("write nft script: {err}")))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|err| EnforceError::Failed(format!("nft: {err}")))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(EnforceError::Failed(format!(
                "nft -f -: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }
}

/// The ruleset defined by `enforcer_apply_linux`. The cgroup rule is static; only
/// the `drop` line and optional rate-limit rules toggle with the global switches.
pub fn ruleset(global: bool) -> String {
    ruleset_with_limits(global, RateLimit::default())
}

/// Builds the nftables script for `global` block and `rate_limit` (KB/s).
pub fn ruleset_with_limits(global: bool, rate_limit: RateLimit) -> String {
    let mut lines = vec![
        format!("add table inet {NFT_TABLE}"),
        format!("delete table inet {NFT_TABLE}"),
        format!("table inet {NFT_TABLE} {{"),
        "  chain out {".to_string(),
        "    type filter hook output priority -10; policy accept;".to_string(),
        "    oifname \"lo\" accept".to_string(),
    ];
    if global {
        lines.push("    drop".to_string());
    } else if let Some(kbps) = rate_limit.up_kbps {
        if kbps == 0 {
            lines.push("    drop".to_string());
        } else {
            lines.push(format!("    limit rate over {kbps} kbytes/second drop"));
        }
    }
    lines.push(format!(
        "    socket cgroupv2 level 1 \"{BLOCKED_CGROUP}\" drop"
    ));
    lines.push("  }".to_string());
    lines.push("  chain in {".to_string());
    lines.push("    type filter hook input priority -10; policy accept;".to_string());
    lines.push("    iifname \"lo\" accept".to_string());
    if global {
        lines.push("    drop".to_string());
    } else if let Some(kbps) = rate_limit.down_kbps {
        if kbps == 0 {
            lines.push("    drop".to_string());
        } else {
            lines.push(format!("    limit rate over {kbps} kbytes/second drop"));
        }
    }
    lines.push(format!(
        "    socket cgroupv2 level 1 \"{BLOCKED_CGROUP}\" drop"
    ));
    lines.push("  }".to_string());
    lines.push("}".to_string());

    let mut script = lines.join("\n");
    script.push('\n');
    script
}
