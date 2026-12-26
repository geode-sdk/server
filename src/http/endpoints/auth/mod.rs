use crate::config::AppData;
use crate::database::repository::{auth_tokens, developers, refresh_tokens};
use crate::http::error::ApiError;
use crate::http::extractors::auth::Auth;
use crate::http::response::ApiResponse;
use actix_web::{Responder, post, web};
use serde::{Deserialize, Serialize};
use sqlx::Acquire;
use utoipa::ToSchema;
use uuid::Uuid;

pub mod database;
pub mod github;
pub mod oidc;
pub mod registration;

#[derive(Serialize, ToSchema)]
struct TokensResponse {
    access_token: String,
    refresh_token: String,
}

#[derive(Deserialize, ToSchema)]
struct RefreshBody {
    refresh_token: String,
}

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(refresh_token)
        .configure(database::router_config)
        .configure(github::router_config)
        .configure(registration::router_config)
        .configure(github::router_config)
        .configure(oidc::router_config);
}

/// Refresh an access token using a refresh token
#[utoipa::path(
    tag = "auth",
    request_body = RefreshBody,
    responses(
        (status = 200, description = "New tokens generated", body = inline(ApiResponse<TokensResponse>)),
        (status = 400, description = "Invalid or expired refresh token")
    )
)]
#[post("/login/refresh")]
#[tracing::instrument(skip_all)]
pub async fn refresh_token(
    json: web::Json<RefreshBody>,
    data: web::Data<AppData>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    let auth_token = auth.token().ok();

    let refresh_token = Uuid::parse_str(&json.refresh_token)
        .or(Err(ApiError::BadRequest("Invalid refresh token".into())))?;

    let mut conn = data.db().acquire().await?;

    let found = developers::find_by_refresh_token(refresh_token, &mut conn)
        .await?
        .ok_or(ApiError::BadRequest(
            "Invalid or expired refresh token".into(),
        ))?;

    let mut tx = conn.begin().await?;

    let new_auth = auth_tokens::generate_token(found.id, true, &mut tx).await?;
    let new_refresh = refresh_tokens::generate_token(found.id, &mut tx).await?;

    if let Some(auth) = auth_token {
        auth_tokens::remove_token(auth, &mut tx).await?;
    }
    refresh_tokens::remove_token(refresh_token, &mut tx).await?;

    tx.commit().await?;

    Ok(web::Json(ApiResponse {
        error: "".into(),
        payload: TokensResponse {
            access_token: new_auth.to_string(),
            refresh_token: new_refresh.to_string(),
        },
    }))
}
