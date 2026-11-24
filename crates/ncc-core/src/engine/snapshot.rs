//! Builds the `Snapshot` sent to the UI on every tick and after every mutation.

use ncc_types::{
    BlockReason, DaemonInfo, EngineEvent, GlobalStatus, ProcessView, RuleId, Snapshot,
    PROTOCOL_VERSION,
};

use crate::tracker::ProcessRecord;

use super::EngineState;

/// Bump `seq`, build, and broadcast. A send with no subscriber is not an error.
pub fn publish_state(state: &mut EngineState) {
    state.seq += 1;
    let snapshot = build_snapshot(state);
    let _ = state.events.send(EngineEvent::State { snapshot });
}

pub fn build_snapshot(state: &EngineState) -> Snapshot {
    let now_ms = state.clock.now_ms();

    let global_rule_id: Option<RuleId> = state
        .rules
        .global_rule()
        .map(|rule| rule.id.clone())
        .filter(|_| state.global.is_on());

    let mut processes: Vec<ProcessView> = state
        .tracker
        .listable()
        .map(|record| process_view(record, &global_rule_id))
        .collect();
    processes.sort_by_key(|view| view.pid);

    Snapshot {
        seq: state.seq,
        ts_ms: now_ms,
        processes,
        interfaces: state.interfaces.clone(),
        rules: state.rules.ordered(),
        settings: state.settings.clone(),
        global: global_status(state),
        capabilities: state.caps.clone(),
        daemon: DaemonInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_version: PROTOCOL_VERSION,
            os: std::env::consts::OS.to_string(),
            started_at_ms: state.started_at_ms,
            mode: state.cfg.mode.as_str().to_string(),
        },
        safe_mode: state.safe_mode,
    }
}

/// `enabled` is `true` in `On` and in `PendingConfirm`. The deadline is an absolute unix ms.
pub(crate) fn global_status(state: &EngineState) -> GlobalStatus {
    let deadline = state.global.pending_deadline().map(|deadline| {
        let remaining = deadline.saturating_duration_since(state.clock.now_instant());
        state.clock.now_ms() + remaining.as_millis() as i64
    });
    GlobalStatus {
        enabled: state.global.is_on(),
        pending_confirm_deadline_ms: deadline,
    }
}

fn process_view(record: &ProcessRecord, global_rule_id: &Option<RuleId>) -> ProcessView {
    let mut reasons: Vec<BlockReason> = Vec::new();
    for id in &record.direct_rules {
        reasons.push(BlockReason {
            rule_id: id.clone(),
            inherited: false,
        });
    }
    for id in &record.inherited_rules {
        if !record.direct_rules.contains(id) {
            reasons.push(BlockReason {
                rule_id: id.clone(),
                inherited: true,
            });
        }
    }
    if let Some(id) = global_rule_id {
        reasons.push(BlockReason {
            rule_id: id.clone(),
            inherited: false,
        });
    }

    ProcessView {
        id: record.key.id(),
        pid: record.raw.pid,
        start_time: record.raw.start_time,
        ppid: record.raw.ppid,
        name: record.raw.name.clone(),
        exe: record.raw.exe.clone(),
        up_bytes_per_sec: record.rate_up,
        down_bytes_per_sec: record.rate_down,
        total_up_bytes: record.total_up,
        total_down_bytes: record.total_down,
        block_state: record.block_state.clone(),
        reasons,
    }
}
