//! Fake port implementations and a ready-made `Platform`, behind the `testing` feature.
//!
//! The fakes share their state through `Arc<Mutex<..>>` and are cheap to clone, so a test can
//! keep one handle to inspect and pass another to `spawn_engine`.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ncc_types::{Granularity, InterfaceId, InterfaceInfo, InterfaceSelection};
use tokio::sync::mpsc;

use crate::ports::{
    AllowedUser, ApplyReport, Clock, DesiredState, EnforceError, Enforcer, EnforcerCapabilities,
    HelperInstaller, HelperStatus, InstallError, InterfaceProvider, Platform, ProcessSource,
    RawProcess, SourceError, SpawnEvent, SpawnWatcher, TrafficBatch, TrafficCaps, TrafficSource,
};

// -- Clock ----------------------------------------------------------------

#[derive(Clone)]
pub struct FakeClock {
    inner: Arc<Mutex<ClockInner>>,
}

struct ClockInner {
    base: Instant,
    start_ms: i64,
    elapsed: Duration,
}

impl FakeClock {
    pub fn new(start_ms: i64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ClockInner {
                // A fake still needs an origin; `Instant::now()` is only allowed here.
                base: Instant::now(),
                start_ms,
                elapsed: Duration::ZERO,
            })),
        }
    }

    pub fn advance(&self, delta: Duration) {
        let mut inner = self.inner.lock().expect("clock lock");
        inner.elapsed += delta;
    }
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> i64 {
        let inner = self.inner.lock().expect("clock lock");
        inner.start_ms + inner.elapsed.as_millis() as i64
    }

    fn now_instant(&self) -> Instant {
        let inner = self.inner.lock().expect("clock lock");
        inner.base + inner.elapsed
    }
}

// -- ProcessSource --------------------------------------------------------

#[derive(Clone, Default)]
pub struct FakeProcessSource {
    processes: Arc<Mutex<Vec<RawProcess>>>,
}

impl FakeProcessSource {
    pub fn new(processes: Vec<RawProcess>) -> Self {
        Self {
            processes: Arc::new(Mutex::new(processes)),
        }
    }

    pub fn set(&self, processes: Vec<RawProcess>) {
        *self.processes.lock().expect("processes lock") = processes;
    }

    pub fn push(&self, process: RawProcess) {
        self.processes.lock().expect("processes lock").push(process);
    }
}

#[async_trait]
impl ProcessSource for FakeProcessSource {
    async fn scan(&self) -> Result<Vec<RawProcess>, SourceError> {
        Ok(self.processes.lock().expect("processes lock").clone())
    }
}

// -- Enforcer -------------------------------------------------------------

#[derive(Clone)]
pub struct FakeEnforcer {
    caps: EnforcerCapabilities,
    init_error: Option<EnforceError>,
    inner: Arc<Mutex<EnforcerInner>>,
}

struct EnforcerInner {
    applied: Vec<DesiredState>,
    report: ApplyReport,
    fail_next: Option<EnforceError>,
    hang: bool,
    clear_all_count: usize,
    shutdowns: Vec<bool>,
}

impl FakeEnforcer {
    pub fn new(caps: EnforcerCapabilities) -> Self {
        Self {
            caps,
            init_error: None,
            inner: Arc::new(Mutex::new(EnforcerInner {
                applied: Vec::new(),
                report: ApplyReport::default(),
                fail_next: None,
                hang: false,
                clear_all_count: 0,
                shutdowns: Vec::new(),
            })),
        }
    }

    /// Linux-like: block by pid, no executable pre-arming.
    pub fn pid() -> Self {
        Self::new(EnforcerCapabilities {
            granularity: Granularity::Pid,
            supported: true,
            prearm_exe_rules: false,
            notes: Vec::new(),
        })
    }

    /// Windows-like: block by image path, executable rules pre-armed.
    pub fn image() -> Self {
        Self::new(EnforcerCapabilities {
            granularity: Granularity::Image,
            supported: true,
            prearm_exe_rules: true,
            notes: Vec::new(),
        })
    }

    pub fn unavailable(message: &str) -> Self {
        Self::new(EnforcerCapabilities::unavailable(message))
    }

    pub fn with_init_error(mut self, error: EnforceError) -> Self {
        self.init_error = Some(error);
        self
    }

    pub fn apply_count(&self) -> usize {
        self.inner.lock().expect("enforcer lock").applied.len()
    }

    pub fn applied(&self) -> Vec<DesiredState> {
        self.inner.lock().expect("enforcer lock").applied.clone()
    }

    pub fn last_applied(&self) -> Option<DesiredState> {
        self.inner
            .lock()
            .expect("enforcer lock")
            .applied
            .last()
            .cloned()
    }

    pub fn set_report(&self, report: ApplyReport) {
        self.inner.lock().expect("enforcer lock").report = report;
    }

    pub fn fail_next(&self, error: EnforceError) {
        self.inner.lock().expect("enforcer lock").fail_next = Some(error);
    }

