//! Errors surfaced by the Toss read-only adapter.

/// Errors produced by the token manager, REST client and WS client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TossError {
    /// An order-surface path or personal WS topic was requested. The adapter
    /// is read-only and refuses these at runtime.
    #[error("order surface forbidden (read-only adapter): {0}")]
    OrderSurfaceForbidden(String),
    /// Credentials were not provided nor found in the environment.
    #[error("toss credentials not configured (set TOSS_CLIENT_ID / TOSS_CLIENT_SECRET)")]
    MissingCredentials,
    /// The OAuth2 token endpoint returned an error.
    #[error("oauth token issuance failed: {0}")]
    TokenIssuance(String),
    /// A REST request failed at the transport layer.
    #[error("rest transport error: {0}")]
    Transport(String),
    /// A non-OK REST status with the API error envelope.
    #[error("rest api error (status {status}): {code}: {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Flat API error code (e.g. `rate-limit-exceeded`).
        code: String,
        /// Server-provided message.
        message: String,
    },
    /// `429 Too Many Requests` after exhausting retries.
    #[error("rate limited (429) after {retries} retries; retry-after: {retry_after_secs:?}")]
    RateLimited {
        /// Number of backoff retries attempted.
        retries: u32,
        /// Server-advised retry delay in seconds, when present.
        retry_after_secs: Option<u64>,
    },
    /// A WS-level or config error.
    #[error("ws error: {0}")]
    Ws(String),
    /// `401 token-revoked` persisted after one re-issuance and retry.
    #[error("token revoked and re-issuance failed: {0}")]
    TokenRevoked(String),
    /// A required optional feature (account reads) is disabled.
    #[error("account read-only access is disabled (enable_account_readonly == false)")]
    AccountReadonlyDisabled,
    /// A non-JSON body arrived where JSON was expected.
    #[error("json decode error: {0}")]
    Json(String),
}
