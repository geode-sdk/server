use crate::{
    auth::{AuthenticationError, password::PasswordError},
    database::DatabaseError,
    email::mailer::MailerError,
    http::response::ApiResponse,
    mod_zip::ModZipError,
    rate_limit::RateLimitError,
    types::models::mod_gd_version::PlatformParseError,
};
use actix_web::{
    HttpRequest, HttpResponse,
    error::{JsonPayloadError, QueryPayloadError},
    http::{StatusCode, header::RETRY_AFTER},
};
use image::ImageError;
use validator::{ValidationError, ValidationErrors};
use zip::result::ZipError;

#[derive(thiserror::Error, Debug)]
pub enum ApiError {
    #[error("Authentication error: {0}")]
    Authentication(#[from] crate::auth::AuthenticationError),
    #[error("You do not have access to this resource")]
    Authorization,
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("{0}")]
    Database(#[from] crate::database::DatabaseError),
    #[error("{0}")]
    Storage(#[from] crate::storage::StorageError),
    #[error("{0}")]
    Email(#[from] crate::email::EmailError),
    #[error("{0}")]
    ModZip(#[from] ModZipError),
    #[error("Database error")]
    SqlxError(#[from] sqlx::Error),
    #[error("Failed to parse response data: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    PayloadTooLarge(String),
    #[error("{0}")]
    #[allow(dead_code)]
    TooManyRequests(String),
    #[error("Internal error: {0}")]
    InternalError(String),
    #[error("{0}")]
    NotFound(String),
    #[error("this functionality is not available on this index instance")]
    NotImplemented,
    #[error("Error: {0}")]
    PlatformParseError(#[from] PlatformParseError),
    #[error("Unable to unzip archive")]
    Zip(#[from] zip::result::ZipError),
    #[error("Failed to contact external resource: {0}")]
    Reqwest(#[from] reqwest::Error),
    #[error("I/O error: {0}")]
    IO(#[from] std::io::Error),
    #[error("failed to send email")]
    Mailer(#[from] MailerError),
    #[error("You are banned from accessing this resource: {}", .0.as_deref().unwrap_or("No reason provided"))]
    Banned(Option<String>),
    #[error("{0}")]
    Password(#[from] PasswordError),
    #[error("{0}")]
    RateLimited(#[from] RateLimitError),
}

impl ApiError {
    pub fn as_response(&self) -> ApiResponse<String> {
        ApiResponse {
            error: self.to_string(),
            payload: "".into(),
        }
    }
}

impl actix_web::ResponseError for ApiError {
    fn status_code(&self) -> StatusCode {
        match self {
            ApiError::Authentication(AuthenticationError::TooManyAttempts) => {
                StatusCode::TOO_MANY_REQUESTS
            }
            ApiError::Authentication(..) => StatusCode::UNAUTHORIZED,
            ApiError::Authorization => StatusCode::FORBIDDEN,
            ApiError::Banned(_) => StatusCode::FORBIDDEN,
            ApiError::Json(..) => StatusCode::BAD_REQUEST,
            ApiError::TooManyRequests(..) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::RateLimited(..) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::BadRequest(..) => StatusCode::BAD_REQUEST,
            ApiError::PayloadTooLarge(..) => StatusCode::PAYLOAD_TOO_LARGE,
            ApiError::Conflict(..) => StatusCode::CONFLICT,
            ApiError::Database(DatabaseError::Conflict(..)) => StatusCode::CONFLICT,
            ApiError::Database(DatabaseError::InvalidInput(..)) => StatusCode::BAD_REQUEST,
            ApiError::NotImplemented => StatusCode::NOT_IMPLEMENTED,
            ApiError::Email(..) => StatusCode::BAD_REQUEST,
            ApiError::ModZip(err) => mod_zip_status_code(err),
            ApiError::PlatformParseError(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn error_response(&self) -> HttpResponse<actix_web::body::BoxBody> {
        let mut response = HttpResponse::build(self.status_code());
        if let ApiError::RateLimited(err) = self {
            response.insert_header((RETRY_AFTER, err.retry_after_secs()));
        }
        response.json(self.as_response())
    }
}

fn mod_zip_status_code(err: &ModZipError) -> StatusCode {
    match err {
        ModZipError::IoError(_) => StatusCode::INTERNAL_SERVER_ERROR,
        ModZipError::ImageError(e) => match e {
            ImageError::Limits(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        },
        ModZipError::ZipError(e) => match e {
            ZipError::InvalidArchive(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        },
        _ => StatusCode::BAD_REQUEST,
    }
}

pub fn query_error_handler(err: QueryPayloadError, _req: &HttpRequest) -> actix_web::Error {
    ApiError::BadRequest(err.to_string()).into()
}

pub fn json_error_handler(err: JsonPayloadError, _req: &HttpRequest) -> actix_web::Error {
    match err {
        JsonPayloadError::OverflowKnownLength { .. } | JsonPayloadError::Overflow { .. } => {
            ApiError::PayloadTooLarge(err.to_string())
        }
        JsonPayloadError::ContentType => {
            ApiError::BadRequest("Expected Content-Type: application/json".into())
        }
        JsonPayloadError::Deserialize(e) => ApiError::BadRequest(e.to_string()),
        _ => ApiError::BadRequest(err.to_string()),
    }
    .into()
}

// validator errors

impl From<ValidationError> for ApiError {
    fn from(value: ValidationError) -> Self {
        ApiError::BadRequest(format_validation_error(&value))
    }
}

impl From<ValidationErrors> for ApiError {
    fn from(value: ValidationErrors) -> Self {
        ApiError::BadRequest(format_validation_errors(&value))
    }
}

pub fn format_validation_error(e: &validator::ValidationError) -> String {
    if let Some(msg) = &e.message {
        return msg.to_string();
    }

    match e.code.as_ref() {
        "length" => {
            let min = e
                .params
                .get("min")
                .and_then(|v| v.as_u64())
                .map(|v| v.to_string());

            let max = e
                .params
                .get("max")
                .and_then(|v| v.as_u64())
                .map(|v| v.to_string());

            match (min, max) {
                (Some(min), Some(max)) => {
                    format!("length must be between {min} and {max} characters")
                }
                (Some(min), None) => format!("length must be at least {min} characters"),
                (None, Some(max)) => format!("length must be at most {max} characters"),
                (None, None) => "invalid length".to_string(),
            }
        }

        e => e.to_owned(),
    }
}

pub fn format_validation_errors(e: &validator::ValidationErrors) -> String {
    use validator::ValidationErrorsKind;

    let mut str_errors = Vec::new();

    for (field, err) in e.errors() {
        match err {
            ValidationErrorsKind::Struct(s) => {
                str_errors.push(format!(
                    "field '{field}' is invalid ({})",
                    format_validation_errors(s)
                ));
            }

            ValidationErrorsKind::Field(errors) => {
                let joined = errors
                    .iter()
                    .map(format_validation_error)
                    .collect::<Vec<_>>()
                    .join(", ");

                str_errors.push(format!("field '{field}' is invalid: {}", joined));
            }

            ValidationErrorsKind::List(map) => {
                for (index, errors) in map {
                    str_errors.push(format!(
                        "field '{field}' at index {index} is invalid ({})",
                        format_validation_errors(errors)
                    ));
                }
            }
        }
    }

    str_errors.join(", ")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use actix_web::ResponseError;

    use super::*;

    #[test]
    fn rate_limited_sets_status_and_retry_after() {
        let err = ApiError::from(RateLimitError::TooManyAttempts(Duration::from_millis(
            39_500,
        )));
        let response = err.error_response();

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers().get(RETRY_AFTER).unwrap(), "40");
    }

    async fn post_json(content_type: &str, body: &'static str) -> (StatusCode, serde_json::Value) {
        use actix_web::{App, test, web};

        #[derive(serde::Deserialize)]
        struct Payload {
            #[allow(dead_code)]
            email: crate::email::EmailAddress,
        }

        let app = test::init_service(
            App::new()
                .app_data(
                    web::JsonConfig::default()
                        .limit(64)
                        .error_handler(json_error_handler),
                )
                .route(
                    "/",
                    web::post().to(|_: web::Json<Payload>| async { HttpResponse::NoContent() }),
                ),
        )
        .await;

        let req = test::TestRequest::post()
            .uri("/")
            .insert_header(("content-type", content_type))
            .set_payload(body)
            .to_request();
        let resp = test::call_service(&app, req).await;
        let status = resp.status();
        (status, test::read_body_json(resp).await)
    }

    #[actix_web::test]
    async fn json_errors_use_api_response() {
        let cases = [
            (
                "application/json",
                "{\"email\": \"not-an-email\"}",
                StatusCode::BAD_REQUEST,
            ),
            ("application/json", "{}", StatusCode::BAD_REQUEST),
            ("application/json", "{", StatusCode::BAD_REQUEST),
            (
                "text/plain",
                "{\"email\": \"a@example.com\"}",
                StatusCode::BAD_REQUEST,
            ),
            (
                "application/json",
                "{\"email\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa@example.com\"}",
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
        ];

        for (content_type, body, expected) in cases {
            let (status, json) = post_json(content_type, body).await;
            assert_eq!(status, expected, "body {body:?}");
            let error = json["error"].as_str().unwrap();
            assert!(!error.is_empty(), "body {body:?}");
            println!("{status} {body:?} -> {error}");
        }
    }
}
