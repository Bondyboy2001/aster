//! The error every API call can return, shaped for the UI.
//!
//! On the wire an error is an HTTP status with the body
//! `{"kind": "...", "message": "..."}`; `kind` is what the UI branches on,
//! `message` is plain English it can show.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// The request makes no sense (a bad page number, a malformed id).
    Invalid(String),
    NotFound(String),
    /// The upload isn't a PDF that can be read.
    BadPdf(String),
    /// The output folder doesn't exist (or isn't a folder).
    Folder(String),
    /// Save was asked for every page, and some aren't done.
    Incomplete(String),
    /// The document's note (named) would change, and is as it was saved:
    /// the UI asks whether to replace it or save a new one.
    Saved(String),
    /// The document's note (named) would change, and was edited since it was
    /// saved.
    SavedEdited(String),
    Io(String),
    /// Anything unexpected, including a caught panic.
    Internal(String),
    /// There is no connection to the OCR server yet.
    NotConnected,
    /// The OCR server refused the key.
    Unauthorized,
    /// The OCR server couldn't be reached or failed.
    Unreachable(String),
}

impl ApiError {
    /// The `kind` the UI sees.
    pub fn kind(&self) -> &'static str {
        match self {
            ApiError::Invalid(_) => "invalid",
            ApiError::NotFound(_) => "notFound",
            ApiError::BadPdf(_) => "badPdf",
            ApiError::Folder(_) => "folder",
            ApiError::Incomplete(_) => "incomplete",
            ApiError::Saved(_) => "saved",
            ApiError::SavedEdited(_) => "savedEdited",
            ApiError::Io(_) => "io",
            ApiError::Internal(_) => "internal",
            ApiError::NotConnected => "notConnected",
            ApiError::Unauthorized => "unauthorized",
            ApiError::Unreachable(_) => "unreachable",
        }
    }

    pub fn status(&self) -> StatusCode {
        match self {
            ApiError::Invalid(_) | ApiError::BadPdf(_) | ApiError::Folder(_) => {
                StatusCode::BAD_REQUEST
            }
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::Incomplete(_)
            | ApiError::Saved(_)
            | ApiError::SavedEdited(_)
            | ApiError::NotConnected => StatusCode::CONFLICT,
            ApiError::Unauthorized | ApiError::Unreachable(_) => StatusCode::BAD_GATEWAY,
            ApiError::Io(_) | ApiError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::NotFound(p) => write!(f, "not found: {p}"),
            ApiError::NotConnected => write!(f, "not connected to the OCR server"),
            ApiError::Unauthorized => write!(f, "the OCR server rejected the key"),
            ApiError::Invalid(m)
            | ApiError::BadPdf(m)
            | ApiError::Folder(m)
            | ApiError::Incomplete(m)
            | ApiError::Saved(m)
            | ApiError::SavedEdited(m)
            | ApiError::Io(m)
            | ApiError::Internal(m)
            | ApiError::Unreachable(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ApiError {}

#[derive(Serialize)]
struct Body {
    kind: &'static str,
    message: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Body {
            kind: self.kind(),
            message: self.to_string(),
        };
        (self.status(), Json(body)).into_response()
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => ApiError::NotFound(e.to_string()),
            _ => ApiError::Io(e.to_string()),
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Run blocking work (hashing, file copies, rendering) off the async
/// threads; a panic in it is an `Internal` error.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
}
