use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::ApiError;
use crate::interface::InterfaceSelection;
use crate::process::ProcessKey;
use crate::rule::{PathMatchMode, RuleId};
use crate::settings::RateLimit;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct BlockRequest {
    pub keys: Vec<ProcessKey>,
    #[serde(default = "default_true")]
    pub include_descendants: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct UnblockRequest {
    pub keys: Vec<ProcessKey>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct AddExecutableRuleRequest {
    pub path: String,
    pub mode: PathMatchMode,
    pub include_descendants: bool,
    pub note: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct RuleIdRequest {
    pub id: RuleId,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct SetRuleEnabledRequest {
    pub id: RuleId,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct SetGlobalBlockRequest {
    pub enabled: bool,
    /// 5..=120, only meaningful when `enabled = true`.
    pub confirm_within_secs: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct SetInterfaceRequest {
    pub selection: InterfaceSelection,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct SettingsPatch {
    pub tick_ms: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct SetGlobalRateLimitRequest {
    pub limit: RateLimit,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct BatchResult {
    /// Same order as `request.keys`.
    pub items: Vec<ItemResult>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct ItemResult {
    pub key: ProcessKey,
    pub outcome: ItemOutcome,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum ItemOutcome {
    Done {
        released_rule_ids: Vec<RuleId>,
        created_rule_id: Option<RuleId>,
    },
    /// Already in the requested state.
    Skipped {
        reason: String,
    },
    Failed {
        error: ApiError,
    },
}

/// Helper installation status reported to the UI.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum HelperStatusDto {
    NotInstalled,
    InstalledStopped,
    Running,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct AppInfo {
    pub version: String,
    pub mode: String,
    pub os: String,
}

/// Convenience constructor used by the engine for per-key outcomes.
impl ItemResult {
    pub fn failed(key: ProcessKey, error: ApiError) -> Self {
        Self {
            key,
            outcome: ItemOutcome::Failed { error },
        }
    }

    pub fn skipped(key: ProcessKey, reason: impl Into<String>) -> Self {
        Self {
            key,
            outcome: ItemOutcome::Skipped {
                reason: reason.into(),
            },
        }
    }
}
