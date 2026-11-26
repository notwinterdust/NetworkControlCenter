//! The single-writer engine: `spawn_engine` startup, `EngineHandle` and `EngineActor`.

mod actor;
mod command;
mod reconcile;
mod snapshot;

#[cfg(all(test, feature = "testing"))]
pub(crate) use actor::apply_rule_to_existing;
pub use actor::EngineActor;
pub use command::Command;

pub(crate) use reconcile::reconcile;
pub(crate) use snapshot::{build_snapshot, global_status, publish_state};

use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ncc_types::{
    AddExecutableRuleRequest, BatchResult, BlockRequest, EngineEvent, GlobalStatus, InterfaceInfo,
    InterfaceSelection, Notice, NoticeLevel, PlatformCapabilities, Rule, RuleId,
    SetGlobalBlockRequest, SetGlobalRateLimitRequest, Settings, SettingsPatch, Snapshot,
    UnblockRequest,
};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::error::EngineError;
use crate::global_guard::GlobalGuard;
use crate::paths::DataPaths;
use crate::persistence::{JsonFile, LoadOutcome, SettingsFile};
use crate::ports::{
    Clock, DesiredState, Enforcer, EnforcerCapabilities, InterfaceProvider, Platform, SpawnWatcher,
    TrafficSource,
};
use crate::rules::RuleStore;
use crate::tracker::ProcessTracker;
use crate::traffic::TrafficAggregator;

/// Which host the engine runs in. Only used for reporting and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMode {
    Daemon,
    InProc,
}

impl HostMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            HostMode::Daemon => "daemon",
            HostMode::InProc => "inproc",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub mode: HostMode,
    /// A process that is never blockable (the engine itself).
    pub own_pid: u32,
    /// Images that are never blockable (daemon exe, UI exe).
    pub protected_images: Vec<String>,
    pub data: DataPaths,
}

/// Pending enforcement retry with an exponential backoff.
#[derive(Debug, Clone, Copy)]
pub struct RetryState {
    /// Starts at 1, gives up after `reconcile::MAX_RETRY_ATTEMPTS`.
    pub attempt: u8,
    pub next_at: Instant,
}

/// Everything the actor owns. Fields are visible to the `engine` submodules only.
pub struct EngineState {
    pub(crate) tracker: ProcessTracker,
    pub(crate) rules: RuleStore,
    pub(crate) settings: Settings,
    pub(crate) settings_file: JsonFile<SettingsFile>,
    pub(crate) global: GlobalGuard,
    pub(crate) traffic: TrafficAggregator,
    pub(crate) caps: PlatformCapabilities,

    pub(crate) enforcer: Box<dyn Enforcer>,
    pub(crate) traffic_source: Box<dyn TrafficSource>,
    pub(crate) spawn_watcher: Box<dyn SpawnWatcher>,
    pub(crate) interface_provider: Box<dyn InterfaceProvider>,
    pub(crate) clock: Arc<dyn Clock>,

    pub(crate) last_applied: Option<DesiredState>,
    pub(crate) retry: Option<RetryState>,
    pub(crate) interfaces: Vec<InterfaceInfo>,
    pub(crate) seq: u64,
    pub(crate) started_at_ms: i64,
    pub(crate) safe_mode: bool,
    pub(crate) events: broadcast::Sender<EngineEvent>,
    pub(crate) cfg: EngineConfig,

    pub(crate) force_apply: bool,
    pub(crate) failed_map: HashMap<ncc_types::ProcessKey, String>,
    pub(crate) unenforceable_map: HashMap<ncc_types::ProcessKey, String>,
    pub(crate) retry_on_spawn: bool,
    pub(crate) apply_error: Option<String>,
    pub(crate) last_failure_notice: Option<String>,
    pub(crate) notified_unenforceable: HashSet<ncc_types::ProcessKey>,
    pub(crate) last_tick: Instant,
}

/// Broadcast a notice. A send with no subscriber is not an error.
pub(crate) fn push_notice(state: &mut EngineState, level: NoticeLevel, message: impl Into<String>) {
    let notice = Notice {
        level,
        message: message.into(),
        ts_ms: state.clock.now_ms(),
    };
    let _ = state.events.send(EngineEvent::Notice { notice });
}

/// New rule identity: UUID v7, lowercase hyphenated.
pub(crate) fn new_rule_id() -> RuleId {
    RuleId(uuid::Uuid::now_v7().to_string())
}

/// Client side of the engine. Every call is a message plus a oneshot reply.
#[derive(Clone)]
pub struct EngineHandle {
    cmd_tx: mpsc::Sender<Command>,
    events: broadcast::Sender<EngineEvent>,
}

