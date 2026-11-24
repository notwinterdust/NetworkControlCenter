//! Builds the declarative `DesiredState` from the tracker and rule store.

use ncc_types::{Granularity, ProcessKey, RuleScope};

use crate::ports::{DesiredState, EnforcerCapabilities};
use crate::rules::{matcher, RuleStore};
use crate::tracker::{ProcessRecord, ProcessTracker};

/// A process that wants to be blocked but that this platform cannot isolate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unenforceable {
    pub key: ProcessKey,
    pub message: String,
}

/// Never blockable: pid 0, the engine itself, kernel threads and protected images.
pub fn is_protected(record: &ProcessRecord, own_pid: u32, protected_images: &[String]) -> bool {
    let pid = record.raw.pid;
    if pid == 0 || pid == own_pid {
        return true;
    }
    match std::env::consts::OS {
        "linux" if pid == 2 || record.raw.ppid == 2 => return true,
        "windows" if pid == 4 => return true,
        _ => {}
    }
    if let Some(exe) = &record.raw.exe {
        let normalized = matcher::normalize_path(exe);
        if protected_images
            .iter()
            .any(|image| matcher::normalize_path(image) == normalized)
        {
            return true;
        }
    }
    false
}

pub struct DesiredStateBuilder;

impl DesiredStateBuilder {
    /// Pure function: same inputs always give the same `DesiredState` (BTreeSet determinism).
    pub fn build(
        tracker: &ProcessTracker,
        rules: &RuleStore,
        global_on: bool,
        caps: &EnforcerCapabilities,
        own_pid: u32,
        protected_images: &[String],
    ) -> (DesiredState, Vec<Unenforceable>) {
        let mut desired = DesiredState {
            global_block: global_on,
            ..Default::default()
        };
        let mut unenforceable = Vec::new();

        let wanted: Vec<&ProcessRecord> = tracker
            .all_keys()
            .into_iter()
            .filter_map(|key| tracker.get(&key))
            .filter(|record| {
                let has_rules =
                    !record.direct_rules.is_empty() || !record.inherited_rules.is_empty();
                has_rules && !is_protected(record, own_pid, protected_images)
            })
            .collect();

        if !caps.supported || caps.granularity == Granularity::None {
            for record in wanted {
                unenforceable.push(Unenforceable {
                    key: record.key,
                    message: "enforcement not supported on this platform".to_string(),
                });
            }
            return (desired, unenforceable);
        }

        if caps.granularity == Granularity::Pid {
            for record in wanted {
                desired.blocked_pids.insert(record.key);
            }
            return (desired, unenforceable);
        }

        // Granularity::Image
        for record in wanted {
            let Some(exe) = &record.raw.exe else {
                unenforceable.push(Unenforceable {
                    key: record.key,
                    message: "executable path unknown".to_string(),
                });
                continue;
            };
            let explicit = record.direct_rules.iter().any(|id| {
                rules
                    .get(id)
                    .is_some_and(|rule| matches!(rule.scope, RuleScope::Executable { .. }))
            });
            if !explicit && matcher::is_shared_image(exe) {
                unenforceable.push(Unenforceable {
                    key: record.key,
                    message: "shared system program cannot be isolated on this OS".to_string(),
                });
                continue;
            }
            desired.blocked_images.insert(matcher::normalize_path(exe));
        }

        // Pre-arm: enabled exact-path executable rules whose program is not running yet.
        for rule in rules.enabled_executable_rules() {
            if let RuleScope::Executable { pattern } = &rule.scope {
                if pattern.mode == ncc_types::PathMatchMode::ExactPath {
                    desired
                        .blocked_images
                        .insert(matcher::normalize_path(&pattern.path));
                }
            }
        }

        // A protected image is never blocked, even when an executable rule names it.
        for image in protected_images {
            desired
                .blocked_images
                .remove(&matcher::normalize_path(image));
        }

        (desired, unenforceable)
    }
}
