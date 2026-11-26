//! Messages the actor receives. Every variant carries a oneshot reply.

use ncc_types::{
    AddExecutableRuleRequest, BatchResult, BlockRequest, GlobalStatus, InterfaceInfo,
    InterfaceSelection, Rule, RuleId, SetGlobalBlockRequest, SetGlobalRateLimitRequest, Settings,
    SettingsPatch, Snapshot, UnblockRequest,
};
use tokio::sync::oneshot;

use crate::error::EngineError;

/// A handler MUST always send a reply, even on error.
pub enum Command {
    GetSnapshot(oneshot::Sender<Result<Snapshot, EngineError>>),
    BlockProcesses(
        BlockRequest,
        oneshot::Sender<Result<BatchResult, EngineError>>,
    ),
    UnblockProcesses(
        UnblockRequest,
        oneshot::Sender<Result<BatchResult, EngineError>>,
    ),
    AddExecutableRule(
        AddExecutableRuleRequest,
        oneshot::Sender<Result<Rule, EngineError>>,
    ),
    RemoveRule(RuleId, oneshot::Sender<Result<(), EngineError>>),
    SetRuleEnabled(RuleId, bool, oneshot::Sender<Result<Rule, EngineError>>),
    SetGlobalBlock(
        SetGlobalBlockRequest,
        oneshot::Sender<Result<GlobalStatus, EngineError>>,
    ),
    ConfirmGlobal(oneshot::Sender<Result<GlobalStatus, EngineError>>),
    SetInterface(
        InterfaceSelection,
        oneshot::Sender<Result<Settings, EngineError>>,
    ),
    UpdateSettings(
        SettingsPatch,
        oneshot::Sender<Result<Settings, EngineError>>,
    ),
    SetGlobalRateLimit(
        SetGlobalRateLimitRequest,
        oneshot::Sender<Result<Settings, EngineError>>,
    ),
    ListInterfaces(oneshot::Sender<Result<Vec<InterfaceInfo>, EngineError>>),
    ResetEnforcement(oneshot::Sender<Result<(), EngineError>>),
    Shutdown {
        cleanup: bool,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
}
