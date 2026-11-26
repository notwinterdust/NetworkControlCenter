//! Ports (traits) implemented by `ncc-platform` and by the Fakes in `testing.rs`.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use ncc_types::{Granularity, InterfaceId, InterfaceInfo, InterfaceSelection, ProcessKey, RateLimit};
use tokio::sync::mpsc;

/// Source-level failures (process list, traffic capture, interfaces, spawn).
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum SourceError {
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Io(String),
}

/// Whole-backend failure from an [`Enforcer`]. Per-item problems go in [`ApplyReport`].
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum EnforceError {
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Failed(String),
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum InstallError {
    #[error("the elevation prompt was cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// All time comes from here. Never call `SystemTime::now()`/`Instant::now()` in core.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
    fn now_instant(&self) -> Instant;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawProcess {
    pub pid: u32,
    pub ppid: u32,
    /// Unix seconds.
    pub start_time: u64,
    pub name: String,
    /// Absolute path, `None` if unreadable.
    pub exe: Option<String>,
}

#[async_trait]
pub trait ProcessSource: Send + Sync {
    async fn scan(&self) -> Result<Vec<RawProcess>, SourceError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesiredState {
    pub global_block: bool,
    pub global_rate_limit: RateLimit,
    /// Filled only when granularity = `Pid`.
    pub blocked_pids: BTreeSet<ProcessKey>,
    /// Normalized paths, only when granularity = `Image`.
    pub blocked_images: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    pub global_ok: bool,
    pub failed_pids: Vec<(ProcessKey, String)>,
    pub failed_images: Vec<(String, String)>,
    /// Images that do not exist yet (Windows pre-arm). A failure to install is not fatal.
    pub pending_images: Vec<String>,
}

impl Default for ApplyReport {
    fn default() -> Self {
        Self {
            global_ok: true,
            failed_pids: Vec::new(),
            failed_images: Vec::new(),
            pending_images: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnforcerCapabilities {
    pub granularity: Granularity,
    pub supported: bool,
    pub prearm_exe_rules: bool,
    pub notes: Vec<String>,
}

impl EnforcerCapabilities {
    /// The unenforceable fallback used when `Enforcer::init` fails.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            granularity: Granularity::None,
            supported: false,
            prearm_exe_rules: false,
            notes: vec![message.into()],
        }
    }
}

/// Declarative, idempotent enforcement.
///
/// `apply` MUST be idempotent: after it returns `Ok`, the OS state equals `desired`
/// (minus entries listed in [`ApplyReport::failed_pids`]/`failed_images`).
#[async_trait]
pub trait Enforcer: Send + Sync {
    async fn init(&mut self) -> Result<EnforcerCapabilities, EnforceError>;
    async fn apply(&mut self, desired: &DesiredState) -> Result<ApplyReport, EnforceError>;
    async fn clear_all(&mut self) -> Result<(), EnforceError>;
    async fn shutdown(&mut self, cleanup: bool);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrafficItem {
    pub pid: u32,
    pub up_bytes: u64,
    pub down_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrafficBatch {
    pub ts_ms: i64,
    pub items: Vec<TrafficItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrafficCaps {
    pub supported: bool,
    pub per_interface: bool,
    pub notes: Vec<String>,
}

#[async_trait]
pub trait TrafficSource: Send + Sync {
    fn capabilities(&self) -> TrafficCaps;
    async fn start(
        &mut self,
        sel: InterfaceSelection,
        out: mpsc::Sender<TrafficBatch>,
    ) -> Result<(), SourceError>;
    async fn reconfigure(&mut self, sel: InterfaceSelection) -> Result<(), SourceError>;
    async fn stop(&mut self);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnEvent {
    pub pid: u32,
    pub ppid: u32,
    pub start_time: u64,
    pub name: String,
    pub exe: Option<String>,
}

#[async_trait]
pub trait SpawnWatcher: Send + Sync {
    fn is_realtime(&self) -> bool;
    async fn start(&mut self, out: mpsc::Sender<SpawnEvent>) -> Result<(), SourceError>;
    async fn stop(&mut self);
}

#[async_trait]
pub trait InterfaceProvider: Send + Sync {
    async fn list(&self) -> Result<Vec<InterfaceInfo>, SourceError>;
    fn interface_for_addr(&self, ip: IpAddr) -> Option<InterfaceId>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperStatus {
    NotInstalled,
    InstalledStopped,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedUser {
    pub uid_or_sid: String,
}

#[async_trait]
pub trait HelperInstaller: Send + Sync {
    async fn status(&self) -> HelperStatus;
    async fn install(&self, allowed: AllowedUser) -> Result<(), InstallError>;
    async fn uninstall(&self) -> Result<(), InstallError>;
}

/// The bundle of ports the engine talks to. `ncc_platform::build_platform()` builds it.
pub struct Platform {
    pub enforcer: Box<dyn Enforcer>,
    pub traffic: Box<dyn TrafficSource>,
    pub spawn: Box<dyn SpawnWatcher>,
    pub processes: Box<dyn ProcessSource>,
    pub interfaces: Box<dyn InterfaceProvider>,
    pub helper: Box<dyn HelperInstaller>,
    pub clock: Arc<dyn Clock>,
}
