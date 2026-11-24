use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::rule::RuleId;

/// Identity of a process. PID alone is not enough because of PID reuse.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct ProcessKey {
    pub pid: u32,
    /// Unix seconds.
    #[ts(type = "number")]
    pub start_time: u64,
}

impl ProcessKey {
    /// Stable string id, `"{pid}:{start_time}"`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.pid, self.start_time)
    }
}

/// Row rendered by the UI for one process.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct ProcessView {
    /// `ProcessKey::id()`.
    pub id: String,
    pub pid: u32,
    #[ts(type = "number")]
    pub start_time: u64,
    pub ppid: u32,
    pub name: String,
    /// `None` when the OS denies access to the executable path.
    pub exe: Option<String>,
    #[ts(type = "number")]
    pub up_bytes_per_sec: u64,
    #[ts(type = "number")]
    pub down_bytes_per_sec: u64,
    /// Since the engine first saw the process.
    #[ts(type = "number")]
    pub total_up_bytes: u64,
    #[ts(type = "number")]
    pub total_down_bytes: u64,
    pub block_state: BlockState,
    pub reasons: Vec<BlockReason>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum BlockState {
    Allowed,
    /// Desired = blocked, enforcer not confirmed yet.
    Pending,
    Blocked,
    Failed {
        message: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct BlockReason {
    pub rule_id: RuleId,
    /// `true` = blocked because an ancestor matched.
    pub inherited: bool,
}
