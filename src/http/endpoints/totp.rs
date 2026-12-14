use actix_web::{HttpResponse, Responder, post, web};
use chrono::{Duration, Utc};
use maud::Markup;
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection};
use utoipa::ToSchema;
use validator::Validate;

use crate::{
    auth::{self, password::Password},
    config::AppData,
    crypto,
    database::repository,
    email::{
        blocklist::ApprovedEmailAddress,
        mailer::{EmailBody, Mailer, OutgoingEmail},
        templates,
    },
    http::{
        error::ApiError,
        extractors::auth::Auth,
        mfa::{TotpState, verify_mfa, verify_totp},
        reauth::reauth,
        response::ApiResponse,
    },
    totp::{self, MfaCode, TotpCode},
};

const SETUP_EXPIRY: Duration = Duration::minutes(30);

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(start_setup)
        .service(confirm_setup)
        .service(disable_totp)
        .service(refresh_recovery_codes);
}

#[derive(ToSchema, Deserialize, Validate)]
struct StartSetupBody {
    #[validate(length(max = auth::password::PASSWORD_MAX))]
    current_password: Password,
}

#[derive(ToSchema, Serialize)]
struct StartSetupResponse {
    secret: String,
    url: String,
}

/// Start TOTP setup
///
/// Generates a new TOTP secret and returns it once, as a base32 setup key and an `otpauth://` URL
/// for QR codes. TOTP is not enabled until the setup is confirmed with a valid code.
/// The setup must be confirmed within 30 minutes. Calling this again before confirming
/// replaces the pending secret and restarts the 30 minutes.
#[utoipa::path(
    tag = "totp",
    request_body = StartSetupBody,
    responses(
        (status = 200, description = "Pending TOTP secret created", body = inline(ApiResponse<StartSetupResponse>)),
        (status = 400, description = "Invalid current password"),
        (status = 401, description = "Unauthorized"),
        (status = 409, description = "Email login is not configured / TOTP is already set up"),
        (status = 429, description = "Too many password attempts"),
        (status = 500, description = "Server error"),
        (status = 501, description = "Encryption is not configured on this instance")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[tracing::instrument(skip_all)]
#[post("/me/totp/setup")]
pub async fn start_setup(
    auth: Auth,
    data: web::Data<AppData>,
    json: web::Json<StartSetupBody>,
) -> Result<impl Responder, ApiError> {
    let Some(encryptor) = data.encryptor() else {
        return Err(ApiError::NotImplemented);
    };

    json.validate()?;

    let developer = auth.developer()?;
    let mut pool = data.db().acquire().await?;

    let json = json.into_inner();

    reauth(
        developer.id,
        json.current_password,
        &data.rate_limiters().password_check_per_developer,
        data.password_hash_pepper().cloned(),
        &mut pool,
    )
    .await?;

    let new_totp = totp::create(&developer.username)?;

    let secret_encrypted = encryptor.encrypt(
        new_totp.secret().as_bytes(),
        crypto::Purpose::TotpSecret,
        &developer.id.to_be_bytes(),
    )?;
    let secretb32 = new_totp.secret().to_base32();
    let url = new_totp.to_url()?;

    if !repository::totp::upsert_unconfirmed(
        developer.id,
        &secret_encrypted,
        Utc::now() + SETUP_EXPIRY,
        &mut pool,
    )
    .await?
    {
        return Err(ApiError::Conflict("You already have TOTP setup".into()));
    }

    Ok(web::Json(ApiResponse {
        error: "".into(),
        payload: StartSetupResponse {
            secret: secretb32,
            url,
        },
    }))
}

#[derive(ToSchema, Serialize)]
struct RecoveryCodesResponse {
    recovery_codes: Vec<String>,
}

#[derive(ToSchema, Deserialize)]
struct ConfirmSetupBody {
    code: TotpCode,
}

/// Confirm TOTP setup
///
/// Enables TOTP once the authenticator produces a valid code for the pending secret.
/// Returns recovery codes, which are only shown once.
#[utoipa::path(
    tag = "totp",
    request_body = ConfirmSetupBody,
    responses(
        (status = 200, description = "TOTP enabled", body = inline(ApiResponse<RecoveryCodesResponse>)),
        (status = 400, description = "Invalid TOTP code"),
        (status = 401, description = "Unauthorized"),
        (status = 409, description = "No pending TOTP setup / setup expired / TOTP is already set up"),
        (status = 429, description = "Too many TOTP attempts"),
        (status = 500, description = "Server error"),
        (status = 501, description = "Encryption is not configured on this instance")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[tracing::instrument(skip_all)]
#[post("/me/totp/confirm")]
pub async fn confirm_setup(
    auth: Auth,
    data: web::Data<AppData>,
    json: web::Json<ConfirmSetupBody>,
) -> Result<impl Responder, ApiError> {
    let encryptor = data.encryptor().ok_or(ApiError::NotImplemented)?;
    let developer = auth.developer()?;
    let mut conn = data.db().acquire().await?;

    verify_totp(
        developer.id,
        &developer.username,
        &json.code,
        TotpState::Pending,
        encryptor,
        &data.rate_limiters().totp_check_per_developer,
        &mut conn,
    )
    .await?;

    let (codes, hashes) = new_recovery_codes()?;

    let mut tx = conn.begin().await?;
    if !repository::totp::confirm(developer.id, &mut tx).await? {
        return Err(ApiError::Conflict(
            "Your request has expired, please start configuring TOTP again".into(),
        ));
    }
    repository::totp::replace_recovery_codes(developer.id, &hashes, &mut tx).await?;
    repository::developers::revoke_sessions(developer.id, &mut tx).await?;
    tx.commit().await?;

    tracing::info!(developer_id = developer.id, "TOTP enabled");
    if let Some(mailer) = data.mailer() {
        notify(
            developer.id,
            "Two-factor authentication enabled | Geode SDK",
            templates::totp::enabled(&developer.username),
            mailer,
            &mut conn,
        )
        .await;
    }

    Ok(web::Json(ApiResponse {
        error: "".into(),
        payload: RecoveryCodesResponse {
            recovery_codes: codes,
        },
    }))
}

#[derive(ToSchema, Deserialize, Validate)]
struct DisableTotpBody {
    #[validate(length(max = auth::password::PASSWORD_MAX))]
    current_password: Password,
    code: MfaCode,
}

/// Disable TOTP
///
/// Requires both the current password and a valid TOTP code. Deletes the secret and all recovery codes.
#[utoipa::path(
    tag = "totp",
    request_body = DisableTotpBody,
    responses(
        (status = 204, description = "TOTP disabled"),
        (status = 400, description = "Invalid current password / invalid TOTP or recovery code"),
        (status = 401, description = "Unauthorized"),
        (status = 409, description = "Email login is not configured / TOTP is not set up"),
        (status = 429, description = "Too many password or TOTP attempts"),
        (status = 500, description = "Server error"),
        (status = 501, description = "Encryption is not configured on this instance")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[tracing::instrument(skip_all)]
#[post("/me/totp/disable")]
pub async fn disable_totp(
    auth: Auth,
    data: web::Data<AppData>,
    json: web::Json<DisableTotpBody>,
) -> Result<impl Responder, ApiError> {
    let encryptor = data.encryptor().ok_or(ApiError::NotImplemented)?;
    json.validate()?;
    let json = json.into_inner();

    let developer = auth.developer()?;
    let mut conn = data.db().acquire().await?;

    reauth(
        developer.id,
        json.current_password,
        &data.rate_limiters().password_check_per_developer,
        data.password_hash_pepper().cloned(),
        &mut conn,
    )
    .await?;

    verify_mfa(
        developer.id,
        &developer.username,
        &json.code,
        encryptor,
        &data.rate_limiters().totp_check_per_developer,
        &mut conn,
    )
    .await?;

    let mut tx = conn.begin().await?;
    repository::totp::delete_recovery_codes(developer.id, &mut tx).await?;
    repository::totp::delete(developer.id, &mut tx).await?;
    tx.commit().await?;

    tracing::info!(developer_id = developer.id, "TOTP disabled");
    if let Some(mailer) = data.mailer() {
        notify(
            developer.id,
            "Two-factor authentication disabled | Geode SDK",
            templates::totp::disabled(&developer.username),
            mailer,
            &mut conn,
        )
        .await;
    }

    Ok(HttpResponse::NoContent())
}

#[derive(ToSchema, Deserialize)]
struct RefreshRecoveryCodesBody {
    code: MfaCode,
}

/// Regenerate TOTP recovery codes
#[utoipa::path(
    tag = "totp",
    request_body = RefreshRecoveryCodesBody,
    responses(
        (status = 200, description = "New recovery codes", body = inline(ApiResponse<RecoveryCodesResponse>)),
        (status = 400, description = "Invalid TOTP or recovery code"),
        (status = 401, description = "Unauthorized"),
        (status = 409, description = "TOTP is not set up"),
        (status = 429, description = "Too many TOTP attempts"),
        (status = 500, description = "Server error"),
        (status = 501, description = "Encryption is not configured on this instance")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[tracing::instrument(skip_all)]
#[post("/me/totp/recovery-codes")]
pub async fn refresh_recovery_codes(
    auth: Auth,
    data: web::Data<AppData>,
    json: web::Json<RefreshRecoveryCodesBody>,
) -> Result<impl Responder, ApiError> {
    let encryptor = data.encryptor().ok_or(ApiError::NotImplemented)?;
    let developer = auth.developer()?;
    let mut conn = data.db().acquire().await?;

    verify_mfa(
        developer.id,
        &developer.username,
        &json.code,
        encryptor,
        &data.rate_limiters().totp_check_per_developer,
        &mut conn,
    )
    .await?;

    let (codes, hashes) = new_recovery_codes()?;

    let mut tx = conn.begin().await?;
    repository::totp::replace_recovery_codes(developer.id, &hashes, &mut tx).await?;
    tx.commit().await?;

    tracing::info!(
        developer_id = developer.id,
        "TOTP recovery codes regenerated"
    );
    if let Some(mailer) = data.mailer() {
        notify(
            developer.id,
            "New two-factor recovery codes | Geode SDK",
            templates::totp::recovery_codes_regenerated(&developer.username),
            mailer,
            &mut conn,
        )
        .await;
    }

    Ok(web::Json(ApiResponse {
        error: "".into(),
        payload: RecoveryCodesResponse {
            recovery_codes: codes,
        },
    }))
}

fn new_recovery_codes() -> Result<(Vec<String>, Vec<String>), ApiError> {
    let codes = totp::generate_recovery_codes().map_err(|e| {
        tracing::error!("failed to generate recovery codes: {e:?}");
        ApiError::InternalError("Internal server error".into())
    })?;
    let hashes = codes.iter().map(|c| totp::hash_recovery_code(c)).collect();

    Ok((codes, hashes))
}

async fn notify(
    developer_id: i32,
    subject: &str,
    html: Markup,
    mailer: &Mailer,
    conn: &mut PgConnection,
) {
    let result: Result<(), ApiError> = async {
        let Some(login_info) =
            repository::developers::find_login_data_for_developer(developer_id, conn).await?
        else {
            return Ok(());
        };

        let to = ApprovedEmailAddress::from_stored(&login_info.email).map_err(|e| {
            ApiError::InternalError(format!("Failed to read the stored email address: {e}"))
        })?;

        mailer
            .send(&OutgoingEmail {
                to,
                subject: subject.into(),
                body: EmailBody::html_with_autogenerated_text(html.into_string())?,
            })
            .await?;

        Ok(())
    }
    .await;

    if let Err(e) = result {
        tracing::error!("failed to send TOTP notification: {e:?}");
    }
}
