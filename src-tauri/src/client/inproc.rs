//! `InProcEngineClient`: the engine runs inside the Tauri process.
//!
//! Used for development and for an elevated manual run, so the whole app can be
//! exercised before the daemon split exists.

use async_trait::async_trait;
use ncc_core::{EngineError, EngineHandle};
use ncc_types::{
    AddExecutableRuleRequest, ApiError, BatchResult, BlockRequest, ConnectionState, EngineEvent,
    GlobalStatus, InterfaceInfo, InterfaceSelection, Rule, RuleId, SetGlobalBlockRequest,
    SetGlobalRateLimitRequest, Settings, SettingsPatch, Snapshot, UnblockRequest,
};
use tokio::sync::{broadcast, watch};

use super::EngineClient;

pub struct InProcEngineClient {
    handle: EngineHandle,
    /// Held so `watch::Receiver::changed()` never resolves just because the sender
    /// was dropped; the in-process link is always `Connected`.
    _connection_tx: watch::Sender<ConnectionState>,
    connection_rx: watch::Receiver<ConnectionState>,
}

impl InProcEngineClient {
    pub fn new(handle: EngineHandle) -> Self {
        let (connection_tx, connection_rx) = watch::channel(ConnectionState::Connected);
        Self {
            handle,
            _connection_tx: connection_tx,
            connection_rx,
        }
    }
}

fn api(err: EngineError) -> ApiError {
    err.to_api()
}

#[async_trait]
impl EngineClient for InProcEngineClient {
    async fn get_snapshot(&self) -> Result<Snapshot, ApiError> {
        self.handle.get_snapshot().await.map_err(api)
    }

    async fn block_processes(&self, request: BlockRequest) -> Result<BatchResult, ApiError> {
        self.handle.block_processes(request).await.map_err(api)
    }

    async fn unblock_processes(&self, request: UnblockRequest) -> Result<BatchResult, ApiError> {
        self.handle.unblock_processes(request).await.map_err(api)
    }

    async fn add_executable_rule(
        &self,
        request: AddExecutableRuleRequest,
    ) -> Result<Rule, ApiError> {
        self.handle.add_executable_rule(request).await.map_err(api)
    }

    async fn remove_rule(&self, id: RuleId) -> Result<(), ApiError> {
        self.handle.remove_rule(id).await.map_err(api)
    }

    async fn set_rule_enabled(&self, id: RuleId, enabled: bool) -> Result<Rule, ApiError> {
        self.handle.set_rule_enabled(id, enabled).await.map_err(api)
    }

    async fn set_global_block(
        &self,
        request: SetGlobalBlockRequest,
    ) -> Result<GlobalStatus, ApiError> {
        self.handle.set_global_block(request).await.map_err(api)
    }

    async fn confirm_global(&self) -> Result<GlobalStatus, ApiError> {
        self.handle.confirm_global().await.map_err(api)
    }

    async fn set_interface(&self, selection: InterfaceSelection) -> Result<Settings, ApiError> {
        self.handle.set_interface(selection).await.map_err(api)
    }

    async fn update_settings(&self, patch: SettingsPatch) -> Result<Settings, ApiError> {
        self.handle.update_settings(patch).await.map_err(api)
    }

    async fn set_global_rate_limit(
        &self,
        request: SetGlobalRateLimitRequest,
    ) -> Result<Settings, ApiError> {
        self.handle.set_global_rate_limit(request).await.map_err(api)
    }

    async fn list_interfaces(&self) -> Result<Vec<InterfaceInfo>, ApiError> {
        self.handle.list_interfaces().await.map_err(api)
    }

    async fn reset_enforcement(&self) -> Result<(), ApiError> {
        self.handle.reset_enforcement().await.map_err(api)
    }

    fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.handle.subscribe()
    }

    fn connection(&self) -> watch::Receiver<ConnectionState> {
        self.connection_rx.clone()
    }
}
