use std::time::Duration;

use crate::{
    auth::AuthenticationError,
    config::AppData,
    database::repository::trusted_publishers,
    http::{error::ApiError, response::ApiResponse},
};
use actix_web::{Responder, post, web};
use chrono::Utc;
use rand::distr::SampleString;
use serde::Deserialize;
use sqlx::Acquire;
use utoipa::ToSchema;

#[derive(Deserialize, ToSchema)]
struct ExchangeParams {
    token: String,
    mod_id: String,
}

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(exchange_oidc_token);
}

/// Exchange GitHub OIDC token for a short-lived Geode publishing token
#[utoipa::path(
    tag = "auth",
    request_body = ExchangeParams,
    responses(
        (status = 200, description = "Publishing token issued (prefixed with `geode_pub_`, valid for 15 minutes)", body = inline(ApiResponse<String>)),
        (status = 400, description = "Bad request"),
        (status = 401, description = "Invalid OIDC token, no matching trusted publisher, or token already used")
    )
)]
#[post("/login/github/oidc")]
#[tracing::instrument(skip_all)]
pub async fn exchange_oidc_token(
    json: web::Json<ExchangeParams>,
    data: web::Data<AppData>,
) -> Result<impl Responder, ApiError> {
    let verifier = data.oidc_verifier();
    let claims = verifier
        .verify(json.token.clone())
        .await
        .map_err(|e| ApiError::Authentication(AuthenticationError::OidcError(e)))?;

    let mut pool = data.db().acquire().await?;

    let publishers = trusted_publishers::get_for_mod(&json.mod_id, &mut pool).await?;
    let matching_publisher = publishers
        .iter()
        .find(|p| verifier.check(p, &claims).is_ok())
        .ok_or(ApiError::Authentication(AuthenticationError::OidcError(
            crate::auth::oidc::OidcError::NoMatchingPublisher,
        )))?;

    let token = rand::distr::Alphanumeric.sample_string(&mut rand::rng(), 32);
    let token_hash = sha256::digest(token.clone());

    let expires_at = Utc::now() + Duration::from_secs(15 * 60);

    let mut tx = pool.begin().await?;

    let replayed = trusted_publishers::mark_jti(claims.jti, claims.expires_at, &mut tx).await?;
    if replayed {
        return Err(ApiError::Authentication(AuthenticationError::OidcError(
            crate::auth::oidc::OidcError::Replayed,
        )));
    }
    trusted_publishers::create_publish_token(
        token_hash,
        matching_publisher.id,
        claims.provenance,
        expires_at,
        &mut tx,
    )
    .await?;
    trusted_publishers::used(matching_publisher.id, &mut tx).await?;

    tx.commit().await?;

    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload: format!("geode_pub_{token}"),
    }))
}
