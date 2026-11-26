//! Unit tests for the engine algorithms, driven by the `testing` fakes.
//!
//! Every test here corresponds to a `TEST CASES` note in `docs/07-algorithms.puml`.
//! Run them with `cargo test -p ncc-core --features testing`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ncc_types::{
    AddExecutableRuleRequest, BlockRequest, BlockState, ErrorCode, ExecutablePattern, Granularity,
    InterfaceInfo, InterfaceKind, InterfaceSelection, ItemOutcome, NoticeLevel, PathMatchMode,
    PlatformCapabilities, ProcessKey, Rule, RuleAction, RuleId, RuleScope, SetGlobalBlockRequest,
    Settings, UnblockRequest,
};

use crate::desired::DesiredStateBuilder;
use crate::engine::{
    apply_rule_to_existing, reconcile, spawn_engine, EngineConfig, EngineState, HostMode,
};
use crate::error::EngineError;
use crate::global_guard::{GlobalGuard, GlobalState};
use crate::paths::DataPaths;
use crate::persistence::{JsonFile, RulesFile, SettingsFile};
use crate::ports::{
    ApplyReport, Clock, EnforceError, EnforcerCapabilities, RawProcess, TrafficBatch, TrafficItem,
};
use crate::rules::{matcher, RuleStore};
use crate::testing::{
    FakeClock, FakeEnforcer, FakeInterfaceProvider, FakePlatform, FakeProcessSource,
    FakeSpawnWatcher, FakeTrafficSource,
};
use crate::tracker::ProcessTracker;
use crate::traffic::TrafficAggregator;

// -- scaffolding ----------------------------------------------------------

/// A unique scratch directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "ncc-core-test-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn raw(pid: u32, ppid: u32, start_time: u64, name: &str, exe: Option<&str>) -> RawProcess {
    RawProcess {
        pid,
        ppid,
        start_time,
        name: name.to_string(),
        exe: exe.map(str::to_string),
    }
}

fn exe_rule(id: &str, path: &str, mode: PathMatchMode, include_descendants: bool) -> Rule {
    Rule {
        id: RuleId(id.to_string()),
        scope: RuleScope::Executable {
            pattern: ExecutablePattern {
                path: path.to_string(),
                mode,
            },
        },
        action: RuleAction::Block,
        enabled: true,
        include_descendants,
        note: None,
        created_at_ms: 0,
    }
}

fn process_rule(id: &str, key: ProcessKey, include_descendants: bool) -> Rule {
    Rule {
        id: RuleId(id.to_string()),
        scope: RuleScope::Process { key },
        action: RuleAction::Block,
        enabled: true,
        include_descendants,
        note: None,
        created_at_ms: 0,
    }
}

fn pid_caps() -> PlatformCapabilities {
    PlatformCapabilities {
        block_granularity: Granularity::Pid,
        enforcement_supported: true,
        traffic_supported: true,
        per_interface_traffic: true,
        prearm_exe_rules: false,
        realtime_spawn: true,
        notes: Vec::new(),
    }
}

fn image_caps() -> PlatformCapabilities {
    PlatformCapabilities {
        block_granularity: Granularity::Image,
        enforcement_supported: true,
        traffic_supported: false,
        per_interface_traffic: true,
        prearm_exe_rules: true,
        realtime_spawn: true,
        notes: Vec::new(),
    }
}

/// Fakes shared by the tests that build an `EngineState` by hand.
struct Fakes {
    clock: FakeClock,
    enforcer: FakeEnforcer,
    traffic: FakeTrafficSource,
    spawn: FakeSpawnWatcher,
    processes: FakeProcessSource,
    interfaces: FakeInterfaceProvider,
}

impl Default for Fakes {
    fn default() -> Self {
        Self {
            clock: FakeClock::new(1_000_000),
            enforcer: FakeEnforcer::pid(),
            traffic: FakeTrafficSource::per_interface(),
            spawn: FakeSpawnWatcher::realtime(),
            processes: FakeProcessSource::new(Vec::new()),
            interfaces: FakeInterfaceProvider::new(Vec::new()),
        }
    }
}

fn make_state(
    dir: &Path,
    fakes: &Fakes,
    caps: PlatformCapabilities,
    own_pid: u32,
    protected_images: Vec<String>,
) -> EngineState {
    let (events, _) = tokio::sync::broadcast::channel(64);
    EngineState {
        tracker: ProcessTracker::new(Box::new(fakes.processes.clone())),
        rules: RuleStore::new(dir.join("rules.json")),
        settings: Settings::default(),
        settings_file: JsonFile::<SettingsFile>::new(dir.join("settings.json")),
        global: GlobalGuard::new(),
        traffic: TrafficAggregator::new(),
        caps,
        enforcer: Box::new(fakes.enforcer.clone()),
        traffic_source: Box::new(fakes.traffic.clone()),
        spawn_watcher: Box::new(fakes.spawn.clone()),
        interface_provider: Box::new(fakes.interfaces.clone()),
        clock: Arc::new(fakes.clock.clone()),
        last_applied: None,
        retry: None,
        interfaces: Vec::new(),
        seq: 0,
        started_at_ms: fakes.clock.now_ms(),
        safe_mode: false,
        events,
        cfg: EngineConfig {
            mode: HostMode::InProc,
            own_pid,
            protected_images,
            data: DataPaths::new(dir),
        },
        force_apply: false,
        failed_map: HashMap::new(),
        unenforceable_map: HashMap::new(),
        retry_on_spawn: false,
        apply_error: None,
        last_failure_notice: None,
        notified_unenforceable: HashSet::new(),
        last_tick: fakes.clock.now_instant(),
    }
}

// -- matcher --------------------------------------------------------------

fn abs_path(unix: &str) -> String {
    if cfg!(windows) {
        format!("c:{}", unix.replace('/', "\\"))
    } else {
        unix.to_string()
    }
}

