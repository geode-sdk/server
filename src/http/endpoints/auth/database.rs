use std::str::FromStr;

use actix_web::{HttpResponse, Responder, post, web};
use chrono::{Duration, Utc};
use serde::Deserialize;
use sqlx::Connection;
use tracing::Instrument;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use crate::{
    auth::{self, AuthenticationError, password::Password},
    config::AppData,
    database::repository::{auth_tokens, developers, password_reset_requests, refresh_tokens},
    email::{
        EmailAddress,
        blocklist::ApprovedEmailAddress,
        mailer::{EmailBody, Mailer, OutgoingEmail},
        templates,
    },
    http::{endpoints::auth::TokensResponse, error::ApiError, response::ApiResponse},
};

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(login)
        .service(forgot_password)
        .service(reset_password);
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
        (status = 500, description = "Server error")
    )
)]
#[post("/login")]
#[tracing::instrument(skip_all)]
pub async fn login(
    data: web::Data<AppData>,
    json: web::Json<EmailLogin>,
) -> Result<impl Responder, ApiError> {
    json.validate()?;
    let json = json.into_inner();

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

const RESET_REQUEST_EXPIRY: Duration = Duration::minutes(30);
const RESET_REQUEST_COOLDOWN: Duration = Duration::minutes(2);

#[derive(ToSchema, Deserialize, Validate)]
struct ForgotPassword {
    email: EmailAddress,
}

/// Start forgot password flow
#[utoipa::path(
    tag = "auth",
    request_body = ForgotPassword,
    responses(
        (status = 204, description = "Maybe sent password reset notification"),
        (status = 501, description = "Email is not configured on this index instance"),
        (status = 500, description = "Server error")
    )
)]
#[tracing::instrument(skip_all)]
#[post("/forgot-password")]
pub async fn forgot_password(
    data: web::Data<AppData>,
    json: web::Json<ForgotPassword>,
) -> Result<impl Responder, ApiError> {
    json.validate()?;

    let mailer = data.mailer().ok_or(ApiError::NotImplemented)?.clone();
    if data.front_url().is_empty() {
        return Err(ApiError::NotImplemented);
    }

    let email = json.into_inner().email;
    let data = data.clone();

    // Backgrounded so response time doesn't reveal whether the account exists
    tokio::spawn(
        async move {
            if let Err(e) = send_password_reset(&data, &mailer, email).await {
                tracing::error!("failed to process password reset request: {e:?}");
            }
        }
        .in_current_span(),
    );

    Ok(HttpResponse::NoContent())
}

async fn send_password_reset(
    data: &AppData,
    mailer: &Mailer,
    email: EmailAddress,
) -> Result<(), ApiError> {
    let (login_info, username) = {
        let mut conn = data.db().acquire().await?;

        let Some(login_info) =
            developers::find_login_data_by_email(&email.to_string(), &mut conn).await?
        else {
            return Ok(());
        };

        if password_reset_requests::has_recent_request(
            login_info.id,
            RESET_REQUEST_COOLDOWN,
            &mut conn,
        )
        .await?
        {
            return Ok(());
        }

        let Some(developer) = developers::get_one(login_info.id, &mut conn).await? else {
            return Ok(());
        };

        (login_info, developer.username)
    };

    let token = Uuid::new_v4();
    let token_hash = sha256::digest(token.to_string());
    let endpoint = format!("{}/password/reset?token={}", data.front_url(), token);

    let to = stored_address(&login_info.email)?;
    let html = templates::password::reset_request(&username, &endpoint).into_string();

    mailer
        .send(&OutgoingEmail {
            to,
            subject: "Password reset | Geode SDK".into(),
            body: EmailBody::html_with_autogenerated_text(html)?,
        })
        .await?;

    let mut conn = data.db().acquire().await?;
    password_reset_requests::create(
        login_info.id,
        &token_hash,
        &(Utc::now() + RESET_REQUEST_EXPIRY),
        &mut conn,
    )
    .await?;

    Ok(())
}

#[derive(ToSchema, Deserialize, Validate)]
struct ResetPassword {
    token: String,
    #[validate(length(min = auth::password::PASSWORD_MIN, max = auth::password::PASSWORD_MAX))]
    password: Password,
    #[validate(must_match(other = "password", message = "passwords do not match"))]
    password_confirmation: Password,
}

/// Finish forgot password flow
#[utoipa::path(
    tag = "auth",
    request_body = ResetPassword,
    responses(
        (status = 204, description = "Password changed"),
        (status = 400, description = "Invalid password / passwords do not match"),
        (status = 404, description = "Reset link is invalid or has expired"),
        (status = 500, description = "Server error")
    )
)]
#[tracing::instrument(skip_all)]
#[post("/reset-password")]
pub async fn reset_password(
    data: web::Data<AppData>,
    json: web::Json<ResetPassword>,
) -> Result<impl Responder, ApiError> {
    json.validate()?;
    let json = json.into_inner();

    let invalid_link =
        || ApiError::NotFound("This password reset link is invalid or has expired".into());

    let token = Uuid::try_parse(&json.token).map_err(|_| invalid_link())?;
    let token_hash = sha256::digest(token.to_string());

    // Checked before hashing so invalid tokens can't trigger Argon2
    {
        let mut conn = data.db().acquire().await?;
        password_reset_requests::find_developer_for_token_hash(&token_hash, &mut conn)
            .await?
            .ok_or_else(invalid_link)?;
    }

    let pepper = data.password_hash_pepper().cloned();
    let password_hash = auth::password::hash(json.password, pepper).await?;

    let mut conn = data.db().acquire().await?;
    let mut tx = conn.begin().await?;

    let developer_id = password_reset_requests::consume(&token_hash, &mut tx)
        .await?
        .ok_or_else(invalid_link)?;

    developers::set_password(developer_id, &password_hash, &mut tx).await?;
    developers::revoke_sessions(developer_id, &mut tx).await?;

    tx.commit().await?;

    if let Some(mailer) = data.mailer() {
        let _ = notify_password_changed(developer_id, &data, mailer)
            .await
            .inspect_err(|e| tracing::error!("failed to send password change notification: {e:?}"));
    }

    Ok(HttpResponse::NoContent())
}

async fn notify_password_changed(
    developer_id: i32,
    data: &AppData,
    mailer: &Mailer,
) -> Result<(), ApiError> {
    let (login_info, developer) = {
        let mut conn = data.db().acquire().await?;
        let login_info = developers::find_login_data_for_developer(developer_id, &mut conn).await?;
        let developer = developers::get_one(developer_id, &mut conn).await?;
        (login_info, developer)
    };

    let (Some(login_info), Some(developer)) = (login_info, developer) else {
        return Ok(());
    };

    let to = stored_address(&login_info.email)?;
    let html = templates::password::changed(&developer.username).into_string();

    mailer
        .send(&OutgoingEmail {
            to,
            subject: "Password changed | Geode SDK".into(),
            body: EmailBody::html_with_autogenerated_text(html)?,
        })
        .await?;

    Ok(())
}

fn stored_address(email: &str) -> Result<ApprovedEmailAddress, ApiError> {
    let parsed = EmailAddress::from_str(email).map_err(|e| {
        tracing::error!("stored email failed to parse: {e}");
        ApiError::InternalError("Failed to read the stored email address".into())
    })?;

    Ok(ApprovedEmailAddress::parse(parsed, None)?)
}
