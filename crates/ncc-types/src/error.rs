use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct ApiError {
    pub code: ErrorCode,
    /// Human readable, English.
    pub message: String,
    pub details: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum ErrorCode {
    NotFound,
    InvalidArgument,
    Protected,
    Unsupported,
    EnforcementFailed,
    PermissionDenied,
    Conflict,
    Io,
    Internal,
    VersionMismatch,
    Disconnected,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }
}
