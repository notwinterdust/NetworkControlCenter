use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::process::ProcessKey;

/// UUID v7, lowercase hyphenated.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct RuleId(pub String);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Rule {
    pub id: RuleId,
    pub scope: RuleScope,
    pub action: RuleAction,
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub include_descendants: bool,
    /// Max 200 chars.
    pub note: Option<String>,
    #[ts(type = "number")]
    pub created_at_ms: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum RuleAction {
    Block,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum RuleScope {
    Global,
    Executable {
        pattern: ExecutablePattern,
    },
    /// Runtime only, never persisted.
    Process {
        key: ProcessKey,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct ExecutablePattern {
    pub path: String,
    pub mode: PathMatchMode,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum PathMatchMode {
    /// `path` is absolute.
    ExactPath,
    /// `path` is a bare file name, no separators.
    FileName,
}