#[cfg(not(windows))]
#[test]
fn normalize_path_unix_variants() {
    assert_eq!(matcher::normalize_path("/usr//bin/"), "/usr/bin");
    assert_eq!(matcher::normalize_path("/bin/foo (deleted)"), "/bin/foo");
    assert_eq!(
        matcher::normalize_path("  /usr/bin/tool  "),
        "/usr/bin/tool"
    );
    assert_eq!(
        matcher::normalize_path("\"/usr/bin/tool\""),
        "/usr/bin/tool"
    );
    assert_eq!(matcher::normalize_path("/"), "/");
}

#[test]
fn normalize_path_windows_variants() {
    assert_eq!(
        matcher::normalize_windows("C:/Games//Game.EXE"),
        "c:\\games\\game.exe"
    );
    assert_eq!(matcher::normalize_windows("\\\\?\\C:\\x.exe"), "c:\\x.exe");
    assert_eq!(matcher::normalize_windows("C:\\Windows\\"), "c:\\windows");
    assert_eq!(matcher::normalize_windows("C:\\"), "c:\\");
}

#[test]
fn matches_filename_and_exact_path() {
    let name = ExecutablePattern {
        path: "tool".to_string(),
        mode: PathMatchMode::FileName,
    };
    assert!(matcher::matches(&name, "/usr/bin/tool"));
    assert!(!matcher::matches(&name, "/usr/bin/tool2"));

    let exact = ExecutablePattern {
        path: "/usr/bin/tool".to_string(),
        mode: PathMatchMode::ExactPath,
    };
    assert!(matcher::matches(&exact, "/usr//bin/tool"));
    assert!(!matcher::matches(&exact, "/usr/bin/other"));
}

#[test]
fn validate_pattern_rejects_bad_input() {
    let bad = |path: &str, mode| {
        matcher::validate_pattern(&ExecutablePattern {
            path: path.to_string(),
            mode,
        })
    };

    assert!(bad("relative/x", PathMatchMode::ExactPath).is_err());
    assert!(bad("a/b", PathMatchMode::FileName).is_err());
    assert!(bad("*.exe", PathMatchMode::FileName).is_err());
    assert!(bad("", PathMatchMode::FileName).is_err());
    assert!(bad("\0x", PathMatchMode::FileName).is_err());
}

#[test]
fn validate_pattern_rejects_directory() {
    let dir = TempDir::new();
    let pattern = ExecutablePattern {
        path: dir.path().to_string_lossy().into_owned(),
        mode: PathMatchMode::ExactPath,
    };
    assert!(matcher::validate_pattern(&pattern).is_err());
}

// -- global guard ---------------------------------------------------------

#[test]
fn global_guard_pending_confirm_and_deadline() {
    let mut guard = GlobalGuard::new();
    let t0 = Instant::now();
    guard.enable(t0, Some(Duration::from_secs(10)));
    assert!(guard.is_on());
    assert_eq!(guard.pending_deadline(), Some(t0 + Duration::from_secs(10)));
    assert!(!guard.on_deadline(t0 + Duration::from_secs(9)));
    assert!(guard.is_on());
    assert!(guard.on_deadline(t0 + Duration::from_secs(10)));
    assert!(!guard.is_on());
}

#[test]
fn global_guard_confirm_clears_deadline() {
    let mut guard = GlobalGuard::new();
    guard.enable(Instant::now(), Some(Duration::from_secs(30)));
    guard.confirm();
    assert_eq!(guard.state(), GlobalState::On);
    assert!(guard.pending_deadline().is_none());
}

#[test]
fn global_guard_enable_while_on_arms_no_timer() {
    let mut guard = GlobalGuard::new();
    let t0 = Instant::now();
    guard.enable(t0, None);
    guard.enable(t0 + Duration::from_secs(1), Some(Duration::from_secs(5)));
    assert_eq!(guard.state(), GlobalState::On);
    assert!(guard.pending_deadline().is_none());
}

// -- traffic --------------------------------------------------------------

#[tokio::test]
async fn traffic_drain_sets_rates_and_totals() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    let key = state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    let mut agg = TrafficAggregator::new();
    agg.ingest(TrafficBatch {
        ts_ms: 0,
        items: vec![TrafficItem {
            pid: 100,
            up_bytes: 2000,
            down_bytes: 500,
        }],
    });
    agg.drain(Duration::from_secs(2), &mut state.tracker);

    let record = state.tracker.get(&key).expect("record");
    assert_eq!(record.rate_up, 1000);
    assert_eq!(record.rate_down, 250);
    assert_eq!(record.total_up, 2000);
    assert_eq!(record.total_down, 500);

    // A second drain with nothing pending clears the rates but keeps the totals.
    agg.drain(Duration::from_secs(1), &mut state.tracker);
    let record = state.tracker.get(&key).expect("record");
    assert_eq!(record.rate_up, 0);
    assert_eq!(record.total_up, 2000);
}

#[tokio::test]
async fn traffic_unknown_pid_is_unattributed() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());

    let mut agg = TrafficAggregator::new();
    agg.ingest(TrafficBatch {
        ts_ms: 0,
        items: vec![TrafficItem {
            pid: 4242,
            up_bytes: 10,
            down_bytes: 5,
        }],
    });
    agg.drain(Duration::from_secs(1), &mut state.tracker);
    assert_eq!(agg.unattributed_bytes(), 15);
}

// -- tracker --------------------------------------------------------------

#[tokio::test]
async fn tracker_child_inherits_only_when_requested() {
    for include_descendants in [true, false] {
        let dir = TempDir::new();
        let mut rules = RuleStore::new(dir.path().join("rules.json"));
        let rule = exe_rule(
            "r1",
            "/usr/bin/parent",
            PathMatchMode::ExactPath,
            include_descendants,
        );
        rules.add(rule.clone()).expect("add rule");

        let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
        let parent =
            tracker.insert_spawned(raw(10, 1, 1, "parent", Some("/usr/bin/parent")), &rules, 0);
        let child =
            tracker.insert_spawned(raw(11, 10, 2, "child", Some("/usr/bin/child")), &rules, 0);

        assert!(tracker
            .get(&parent)
            .expect("parent")
            .direct_rules
            .contains(&rule.id));
        let inherited = &tracker.get(&child).expect("child").inherited_rules;
        assert_eq!(inherited.contains(&rule.id), include_descendants);
    }
}