impl EngineHandle {
    async fn request<T, F>(&self, build: F) -> Result<T, EngineError>
    where
        F: FnOnce(oneshot::Sender<Result<T, EngineError>>) -> Command,
    {
        let (tx, rx) = oneshot::channel();
        if self.cmd_tx.send(build(tx)).await.is_err() {
            return Err(EngineError::ShuttingDown);
        }
        match rx.await {
            Ok(result) => result,
            Err(_) => Err(EngineError::ShuttingDown),
        }
    }

    pub async fn get_snapshot(&self) -> Result<Snapshot, EngineError> {
        self.request(Command::GetSnapshot).await
    }

    pub async fn block_processes(&self, req: BlockRequest) -> Result<BatchResult, EngineError> {
        self.request(|reply| Command::BlockProcesses(req, reply))
            .await
    }

    pub async fn unblock_processes(&self, req: UnblockRequest) -> Result<BatchResult, EngineError> {
        self.request(|reply| Command::UnblockProcesses(req, reply))
            .await
    }

    pub async fn add_executable_rule(
        &self,
        req: AddExecutableRuleRequest,
    ) -> Result<Rule, EngineError> {
        self.request(|reply| Command::AddExecutableRule(req, reply))
            .await
    }

    pub async fn remove_rule(&self, id: RuleId) -> Result<(), EngineError> {
        self.request(|reply| Command::RemoveRule(id, reply)).await
    }

    pub async fn set_rule_enabled(&self, id: RuleId, enabled: bool) -> Result<Rule, EngineError> {
        self.request(|reply| Command::SetRuleEnabled(id, enabled, reply))
            .await
    }

    pub async fn set_global_block(
        &self,
        req: SetGlobalBlockRequest,
    ) -> Result<GlobalStatus, EngineError> {
        self.request(|reply| Command::SetGlobalBlock(req, reply))
            .await
    }

    pub async fn confirm_global(&self) -> Result<GlobalStatus, EngineError> {
        self.request(Command::ConfirmGlobal).await
    }

    pub async fn set_interface(&self, sel: InterfaceSelection) -> Result<Settings, EngineError> {
        self.request(|reply| Command::SetInterface(sel, reply))
            .await
    }

    pub async fn update_settings(&self, patch: SettingsPatch) -> Result<Settings, EngineError> {
        self.request(|reply| Command::UpdateSettings(patch, reply))
            .await
    }

    pub async fn set_global_rate_limit(
        &self,
        req: SetGlobalRateLimitRequest,
    ) -> Result<Settings, EngineError> {
        self.request(|reply| Command::SetGlobalRateLimit(req, reply))
            .await
    }

    pub async fn list_interfaces(&self) -> Result<Vec<InterfaceInfo>, EngineError> {
        self.request(Command::ListInterfaces).await
    }

    pub async fn reset_enforcement(&self) -> Result<(), EngineError> {
        self.request(Command::ResetEnforcement).await
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    pub async fn shutdown(&self, cleanup: bool) -> Result<(), EngineError> {
        self.request(|reply| Command::Shutdown { cleanup, reply })
            .await
    }
}

/// Build the engine and start its actor. Returns once the initial reconcile finished,
/// so the first published snapshot is already correct.
pub async fn spawn_engine(
    cfg: EngineConfig,
    platform: Platform,
) -> Result<(EngineHandle, JoinHandle<()>), EngineError> {
    // 1. data directory (unix mode 0700).
    fs::create_dir_all(cfg.data.data_dir()).map_err(|e| EngineError::io(e.to_string()))?;
    #[cfg(unix)]
    {
        // Not target_os dispatch: `0700` is what the spec asks for on unix.
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = fs::metadata(cfg.data.data_dir()) {
            let mut perms = metadata.permissions();
            perms.set_mode(0o700);
            let _ = fs::set_permissions(cfg.data.data_dir(), perms);
        }
    }

    let Platform {
        enforcer,
        traffic: traffic_source,
        spawn: spawn_watcher,
        processes,
        interfaces: interface_provider,
        helper: _helper,
        clock,
    } = platform;

    let mut enforcer = enforcer;
    let mut traffic_source = traffic_source;
    let mut spawn_watcher = spawn_watcher;

    let started_at_ms = clock.now_ms();
    let mut startup_notices: Vec<(NoticeLevel, String)> = Vec::new();

    // 2. settings.
    let mut settings_file = JsonFile::<SettingsFile>::new(cfg.data.settings_file.clone());
    let settings = match settings_file.load() {
        LoadOutcome::Loaded(file) => {
            let mut settings = file.settings;
            settings.tick_ms = settings.tick_ms.clamp(500, 5000);
            settings
        }
        LoadOutcome::Missing => Settings::default(),
        LoadOutcome::Corrupt => {
            startup_notices.push((
                NoticeLevel::Warning,
                "settings file was corrupt; settings were reset to defaults".to_string(),
            ));
            Settings::default()
        }
        LoadOutcome::TooNew => {
            settings_file.disable_saving();
            startup_notices.push((
                NoticeLevel::Error,
                "settings file was written by a newer version; settings will not be saved"
                    .to_string(),
            ));
            Settings::default()
        }
    };

    // 3. rules.
    let mut rules = RuleStore::new(cfg.data.rules_file.clone());
    let rule_outcome = rules.load();
    let safe_mode = rules.safe_mode();
    for (level, message) in rule_outcome.notices {
        startup_notices.push((level, message));
    }

    // 4. enforcer.
    let enforcer_caps = match tokio::time::timeout(Duration::from_secs(10), enforcer.init()).await {
        Ok(Ok(caps)) => caps,
        Ok(Err(err)) => {
            startup_notices.push((
                NoticeLevel::Error,
                format!("Enforcement unavailable: {err}"),
            ));
            EnforcerCapabilities::unavailable(err.to_string())
        }
        Err(_) => {
            startup_notices.push((
                NoticeLevel::Error,
                "Enforcement unavailable: initialisation timed out".to_string(),
            ));
            EnforcerCapabilities::unavailable("initialisation timed out")
        }
    };

    // 5. traffic capture.
    let traffic_caps = traffic_source.capabilities();
    let (traffic_tx, traffic_rx) = mpsc::channel(256);
    let mut traffic_supported = traffic_caps.supported;
    match tokio::time::timeout(
        Duration::from_secs(5),
        traffic_source.start(settings.interface.clone(), traffic_tx),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            traffic_supported = false;
            startup_notices.push((
                NoticeLevel::Warning,
                format!("Traffic capture unavailable: {err}"),
            ));
        }
        Err(_) => {
            traffic_supported = false;
            startup_notices.push((
                NoticeLevel::Warning,
                "Traffic capture start timed out".to_string(),
            ));
        }
    }

