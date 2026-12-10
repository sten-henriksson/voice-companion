use thiserror::Error;

/// Errors produced by voice-core. Messages never contain secret values.
#[derive(Debug, Error)]
pub enum Error {
    #[error("storage error: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("http error: {0}")]
    Http(String),
    #[error("backend returned status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("missing secret for key reference '{0}'")]
    MissingSecret(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // reqwest errors include the URL; strip query strings, which may carry keys (Gemini).
        Error::Http(crate::secrets::redact_url_query(&e.to_string()))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
