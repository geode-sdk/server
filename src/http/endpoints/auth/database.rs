use actix_web::{Responder, post, web};
use serde::Deserialize;
use sqlx::Connection;
use utoipa::ToSchema;
use validator::Validate;

use crate::{
    auth::{self, AuthenticationError, password::Password},
    config::AppData,
    database::repository::{auth_tokens, developers, refresh_tokens},
    email::EmailAddress,
    http::{
        endpoints::auth::TokensResponse, error::ApiError, extractors::ip::ClientIp,
        response::ApiResponse,
    },
};

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(login);
}

#[derive(ToSchema, Validate, Deserialize)]
struct EmailLogin {
    email: EmailAddress,
    #[validate(length(max = auth::password::PASSWORD_MAX))]
    password: Password,
}

/// Login using email
#[utoipa::path(
    tag = "auth",
    responses(
        (status = 200, description = "Authenticated", body = inline(ApiResponse<TokensResponse>)),
        (status = 401, description = "Invalid login"),
        (status = 429, description = "Too many login attempts"),
        (status = 500, description = "Server error")
    )
)]
#[post("/login")]
#[tracing::instrument(skip_all)]
pub async fn login(
    client_ip: ClientIp,
    data: web::Data<AppData>,
    json: web::Json<EmailLogin>,
) -> Result<impl Responder, ApiError> {
    json.validate()?;
    let json = json.into_inner();

    let limiters = data.rate_limiters();
    limiters.login_per_ip.attempt(client_ip.into()).await?;
    limiters
        .login_per_email
        .attempt(json.email.to_string().to_lowercase())
        .await?;

    let login_data = {
        let mut pool = data.db().acquire().await?;

        let email = json.email.to_string();

        developers::find_login_data_by_email(&email, &mut pool).await?
    };

    let password_hash = login_data.as_ref().map(|data| &data.password_hash).cloned();
    let pepper = data.password_hash_pepper().cloned();

    if !auth::password::verify_or_dummy(password_hash, json.password, pepper).await? {
        return Err(AuthenticationError::InvalidCredentials.into());
    }

    let login_data = login_data.ok_or(AuthenticationError::InvalidCredentials)?;

    let mut pool = data.db().acquire().await?;
    let mut tx = pool.begin().await?;

    let token = auth_tokens::generate_token(login_data.id, true, &mut tx).await?;
    let refresh = refresh_tokens::generate_token(login_data.id, &mut tx).await?;

    tx.commit().await?;

    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload: TokensResponse {
            access_token: token.to_string(),
            refresh_token: refresh.to_string(),
        },
    }))
}
