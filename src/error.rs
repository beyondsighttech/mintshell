use std::fmt;

/// Unified error type for MintShell operations.
/// Messages returned by `Display` are suitable for user-facing display and
/// screen-reader announcements, and must never contain secrets or passwords.
#[derive(Debug, Clone)]
pub enum AppError {
    Config(String),
    Io(String),
    DBus(String),
    Network(String),
    Audio(String),
    X11(String),
    Shortcut(String),
    Launch(String),
    Unavailable(String),
    AuthFailed(String),
}

impl AppError {
    pub fn user_message(&self) -> &str {
        match self {
            AppError::Config(m)
            | AppError::Io(m)
            | AppError::DBus(m)
            | AppError::Network(m)
            | AppError::Audio(m)
            | AppError::X11(m)
            | AppError::Shortcut(m)
            | AppError::Launch(m)
            | AppError::Unavailable(m)
            | AppError::AuthFailed(m) => m,
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.user_message())
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        AppError::Io(err.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        AppError::Config(format!("JSON error: {err}"))
    }
}

pub type AppResult<T> = Result<T, AppError>;
