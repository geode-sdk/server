use chrono::Utc;
use sqlx::PgConnection;

use crate::{
    crypto::{self, Encryptor, Purpose},
    database::{DatabaseError, repository},
    http::error::ApiError,
    rate_limit::{RateLimitError, RateLimiter},
    totp::{self, MfaCode, RecoveryCode, TotpCode},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotpState {
    Pending,
    Confirmed,
}

#[derive(thiserror::Error, Debug)]
pub enum VerifyMfaError {
    #[error("TOTP is not set up")]
    NotSetUp,
    #[error("TOTP is already confirmed")]
    AlreadyConfirmed,
    #[error("TOTP setup expired")]
    SetupExpired,
    #[error("invalid TOTP code")]
    InvalidCode,
    #[error("rate limited")]
    RateLimited(#[from] RateLimitError),
    #[error("database error: {0}")]
    Database(#[from] DatabaseError),
    #[error("crypto error: {0}")]
    Crypto(#[from] crypto::Error),
    #[error("TOTP error: {0}")]
    Totp(#[from] totp_rs::TotpError),
}

impl From<VerifyMfaError> for ApiError {
    fn from(value: VerifyMfaError) -> Self {
        match value {
            VerifyMfaError::NotSetUp => ApiError::Conflict("You don't have TOTP set up".into()),
            VerifyMfaError::AlreadyConfirmed => {
                ApiError::Conflict("You already have TOTP set up".into())
            }
            VerifyMfaError::SetupExpired => {
                ApiError::Conflict("Your TOTP setup expired, please start it again".into())
            }
            VerifyMfaError::InvalidCode => ApiError::BadRequest("Invalid code".into()),
            VerifyMfaError::RateLimited(e) => ApiError::RateLimited(e),
            VerifyMfaError::Database(e) => ApiError::Database(e),
            VerifyMfaError::Crypto(e) => e.into(),
            VerifyMfaError::Totp(e) => e.into(),
        }
    }
}

pub async fn verify_mfa(
    developer_id: i32,
    username: &str,
    code: &MfaCode,
    encryptor: &Encryptor,
    rate_limiter: &RateLimiter<i32>,
    conn: &mut PgConnection,
) -> Result<(), VerifyMfaError> {
    match code {
        MfaCode::Totp(code) => {
            verify_totp(
                developer_id,
                username,
                code,
                TotpState::Confirmed,
                encryptor,
                rate_limiter,
                conn,
            )
            .await
        }
        MfaCode::Recovery(code) => {
            verify_recovery_code(developer_id, code, rate_limiter, conn).await
        }
    }
}

/// Checks a TOTP code against the developer's stored secret and marks its time step as used,
/// so the same code can't be accepted twice.
pub async fn verify_totp(
    developer_id: i32,
    username: &str,
    code: &TotpCode,
    expected_state: TotpState,
    encryptor: &Encryptor,
    rate_limiter: &RateLimiter<i32>,
    conn: &mut PgConnection,
) -> Result<(), VerifyMfaError> {
    let row = repository::totp::find_with_secret(developer_id, &mut *conn)
        .await?
        .ok_or(VerifyMfaError::NotSetUp)?;

    match (expected_state, row.confirmed_at.is_some()) {
        (TotpState::Pending, true) => return Err(VerifyMfaError::AlreadyConfirmed),
        (TotpState::Confirmed, false) => return Err(VerifyMfaError::NotSetUp),
        (TotpState::Pending, false) if row.expires_at.is_some_and(|e| e <= Utc::now()) => {
            return Err(VerifyMfaError::SetupExpired);
        }
        _ => {}
    }

    rate_limiter.attempt(developer_id).await?;

    let secret = encryptor.decrypt(
        row.secret_encrypted,
        Purpose::TotpSecret,
        &developer_id.to_be_bytes(),
    )?;
    let totp = totp::create_from_existing(&secret, username)?;

    let step = totp
        .check_current(code.as_str())
        .ok_or(VerifyMfaError::InvalidCode)?;
    let step = i64::try_from(step).map_err(|_| VerifyMfaError::InvalidCode)?;

    if !repository::totp::use_step(developer_id, step, &mut *conn).await? {
        return Err(VerifyMfaError::InvalidCode);
    }

    rate_limiter.reset(&developer_id).await;

    Ok(())
}

async fn verify_recovery_code(
    developer_id: i32,
    code: &RecoveryCode,
    rate_limiter: &RateLimiter<i32>,
    conn: &mut PgConnection,
) -> Result<(), VerifyMfaError> {
    if !repository::totp::exists_confirmed_for_developer(developer_id, &mut *conn).await? {
        return Err(VerifyMfaError::NotSetUp);
    }

    rate_limiter.attempt(developer_id).await?;

    if !repository::totp::use_recovery_code(developer_id, &code.hash(), &mut *conn).await? {
        return Err(VerifyMfaError::InvalidCode);
    }

    rate_limiter.reset(&developer_id).await;
    tracing::info!(developer_id, "TOTP recovery code used");

    Ok(())
}
