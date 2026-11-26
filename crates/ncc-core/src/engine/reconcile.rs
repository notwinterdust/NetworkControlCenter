//! `reconcile`: build the desired state, apply it when it changed, derive block states and retries.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ncc_types::{BlockState, NoticeLevel, ProcessKey};

use crate::desired::{is_protected, DesiredStateBuilder};
use crate::ports::{ApplyReport, DesiredState, EnforcerCapabilities};
use crate::rules::matcher;
use crate::tracker::ProcessRecord;

use super::{push_notice, EngineState, RetryState};

/// Attempts before the engine gives up until the next state change.
pub const MAX_RETRY_ATTEMPTS: u8 = 5;

const APPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// The only place `block_state` is written, and the only caller of `Enforcer::apply`.
pub async fn reconcile(state: &mut EngineState) {
    let enforcer_caps = EnforcerCapabilities {
        granularity: state.caps.block_granularity,
        supported: state.caps.enforcement_supported,
        prearm_exe_rules: state.caps.prearm_exe_rules,
        notes: state.caps.notes.clone(),
    };

    let (mut desired, unenforceable) = DesiredStateBuilder::build(
        &state.tracker,
        &state.rules,
        state.global.is_on(),
        &enforcer_caps,
        state.cfg.own_pid,
        &state.cfg.protected_images,
    );
    desired.global_rate_limit = state.settings.global_rate_limit;

    state.unenforceable_map = unenforceable
        .into_iter()
        .map(|item| (item.key, item.message))
        .collect();

    let needs_apply = state.last_applied.as_ref() != Some(&desired) || state.force_apply;
    if needs_apply {
        state.force_apply = false;
        let outcome = tokio::time::timeout(APPLY_TIMEOUT, state.enforcer.apply(&desired)).await;
        match outcome {
            Ok(Ok(report)) => {
                state.last_applied = Some(desired.clone());
                let failed = failed_map_from_report(state, &report);
                state.failed_map = failed;
                state.retry_on_spawn = !report.pending_images.is_empty();
                state.apply_error = None;
                state.retry = None;
                state.last_failure_notice = None;
                if !report.global_ok && desired.global_block {
                    state.apply_error = Some("global block failed".to_string());
                }
            }
            Ok(Err(error)) => schedule_retry(state, error.to_string()),
            Err(_) => schedule_retry(state, "enforcement apply timed out".to_string()),
        }
    }

    derive_block_states(state);
    notify_unenforceable(state);
}

fn failed_map_from_report(
    state: &mut EngineState,
    report: &ApplyReport,
) -> HashMap<ProcessKey, String> {
    let mut failed: HashMap<ProcessKey, String> = HashMap::new();
    for (key, message) in &report.failed_pids {
        failed.insert(*key, message.clone());
    }
    if !report.failed_images.is_empty() {
        let images: Vec<(String, String)> = report
            .failed_images
            .iter()
            .map(|(path, message)| (matcher::normalize_path(path), message.clone()))
            .collect();
        for record in state.tracker.values_mut() {
            let Some(exe) = &record.raw.exe else {
                continue;
            };
            let normalized = matcher::normalize_path(exe);
            if let Some((_, message)) = images.iter().find(|(path, _)| *path == normalized) {
                failed.insert(record.key, message.clone());
            }
        }
    }
    failed
}

fn schedule_retry(state: &mut EngineState, message: String) {
    state.apply_error = Some(message.clone());
    let attempt = state.retry.map_or(1, |retry| retry.attempt + 1);
    if attempt <= MAX_RETRY_ATTEMPTS {
        let backoff = 1u64 << (attempt - 1);
        let next_at = state.clock.now_instant() + Duration::from_secs(backoff);
        state.retry = Some(RetryState { attempt, next_at });
    } else {
        state.retry = None;
    }
    if state.last_failure_notice.as_deref() != Some(message.as_str()) {
        state.last_failure_notice = Some(message.clone());
        push_notice(
            state,
            NoticeLevel::Error,
            format!("Enforcement failed: {message}"),
        );
    }
}

fn derive_block_states(state: &mut EngineState) {
    let global_on = state.global.is_on();
    let own_pid = state.cfg.own_pid;
    let protected = state.cfg.protected_images.clone();
    let unenforceable = state.unenforceable_map.clone();
    let failed = state.failed_map.clone();
    let apply_error = state.apply_error.clone();
    let last_applied = state.last_applied.clone();

    for record in state.tracker.values_mut() {
        let has_rules = !record.direct_rules.is_empty() || !record.inherited_rules.is_empty();
        let wants = (global_on || has_rules) && !is_protected(record, own_pid, &protected);
        record.block_state = if !wants {
            BlockState::Allowed
        } else if let Some(message) = unenforceable.get(&record.key) {
            BlockState::Failed {
                message: message.clone(),
            }
        } else if let Some(message) = failed.get(&record.key) {
            BlockState::Failed {
                message: message.clone(),
            }
        } else if let Some(message) = &apply_error {
            BlockState::Failed {
                message: message.clone(),
            }
        } else if is_covered(&last_applied, record) {
            BlockState::Blocked
        } else {
            BlockState::Pending
        };
    }
}

fn is_covered(last_applied: &Option<DesiredState>, record: &ProcessRecord) -> bool {
    let Some(desired) = last_applied else {
        return false;
    };
    if desired.global_block {
        return true;
    }
    if desired.blocked_pids.contains(&record.key) {
        return true;
    }
    if let Some(exe) = &record.raw.exe {
        if desired
            .blocked_images
            .contains(&matcher::normalize_path(exe))
        {
            return true;
        }
    }
    false
}

fn notify_unenforceable(state: &mut EngineState) {
    let alive: HashSet<ProcessKey> = state.tracker.all_keys().into_iter().collect();
    state
        .notified_unenforceable
        .retain(|key| alive.contains(key));

    let mut fresh: Vec<ProcessKey> = state
        .unenforceable_map
        .keys()
        .filter(|key| !state.notified_unenforceable.contains(key))
        .copied()
        .collect();
    fresh.sort();
    for key in fresh {
        if state.notified_unenforceable.insert(key) {
            if let Some(message) = state.unenforceable_map.get(&key).cloned() {
                push_notice(
                    state,
                    NoticeLevel::Warning,
                    format!("{}: {}", key.id(), message),
                );
            }
        }
    }
}
