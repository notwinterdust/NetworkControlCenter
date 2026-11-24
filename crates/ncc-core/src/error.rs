use ncc_types::{ApiError, ErrorCode};

/// Error returned by every `EngineHandle` method and inside the actor.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum EngineError {
    #[error("engine is shutting down")]
    ShuttingDown,
    #[error("safe mode: the rules file was written by a newer version")]
    SafeMode,
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    InvalidArgument(String),
    #[error("{0}")]
    Protected(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    EnforcementFailed(String),
    #[error("{0}")]
    Permission(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Internal(String),
}

impl EngineError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidArgument(message.into())
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::Io(message.into())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    /// Map to the wire error type. `SafeMode` maps to `Conflict` on purpose.
    pub fn to_api(&self) -> ApiError {
        let code = match self {
            EngineError::ShuttingDown => ErrorCode::Disconnected,
            EngineError::SafeMode => ErrorCode::Conflict,
            EngineError::NotFound => ErrorCode::NotFound,
            EngineError::InvalidArgument(_) => ErrorCode::InvalidArgument,
            EngineError::Protected(_) => ErrorCode::Protected,
            EngineError::Unsupported(_) => ErrorCode::Unsupported,
            EngineError::Conflict(_) => ErrorCode::Conflict,
            EngineError::EnforcementFailed(_) => ErrorCode::EnforcementFailed,
            EngineError::Permission(_) => ErrorCode::PermissionDenied,
            EngineError::Io(_) => ErrorCode::Io,
            EngineError::Timeout(_) => ErrorCode::EnforcementFailed,
            EngineError::Internal(_) => ErrorCode::Internal,
        };
        ApiError {
            code,
            message: self.to_string(),
            details: None,
        }
    }
}
