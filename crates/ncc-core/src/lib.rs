//! Engine logic and ports (traits). NO OS code, fully unit-testable.

pub mod desired;
pub mod engine;
pub mod error;
pub mod global_guard;
pub mod paths;
pub mod persistence;
pub mod ports;
pub mod rules;
pub mod tracker;
pub mod traffic;

#[cfg(feature = "testing")]
pub mod testing;

#[cfg(all(test, feature = "testing"))]
mod tests;

pub use desired::{DesiredStateBuilder, Unenforceable};
pub use engine::{
    spawn_engine, EngineActor, EngineConfig, EngineHandle, EngineState, HostMode, RetryState,
};
pub use error::EngineError;
pub use global_guard::{GlobalGuard, GlobalState};
pub use paths::DataPaths;
pub use persistence::{JsonFile, LoadOutcome, RulesFile, SettingsFile, SCHEMA_VERSION};
pub use ports::{
    AllowedUser, ApplyReport, Clock, DesiredState, EnforceError, Enforcer, EnforcerCapabilities,
    HelperInstaller, HelperStatus, InstallError, InterfaceProvider, Platform, ProcessSource,
    RawProcess, SourceError, SpawnEvent, SpawnWatcher, TrafficBatch, TrafficCaps, TrafficItem,
    TrafficSource,
};
pub use rules::{matcher, RuleLoadOutcome, RuleStore};
pub use tracker::{GraveEntry, ProcessRecord, ProcessTracker, RefreshDiff};
pub use traffic::TrafficAggregator;

pub use ncc_types;
pub use ncc_types::*;
