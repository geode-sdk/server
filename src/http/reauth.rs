use sqlx::PgConnection;

use crate::{
    auth::{
        self,
        password::{Password, PasswordError},
    },
    database::{DatabaseError, repository},
    http::error::ApiError,
    rate_limit::{RateLimitError, RateLimiter},
    types::models::developer::DeveloperEmailLogin,
};

#[derive(thiserror::Error, Debug)]
pub enum ReauthError {
    #[error("no developer login info")]
    NoLoginInfo,
    #[error("invalid password")]
    InvalidPassword,
    #[error("rate limited")]
    RateLimited(#[from] RateLimitError),
    #[error("database error: {0}")]
    Database(#[from] DatabaseError),
    #[error("password error: {0}")]
    Password(#[from] PasswordError),
}

impl From<ReauthError> for ApiError {
    fn from(value: ReauthError) -> Self {
        match value {
            ReauthError::NoLoginInfo => {
                ApiError::Conflict("You don't have email login set up".into())
            }
            ReauthError::InvalidPassword => ApiError::BadRequest("Invalid password".into()),
            ReauthError::RateLimited(e) => ApiError::RateLimited(e),
            ReauthError::Database(e) => ApiError::Database(e),
            ReauthError::Password(e) => ApiError::Password(e),
        }
    }
}

// Checks if the passed password is valid for a given developer.
// Useful for re-checking the password for sensible account operations.
pub async fn reauth(
    developer_id: i32,
    password: Password,
    rate_limiter: &RateLimiter<i32>,
    password_pepper: Option<String>,
    conn: &mut PgConnection,
) -> Result<DeveloperEmailLogin, ReauthError> {
    let Some(login_info) =
        repository::developers::find_login_data_for_developer(developer_id, &mut *conn).await?
    else {
        return Err(ReauthError::NoLoginInfo);
    };

    rate_limiter.attempt(developer_id).await?;

    if !auth::password::verify(login_info.password_hash.clone(), password, password_pepper).await? {
        return Err(ReauthError::InvalidPassword);
    }

    rate_limiter.reset(&developer_id).await;

    Ok(login_info)
}
