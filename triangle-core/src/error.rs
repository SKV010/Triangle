use thiserror::Error;

/// FFI-friendly error type for all `triangle-core` operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TriangleError {
    #[error("invalid configuration: {reason}")]
    InvalidConfig { reason: String },

    #[error("discovery error: {reason}")]
    Discovery { reason: String },

    #[error("catalog error: {reason}")]
    Catalog { reason: String },

    #[error("swarm error: {reason}")]
    Swarm { reason: String },

    #[error("bridge error: {reason}")]
    Bridge { reason: String },

    #[error("media item not found for infohash: {infohash}")]
    NotFound { infohash: String },

    #[error("invalid byte range")]
    InvalidRange,

    #[error("I/O error: {reason}")]
    Io { reason: String },

    #[error("operation timed out")]
    Timeout,
}

impl From<std::io::Error> for TriangleError {
    fn from(err: std::io::Error) -> Self {
        Self::Io {
            reason: err.to_string(),
        }
    }
}
