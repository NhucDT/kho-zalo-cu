//! Error type shared by every service and command.
//!
//! Serializes to a plain string so the frontend receives a readable message
//! from a rejected `invoke(...)` promise.

use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("io error: {0}")]
    Io(String),

    #[error("path not found: {0}")]
    NotFound(String),

    #[error("access denied: {0} is outside the allowed data directory")]
    AccessDenied(String),

    #[error("no data source is currently selected")]
    NoSource,

    #[error("not a readable SQLite database: {0}")]
    NotSqlite(String),

    #[error("database error: {0}")]
    Database(String),

    #[error("unsupported operation: {0}")]
    Unsupported(String),

    #[error("image error: {0}")]
    Image(String),
}

pub type AppResult<T> = Result<T, AppError>;

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => AppError::NotFound(e.to_string()),
            std::io::ErrorKind::PermissionDenied => AppError::AccessDenied(e.to_string()),
            _ => AppError::Io(e.to_string()),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        AppError::Database(e.to_string())
    }
}

impl From<image::ImageError> for AppError {
    fn from(e: image::ImageError) -> Self {
        AppError::Image(e.to_string())
    }
}
