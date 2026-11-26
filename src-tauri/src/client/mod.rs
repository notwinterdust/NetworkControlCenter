//! The client abstraction the Tauri shell talks to.
//!
//! Two implementations exist in the final design:
//! * [`inproc::InProcEngineClient`] runs the engine inside this process (dev / elevated run).
//! * `ipc::IpcEngineClient` talks to the privileged daemon over local IPC.

pub mod inproc;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod ipc;

use async_trait::async_trait;
use ncc_types::{
    AddExecutableRuleRequest, ApiError, BatchResult, BlockRequest, ConnectionState, EngineEvent,
    GlobalStatus, InterfaceInfo, InterfaceSelection, Rule, RuleId, SetGlobalBlockRequest,
    SetGlobalRateLimitRequest, Settings, SettingsPatch, Snapshot, UnblockRequest,
};
use tokio::sync::{broadcast, watch};

/// Everything the UI can ask for. Commands hold one of these and contain no logic.
#[async_trait]
pub trait EngineClient: Send + Sync {
    async fn get_snapshot(&self) -> Result<Snapshot, ApiError>;
    async fn block_processes(&self, request: BlockRequest) -> Result<BatchResult, ApiError>;
    async fn unblock_processes(&self, request: UnblockRequest) -> Result<BatchResult, ApiError>;
    async fn add_executable_rule(
        &self,
        request: AddExecutableRuleRequest,
    ) -> Result<Rule, ApiError>;
    async fn remove_rule(&self, id: RuleId) -> Result<(), ApiError>;
    async fn set_rule_enabled(&self, id: RuleId, enabled: bool) -> Result<Rule, ApiError>;
    async fn set_global_block(
        &self,
        request: SetGlobalBlockRequest,
    ) -> Result<GlobalStatus, ApiError>;
    async fn confirm_global(&self) -> Result<GlobalStatus, ApiError>;
    async fn set_interface(&self, selection: InterfaceSelection) -> Result<Settings, ApiError>;
    async fn update_settings(&self, patch: SettingsPatch) -> Result<Settings, ApiError>;
    async fn set_global_rate_limit(
        &self,
        request: SetGlobalRateLimitRequest,
    ) -> Result<Settings, ApiError>;
    async fn list_interfaces(&self) -> Result<Vec<InterfaceInfo>, ApiError>;
    async fn reset_enforcement(&self) -> Result<(), ApiError>;

    fn subscribe(&self) -> broadcast::Receiver<EngineEvent>;
    fn connection(&self) -> watch::Receiver<ConnectionState>;
}
