//! Shell-level errors. [`AppError::to_api`] is the only shape that crosses the
//! Tauri boundary, so the UI never sees `Debug` output.

use ncc_core::{EngineError, InstallError};
use ncc_types::{ApiError, ErrorCode};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// The user dismissed the OS elevation prompt.
    #[error("the elevation prompt was cancelled")]
    Cancelled,
    #[error("{0}")]
    Install(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Internal(String),
}

impl AppError {
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    /// Map to the wire error type.
    pub fn to_api(&self) -> ApiError {
        match self {
            AppError::Engine(err) => err.to_api(),
            AppError::Cancelled => ApiError {
                code: ErrorCode::PermissionDenied,
                message: "cancelled".to_string(),
                details: None,
            },
            AppError::Install(message) => ApiError {
                code: ErrorCode::Io,
                message: message.clone(),
                details: None,
            },
            AppError::Unsupported(message) => ApiError {
                code: ErrorCode::Unsupported,
                message: message.clone(),
                details: None,
            },
            AppError::Internal(message) => ApiError {
                code: ErrorCode::Internal,
                message: message.clone(),
                details: None,
            },
        }
    }
}

impl From<InstallError> for AppError {
    fn from(err: InstallError) -> Self {
        match err {
            InstallError::Cancelled => AppError::Cancelled,
            InstallError::Failed(message) => AppError::Install(message),
        }
    }
}