    // 6. spawn watcher.
    let (spawn_tx, spawn_rx) = mpsc::channel(256);
    let mut realtime_spawn = spawn_watcher.is_realtime();
    if let Err(err) = spawn_watcher.start(spawn_tx).await {
        tracing::warn!(error = %err, "spawn watcher failed to start");
        realtime_spawn = false;
    }

    // 7. interfaces.
    let interfaces = match interface_provider.list().await {
        Ok(list) => list,
        Err(err) => {
            startup_notices.push((
                NoticeLevel::Warning,
                format!("Interface list unavailable: {err}"),
            ));
            Vec::new()
        }
    };

    // 8. capabilities.
    let mut notes = enforcer_caps.notes.clone();
    notes.extend(traffic_caps.notes.iter().cloned());
    let caps = PlatformCapabilities {
        block_granularity: enforcer_caps.granularity,
        enforcement_supported: enforcer_caps.supported,
        traffic_supported,
        per_interface_traffic: traffic_caps.per_interface,
        prearm_exe_rules: enforcer_caps.prearm_exe_rules,
        realtime_spawn,
        notes,
    };

    // 9. tracker: every existing process goes through insert_spawned in ascending order.
    let mut tracker = ProcessTracker::new(processes);
    let now = clock.now_instant();
    if let Err(err) = tracker.refresh(&rules, now, clock.now_ms()).await {
        startup_notices.push((
            NoticeLevel::Warning,
            format!("Process list unavailable: {err}"),
        ));
    }

    // 10. a persisted enabled Global rule goes straight to On (fail-closed after reboot).
    let mut global = GlobalGuard::new();
    if let Some(rule) = rules.global_rule() {
        if rule.enabled {
            global.enable(clock.now_instant(), None);
        }
    }

    let (events, _) = broadcast::channel(64);
    let (cmd_tx, cmd_rx) = mpsc::channel(64);

    let mut state = EngineState {
        tracker,
        rules,
        settings,
        settings_file,
        global,
        traffic: TrafficAggregator::new(),
        caps,
        enforcer,
        traffic_source,
        spawn_watcher,
        interface_provider,
        clock,
        last_applied: None,
        retry: None,
        interfaces,
        seq: 0,
        started_at_ms,
        safe_mode,
        events: events.clone(),
        cfg,
        force_apply: false,
        failed_map: HashMap::new(),
        unenforceable_map: HashMap::new(),
        retry_on_spawn: false,
        apply_error: None,
        last_failure_notice: None,
        notified_unenforceable: HashSet::new(),
        last_tick: now,
    };

    // 11. one reconcile: persisted rules are enforced immediately.
    reconcile(&mut state).await;

    // 12. actor.
    let mut actor = EngineActor::new(state, cmd_rx, spawn_rx, traffic_rx, startup_notices);
    let join = tokio::spawn(async move { actor.run().await });

    let handle = EngineHandle { cmd_tx, events };
    Ok((handle, join))
}