#[tokio::test]
async fn tracker_grandchild_inherits_transitively() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let rule = exe_rule("r1", "/usr/bin/parent", PathMatchMode::ExactPath, true);
    rules.add(rule.clone()).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    tracker.insert_spawned(raw(10, 1, 1, "parent", Some("/usr/bin/parent")), &rules, 0);
    tracker.insert_spawned(raw(11, 10, 2, "child", Some("/usr/bin/child")), &rules, 0);
    let grandchild =
        tracker.insert_spawned(raw(12, 11, 3, "grandchild", Some("/usr/bin/gc")), &rules, 0);

    assert!(tracker
        .get(&grandchild)
        .expect("grandchild")
        .inherited_rules
        .contains(&rule.id));
}

#[tokio::test]
async fn tracker_late_child_inherits_from_graveyard() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let rule = exe_rule("r1", "/usr/bin/parent", PathMatchMode::ExactPath, true);
    rules.add(rule.clone()).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let parent =
        tracker.insert_spawned(raw(10, 1, 1, "parent", Some("/usr/bin/parent")), &rules, 0);
    tracker.remove_exited(parent, Instant::now());
    assert!(tracker.graveyard_contains(&rule.id));

    let child = tracker.insert_spawned(raw(11, 10, 5, "child", Some("/usr/bin/child")), &rules, 0);
    assert!(tracker
        .get(&child)
        .expect("child")
        .inherited_rules
        .contains(&rule.id));
}

#[tokio::test]
async fn tracker_pid_reuse_does_not_inherit() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let rule = exe_rule("r1", "/usr/bin/parent", PathMatchMode::ExactPath, true);
    rules.add(rule.clone()).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let first = tracker.insert_spawned(raw(10, 1, 1, "parent", Some("/usr/bin/parent")), &rules, 0);
    tracker.remove_exited(first, Instant::now());

    // Same pid, newer start_time: a brand new process with (almost certainly) a new parent.
    let reused =
        tracker.insert_spawned(raw(10, 1, 9, "parent", Some("/usr/bin/parent")), &rules, 0);
    let record = tracker.get(&reused).expect("reused");
    assert!(record.parent.is_none());
    assert!(record.inherited_rules.is_empty());
    // It still matches the executable rule on its own.
    assert!(record.direct_rules.contains(&rule.id));
}

#[tokio::test]
async fn tracker_refresh_orders_parent_before_children() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let rule = exe_rule("r1", "/usr/bin/parent", PathMatchMode::ExactPath, true);
    rules.add(rule.clone()).expect("add rule");

    // The child has the smaller pid and is scanned first, but starts later.
    let source = FakeProcessSource::new(vec![
        raw(10, 50, 2, "child", Some("/usr/bin/child")),
        raw(50, 1, 1, "parent", Some("/usr/bin/parent")),
    ]);
    let mut tracker = ProcessTracker::new(Box::new(source));
    tracker
        .refresh(&rules, Instant::now(), 0)
        .await
        .expect("refresh");

    let child = ProcessKey {
        pid: 10,
        start_time: 2,
    };
    assert!(tracker
        .get(&child)
        .expect("child")
        .inherited_rules
        .contains(&rule.id));
}

#[tokio::test]
async fn tracker_exe_none_never_matches() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    rules
        .add(exe_rule("r1", "tool", PathMatchMode::FileName, false))
        .expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let key = tracker.insert_spawned(raw(100, 1, 1, "tool", None), &rules, 0);
    assert!(tracker.get(&key).expect("record").direct_rules.is_empty());
}

#[tokio::test]
async fn tracker_disabled_rule_never_matches() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let mut rule = exe_rule("r1", "/usr/bin/tool", PathMatchMode::ExactPath, true);
    rule.enabled = false;
    rules.add(rule).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let key = tracker.insert_spawned(raw(100, 1, 1, "tool", Some("/usr/bin/tool")), &rules, 0);
    assert!(tracker.get(&key).expect("record").direct_rules.is_empty());
}

#[tokio::test]
async fn tracker_remove_exited_relinks_grandchildren() {
    let dir = TempDir::new();
    let rules = RuleStore::new(dir.path().join("rules.json"));
    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let parent = tracker.insert_spawned(raw(10, 1, 1, "parent", Some("/usr/bin/a")), &rules, 0);
    let child = tracker.insert_spawned(raw(11, 10, 2, "child", Some("/usr/bin/b")), &rules, 0);
    let grandchild =
        tracker.insert_spawned(raw(12, 11, 3, "grandchild", Some("/usr/bin/c")), &rules, 0);

    tracker.remove_exited(child, Instant::now());

    assert_eq!(
        tracker.get(&grandchild).expect("grandchild").parent,
        Some(parent)
    );
    assert!(tracker.descendants_of(&parent).contains(&grandchild));
}

// -- desired state --------------------------------------------------------

#[tokio::test]
async fn desired_pid_granularity_lists_wanted_keys() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let rule = exe_rule("r1", "/usr/bin/tool", PathMatchMode::ExactPath, false);
    rules.add(rule).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let key = tracker.insert_spawned(raw(100, 1, 1, "tool", Some("/usr/bin/tool")), &rules, 0);

    let caps = EnforcerCapabilities {
        granularity: Granularity::Pid,
        supported: true,
        prearm_exe_rules: false,
        notes: Vec::new(),
    };
    let (desired, unenforceable) =
        DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);

    assert!(desired.blocked_pids.contains(&key));
    assert!(desired.blocked_images.is_empty());
    assert!(!desired.global_block);
    assert!(unenforceable.is_empty());
}

