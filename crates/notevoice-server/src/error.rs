use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    /// Sent as `Retry-After` for throttling responses.
    pub retry_after: Option<u64>,
    /// A 5xx whose message is safe and actionable for the client (no paths,
    /// SQL or upstream bodies), e.g. "the inference engine is not running".
    pub public: bool,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            retry_after: None,
            public: false,
        }
    }

    /// 503 with a message the client may see (the details go to the log).
    pub fn unavailable(public_message: impl Into<String>, detail: impl std::fmt::Display) -> Self {
        let message = public_message.into();
        tracing::warn!(detail = %detail, "{message}");
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message,
            retry_after: Some(5),
            public: true,
        }
    }

    /// Attaches a `Retry-After` header (seconds).
    pub fn retry_after(mut self, seconds: u64) -> Self {
        self.retry_after = Some(seconds);
        self
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, format!("{what} not found"))
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.status.is_server_error() && self.public {
            let mut response = (
                self.status,
                Json(json!({ "error": self.message, "retry": true })),
            )
                .into_response();
            if let Some(seconds) = self.retry_after {
                if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                    response.headers_mut().insert(header::RETRY_AFTER, value);
                }
            }
            return response;
        }
        if self.status.is_server_error() {
            // Server errors can carry paths, SQL and upstream bodies. Log them
            // with a correlation id and give the client only that id.
            let reference = uuid::Uuid::new_v4().simple().to_string();
            let reference = reference[..12].to_string();
            tracing::error!(error = %self.message, reference = %reference, "request failed");
            return (
                self.status,
                Json(json!({
                    "error": "internal error",
                    "reference": reference,
                    "hint": "the gateway log has the details for this reference",
                })),
            )
                .into_response();
        }
        let mut response = (self.status, Json(json!({ "error": self.message }))).into_response();
        if let Some(seconds) = self.retry_after {
            if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        response
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, format!("json: {error}"))
    }
}

impl From<std::io::Error> for ApiError {
    fn from(error: std::io::Error) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, format!("io: {error}"))
    }
}
