pub mod github;
pub mod password;
pub mod oidc;

#[derive(thiserror::Error, Debug)]
pub enum AuthenticationError {
    #[error("No authentication token provided")]
    NoToken,
    #[error("Provided token is invalid")]
    InvalidToken,
    #[error("User auth pending")]
    UserAuthPending,
    #[error("Failed to communicate with GitHub")]
    RequestError(#[from] reqwest::Error),
    #[error("{0}")]
    InternalError(String),
    #[error("{0}")]
    Database(#[from] crate::database::DatabaseError),
    #[error("Unknown database error")]
    SqlxError(#[from] sqlx::Error),
    #[error("Invalid credentials")]
    InvalidCredentials,
    #[error("Too many login attempts from this IP address")]
    TooManyAttempts,
    #[error("{0}")]
    OidcError(#[from] oidc::OidcError),
}