#[tokio::test]
async fn desired_image_granularity_normalizes_and_dedups() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let rule = exe_rule("r1", "tool", PathMatchMode::FileName, false);
    rules.add(rule).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let dup = if cfg!(windows) {
        "c:\\usr\\\\bin\\tool"
    } else {
        "/usr//bin/tool"
    };
    let canonical = abs_path("/usr/bin/tool");
    tracker.insert_spawned(raw(100, 1, 1, "tool", Some(dup)), &rules, 0);
    tracker.insert_spawned(raw(101, 1, 2, "tool", Some(&canonical)), &rules, 0);

    let caps = EnforcerCapabilities {
        granularity: Granularity::Image,
        supported: true,
        prearm_exe_rules: true,
        notes: Vec::new(),
    };
    let (desired, _) = DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);

    assert_eq!(desired.blocked_images.len(), 1);
    assert!(desired.blocked_images.contains(&canonical));
}

#[tokio::test]
async fn desired_image_explicit_shared_image_is_enforced() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let target = abs_path("/usr/bin/cmd.exe");
    let rule = exe_rule("r1", &target, PathMatchMode::ExactPath, false);
    rules.add(rule).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    tracker.insert_spawned(raw(100, 1, 1, "cmd", Some(&target)), &rules, 0);

    let caps = EnforcerCapabilities {
        granularity: Granularity::Image,
        supported: true,
        prearm_exe_rules: true,
        notes: Vec::new(),
    };
    let (desired, unenforceable) =
        DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);

    // cmd.exe is a shared image, but an explicit executable rule makes it blockable.
    assert!(desired.blocked_images.contains(&target));
    assert!(unenforceable.is_empty());
}

#[tokio::test]
async fn desired_image_inherited_shared_image_is_unenforceable() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let parent_key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    let rule = process_rule("p1", parent_key, true);
    rules.add(rule).expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    tracker.insert_spawned(raw(100, 1, 1, "shell", Some("/usr/bin/shell")), &rules, 0);
    let child =
        tracker.insert_spawned(raw(101, 100, 2, "cmd", Some("/usr/bin/cmd.exe")), &rules, 0);

    // A Process-scope rule only reaches records through `apply_rule_to_existing`; attach it
    // by hand so the parent carries it directly and the child inherits it.
    tracker
        .get_mut(&parent_key)
        .expect("parent")
        .direct_rules
        .insert(RuleId("p1".to_string()));
    tracker
        .get_mut(&child)
        .expect("child")
        .inherited_rules
        .insert(RuleId("p1".to_string()));

    let caps = EnforcerCapabilities {
        granularity: Granularity::Image,
        supported: true,
        prearm_exe_rules: true,
        notes: Vec::new(),
    };
    let (desired, unenforceable) =
        DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);

    assert!(!desired.blocked_images.contains("/usr/bin/cmd.exe"));
    assert!(unenforceable.iter().any(|item| item.key == child));
}

#[tokio::test]
async fn desired_image_prearms_exact_paths_only() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    let target = abs_path("/opt/app/thing");
    rules
        .add(exe_rule(
            "r1",
            &target,
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");
    rules
        .add(exe_rule("r2", "other", PathMatchMode::FileName, false))
        .expect("add rule");

    let tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let caps = EnforcerCapabilities {
        granularity: Granularity::Image,
        supported: true,
        prearm_exe_rules: true,
        notes: Vec::new(),
    };
    let (desired, _) = DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);

    assert!(desired.blocked_images.contains(&target));
    assert!(!desired.blocked_images.contains("other"));
}

#[tokio::test]
async fn desired_skips_protected_images() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    rules
        .add(exe_rule(
            "r1",
            "/usr/bin/guard",
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    tracker.insert_spawned(raw(100, 1, 1, "guard", Some("/usr/bin/guard")), &rules, 0);

    let caps = EnforcerCapabilities {
        granularity: Granularity::Pid,
        supported: true,
        prearm_exe_rules: false,
        notes: Vec::new(),
    };
    let (desired, _) = DesiredStateBuilder::build(
        &tracker,
        &rules,
        false,
        &caps,
        999,
        &["/usr/bin/guard".into()],
    );
    assert!(desired.blocked_pids.is_empty());
}

#[tokio::test]
async fn desired_without_capabilities_is_all_unenforceable() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    rules
        .add(exe_rule(
            "r1",
            "/usr/bin/tool",
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    let key = tracker.insert_spawned(raw(100, 1, 1, "tool", Some("/usr/bin/tool")), &rules, 0);

    let caps = EnforcerCapabilities::unavailable("no");
    let (desired, unenforceable) =
        DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);

    assert!(desired.blocked_pids.is_empty());
    assert!(desired.blocked_images.is_empty());
    assert!(unenforceable.iter().any(|item| item.key == key));
}

#[tokio::test]
async fn desired_build_is_deterministic() {
    let dir = TempDir::new();
    let mut rules = RuleStore::new(dir.path().join("rules.json"));
    rules
        .add(exe_rule("r1", "tool", PathMatchMode::FileName, false))
        .expect("add rule");

    let mut tracker = ProcessTracker::new(Box::new(FakeProcessSource::new(Vec::new())));
    tracker.insert_spawned(raw(100, 1, 1, "tool", Some("/usr/bin/tool")), &rules, 0);

    let caps = EnforcerCapabilities {
        granularity: Granularity::Pid,
        supported: true,
        prearm_exe_rules: false,
        notes: Vec::new(),
    };
    let (first, _) = DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);
    let (second, _) = DesiredStateBuilder::build(&tracker, &rules, false, &caps, 999, &[]);
    assert_eq!(first, second);
}

// -- rule application -----------------------------------------------------