    /// Make `apply` never return, to exercise the apply timeout.
    pub fn hang(&self) {
        self.inner.lock().expect("enforcer lock").hang = true;
    }

    pub fn clear_all_count(&self) -> usize {
        self.inner.lock().expect("enforcer lock").clear_all_count
    }

    pub fn shutdown_flags(&self) -> Vec<bool> {
        self.inner.lock().expect("enforcer lock").shutdowns.clone()
    }
}

#[async_trait]
impl Enforcer for FakeEnforcer {
    async fn init(&mut self) -> Result<EnforcerCapabilities, EnforceError> {
        match &self.init_error {
            Some(error) => Err(error.clone()),
            None => Ok(self.caps.clone()),
        }
    }

    async fn apply(&mut self, desired: &DesiredState) -> Result<ApplyReport, EnforceError> {
        let (hang, report, fail_next) = {
            let mut inner = self.inner.lock().expect("enforcer lock");
            inner.applied.push(desired.clone());
            (inner.hang, inner.report.clone(), inner.fail_next.take())
        };
        if hang {
            return std::future::pending::<Result<ApplyReport, EnforceError>>().await;
        }
        if let Some(error) = fail_next {
            return Err(error);
        }
        Ok(report)
    }

    async fn clear_all(&mut self) -> Result<(), EnforceError> {
        let mut inner = self.inner.lock().expect("enforcer lock");
        inner.clear_all_count += 1;
        inner.applied.clear();
        Ok(())
    }

    async fn shutdown(&mut self, cleanup: bool) {
        self.inner
            .lock()
            .expect("enforcer lock")
            .shutdowns
            .push(cleanup);
    }
}

// -- TrafficSource --------------------------------------------------------

#[derive(Clone)]
pub struct FakeTrafficSource {
    caps: TrafficCaps,
    inner: Arc<Mutex<TrafficInner>>,
}

struct TrafficInner {
    out: Option<mpsc::Sender<TrafficBatch>>,
    start_error: Option<SourceError>,
    started: bool,
    reconfigures: Vec<InterfaceSelection>,
    stopped: bool,
}

impl FakeTrafficSource {
    pub fn new(caps: TrafficCaps) -> Self {
        Self {
            caps,
            inner: Arc::new(Mutex::new(TrafficInner {
                out: None,
                start_error: None,
                started: false,
                reconfigures: Vec::new(),
                stopped: false,
            })),
        }
    }

    /// Supported, per-interface, no notes.
    pub fn per_interface() -> Self {
        Self::new(TrafficCaps {
            supported: true,
            per_interface: true,
            notes: Vec::new(),
        })
    }

    pub fn with_start_error(error: SourceError) -> Self {
        let source = Self::new(TrafficCaps::default_caps());
        source.inner.lock().expect("traffic lock").start_error = Some(error);
        source
    }

    pub fn is_started(&self) -> bool {
        self.inner.lock().expect("traffic lock").started
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.lock().expect("traffic lock").stopped
    }

    pub fn reconfigures(&self) -> Vec<InterfaceSelection> {
        self.inner
            .lock()
            .expect("traffic lock")
            .reconfigures
            .clone()
    }

    /// Push a batch as if the capture thread produced it.
    pub async fn emit(&self, batch: TrafficBatch) {
        let sender = self.inner.lock().expect("traffic lock").out.clone();
        if let Some(sender) = sender {
            let _ = sender.send(batch).await;
        }
    }
}

impl TrafficCaps {
    fn default_caps() -> Self {
        Self {
            supported: false,
            per_interface: false,
            notes: Vec::new(),
        }
    }
}

#[async_trait]
impl TrafficSource for FakeTrafficSource {
    fn capabilities(&self) -> TrafficCaps {
        self.caps.clone()
    }

    async fn start(
        &mut self,
        sel: InterfaceSelection,
        out: mpsc::Sender<TrafficBatch>,
    ) -> Result<(), SourceError> {
        let mut inner = self.inner.lock().expect("traffic lock");
        if let Some(error) = inner.start_error.clone() {
            return Err(error);
        }
        inner.out = Some(out);
        inner.started = true;
        inner.reconfigures.push(sel);
        Ok(())
    }

    async fn reconfigure(&mut self, sel: InterfaceSelection) -> Result<(), SourceError> {
        self.inner
            .lock()
            .expect("traffic lock")
            .reconfigures
            .push(sel);
        Ok(())
    }

    async fn stop(&mut self) {
        let mut inner = self.inner.lock().expect("traffic lock");
        inner.stopped = true;
        inner.out = None;
    }
}

// -- SpawnWatcher ---------------------------------------------------------

#[derive(Clone, Default)]
pub struct FakeSpawnWatcher {
    inner: Arc<Mutex<SpawnInner>>,
}

#[derive(Default)]
struct SpawnInner {
    realtime: bool,
    out: Option<mpsc::Sender<SpawnEvent>>,
    started: bool,
    stopped: bool,
}

