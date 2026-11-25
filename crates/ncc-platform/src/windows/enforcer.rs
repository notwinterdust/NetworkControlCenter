//! The Windows [`Enforcer`]: WFP filters at ALE layers, keyed by image path.
//!
//! [`Enforcer`]: ncc_core::Enforcer

use std::collections::HashMap;

use async_trait::async_trait;
use ncc_core::{
    ApplyReport, DesiredState, EnforceError, Enforcer, EnforcerCapabilities, Granularity,
};

use super::wfp::{group_enumerated, WfpError, WfpSession};

/// What `WindowsEnforcer` currently has installed, so `apply` can diff against it.
#[derive(Debug, Default)]
pub struct WindowsApplied {
    /// Normalized image path -> the four filter ids that block it.
    pub images: HashMap<String, Vec<u64>>,
    /// Ids of the global block/loopback pair.
    pub global: Vec<u64>,
}

/// WFP enforcement. Blocks by program path, so every instance of a blocked exe is
/// stopped, and rules can be pre-armed for images that are not running yet.
pub struct WindowsEnforcer {
    /// Present only after a successful `init`; opening the engine needs an
    /// elevated token, so it cannot be done in the constructor.
    wfp: Option<WfpSession>,
    applied: WindowsApplied,
}

impl WindowsEnforcer {
    pub fn new() -> Self {
        Self {
            wfp: None,
            applied: WindowsApplied::default(),
        }
    }
}

impl Default for WindowsEnforcer {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Enforcer for WindowsEnforcer {
    async fn init(&mut self) -> Result<EnforcerCapabilities, EnforceError> {
        let wfp = WfpSession::open()?;
        wfp.ensure_provider_and_sublayer()?;
        // Re-adopt the filters a previous run left behind so `apply` can drop the
        // ones that are no longer wanted instead of stacking duplicates.
        let existing = wfp.enumerate_ours()?;
        let (images, global) = group_enumerated(&existing);
        self.applied = WindowsApplied { images, global };
        self.wfp = Some(wfp);
        Ok(EnforcerCapabilities {
            granularity: Granularity::Image,
            supported: true,
            prearm_exe_rules: true,
            notes: vec![
                "Windows blocks by program path: all instances of the same exe are blocked"
                    .to_string(),
            ],
        })
    }

    async fn apply(&mut self, desired: &DesiredState) -> Result<ApplyReport, EnforceError> {
        let Some(wfp) = self.wfp.as_ref() else {
            // `init` never succeeded, so there is nothing to enforce with. Report
            // the global block as failed but do not error, which would retry.
            let mut report = ApplyReport::default();
            report.global_ok = !desired.global_block;
            return Ok(report);
        };

        let mut report = ApplyReport::default();
        wfp.transaction_begin()?;

        // Global block: install or remove the whole pair atomically.
        if desired.global_block && self.applied.global.is_empty() {
            match wfp.add_global_block() {
                Ok(ids) => self.applied.global = ids,
                Err(err) => {
                    report.global_ok = false;
                    tracing::warn!(error = %err, "could not install the global block");
                }
            }
        } else if !desired.global_block && !self.applied.global.is_empty() {
            if let Err(err) = wfp.remove_filters(&self.applied.global) {
                report.global_ok = false;
                tracing::warn!(error = %err, "could not lift the global block");
            } else {
                self.applied.global.clear();
            }
        }

        // Release images that are no longer desired.
        let to_release: Vec<(String, Vec<u64>)> = self
            .applied
            .images
            .iter()
            .filter(|(path, _)| !desired.blocked_images.contains(*path))
            .map(|(path, ids)| (path.clone(), ids.clone()))
            .collect();
        for (path, ids) in to_release {
            match wfp.remove_filters(&ids) {
                Ok(()) => {
                    self.applied.images.remove(&path);
                }
                Err(err) => report.failed_images.push((path, err.to_string())),
            }
        }

        // Acquire images that are newly desired.
        let to_block: Vec<String> = desired
            .blocked_images
            .iter()
            .filter(|path| !self.applied.images.contains_key(*path))
            .cloned()
            .collect();
        for path in to_block {
            match wfp.add_image_block(&path) {
                Ok(ids) => {
                    self.applied.images.insert(path, ids);
                }
                // The image is not on disk yet: it will be installed on a later apply.
                Err(WfpError::Missing) => report.pending_images.push(path),
                Err(WfpError::Failed(message)) => report.failed_images.push((path, message)),
            }
        }

        wfp.transaction_commit()?;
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
        // Removing the filters makes them non-persistent again, so nothing is left
        // behind for the next `init` to re-adopt.
        if let Err(err) = self.clear_all().await {
            tracing::warn!(error = %err, "could not clear enforcement while shutting down");
        }
    }
}