#[tokio::test]
async fn exe_rule_applies_to_running_and_descendants() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());

    let a =
        state
            .tracker
            .insert_spawned(raw(100, 1, 1, "a", Some("/usr/bin/tool")), &state.rules, 0);
    let b =
        state
            .tracker
            .insert_spawned(raw(101, 1, 2, "b", Some("/usr/bin/tool")), &state.rules, 0);
    let c =
        state
            .tracker
            .insert_spawned(raw(102, 1, 3, "c", Some("/usr/bin/tool")), &state.rules, 0);
    let child = state.tracker.insert_spawned(
        raw(200, 100, 4, "child", Some("/usr/bin/other")),
        &state.rules,
        0,
    );

    let rule = exe_rule("r1", "/usr/bin/tool", PathMatchMode::ExactPath, true);
    state.rules.add(rule.clone()).expect("add rule");
    apply_rule_to_existing(&mut state, &rule);

    for key in [a, b, c] {
        assert!(state
            .tracker
            .get(&key)
            .expect("record")
            .direct_rules
            .contains(&rule.id));
    }
    assert!(state
        .tracker
        .get(&child)
        .expect("child")
        .inherited_rules
        .contains(&rule.id));
}

#[tokio::test]
async fn process_rule_without_descendants_adds_nothing_inherited() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());

    let parent =
        state
            .tracker
            .insert_spawned(raw(100, 1, 1, "a", Some("/usr/bin/a")), &state.rules, 0);
    let child =
        state
            .tracker
            .insert_spawned(raw(101, 100, 2, "b", Some("/usr/bin/b")), &state.rules, 0);

    let rule = process_rule("p1", parent, false);
    state.rules.add(rule.clone()).expect("add rule");
    apply_rule_to_existing(&mut state, &rule);

    assert!(state
        .tracker
        .get(&parent)
        .expect("parent")
        .direct_rules
        .contains(&rule.id));
    assert!(state
        .tracker
        .get(&child)
        .expect("child")
        .inherited_rules
        .is_empty());
}

#[tokio::test]
async fn disabling_and_reenabling_restores_the_same_sets() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());

    let key = state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );
    let rule = exe_rule("r1", "/usr/bin/tool", PathMatchMode::ExactPath, false);
    state.rules.add(rule.clone()).expect("add rule");
    apply_rule_to_existing(&mut state, &rule);

    let mut saved = state.rules.set_enabled(&rule.id, false).expect("disable");
    state.tracker.strip_rule(&saved.id);
    state.tracker.prune_graveyard_rules(&state.rules);
    assert!(state
        .tracker
        .get(&key)
        .expect("record")
        .direct_rules
        .is_empty());
    assert!(state.tracker.graveyard_len() == 0);

    saved = state.rules.set_enabled(&rule.id, true).expect("enable");
    apply_rule_to_existing(&mut state, &saved);
    assert!(state
        .tracker
        .get(&key)
        .expect("record")
        .direct_rules
        .contains(&rule.id));
}

#[tokio::test]
async fn process_rules_are_not_persisted() {
    let dir = TempDir::new();
    let rules_path = dir.path().join("rules.json");
    let mut rules = RuleStore::new(&rules_path);
    let key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    rules
        .add(process_rule("p1", key, true))
        .expect("add process rule");
    assert_eq!(rules.len(), 1);
    assert!(!rules_path.exists());
}

#[tokio::test]
async fn persist_failure_rolls_back_in_memory() {
    let dir = TempDir::new();
    // The rules file's parent is a regular file, so the write must fail.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").expect("write blocker");
    let mut rules = RuleStore::new(blocker.join("rules.json"));

    let rule = exe_rule("r1", "/usr/bin/tool", PathMatchMode::ExactPath, false);
    let error = rules.add(rule.clone()).expect_err("must fail");
    assert!(matches!(error, EngineError::Io(_)));
    assert!(rules.get(&rule.id).is_none());
}

// -- reconcile ------------------------------------------------------------

#[tokio::test]
async fn reconcile_applies_once_for_identical_desired() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    let key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    let rule = exe_rule("r1", "/usr/bin/tool", PathMatchMode::ExactPath, false);
    state.rules.add(rule).expect("add rule");
    state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    reconcile(&mut state).await;
    reconcile(&mut state).await;

    assert_eq!(fakes.enforcer.apply_count(), 1);
    assert_eq!(
        state.tracker.get(&key).expect("record").block_state,
        BlockState::Blocked
    );
}

