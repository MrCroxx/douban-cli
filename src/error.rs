use thiserror::Error;

pub type Result<T> = std::result::Result<T, DoubanError>;

#[derive(Debug, Error)]
pub enum DoubanError {
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("failed to parse response: {0}")]
    Parse(String),

    #[error("douban API error (status {status}): {message}")]
    Api { status: u16, message: String },

    #[error("authentication required: {0}")]
    AuthRequired(String),

    #[error("session expired or invalid: {0}")]
    SessionInvalid(String),

    #[error(
        "request blocked by Douban anti-bot / captcha gate ({url}); try logging in first or retrying later"
    )]
    AntiBotBlocked { url: String },

    #[error("conflict detected before write: {0}")]
    WriteConflict(String),

    #[error("post-write verification failed: {0}")]
    VerificationFailed(String),

    #[error("invalid argument: {0}")]
    InvalidInput(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("CSV error: {0}")]
    Csv(#[from] csv::Error),
}
