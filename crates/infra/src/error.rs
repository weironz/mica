use axum::{
  Json,
  http::StatusCode,
  response::{IntoResponse, Response},
};
use serde::Serialize;

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
  #[error("bad request: {0}")]
  BadRequest(String),

  /// A 400 whose *reason* the client has to act on, not merely display.
  /// [`Self::BadRequest`] serializes as the generic code `bad_request`, so the
  /// only thing telling "the archive has no Markdown in it" apart from any other
  /// rejection was its English message — and the client then showed that message
  /// to the user verbatim, untranslated. The first field is the stable machine
  /// code; the second is still the human-readable message for logs.
  #[error("bad request: {1}")]
  BadRequestCode(&'static str, String),

  #[error("unauthorized")]
  Unauthorized,

  #[error("forbidden")]
  Forbidden,

  #[error("forbidden: {1}")]
  ForbiddenCode(&'static str, String),

  #[error("upgrade required: {1}")]
  UpgradeRequired(&'static str, String),

  #[error("not found")]
  NotFound,

  #[error("conflict: {0}")]
  Conflict(String),

  /// A 409 the client has to tell apart from other conflicts.
  #[error("conflict: {1}")]
  ConflictCode(&'static str, String),

  #[error("service unavailable: {0}")]
  Unavailable(String),

  #[error("database error: {0}")]
  Database(#[from] sqlx::Error),

  #[error("database migration error: {0}")]
  Migration(#[from] sqlx::migrate::MigrateError),

  #[error("internal error: {0}")]
  Internal(String),
}

/// The constraint name the page-tree trigger raises with (migrations 0011 and
/// 0033): the parent was not a live folder in the child's workspace AT THE
/// MOMENT OF THE WRITE. The API checks the same rule up front and answers 400 /
/// 404 there, so reaching the trigger means the tree changed in between — a
/// folder trashed while an import was still filling it. That is the caller's
/// conflict to resolve, not a server fault.
const PARENT_GUARD_CONSTRAINT: &str = "views_parent_must_be_folder";

fn is_parent_guard(error: &sqlx::Error) -> bool {
  error
    .as_database_error()
    .and_then(|e| e.constraint())
    .is_some_and(|c| c == PARENT_GUARD_CONSTRAINT)
}

fn is_database_unavailable(error: &sqlx::Error) -> bool {
  matches!(
    error,
    sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed
  )
}

impl ApiError {
  /// The message a CLIENT may see. Database and migration errors carry the
  /// raw sqlx/Postgres text (constraint and column names, sometimes values);
  /// that is logged here and replaced with a generic line. `Internal` keeps
  /// its message: those are written by hand for the user ("AI returned an
  /// empty response"), and the sites that used to embed foreign error text
  /// with secrets in it no longer do.
  pub fn public_message(&self) -> String {
    match self {
      Self::Database(e) if is_parent_guard(e) => {
        "the target folder changed while this ran — it was deleted, or is not a folder in \
         this workspace; refresh and try again"
          .to_string()
      }
      Self::Database(error) if is_database_unavailable(error) => {
        tracing::error!(error = %self, "database connection unavailable");
        "database temporarily unavailable; refresh before retrying".to_string()
      }
      Self::Database(_) | Self::Migration(_) => {
        tracing::error!(error = %self, "database error");
        "internal database error".to_string()
      }
      _ => self.to_string(),
    }
  }
}

#[derive(Debug, Serialize)]
struct ErrorBody {
  code: &'static str,
  message: String,
}

impl IntoResponse for ApiError {
  fn into_response(self) -> Response {
    let (status, code) = match &self {
      Self::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request"),
      Self::BadRequestCode(code, _) => (StatusCode::BAD_REQUEST, *code),
      Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
      Self::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
      Self::ForbiddenCode(code, _) => (StatusCode::FORBIDDEN, *code),
      Self::UpgradeRequired(code, _) => (StatusCode::UPGRADE_REQUIRED, *code),
      Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
      Self::Conflict(_) => (StatusCode::CONFLICT, "conflict"),
      Self::ConflictCode(code, _) => (StatusCode::CONFLICT, *code),
      Self::Unavailable(_) => (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable"),
      Self::Database(e) if is_parent_guard(e) => (StatusCode::CONFLICT, "conflict"),
      Self::Database(e) if is_database_unavailable(e) => {
        (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable")
      }
      Self::Database(_) | Self::Migration(_) | Self::Internal(_) => {
        (StatusCode::INTERNAL_SERVER_ERROR, "internal")
      }
    };

    let body = ErrorBody {
      code,
      message: self.public_message(),
    };

    (status, Json(body)).into_response()
  }
}

#[cfg(test)]
mod public_message_tests {
  use super::ApiError;
  use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};

  /// THE BUG (C3): a database error's text — constraint, column, sometimes the
  /// offending value — went straight into the response body.
  #[test]
  fn database_errors_do_not_reach_the_client_verbatim() {
    let error = ApiError::Database(sqlx::Error::Protocol(
      "relation \"secret_table\" does not exist".into(),
    ));
    assert_eq!(error.public_message(), "internal database error");
    assert!(
      error.to_string().contains("secret_table"),
      "the log keeps the detail"
    );

    let authored = ApiError::Internal("AI returned an empty response".into());
    assert_eq!(
      authored.public_message(),
      "internal error: AI returned an empty response"
    );
  }

  #[tokio::test]
  async fn connection_failures_are_unavailable_without_exposing_details() {
    for error in [
      sqlx::Error::Io(std::io::Error::other(
        "private-db-host: temporary name resolution failure",
      )),
      sqlx::Error::PoolTimedOut,
      sqlx::Error::PoolClosed,
    ] {
      let response = ApiError::Database(error).into_response();
      assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
      let body =
        String::from_utf8(to_bytes(response.into_body(), 2048).await.unwrap().to_vec()).unwrap();
      assert!(body.contains("service_unavailable"));
      assert!(body.contains("refresh before retrying"));
      assert!(!body.contains("private-db-host"));
    }
  }

  #[test]
  fn query_errors_remain_internal_errors() {
    let response = ApiError::Database(sqlx::Error::Protocol("bad query".into())).into_response();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
  }
}
