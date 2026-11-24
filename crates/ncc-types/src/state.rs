use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::interface::InterfaceInfo;
use crate::process::ProcessView;
use crate::rule::Rule;
use crate::settings::Settings;

/// Full state pushed to the UI on every tick and after every mutation.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Snapshot {
    /// Monotonic per engine run.
    #[ts(type = "number")]
    pub seq: u64,
    #[ts(type = "number")]
    pub ts_ms: i64,
    pub processes: Vec<ProcessView>,
    pub interfaces: Vec<InterfaceInfo>,
    /// Global, Executable and Process rules.
    pub rules: Vec<Rule>,
    pub settings: Settings,
    pub global: GlobalStatus,
    pub capabilities: PlatformCapabilities,
    pub daemon: DaemonInfo,
    /// `true` = rule file unreadable, saving disabled.
    pub safe_mode: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct GlobalStatus {
    pub enabled: bool,
    #[ts(type = "number | null")]
    pub pending_confirm_deadline_ms: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct DaemonInfo {
    pub version: String,
    pub protocol_version: u32,
    /// `linux`, `windows`, `macos`.
    pub os: String,
    #[ts(type = "number")]
    pub started_at_ms: i64,
    /// `daemon` or `inproc`.
    pub mode: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct PlatformCapabilities {
    pub block_granularity: Granularity,
    pub enforcement_supported: bool,
    pub traffic_supported: bool,
    pub per_interface_traffic: bool,
    pub prearm_exe_rules: bool,
    pub realtime_spawn: bool,
    /// Shown in the UI as info.
    pub notes: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum Granularity {
    Pid,
    Image,
    None,
}

/// Connection state as seen by the UI.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum ConnectionState {
    Connecting,
    Connected,
    Disconnected,
    VersionMismatch {
        daemon_protocol: u32,
        app_protocol: u32,
    },
    HelperMissing,
    AuthDenied,
}
