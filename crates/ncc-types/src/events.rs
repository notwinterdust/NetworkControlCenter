use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::state::Snapshot;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum EngineEvent {
    State { snapshot: Snapshot },
    Notice { notice: Notice },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Notice {
    pub level: NoticeLevel,
    pub message: String,
    #[ts(type = "number")]
    pub ts_ms: i64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}