impl FakeSpawnWatcher {
    pub fn realtime() -> Self {
        let watcher = Self::default();
        watcher.inner.lock().expect("spawn lock").realtime = true;
        watcher
    }

    pub fn is_started(&self) -> bool {
        self.inner.lock().expect("spawn lock").started
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.lock().expect("spawn lock").stopped
    }

    pub async fn emit(&self, event: SpawnEvent) {
        let sender = self.inner.lock().expect("spawn lock").out.clone();
        if let Some(sender) = sender {
            let _ = sender.send(event).await;
        }
    }
}

#[async_trait]
impl SpawnWatcher for FakeSpawnWatcher {
    fn is_realtime(&self) -> bool {
        self.inner.lock().expect("spawn lock").realtime
    }

    async fn start(&mut self, out: mpsc::Sender<SpawnEvent>) -> Result<(), SourceError> {
        let mut inner = self.inner.lock().expect("spawn lock");
        inner.out = Some(out);
        inner.started = true;
        Ok(())
    }

    async fn stop(&mut self) {
        self.inner.lock().expect("spawn lock").stopped = true;
    }
}

// -- InterfaceProvider ----------------------------------------------------

#[derive(Clone, Default)]
pub struct FakeInterfaceProvider {
    interfaces: Arc<Mutex<Vec<InterfaceInfo>>>,
}

impl FakeInterfaceProvider {
    pub fn new(interfaces: Vec<InterfaceInfo>) -> Self {
        Self {
            interfaces: Arc::new(Mutex::new(interfaces)),
        }
    }

    pub fn set(&self, interfaces: Vec<InterfaceInfo>) {
        *self.interfaces.lock().expect("interfaces lock") = interfaces;
    }
}

#[async_trait]
impl InterfaceProvider for FakeInterfaceProvider {
    async fn list(&self) -> Result<Vec<InterfaceInfo>, SourceError> {
        Ok(self.interfaces.lock().expect("interfaces lock").clone())
    }

    fn interface_for_addr(&self, _ip: IpAddr) -> Option<InterfaceId> {
        None
    }
}

// -- HelperInstaller ------------------------------------------------------

#[derive(Clone, Default)]
pub struct FakeHelperInstaller {
    inner: Arc<Mutex<HelperInner>>,
}

#[derive(Default)]
struct HelperInner {
    status: Option<HelperStatus>,
    installed: Vec<String>,
    uninstalled: usize,
}

impl FakeHelperInstaller {
    pub fn with_status(status: HelperStatus) -> Self {
        let installer = Self::default();
        installer.inner.lock().expect("helper lock").status = Some(status);
        installer
    }

    pub fn installed(&self) -> Vec<String> {
        self.inner.lock().expect("helper lock").installed.clone()
    }

    pub fn uninstalled(&self) -> usize {
        self.inner.lock().expect("helper lock").uninstalled
    }
}

#[async_trait]
impl HelperInstaller for FakeHelperInstaller {
    async fn status(&self) -> HelperStatus {
        self.inner
            .lock()
            .expect("helper lock")
            .status
            .unwrap_or(HelperStatus::NotInstalled)
    }

    async fn install(&self, allowed: AllowedUser) -> Result<(), InstallError> {
        self.inner
            .lock()
            .expect("helper lock")
            .installed
            .push(allowed.uid_or_sid);
        Ok(())
    }

    async fn uninstall(&self) -> Result<(), InstallError> {
        self.inner.lock().expect("helper lock").uninstalled += 1;
        Ok(())
    }
}

// -- Platform -------------------------------------------------------------

/// A `Platform` made of fakes. Clone the individual fakes out to inspect them after use.
#[derive(Clone, Default)]
pub struct FakePlatform {
    pub clock: FakeClock,
    pub enforcer: FakeEnforcer,
    pub traffic: FakeTrafficSource,
    pub spawn: FakeSpawnWatcher,
    pub processes: FakeProcessSource,
    pub interfaces: FakeInterfaceProvider,
    pub helper: FakeHelperInstaller,
}

impl FakePlatform {
    pub fn pid_granularity() -> Self {
        Self {
            enforcer: FakeEnforcer::pid(),
            traffic: FakeTrafficSource::per_interface(),
            ..Self::default()
        }
    }

    /// A new `Platform` that hands out clones of the fakes.
    pub fn platform(&self) -> Platform {
        Platform {
            enforcer: Box::new(self.enforcer.clone()),
            traffic: Box::new(self.traffic.clone()),
            spawn: Box::new(self.spawn.clone()),
            processes: Box::new(self.processes.clone()),
            interfaces: Box::new(self.interfaces.clone()),
            helper: Box::new(self.helper.clone()),
            clock: Arc::new(self.clock.clone()),
        }
    }
}

impl Default for FakeEnforcer {
    fn default() -> Self {
        Self::pid()
    }
}

impl Default for FakeTrafficSource {
    fn default() -> Self {
        Self::per_interface()
    }
}
