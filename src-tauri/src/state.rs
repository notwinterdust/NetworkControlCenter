//! Shared state handed to every `#[tauri::command]`.

use std::sync::Arc;

use async_trait::async_trait;
use ncc_core::{AllowedUser, HelperInstaller, HelperStatus, HostMode, InstallError};

use crate::client::EngineClient;
use crate::supervisor::SupervisorHandle;

pub struct AppState {
    pub client: Arc<dyn EngineClient>,
    pub helper: Arc<dyn HelperInstaller>,
    pub supervisor: SupervisorHandle,
    pub mode: HostMode,
}

/// Fills the `helper` slot of the [`ncc_core::Platform`] handed to the engine
/// while the real installer stays in [`AppState`]. The engine never consults it.
pub struct InertHelperInstaller;

#[async_trait]
impl HelperInstaller for InertHelperInstaller {
    async fn status(&self) -> HelperStatus {
        HelperStatus::NotInstalled
    }

    async fn install(&self, _allowed: AllowedUser) -> Result<(), InstallError> {
        Err(InstallError::Failed(
            "no helper installer in this build".to_string(),
        ))
    }

    async fn uninstall(&self) -> Result<(), InstallError> {
        Err(InstallError::Failed(
            "no helper installer in this build".to_string(),
        ))
    }
}
