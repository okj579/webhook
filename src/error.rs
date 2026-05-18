use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("hook not found")]
    NotFound,
    #[error("missing signature header")]
    MissingSignature,
    #[error("invalid signature")]
    InvalidSignature,
    #[error("header validation failed: {0}")]
    HeaderMismatch(String),
    #[error("invalid JSON body")]
    InvalidJson,
    #[error("payload validation failed: {0}")]
    PayloadMismatch(String),
    #[error("script failed: {0}")]
    ScriptError(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::NotFound => StatusCode::NOT_FOUND,
            AppError::ScriptError(_) => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST,
        };
        (status, self.to_string()).into_response()
    }
}
