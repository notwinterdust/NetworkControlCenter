//! `EngineActor`: the biased `select!` loop and every handler it calls.

use std::collections::BTreeSet;
use std::time::Duration;

use ncc_types::{
    AddExecutableRuleRequest, BatchResult, BlockRequest, ExecutablePattern, GlobalStatus,
    InterfaceSelection, ItemOutcome, ItemResult, NoticeLevel, ProcessKey, RateLimit, Rule,
    RuleAction, RuleId, RuleScope, SetGlobalBlockRequest, SetGlobalRateLimitRequest, Settings,
    SettingsPatch, UnblockRequest,
};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use crate::desired::is_protected;
use crate::error::EngineError;
use crate::persistence::{SettingsFile, SCHEMA_VERSION};
use crate::ports::{RawProcess, SpawnEvent, TrafficBatch};
use crate::rules::matcher;

use super::{
    build_snapshot, global_status, new_rule_id, publish_state, push_notice, reconcile, Command,
    EngineState,
};

/// What woke the loop this iteration.
enum Wake {
    Command(Command),
    Spawn(SpawnEvent),
    Traffic(TrafficBatch),
    Refresh,
    Tick,
    GlobalDeadline,
    EnforceRetry,
    InterfacesPoll,
    /// A channel that can never fire again; nothing to do.
    Idle,
    /// All handles were dropped.
    Shutdown,
}

/// How a block request key was classified before mutating anything.
enum BlockPre {
    Missing,
    Protected,
    AlreadyManual,
    Ready,
}

pub struct EngineActor {
    state: EngineState,
    cmd_rx: mpsc::Receiver<Command>,
    spawn_rx: mpsc::Receiver<SpawnEvent>,
    traffic_rx: mpsc::Receiver<TrafficBatch>,
    refresh_timer: tokio::time::Interval,
    tick_timer: tokio::time::Interval,
    iface_timer: tokio::time::Interval,
    startup_notices: Vec<(NoticeLevel, String)>,
}

impl EngineActor {
    pub(crate) fn new(
        state: EngineState,
        cmd_rx: mpsc::Receiver<Command>,
        spawn_rx: mpsc::Receiver<SpawnEvent>,
        traffic_rx: mpsc::Receiver<TrafficBatch>,
        startup_notices: Vec<(NoticeLevel, String)>,
    ) -> Self {
        let refresh_ms = if state.caps.realtime_spawn { 1000 } else { 250 };
        let mut refresh_timer = tokio::time::interval(Duration::from_millis(refresh_ms));
        refresh_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut tick_timer =
            tokio::time::interval(Duration::from_millis(state.settings.tick_ms as u64));
        tick_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut iface_timer = tokio::time::interval(Duration::from_millis(5000));
        iface_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);