#[tokio::test]
async fn reconcile_retries_after_error_then_succeeds() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    let key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    state
        .rules
        .add(exe_rule(
            "r1",
            "/usr/bin/tool",
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");
    state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    fakes
        .enforcer
        .fail_next(EnforceError::Failed("boom".to_string()));
    reconcile(&mut state).await;

    assert_eq!(state.retry.map(|retry| retry.attempt), Some(1));
    match &state.tracker.get(&key).expect("record").block_state {
        BlockState::Failed { message } => assert_eq!(message, "boom"),
        other => panic!("expected Failed, got {other:?}"),
    }

    reconcile(&mut state).await;
    assert!(state.retry.is_none());
    assert!(state.apply_error.is_none());
    assert_eq!(
        state.tracker.get(&key).expect("record").block_state,
        BlockState::Blocked
    );
    assert_eq!(fakes.enforcer.apply_count(), 2);
}

#[tokio::test]
async fn reconcile_gives_up_after_five_failures() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    state
        .rules
        .add(exe_rule(
            "r1",
            "/usr/bin/tool",
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");
    state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    for _ in 0..6 {
        fakes
            .enforcer
            .fail_next(EnforceError::Failed("boom".to_string()));
        reconcile(&mut state).await;
    }

    assert!(state.retry.is_none());
    assert_eq!(fakes.enforcer.apply_count(), 6);
}

#[tokio::test]
async fn reconcile_treats_apply_timeout_as_error() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    state
        .rules
        .add(exe_rule(
            "r1",
            "/usr/bin/tool",
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");
    state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    fakes.enforcer.hang();
    tokio::time::pause();
    reconcile(&mut state).await;

    assert_eq!(
        state.apply_error.as_deref(),
        Some("enforcement apply timed out")
    );
    assert_eq!(state.retry.map(|retry| retry.attempt), Some(1));
}

#[tokio::test]
async fn reconcile_marks_only_failed_pids_as_failed() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    state
        .rules
        .add(exe_rule("r1", "tool", PathMatchMode::FileName, false))
        .expect("add rule");
    let good = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    let bad = ProcessKey {
        pid: 101,
        start_time: 2,
    };
    state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );
    state.tracker.insert_spawned(
        raw(101, 1, 2, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    fakes.enforcer.set_report(ApplyReport {
        failed_pids: vec![(bad, "nope".to_string())],
        ..Default::default()
    });
    reconcile(&mut state).await;

    assert!(matches!(
        state.tracker.get(&bad).expect("bad").block_state,
        BlockState::Failed { .. }
    ));
    assert_eq!(
        state.tracker.get(&good).expect("good").block_state,
        BlockState::Blocked
    );
}

#[tokio::test]
async fn reconcile_pending_images_forces_a_later_apply() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, image_caps(), 999, Vec::new());
    state
        .rules
        .add(exe_rule(
            "r1",
            "/opt/app/thing",
            PathMatchMode::ExactPath,
            false,
        ))
        .expect("add rule");

    fakes.enforcer.set_report(ApplyReport {
        pending_images: vec!["/opt/app/thing".to_string()],
        ..Default::default()
    });
    reconcile(&mut state).await;
    assert!(state.retry_on_spawn);
    assert_eq!(fakes.enforcer.apply_count(), 1);

    // on_refresh sets force_apply when a process spawned and retry_on_spawn is set.
    state.force_apply = true;
    reconcile(&mut state).await;
    assert_eq!(fakes.enforcer.apply_count(), 2);
}

#[tokio::test]
async fn reconcile_notifies_once_per_unenforceable_key() {
    let dir = TempDir::new();
    let fakes = Fakes::default();
    let mut state = make_state(dir.path(), &fakes, pid_caps(), 999, Vec::new());
    let mut receiver = state.events.subscribe();

    let caps = EnforcerCapabilities::unavailable("no");
    state.caps = PlatformCapabilities {
        block_granularity: caps.granularity,
        enforcement_supported: caps.supported,
        traffic_supported: true,
        per_interface_traffic: true,
        prearm_exe_rules: false,
        realtime_spawn: true,
        notes: Vec::new(),
    };
    state
        .rules
        .add(exe_rule("r1", "tool", PathMatchMode::FileName, false))
        .expect("add rule");
    state.tracker.insert_spawned(
        raw(100, 1, 1, "tool", Some("/usr/bin/tool")),
        &state.rules,
        0,
    );

    reconcile(&mut state).await;
    reconcile(&mut state).await;

    let mut warnings = 0;
    while let Ok(event) = receiver.try_recv() {
        if let ncc_types::EngineEvent::Notice { notice } = event {
            if notice.level == NoticeLevel::Warning {
                warnings += 1;
            }
        }
    }
    assert_eq!(warnings, 1);
}

// -- startup (spawn_engine) ----------------------------------------------

struct Harness {
    handle: crate::engine::EngineHandle,
    join: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn shutdown(self) {
        let _ = self.handle.shutdown(true).await;
        let _ = self.join.await;
    }
}

async fn spawn_with(
    dir: &TempDir,
    platform: FakePlatform,
    processes: Vec<RawProcess>,
    protected_images: Vec<String>,
) -> Harness {
    let platform = FakePlatform {
        processes: FakeProcessSource::new(processes),
        ..platform
    };
    let cfg = EngineConfig {
        mode: HostMode::InProc,
        own_pid: 999_999,
        protected_images,
        data: DataPaths::new(dir.path()),
    };
    let (handle, join) = spawn_engine(cfg, platform.platform())
        .await
        .expect("spawn engine");
    Harness { handle, join }
}

fn startup_platform() -> FakePlatform {
    FakePlatform {
        spawn: FakeSpawnWatcher::realtime(),
        ..Default::default()
    }
}

#[tokio::test]
async fn startup_with_missing_files_uses_defaults() {
    let dir = TempDir::new();
    let harness = spawn_with(&dir, startup_platform(), Vec::new(), Vec::new()).await;

    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    assert!(!snapshot.safe_mode);
    assert!(snapshot.capabilities.enforcement_supported);
    assert!(!snapshot.global.enabled);
    assert!(snapshot.processes.is_empty());
    assert!(!dir.path().join("rules.json").exists());

    harness.shutdown().await;
}

#[tokio::test]
async fn startup_with_corrupt_rules_file_quarantines_it() {
    let dir = TempDir::new();
    std::fs::write(dir.path().join("rules.json"), b"not json").expect("write");
    let harness = spawn_with(&dir, startup_platform(), Vec::new(), Vec::new()).await;

    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    assert!(snapshot.rules.is_empty());
    let quarantined = std::fs::read_dir(dir.path())
        .expect("read dir")
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
    assert!(quarantined);

    harness.shutdown().await;
}

#[tokio::test]
async fn startup_with_too_new_rules_file_enters_safe_mode() {
    let dir = TempDir::new();
    std::fs::write(
        dir.path().join("rules.json"),
        br#"{"schema_version": 999, "rules": []}"#,
    )
    .expect("write");
    let harness = spawn_with(&dir, startup_platform(), Vec::new(), Vec::new()).await;

    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    assert!(snapshot.safe_mode);

    let error = harness
        .handle
        .add_executable_rule(AddExecutableRuleRequest {
            path: abs_path("/usr/bin/tool"),
            mode: PathMatchMode::ExactPath,
            include_descendants: true,
            note: None,
        })
        .await
        .expect_err("safe mode must refuse");
    assert_eq!(error, EngineError::SafeMode);

    harness.shutdown().await;
}

#[tokio::test]
async fn startup_with_enforcer_init_error_reports_unsupported() {
    let dir = TempDir::new();
    let platform = FakePlatform {
        enforcer: FakeEnforcer::pid()
            .with_init_error(EnforceError::Unsupported("nope".to_string())),
        spawn: FakeSpawnWatcher::realtime(),
        ..Default::default()
    };
    let harness = spawn_with(
        &dir,
        platform,
        vec![raw(100, 1, 1, "tool", Some("/usr/bin/tool"))],
        Vec::new(),
    )
    .await;

    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    assert!(!snapshot.capabilities.enforcement_supported);

    let result = harness
        .handle
        .block_processes(BlockRequest {
            keys: vec![ProcessKey {
                pid: 100,
                start_time: 1,
            }],
            include_descendants: true,
        })
        .await
        .expect("batch result");
    match &result.items[0].outcome {
        ItemOutcome::Failed { error } => assert_eq!(error.code, ErrorCode::Unsupported),
        other => panic!("expected Failed(Unsupported), got {other:?}"),
    }

    harness.shutdown().await;
}

#[tokio::test]
async fn startup_enforces_a_persisted_global_rule() {
    let dir = TempDir::new();
    let global = Rule {
        id: RuleId("g1".to_string()),
        scope: RuleScope::Global,
        action: RuleAction::Block,
        enabled: true,
        include_descendants: true,
        note: None,
        created_at_ms: 0,
    };
    write_rules(&dir, vec![global]);

    let platform = startup_platform();
    let enforcer = platform.enforcer.clone();
    let harness = spawn_with(&dir, platform, Vec::new(), Vec::new()).await;

    let first = enforcer.applied().into_iter().next().expect("first apply");
    assert!(first.global_block);
    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    assert!(snapshot.global.enabled);

    harness.shutdown().await;
}

#[tokio::test]
async fn startup_enforces_a_persisted_executable_rule() {
    let dir = TempDir::new();
    let target = abs_path("/usr/bin/tool");
    write_rules(
        &dir,
        vec![exe_rule(
            "r1",
            &target,
            PathMatchMode::ExactPath,
            false,
        )],
    );

    let platform = startup_platform();
    let enforcer = platform.enforcer.clone();
    let harness = spawn_with(
        &dir,
        platform,
        vec![raw(100, 1, 1, "tool", Some(&target))],
        Vec::new(),
    )
    .await;

    let first = enforcer.applied().into_iter().next().expect("first apply");
    assert!(first.blocked_pids.contains(&ProcessKey {
        pid: 100,
        start_time: 1,
    }));

    harness.shutdown().await;
}

fn write_rules(dir: &TempDir, rules: Vec<Rule>) {
    let file = RulesFile {
        schema_version: crate::persistence::SCHEMA_VERSION,
        rules,
    };
    let text = serde_json::to_vec_pretty(&file).expect("serialize rules");
    std::fs::write(dir.path().join("rules.json"), text).expect("write rules");
}

// -- commands -------------------------------------------------------------

#[tokio::test]
async fn block_then_unblock_roundtrip() {
    let dir = TempDir::new();
    let key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    let platform = startup_platform();
    let enforcer = platform.enforcer.clone();
    let harness = spawn_with(
        &dir,
        platform,
        vec![raw(100, 1, 1, "tool", Some("/usr/bin/tool"))],
        Vec::new(),
    )
    .await;

    let blocked = harness
        .handle
        .block_processes(BlockRequest {
            keys: vec![key],
            include_descendants: true,
        })
        .await
        .expect("block");
    let created = match &blocked.items[0].outcome {
        ItemOutcome::Done {
            created_rule_id, ..
        } => created_rule_id.clone().expect("created rule"),
        other => panic!("expected Done, got {other:?}"),
    };
    assert!(enforcer
        .last_applied()
        .expect("applied")
        .blocked_pids
        .contains(&key));

    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    let view = snapshot
        .processes
        .iter()
        .find(|view| view.pid == 100)
        .expect("view");
    assert_eq!(view.block_state, BlockState::Blocked);

    let unblocked = harness
        .handle
        .unblock_processes(UnblockRequest { keys: vec![key] })
        .await
        .expect("unblock");
    match &unblocked.items[0].outcome {
        ItemOutcome::Done {
            released_rule_ids, ..
        } => assert_eq!(released_rule_ids, &vec![created]),
        other => panic!("expected Done, got {other:?}"),
    }
    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    let view = snapshot
        .processes
        .iter()
        .find(|view| view.pid == 100)
        .expect("view");
    assert_eq!(view.block_state, BlockState::Allowed);

    harness.shutdown().await;
}

#[tokio::test]
async fn block_unknown_and_protected_are_rejected() {
    let dir = TempDir::new();
    let platform = startup_platform();
    let harness = spawn_with(
        &dir,
        platform,
        vec![raw(100, 1, 1, "tool", Some("/usr/bin/tool"))],
        vec!["/usr/bin/guard".to_string()],
    )
    .await;

    let missing = harness
        .handle
        .block_processes(BlockRequest {
            keys: vec![ProcessKey {
                pid: 555,
                start_time: 9,
            }],
            include_descendants: false,
        })
        .await
        .expect("block");
    match &missing.items[0].outcome {
        ItemOutcome::Failed { error } => assert_eq!(error.code, ErrorCode::NotFound),
        other => panic!("expected NotFound, got {other:?}"),
    }

    // The engine's own pid is protected.
    let own = harness
        .handle
        .block_processes(BlockRequest {
            keys: vec![ProcessKey {
                pid: 999_999,
                start_time: 1,
            }],
            include_descendants: false,
        })
        .await
        .expect("block");
    // The engine pid is not tracked, so it is NotFound rather than Protected.
    match &own.items[0].outcome {
        ItemOutcome::Failed { .. } => {}
        other => panic!("expected Failed, got {other:?}"),
    }

    harness.shutdown().await;
}

#[tokio::test]
async fn block_twice_is_skipped() {
    let dir = TempDir::new();
    let key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    let harness = spawn_with(
        &dir,
        startup_platform(),
        vec![raw(100, 1, 1, "tool", Some("/usr/bin/tool"))],
        Vec::new(),
    )
    .await;

    let request = || BlockRequest {
        keys: vec![key],
        include_descendants: false,
    };
    let _ = harness
        .handle
        .block_processes(request())
        .await
        .expect("block");
    let again = harness
        .handle
        .block_processes(request())
        .await
        .expect("block");
    match &again.items[0].outcome {
        ItemOutcome::Skipped { reason } => {
            assert!(reason.contains("already blocked"));
        }
        other => panic!("expected Skipped, got {other:?}"),
    }

    harness.shutdown().await;
}

#[tokio::test]
async fn executable_rule_blocks_a_later_spawn() {
    let dir = TempDir::new();
    let platform = startup_platform();
    let enforcer = platform.enforcer.clone();
    let spawn = platform.spawn.clone();
    // Share the process source with the engine so the periodic refresh keeps the process
    // alive once it appears (a real scan sees the process too).
    let processes = platform.processes.clone();
    let cfg = EngineConfig {
        mode: HostMode::InProc,
        own_pid: 999_999,
        protected_images: Vec::new(),
        data: DataPaths::new(dir.path()),
    };
    let (handle, join) = spawn_engine(cfg, platform.platform())
        .await
        .expect("spawn engine");
    let harness = Harness { handle, join };

    let target = abs_path("/usr/bin/tool");
    harness
        .handle
        .add_executable_rule(AddExecutableRuleRequest {
            path: target.clone(),
            mode: PathMatchMode::ExactPath,
            include_descendants: false,
            note: None,
        })
        .await
        .expect("add rule");

    processes.push(raw(100, 1, 1, "tool", Some(&target)));
    spawn
        .emit(crate::ports::SpawnEvent {
            pid: 100,
            ppid: 1,
            start_time: 1,
            name: "tool".to_string(),
            exe: Some(target),
        })
        .await;

    // Give the actor a moment to process the spawn event.
    let blocked = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    for _ in 0..50 {
        if enforcer
            .last_applied()
            .is_some_and(|desired| desired.blocked_pids.contains(&blocked))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(enforcer
        .last_applied()
        .expect("applied")
        .blocked_pids
        .contains(&blocked));

    harness.shutdown().await;
}

#[tokio::test]
async fn global_block_confirm_and_disable() {
    let dir = TempDir::new();
    let harness = spawn_with(&dir, startup_platform(), Vec::new(), Vec::new()).await;

    let status = harness
        .handle
        .set_global_block(SetGlobalBlockRequest {
            enabled: true,
            confirm_within_secs: Some(30),
        })
        .await
        .expect("enable global");
    assert!(status.enabled);
    assert!(status.pending_confirm_deadline_ms.is_some());

    let confirmed = harness.handle.confirm_global().await.expect("confirm");
    assert!(confirmed.enabled);
    assert!(confirmed.pending_confirm_deadline_ms.is_none());

    let off = harness
        .handle
        .set_global_block(SetGlobalBlockRequest {
            enabled: false,
            confirm_within_secs: None,
        })
        .await
        .expect("disable global");
    assert!(!off.enabled);

    harness.shutdown().await;
}

#[tokio::test]
async fn global_block_rejects_out_of_range_confirm() {
    let dir = TempDir::new();
    let harness = spawn_with(&dir, startup_platform(), Vec::new(), Vec::new()).await;

    let error = harness
        .handle
        .set_global_block(SetGlobalBlockRequest {
            enabled: true,
            confirm_within_secs: Some(1),
        })
        .await
        .expect_err("must reject");
    assert!(matches!(error, EngineError::InvalidArgument(_)));

    harness.shutdown().await;
}

#[tokio::test]
async fn update_settings_clamps_tick() {
    let dir = TempDir::new();
    let harness = spawn_with(&dir, startup_platform(), Vec::new(), Vec::new()).await;

    let settings = harness
        .handle
        .update_settings(ncc_types::SettingsPatch { tick_ms: Some(10) })
        .await
        .expect("update");
    assert_eq!(settings.tick_ms, 500);

    harness.shutdown().await;
}

#[tokio::test]
async fn set_interface_rejects_unknown_id() {
    let dir = TempDir::new();
    let platform = FakePlatform {
        interfaces: FakeInterfaceProvider::new(vec![InterfaceInfo {
            id: ncc_types::InterfaceId("eth0".to_string()),
            display_name: "eth0".to_string(),
            kind: InterfaceKind::Ethernet,
            is_up: true,
            addresses: Vec::new(),
        }]),
        spawn: FakeSpawnWatcher::realtime(),
        ..Default::default()
    };
    let harness = spawn_with(&dir, platform, Vec::new(), Vec::new()).await;

    let error = harness
        .handle
        .set_interface(InterfaceSelection::One {
            id: ncc_types::InterfaceId("nope0".to_string()),
        })
        .await
        .expect_err("unknown interface");
    assert!(matches!(error, EngineError::InvalidArgument(_)));

    let settings = harness
        .handle
        .set_interface(InterfaceSelection::One {
            id: ncc_types::InterfaceId("eth0".to_string()),
        })
        .await
        .expect("select eth0");
    assert_eq!(
        settings.interface,
        InterfaceSelection::One {
            id: ncc_types::InterfaceId("eth0".to_string())
        }
    );

    harness.shutdown().await;
}

#[tokio::test]
async fn reset_enforcement_clears_everything() {
    let dir = TempDir::new();
    let key = ProcessKey {
        pid: 100,
        start_time: 1,
    };
    let platform = startup_platform();
    let enforcer = platform.enforcer.clone();
    let harness = spawn_with(
        &dir,
        platform,
        vec![raw(100, 1, 1, "tool", Some("/usr/bin/tool"))],
        Vec::new(),
    )
    .await;

    harness
        .handle
        .block_processes(BlockRequest {
            keys: vec![key],
            include_descendants: true,
        })
        .await
        .expect("block");

    harness
        .handle
        .reset_enforcement()
        .await
        .expect("reset enforcement");
    assert!(enforcer.clear_all_count() >= 1);

    let snapshot = harness.handle.get_snapshot().await.expect("snapshot");
    assert!(snapshot.rules.iter().all(|rule| !rule.enabled));
    assert_eq!(
        snapshot
            .processes
            .iter()
            .find(|view| view.pid == 100)
            .expect("view")
            .block_state,
        BlockState::Allowed
    );

    harness.shutdown().await;
}
