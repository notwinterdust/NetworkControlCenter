//! `#[tauri::command]` functions.
//!
//! Each command is a one-line delegation to [`AppState`]; no logic lives here.

use ncc_core::{AllowedUser, HelperStatus, HostMode};
use ncc_types::{
    AddExecutableRuleRequest, ApiError, AppInfo, BatchResult, BlockRequest, ConnectionState,
    GlobalStatus, HelperStatusDto, InterfaceInfo, Rule, RuleIdRequest, SetGlobalBlockRequest,
    SetInterfaceRequest, SetRuleEnabledRequest, Settings, SettingsPatch, Snapshot, UnblockRequest,
};
use tauri::State;

use crate::error::AppError;
use crate::state::AppState;

const HELPER_UNSUPPORTED: &str = "helper installation is not available in in-process mode";

#[tauri::command]
pub async fn get_snapshot(state: State<'_, AppState>) -> Result<Snapshot, ApiError> {
    state.client.get_snapshot().await
}

#[tauri::command]
pub async fn block_processes(
    state: State<'_, AppState>,
    request: BlockRequest,
) -> Result<BatchResult, ApiError> {
    state.client.block_processes(request).await
}

#[tauri::command]
pub async fn unblock_processes(
    state: State<'_, AppState>,
    request: UnblockRequest,
) -> Result<BatchResult, ApiError> {
    state.client.unblock_processes(request).await
}

#[tauri::command]
pub async fn add_executable_rule(
    state: State<'_, AppState>,
    request: AddExecutableRuleRequest,
) -> Result<Rule, ApiError> {
    state.client.add_executable_rule(request).await
}

#[tauri::command]
pub async fn remove_rule(state: State<'_, AppState>, request: RuleIdRequest) -> Result<(), ApiError> {
    state.client.remove_rule(request.id).await
}

#[tauri::command]
pub async fn set_rule_enabled(
    state: State<'_, AppState>,
    request: SetRuleEnabledRequest,
) -> Result<Rule, ApiError> {
    state.client.set_rule_enabled(request.id, request.enabled).await
}

#[tauri::command]
pub async fn set_global_block(
    state: State<'_, AppState>,
    request: SetGlobalBlockRequest,
) -> Result<GlobalStatus, ApiError> {
    state.client.set_global_block(request).await
}

#[tauri::command]
pub async fn confirm_global(state: State<'_, AppState>) -> Result<GlobalStatus, ApiError> {
    state.client.confirm_global().await
}

#[tauri::command]
pub async fn set_interface(
    state: State<'_, AppState>,
    request: SetInterfaceRequest,
) -> Result<Settings, ApiError> {
    state.client.set_interface(request.selection).await
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    request: SettingsPatch,
) -> Result<Settings, ApiError> {
    state.client.update_settings(request).await
}

#[tauri::command]
pub async fn list_interfaces(state: State<'_, AppState>) -> Result<Vec<InterfaceInfo>, ApiError> {
    state.client.list_interfaces().await
}

#[tauri::command]
pub async fn reset_enforcement(state: State<'_, AppState>) -> Result<(), ApiError> {
    state.client.reset_enforcement().await
}

#[tauri::command]
pub fn connection_state(state: State<'_, AppState>) -> ConnectionState {
    state.client.connection().borrow().clone()
}

#[tauri::command]
pub async fn helper_status(state: State<'_, AppState>) -> Result<HelperStatusDto, ApiError> {
    if state.mode == HostMode::InProc {
        return Err(AppError::unsupported(HELPER_UNSUPPORTED).to_api());
    }
    Ok(match state.helper.status().await {
        HelperStatus::NotInstalled => HelperStatusDto::NotInstalled,
        HelperStatus::InstalledStopped => HelperStatusDto::InstalledStopped,
        HelperStatus::Running => HelperStatusDto::Running,
    })
}

#[tauri::command]
pub async fn helper_install(state: State<'_, AppState>) -> Result<(), ApiError> {
    if state.mode == HostMode::InProc {
        return Err(AppError::unsupported(HELPER_UNSUPPORTED).to_api());
    }
    let allowed = AllowedUser {
        uid_or_sid: current_user()?,
    };
    // The elevation prompt blocks, so it must leave the async worker threads.
    // A plain OS thread is used because `block_on` panics inside `spawn_blocking`.
    let helper = state.helper.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(tauri::async_runtime::block_on(helper.install(allowed)));
    });
    rx.await
        .map_err(|err| AppError::internal(err.to_string()).to_api())?
        .map_err(|err| AppError::from(err).to_api())?;
    state.supervisor.poke();
    Ok(())
}

#[tauri::command]
pub async fn helper_uninstall(state: State<'_, AppState>) -> Result<(), ApiError> {
    if state.mode == HostMode::InProc {
        return Err(AppError::unsupported(HELPER_UNSUPPORTED).to_api());
    }
    let helper = state.helper.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(tauri::async_runtime::block_on(helper.uninstall()));
    });
    rx.await
        .map_err(|err| AppError::internal(err.to_string()).to_api())?
        .map_err(|err| AppError::from(err).to_api())?;
    state.supervisor.poke();
    Ok(())
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        mode: state.mode.as_str().to_string(),
        os: std::env::consts::OS.to_string(),
    }
}

/// Identifies the current user to the installer (`uid` on unix, `SID` on windows).
#[cfg(unix)]
fn current_user() -> Result<String, ApiError> {
    // SAFETY: `getuid` takes no arguments and has no failure mode.
    let uid = unsafe { libc::getuid() };
    Ok(uid.to_string())
}

#[cfg(windows)]
fn current_user() -> Result<String, ApiError> {
    Err(AppError::unsupported("reading the current user SID is not implemented yet").to_api())
}