        Self {
            state,
            cmd_rx,
            spawn_rx,
            traffic_rx,
            refresh_timer,
            tick_timer,
            iface_timer,
            startup_notices,
        }
    }

    /// The biased `select!` loop. Each arm runs to completion before the next iteration.
    pub async fn run(&mut self) {
        for (level, message) in std::mem::take(&mut self.startup_notices) {
            push_notice(&mut self.state, level, message);
        }
        publish_state(&mut self.state);

        loop {
            let global_deadline = self.state.global.pending_deadline();
            let retry_at = self.state.retry.map(|retry| retry.next_at);

            let wake = tokio::select! {
                biased;
                maybe = self.cmd_rx.recv() => match maybe {
                    Some(cmd) => Wake::Command(cmd),
                    None => Wake::Shutdown,
                },
                maybe = self.spawn_rx.recv() => match maybe {
                    Some(event) => Wake::Spawn(event),
                    None => Wake::Idle,
                },
                maybe = self.traffic_rx.recv() => match maybe {
                    Some(batch) => Wake::Traffic(batch),
                    None => Wake::Idle,
                },
                _ = self.refresh_timer.tick() => Wake::Refresh,
                _ = self.tick_timer.tick() => Wake::Tick,
                _ = sleep_until_optional(global_deadline) => Wake::GlobalDeadline,
                _ = sleep_until_optional(retry_at) => Wake::EnforceRetry,
                _ = self.iface_timer.tick() => Wake::InterfacesPoll,
            };

            match wake {
                Wake::Shutdown => {
                    self.shutdown(false).await;
                    break;
                }
                Wake::Command(Command::Shutdown { cleanup, reply }) => {
                    self.shutdown(cleanup).await;
                    let _ = reply.send(Ok(()));
                    break;
                }
                Wake::Command(cmd) => self.on_command(cmd).await,
                Wake::Spawn(event) => self.on_spawn(event).await,
                Wake::Traffic(batch) => self.on_traffic(batch),
                Wake::Refresh => self.on_refresh().await,
                Wake::Tick => self.on_tick(),
                Wake::GlobalDeadline => self.on_global_deadline().await,
                Wake::EnforceRetry => self.on_enforce_retry().await,
                Wake::InterfacesPoll => self.on_interfaces_poll().await,
                Wake::Idle => {}
            }
        }
    }

    async fn on_command(&mut self, cmd: Command) {
        match cmd {
            Command::GetSnapshot(reply) => {
                let snapshot = build_snapshot(&self.state);
                let _ = reply.send(Ok(snapshot));
            }
            Command::BlockProcesses(req, reply) => {
                let items = self.block_processes(&req);
                self.reconcile_and_publish().await;
                let _ = reply.send(Ok(BatchResult { items }));
            }
            Command::UnblockProcesses(req, reply) => {
                let items = self.unblock_processes(&req);
                self.reconcile_and_publish().await;
                let _ = reply.send(Ok(BatchResult { items }));
            }
            Command::AddExecutableRule(req, reply) => {
                let _ = reply.send(self.add_executable_rule(req).await);
            }
            Command::RemoveRule(id, reply) => {
                let _ = reply.send(self.remove_rule(id).await);
            }
            Command::SetRuleEnabled(id, enabled, reply) => {
                let _ = reply.send(self.set_rule_enabled(id, enabled).await);
            }
            Command::SetGlobalBlock(req, reply) => {
                let _ = reply.send(self.set_global_block(req).await);
            }
            Command::ConfirmGlobal(reply) => {
                self.state.global.confirm();
                publish_state(&mut self.state);
                let _ = reply.send(Ok(global_status(&self.state)));
            }
            Command::SetInterface(selection, reply) => {
                let _ = reply.send(self.set_interface(selection).await);
            }
            Command::UpdateSettings(patch, reply) => {
                let _ = reply.send(self.update_settings(patch));
            }
            Command::SetGlobalRateLimit(req, reply) => {
                let _ = reply.send(self.set_global_rate_limit(req).await);
            }
            Command::ListInterfaces(reply) => {
                let _ = reply.send(Ok(self.state.interfaces.clone()));
            }
            Command::ResetEnforcement(reply) => {
                let _ = reply.send(self.reset_enforcement().await);
            }
            Command::Shutdown { reply, .. } => {
                let _ = reply.send(Ok(()));
            }
        }
    }

    // -- commands ---------------------------------------------------------

    fn block_processes(&mut self, req: &BlockRequest) -> Vec<ItemResult> {
        let now_ms = self.state.clock.now_ms();
        req.keys
            .iter()
            .map(|key| ItemResult {
                key: *key,
                outcome: self.block_one(*key, req.include_descendants, now_ms),
            })
            .collect()
    }

    fn block_one(
        &mut self,
        key: ProcessKey,
        include_descendants: bool,
        now_ms: i64,
    ) -> ItemOutcome {
        // Nothing can be enforced on a platform whose enforcer failed to initialise.
        if !self.state.caps.enforcement_supported {
            return ItemOutcome::Failed {
                error: EngineError::Unsupported(
                    "enforcement is not supported on this platform".to_string(),
                )
                .to_api(),
            };
        }

        let own_pid = self.state.cfg.own_pid;
        let protected_images = self.state.cfg.protected_images.clone();

        let pre = match self.state.tracker.get(&key) {
            None => BlockPre::Missing,
            Some(record) => {
                if is_protected(record, own_pid, &protected_images) {
                    BlockPre::Protected
                } else if self.state.rules.process_rule_for(&key).is_some() {
                    BlockPre::AlreadyManual
                } else {
                    BlockPre::Ready
                }
            }
        };

        match pre {
            BlockPre::Missing => ItemOutcome::Failed {
                error: EngineError::NotFound.to_api(),
            },
            BlockPre::Protected => ItemOutcome::Failed {
                error: EngineError::Protected(format!("process {} cannot be blocked", key.id()))
                    .to_api(),
            },
            BlockPre::AlreadyManual => ItemOutcome::Skipped {
                reason: "already blocked by a manual rule".to_string(),
            },
            BlockPre::Ready => {
                let rule = Rule {
                    id: new_rule_id(),
                    scope: RuleScope::Process { key },
                    action: RuleAction::Block,
                    enabled: true,
                    include_descendants,
                    note: None,
                    created_at_ms: now_ms,
                };
                let id = rule.id.clone();
                if let Err(err) = self.state.rules.add(rule.clone()) {
                    return ItemOutcome::Failed {
                        error: err.to_api(),
                    };
                }
                apply_rule_to_existing(&mut self.state, &rule);
                ItemOutcome::Done {
                    released_rule_ids: Vec::new(),
                    created_rule_id: Some(id),
                }
            }
        }
    }

    fn unblock_processes(&mut self, req: &UnblockRequest) -> Vec<ItemResult> {
        let global_on = self.state.global.is_on();
        req.keys
            .iter()
            .map(|key| ItemResult {
                key: *key,
                outcome: self.unblock_one(*key, global_on),
            })
            .collect()
    }

    fn unblock_one(&mut self, key: ProcessKey, global_on: bool) -> ItemOutcome {
        let Some(record) = self.state.tracker.get(&key) else {
            return ItemOutcome::Failed {
                error: EngineError::NotFound.to_api(),
            };
        };
        let blocked =
            global_on || !record.direct_rules.is_empty() || !record.inherited_rules.is_empty();
        if !blocked {
            return ItemOutcome::Skipped {
                reason: "not blocked".to_string(),
            };
        }

        let referenced: BTreeSet<RuleId> = record
            .direct_rules
            .iter()
            .chain(record.inherited_rules.iter())
            .cloned()
            .collect();

        let mut process_rule_ids: Vec<RuleId> = Vec::new();
        let mut blocked_by_other = false;
        for id in &referenced {
            match self.state.rules.get(id) {
                Some(rule) if matches!(rule.scope, RuleScope::Process { .. }) => {
                    process_rule_ids.push(id.clone());
                }
                Some(_) => blocked_by_other = true,
                None => {}
            }
        }

        if process_rule_ids.is_empty() {
            let reason = if blocked_by_other {
                "blocked by an executable rule: disable that rule instead".to_string()
            } else {
                "blocked by the global rule: disable it instead".to_string()
            };
            return ItemOutcome::Failed {
                error: EngineError::Conflict(reason).to_api(),
            };
        }

        for id in &process_rule_ids {
            let _ = self.state.rules.remove(id);
            self.state.tracker.strip_rule(id);
        }
        ItemOutcome::Done {
            released_rule_ids: process_rule_ids,
            created_rule_id: None,
        }
    }

    async fn add_executable_rule(
        &mut self,
        req: AddExecutableRuleRequest,
    ) -> Result<Rule, EngineError> {
        if let Some(note) = &req.note {
            if note.chars().count() > 200 {
                return Err(EngineError::invalid("note must be at most 200 characters"));
            }
        }
        let pattern = matcher::validate_pattern(&ExecutablePattern {
            path: req.path.clone(),
            mode: req.mode,
        })?;
        let rule = Rule {
            id: new_rule_id(),
            scope: RuleScope::Executable { pattern },
            action: RuleAction::Block,
            enabled: true,
            include_descendants: req.include_descendants,
            note: req.note.clone(),
            created_at_ms: self.state.clock.now_ms(),
        };
        self.state.rules.add(rule.clone())?;
        apply_rule_to_existing(&mut self.state, &rule);
        self.reconcile_and_publish().await;
        Ok(rule)
    }

    async fn remove_rule(&mut self, id: RuleId) -> Result<(), EngineError> {
        let rule = self.state.rules.remove(&id)?;
        self.state.tracker.strip_rule(&id);
        if matches!(rule.scope, RuleScope::Global) {
            self.state.global.disable();
        }
        self.reconcile_and_publish().await;
        Ok(())
    }

    async fn set_rule_enabled(&mut self, id: RuleId, enabled: bool) -> Result<Rule, EngineError> {
        let rule = self.state.rules.set_enabled(&id, enabled)?;
        match &rule.scope {
            RuleScope::Global => {
                if enabled {
                    let now = self.state.clock.now_instant();
                    self.state.global.enable(now, None);
                } else {
                    self.state.global.disable();
                }
            }
            _ if enabled => apply_rule_to_existing(&mut self.state, &rule),
            _ => {
                self.state.tracker.strip_rule(&id);
                self.state.tracker.prune_graveyard_rules(&self.state.rules);
            }
        }
        self.reconcile_and_publish().await;
        Ok(rule)
    }

    async fn set_global_block(
        &mut self,
        req: SetGlobalBlockRequest,
    ) -> Result<GlobalStatus, EngineError> {
        if !req.enabled {
            self.state.global.disable();
            if let Some(details) = self.global_rule_summary() {
                if details.1 {
                    let _ = self.state.rules.set_enabled(&details.0, false);
                }
            }
            self.reconcile_and_publish().await;
            return Ok(global_status(&self.state));
        }

        let confirm_within = match req.confirm_within_secs {
            Some(secs) if (5..=120).contains(&secs) => Some(Duration::from_secs(secs as u64)),
            Some(_) => {
                return Err(EngineError::invalid(
                    "confirm_within_secs must be between 5 and 120",
                ))
            }
            None => None,
        };

        match self.global_rule_summary() {
            Some((_id, true)) => {}
            Some((id, false)) => {
                self.state.rules.set_enabled(&id, true)?;
            }
            None => {
                let rule = Rule {
                    id: new_rule_id(),
                    scope: RuleScope::Global,
                    action: RuleAction::Block,
                    enabled: true,
                    include_descendants: true,
                    note: None,
                    created_at_ms: self.state.clock.now_ms(),
                };
                self.state.rules.add(rule)?;
            }
        }

        let now = self.state.clock.now_instant();
        self.state.global.enable(now, confirm_within);
        self.reconcile_and_publish().await;

        if self.state.apply_error.is_some() {
            let message = self
                .state
                .apply_error
                .clone()
                .unwrap_or_else(|| "global block failed".to_string());
            self.state.global.disable();
            if let Some((id, _)) = self.global_rule_summary() {
                let _ = self.state.rules.set_enabled(&id, false);
            }
            self.reconcile_and_publish().await;
            return Err(EngineError::EnforcementFailed(message));
        }

        Ok(global_status(&self.state))
    }

    async fn set_interface(
        &mut self,
        selection: InterfaceSelection,
    ) -> Result<Settings, EngineError> {
        if !self.state.caps.per_interface_traffic && selection != InterfaceSelection::All {
            return Err(EngineError::unsupported(
                "per-interface selection is not supported on this platform",
            ));
        }
        if let InterfaceSelection::One { id } = &selection {
            if !self.state.interfaces.iter().any(|info| &info.id == id) {
                return Err(EngineError::invalid(format!("unknown interface {}", id.0)));
            }
        }

        let previous = self.state.settings.interface.clone();
        self.state.settings.interface = selection.clone();
        if let Err(err) = self.save_settings() {
            self.state.settings.interface = previous;
            return Err(err);
        }

        match tokio::time::timeout(
            Duration::from_secs(5),
            self.state.traffic_source.reconfigure(selection),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => self.notice(
                NoticeLevel::Error,
                format!("Failed to switch interface: {err}"),
            ),
            Err(_) => {
                self.notice(
                    NoticeLevel::Error,
                    "Failed to switch interface: timed out".to_string(),
                );
            }
        }

        self.state.traffic.reset();
        for record in self.state.tracker.values_mut() {
            record.rate_up = 0;
            record.rate_down = 0;
        }
        publish_state(&mut self.state);
        Ok(self.state.settings.clone())
    }

    fn update_settings(&mut self, patch: SettingsPatch) -> Result<Settings, EngineError> {
        if let Some(tick_ms) = patch.tick_ms {
            let clamped = tick_ms.clamp(500, 5000);
            if clamped != self.state.settings.tick_ms {
                let previous = self.state.settings.tick_ms;
                self.state.settings.tick_ms = clamped;
                if let Err(err) = self.save_settings() {
                    self.state.settings.tick_ms = previous;
                    return Err(err);
                }
                let mut tick_timer = tokio::time::interval(Duration::from_millis(clamped as u64));
                tick_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
                self.tick_timer = tick_timer;
            }
        }
        publish_state(&mut self.state);
        Ok(self.state.settings.clone())
    }

    async fn set_global_rate_limit(
        &mut self,
        req: SetGlobalRateLimitRequest,
    ) -> Result<Settings, EngineError> {
        let previous = self.state.settings.global_rate_limit;
        self.state.settings.global_rate_limit = req.limit;
        if let Err(err) = self.save_settings() {
            self.state.settings.global_rate_limit = previous;
            return Err(err);
        }
        self.reconcile_and_publish().await;
        if let Some(err) = &self.state.apply_error {
            return Err(EngineError::EnforcementFailed(err.clone()));
        }
        Ok(self.state.settings.clone())
    }

    async fn reset_enforcement(&mut self) -> Result<(), EngineError> {
        self.state.global.disable();
        self.state.settings.global_rate_limit = RateLimit::default();
        let _ = self.save_settings();
        self.state.rules.reset_all()?;
        for record in self.state.tracker.values_mut() {
            record.direct_rules.clear();
            record.inherited_rules.clear();
        }
        self.state.tracker.prune_graveyard_rules(&self.state.rules);

        if tokio::time::timeout(Duration::from_secs(10), self.state.enforcer.clear_all())
            .await
            .is_err()
        {
            tracing::warn!("enforcer clear_all timed out");
        }

        self.state.last_applied = None;
        self.reconcile_and_publish().await;
        Ok(())
    }

    /// `(rule id, enabled)` of the Global rule, if any.
    fn global_rule_summary(&self) -> Option<(RuleId, bool)> {
        self.state
            .rules
            .global_rule()
            .map(|rule| (rule.id.clone(), rule.enabled))
    }

    fn save_settings(&mut self) -> Result<(), EngineError> {
        let file = SettingsFile {
            schema_version: SCHEMA_VERSION,
            settings: self.state.settings.clone(),
        };
        self.state.settings_file.save(&file)
    }

    // -- background handlers ---------------------------------------------

    async fn on_spawn(&mut self, event: SpawnEvent) {
        let raw = RawProcess {
            pid: event.pid,
            ppid: event.ppid,
            start_time: event.start_time,
            name: event.name,
            exe: event.exe,
        };
        let now_ms = self.state.clock.now_ms();
        self.state
            .tracker
            .insert_spawned(raw, &self.state.rules, now_ms);
        reconcile(&mut self.state).await;
    }

    fn on_traffic(&mut self, batch: TrafficBatch) {
        self.state.traffic.ingest(batch);
    }

    async fn on_refresh(&mut self) {
        let now = self.state.clock.now_instant();
        let now_ms = self.state.clock.now_ms();
        match self
            .state
            .tracker
            .refresh(&self.state.rules, now, now_ms)
            .await
        {
            Ok(diff) => {
                if !diff.is_empty() || self.state.force_apply {
                    if self.state.retry_on_spawn && !diff.spawned.is_empty() {
                        self.state.force_apply = true;
                    }
                    reconcile(&mut self.state).await;
                }
            }
            Err(err) => tracing::warn!(error = %err, "process refresh failed"),
        }
    }

    fn on_tick(&mut self) {
        let now = self.state.clock.now_instant();
        let dt = now.saturating_duration_since(self.state.last_tick);
        self.state.last_tick = now;
        self.state.traffic.drain(dt, &mut self.state.tracker);
        publish_state(&mut self.state);
    }

    async fn on_global_deadline(&mut self) {
        let now = self.state.clock.now_instant();
        if self.state.global.on_deadline(now) {
            if let Some((id, _)) = self.global_rule_summary() {
                let _ = self.state.rules.set_enabled(&id, false);
            }
            self.notice(
                NoticeLevel::Warning,
                "Global block reverted: not confirmed".to_string(),
            );
            self.reconcile_and_publish().await;
        }
    }

    async fn on_enforce_retry(&mut self) {
        self.state.force_apply = true;
        reconcile(&mut self.state).await;
    }

    async fn on_interfaces_poll(&mut self) {
        match self.state.interface_provider.list().await {
            Ok(list) => {
                if list != self.state.interfaces {
                    self.state.interfaces = list;
                    publish_state(&mut self.state);
                    if let InterfaceSelection::One { id } = self.state.settings.interface.clone() {
                        if !self.state.interfaces.iter().any(|info| info.id == id) {
                            self.notice(
                                NoticeLevel::Warning,
                                format!("Interface {} disappeared", id.0),
                            );
                        }
                    }
                }
            }
            Err(err) => tracing::warn!(error = %err, "interface poll failed"),
        }
    }

    async fn reconcile_and_publish(&mut self) {
        reconcile(&mut self.state).await;
        publish_state(&mut self.state);
    }

    fn notice(&mut self, level: NoticeLevel, message: impl Into<String>) {
        push_notice(&mut self.state, level, message);
    }

    async fn shutdown(&mut self, cleanup: bool) {
        self.state.traffic_source.stop().await;
        self.state.spawn_watcher.stop().await;
        self.state.enforcer.shutdown(cleanup).await;
    }
}

/// Insert `rule` into every record it currently targets (and their descendants).
pub(crate) fn apply_rule_to_existing(state: &mut EngineState, rule: &Rule) {
    if !rule.enabled {
        return;
    }
    let targets: Vec<ProcessKey> = match &rule.scope {
        RuleScope::Global => return,
        RuleScope::Executable { pattern } => state.tracker.keys_matching_exe(pattern),
        RuleScope::Process { key } => {
            if state.tracker.contains(key) {
                vec![*key]
            } else {
                Vec::new()
            }
        }
    };

    for key in &targets {
        if let Some(record) = state.tracker.get_mut(key) {
            record.direct_rules.insert(rule.id.clone());
        }
        if rule.include_descendants {
            let descendants = state.tracker.descendants_of(key);
            for descendant in descendants {
                if let Some(record) = state.tracker.get_mut(&descendant) {
                    record.inherited_rules.insert(rule.id.clone());
                }
            }
        }
    }
}

/// Waits for `deadline`, or forever when there is none.
async fn sleep_until_optional(deadline: Option<std::time::Instant>) {
    match deadline {
        Some(instant) => {
            tokio::time::sleep_until(tokio::time::Instant::from_std(instant)).await;
        }
        None => std::future::pending::<()>().await,
    }
}
