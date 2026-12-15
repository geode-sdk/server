use crate::http::error::ApiError;

pub mod claims;
pub mod providers;
pub mod registry;
pub mod verify;

#[derive(thiserror::Error, Debug)]
pub enum OidcError {
    #[error("Malformed token")]
    MalformedToken,
    #[error("Unsupported signing algorithm")]
    UnsupportedAlgorithm,
    #[error("Token header has no `kid`")]
    MissingKeyId,
    #[error("No signing key with kid `{0}`")]
    UnknownKeyId(String),
    #[error("Failed to fetch JWKS: {0}")]
    JwksFetch(#[from] reqwest::Error),
    #[error("Failed to fetch repository")]
    RepoFetch,
    #[error("{0}")]
    InternalError(String),
    #[error("Invalid JWKS: {0}")]
    InvalidJwks(String),
    #[error("Invalid JWT signature")]
    InvalidSignature,
    #[error("Token expired")]
    Expired,
    #[error("Token not yet valid")]
    NotYetValid,
    #[error("Invalid issuer")]
    InvalidIssuer,
    #[error("Invalid audience")]
    InvalidAudience,
    #[error("Missing claim `{0}`")]
    MissingClaim(String),
    #[error("Invalid token payload: {0}")]
    InvalidPayload(String),
    #[error("Invalid claim `{claim}`: {reason}")]
    InvalidClaim { claim: &'static str, reason: String },
    #[error("Token has already been used")]
    Replayed,
    #[error("No trusted publisher matches this workflow")]
    NoMatchingPublisher,
    #[error("Unknown database error")]
    Database(#[from] crate::database::DatabaseError),
}

impl From<jsonwebtoken::errors::Error> for OidcError {
    fn from(e: jsonwebtoken::errors::Error) -> Self {
        use jsonwebtoken::errors::ErrorKind as K;
        match e.kind() {
            K::InvalidSignature => Self::InvalidSignature,
            K::ExpiredSignature => Self::Expired,
            K::ImmatureSignature => Self::NotYetValid,
            K::InvalidIssuer => Self::InvalidIssuer,
            K::InvalidAudience => Self::InvalidAudience,
            K::InvalidAlgorithm | K::MissingAlgorithm => Self::UnsupportedAlgorithm,
            K::MissingRequiredClaim(c) => Self::MissingClaim(c.clone()),
            K::Json(err) => Self::InvalidPayload(err.to_string()),
            K::InvalidRsaKey(_) | K::InvalidKeyFormat => Self::InvalidJwks(e.to_string()),
            _ => Self::MalformedToken,
        }
    }
}

impl From<OidcError> for ApiError {
    fn from(e: OidcError) -> Self {
        match e {
            OidcError::JwksFetch(e) => Self::Reqwest(e),
            OidcError::Database(e) => Self::Database(e),
            _ => Self::Authentication(super::AuthenticationError::OidcError(e)),
        }
    }
}
