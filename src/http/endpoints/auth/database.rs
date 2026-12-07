use actix_web::{Responder, post, web};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use crate::{
    auth::{self, AuthenticationError, password::Password},
    config::AppData,
    database::{
        DatabaseError,
        repository::{auth_tokens, developers, mfa_login_challenges, refresh_tokens, totp},
    },
    email::EmailAddress,
    http::{
        endpoints::auth::TokensResponse, error::ApiError, extractors::ip::ClientIp,
        mfa::verify_mfa, response::ApiResponse,
    },
    totp::MfaCode,
};

const MFA_CHALLENGE_EXPIRY: Duration = Duration::minutes(5);
const MFA_CHALLENGE_MAX_ATTEMPTS: i16 = 5;

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(login).service(login_mfa);
}

#[derive(Serialize, ToSchema)]
struct MfaChallengeResponse {
    mfa_required: bool,
    challenge: String,
}

#[derive(Serialize, ToSchema)]
#[serde(untagged)]
enum LoginResponse {
    Tokens(TokensResponse),
    MfaRequired(MfaChallengeResponse),
}

#[derive(ToSchema, Validate, Deserialize)]
struct EmailLogin {
    email: EmailAddress,
    #[validate(length(max = auth::password::PASSWORD_MAX))]
    password: Password,
}

/// Login using email
///
/// Returns tokens, or `{ mfa_required: true, challenge }` when the developer has TOTP enabled.
/// In that case, finish logging in with `/login/mfa` within 5 minutes.
#[utoipa::path(
    tag = "auth",
    request_body = EmailLogin,
    responses(
        (status = 200, description = "Authenticated, or a second factor is required", body = inline(ApiResponse<LoginResponse>)),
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

    let mut conn = data.db().acquire().await?;

    let payload = if totp::exists_confirmed_for_developer(login_data.id, &mut conn).await? {
        let challenge = Uuid::new_v4().to_string();
        mfa_login_challenges::create(
            login_data.id,
            &sha256::digest(&challenge),
            Utc::now() + MFA_CHALLENGE_EXPIRY,
            &mut conn,
        )
        .await?;

        LoginResponse::MfaRequired(MfaChallengeResponse {
            mfa_required: true,
            challenge,
        })
    } else {
        LoginResponse::Tokens(issue_tokens(login_data.id, &mut conn).await?)
    };

    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload,
    }))
}

#[derive(ToSchema, Deserialize)]
struct MfaLogin {
    challenge: String,
    code: MfaCode,
}

/// Finish logging in with a second factor
///
/// Takes the challenge returned by `/login` and a TOTP code or a recovery code.
/// A challenge allows 5 attempts and expires after 5 minutes.
#[utoipa::path(
    tag = "auth",
    request_body = MfaLogin,
    responses(
        (status = 200, description = "Authenticated", body = inline(ApiResponse<TokensResponse>)),
        (status = 400, description = "Invalid code"),
        (status = 401, description = "Invalid, expired or exhausted challenge"),
        (status = 429, description = "Too many attempts"),
        (status = 500, description = "Server error"),
        (status = 501, description = "Encryption is not configured on this instance")
    )
)]
#[post("/login/mfa")]
#[tracing::instrument(skip_all)]
pub async fn login_mfa(
    client_ip: ClientIp,
    data: web::Data<AppData>,
    json: web::Json<MfaLogin>,
) -> Result<impl Responder, ApiError> {
    data.rate_limiters()
        .login_per_ip
        .attempt(client_ip.into())
        .await?;

    let challenge =
        Uuid::parse_str(json.challenge.trim()).map_err(|_| AuthenticationError::InvalidToken)?;
    let challenge_hash = sha256::digest(challenge.to_string());

    let mut conn = data.db().acquire().await?;

    let developer_id =
        mfa_login_challenges::claim_attempt(&challenge_hash, MFA_CHALLENGE_MAX_ATTEMPTS, &mut conn)
            .await?
            .ok_or(AuthenticationError::InvalidToken)?;

    let developer = developers::get_one(developer_id, &mut conn)
        .await?
        .ok_or(AuthenticationError::InvalidToken)?;
    let encryptor = data.encryptor().ok_or(ApiError::NotImplemented)?;

    verify_mfa(
        developer.id,
        &developer.username,
        &json.code,
        encryptor,
        &data.rate_limiters().totp_check_per_developer,
        &mut conn,
    )
    .await?;

    mfa_login_challenges::delete(&challenge_hash, &mut conn).await?;
    let tokens = issue_tokens(developer.id, &mut conn).await?;

    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload: tokens,
    }))
}

async fn issue_tokens(
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<TokensResponse, DatabaseError> {
    let mut tx = conn.begin().await?;

    let token = auth_tokens::generate_token(developer_id, true, &mut tx).await?;
    let refresh = refresh_tokens::generate_token(developer_id, &mut tx).await?;

    tx.commit().await?;

    Ok(TokensResponse {
        access_token: token.to_string(),
        refresh_token: refresh.to_string(),
    })
}
