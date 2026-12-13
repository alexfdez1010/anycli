use serde_json::Value;
use thiserror::Error;

use crate::types::output::{ErrorCode, ExitCode};

#[derive(Debug, Error)]
#[error("{message}")]
pub struct AnycliError {
    pub code: ErrorCode,
    pub message: String,
    pub exit_code: ExitCode,
    pub hint: Option<String>,
    pub details: Option<Value>,
}

pub type AnycliResult<T> = Result<T, AnycliError>;

impl AnycliError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let exit_code = match code {
            ErrorCode::ValidationError => ExitCode::Usage,
            ErrorCode::AuthRequired => ExitCode::AuthRequired,
            ErrorCode::NotFound => ExitCode::NotFound,
            ErrorCode::ConnectionError => ExitCode::Connection,
            ErrorCode::Conflict
            | ErrorCode::CryptoError
            | ErrorCode::BundleError
            | ErrorCode::IoError
            | ErrorCode::InternalError => ExitCode::Error,
        };
        Self {
            code,
            message: message.into(),
            exit_code,
            hint: None,
            details: None,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_exit_code(mut self, exit_code: ExitCode) -> Self {
        self.exit_code = exit_code;
        self
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ValidationError, message)
    }

    pub fn auth_required(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::AuthRequired, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    pub fn connection(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ConnectionError, message)
    }

    pub fn crypto(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::CryptoError, message)
    }

    pub fn bundle(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BundleError, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::IoError, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InternalError, message)
    }
}

impl From<std::io::Error> for AnycliError {
    fn from(err: std::io::Error) -> Self {
        Self::io(err.to_string())
    }
}

impl From<serde_json::Error> for AnycliError {
    fn from(err: serde_json::Error) -> Self {
        Self::validation(format!("JSON serialization/parsing error: {err}"))
    }
}
