//! Error types shared across storage, cognition, policy, transport, and CLI layers.

use thiserror::Error;

/// Unified error type returned by `opensecond-memory` operations.
#[derive(Debug, Error)]
pub enum MemoryError {
    /// A mutating operation was attempted while running in read-only mode.
    #[error("server is running in read-only mode; mutating operations are refused")]
    ReadOnly,

    /// A Space identifier failed normalization or syntax checks.
    #[error("invalid space identifier '{0}'")]
    InvalidSpace(String),

    /// A requested Space is outside the configured allowlist (`--space`).
    #[error("space '{requested}' is not allowed; permitted spaces: {allowed:?}")]
    SpaceForbidden {
        /// Space that was requested.
        requested: String,
        /// Allowlisted Spaces configured on this server.
        allowed: Vec<String>,
    },

    /// An operation attempted to link or mutate records across two distinct Spaces.
    #[error("cross-space access denied between '{from}' and '{to}'")]
    CrossSpaceDenied {
        /// Source Space identifier.
        from: String,
        /// Target Space identifier.
        to: String,
    },

    /// Caller supplied invalid input parameters.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Requested record was not found inside the permitted Space.
    #[error("not found: {0}")]
    NotFound(String),

    /// SQLite or JSON persistence failure.
    #[error("storage error: {0}")]
    Storage(String),

    /// Failure raised by an `opensecond/cognition` primitive.
    #[error("cognition error: {0}")]
    Cognition(String),

    /// Failure calling or decoding an optional HTTP embedding endpoint.
    #[error("embedding error: {0}")]
    Embedding(String),

    /// Underlying filesystem or transport I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[cfg(feature = "sqlite")]
impl From<rusqlite::Error> for MemoryError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Storage(err.to_string())
    }
}

impl From<serde_json::Error> for MemoryError {
    fn from(err: serde_json::Error) -> Self {
        Self::Storage(err.to_string())
    }
}

#[cfg(feature = "postgres")]
impl From<sqlx::Error> for MemoryError {
    fn from(err: sqlx::Error) -> Self {
        Self::Storage(err.to_string())
    }
}
