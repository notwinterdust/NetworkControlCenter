use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::interface::InterfaceSelection;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct RateLimit {
    /// Upload limit in KB/s, `None` = unlimited.
    #[ts(type = "number | null")]
    pub up_kbps: Option<u64>,
    /// Download limit in KB/s, `None` = unlimited.
    #[ts(type = "number | null")]
    pub down_kbps: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Settings {
    pub interface: InterfaceSelection,
    /// 500..=5000, default 1000.
    pub tick_ms: u32,
    #[serde(default)]
    pub global_rate_limit: RateLimit,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interface: InterfaceSelection::All,
            tick_ms: 1000,
            global_rate_limit: RateLimit::default(),
        }
    }
}
