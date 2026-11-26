//! `#[tauri::command]` functions.
//!
//! Each command is a one-line delegation to [`AppState`]; no logic lives here.

use ncc_core::{AllowedUser, HelperStatus, HostMode};
use ncc_types::{
    AddExecutableRuleRequest, ApiError, AppInfo, BatchResult, BlockRequest, ConnectionState,
    GlobalStatus, HelperStatusDto, InterfaceInfo, Rule, RuleIdRequest, SetGlobalBlockRequest,
    SetGlobalRateLimitRequest, SetInterfaceRequest, SetRuleEnabledRequest, Settings,
    SettingsPatch, Snapshot, UnblockRequest,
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
pub async fn set_global_rate_limit(
    state: State<'_, AppState>,
    request: SetGlobalRateLimitRequest,
) -> Result<Settings, ApiError> {
    state.client.set_global_rate_limit(request).await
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

/// The current user's SID in SDDL form (e.g. `S-1-5-21-...`), used by the helper
/// installer to build the named pipe's DACL.
#[cfg(windows)]
fn current_user() -> Result<String, ApiError> {
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let internal = |message: String| AppError::internal(message).to_api();

    let mut token = HANDLE::default();
    // SAFETY: the process pseudo-handle is always valid; `token` is written on success.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|err| internal(format!("could not open the process token: {err}")))?;

    // A null buffer reports the required size in `needed`.
    let mut needed = 0u32;
    // SAFETY: a null buffer with length 0 is the documented way to query the size.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        // SAFETY: the token handle opened above is no longer needed.
        unsafe {
            let _ = CloseHandle(token);
        }
        return Err(internal(
            "could not size the process token information".to_string(),
        ));
    }

    let mut buffer = vec![0u8; needed as usize];
    // SAFETY: `buffer` holds exactly `needed` bytes, the size reported above.
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    };
    // SAFETY: the token handle opened above is no longer needed.
    unsafe {
        let _ = CloseHandle(token);
    }
    result.map_err(|err| internal(format!("could not read the process token: {err}")))?;

    // SAFETY: `TokenUser` filled the buffer with a `TOKEN_USER` whose `Sid` points
    // into `buffer`, which stays alive for the rest of the function.
    let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid };

    let mut sid_string = windows::core::PWSTR::null();
    // SAFETY: `sid` points into `buffer`; on success `sid_string` owns a new buffer.
    unsafe { ConvertSidToStringSidW(sid, &mut sid_string) }
        .map_err(|err| internal(format!("could not format the user SID: {err}")))?;
    // SAFETY: `ConvertSidToStringSidW` produced a valid NUL-terminated string.
    let text = unsafe { sid_string.to_string() }
        .map_err(|err| internal(format!("the user SID is not valid UTF-16: {err}")))?;
    // SAFETY: the string was allocated by the OS and must be released with `LocalFree`.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sid_string.0.cast())));
    }

    Ok(text)
}
