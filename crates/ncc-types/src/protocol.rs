use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::ApiError;
use crate::events::EngineEvent;
use crate::state::DaemonInfo;

/// Bumped on ANY breaking change to `Frame`, method names, or DTO shapes.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Hello {
    pub protocol_version: u32,
    pub client_version: String,
    /// `"tauri-app"`.
    pub client_kind: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Welcome {
    pub protocol_version: u32,
    pub daemon: DaemonInfo,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum Frame {
    Request {
        #[ts(type = "number")]
        id: u64,
        method: String,
        #[ts(type = "unknown")]
        params: serde_json::Value,
    },
    Response {
        #[ts(type = "number")]
        id: u64,
        #[ts(type = "unknown")]
        result: Option<serde_json::Value>,
        error: Option<ApiError>,
    },
    Event {
        event: EngineEvent,
    },
}
