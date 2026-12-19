use std::pin::Pin;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use crate::{auth::oidc::{OidcError, claims::{OidcClaims, OwnerId, RepositoryId}}, http::error::ApiError};

pub mod codeberg;
pub mod github;

#[derive(sqlx::Type, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, ToSchema)]
#[sqlx(type_name = "provider_type", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    GitHub,
    Codeberg,
}

pub struct ResolvedRepository {
    pub repository: RepositoryId,
    pub owner: OwnerId,
    pub full_name: String,
}

#[derive(thiserror::Error, Debug)]
pub enum ForgeResolveError {
    #[error("Unknown issuer")]
    UnknownIssuer,
    #[error("Invalid repository format: {0}")]
    InvalidFormat(String),
    #[error("Repository {0} not found or not public")]
    NotFound(String),
    #[error("Failed to fetch: {0}")]
    Fetch(#[from] reqwest::Error),
    #[error("{0}")]
    InternalError(String),
}

impl From<ForgeResolveError> for ApiError {
    fn from(e: ForgeResolveError) -> Self {
        match e {
            ForgeResolveError::UnknownIssuer => ApiError::BadRequest("Unknown issuer".to_owned()),
            ForgeResolveError::InvalidFormat(e) => ApiError::BadRequest(e),
            ForgeResolveError::NotFound(e) => ApiError::BadRequest(e),
            ForgeResolveError::Fetch(e) => ApiError::Reqwest(e),
            ForgeResolveError::InternalError(e) => ApiError::InternalError(e),
        }
    }
}

pub type ResolveBoxFuture<'a> = Pin<Box<dyn Future<Output = Result<ResolvedRepository, ForgeResolveError>> + Send + 'a>>;

pub trait ForgeProvider: Send + Sync {
    fn kind(&self) -> ForgeKind;
    fn name(&self) -> &str;
    fn display_name(&self) -> &str;
    fn workflow_dir(&self) -> &str;
    fn supports_environments(&self) -> bool;
    
    fn issuer(&self) -> &str;
    fn jwks_url(&self) -> &str;
    
    fn resolve_repository<'a>(&'a self, repo: &'a str) -> ResolveBoxFuture<'a>;
    fn valid_events(&self) -> &[&str];

    fn parse_claims(&self, raw: serde_json::Value) -> Result<OidcClaims, OidcError>;
}

pub fn normalize_workflow_path(path: &str, dir: &str) -> Option<String> {
    let file = if let Some(str) = path.strip_prefix(&format!("{dir}/workflows/")) {
        str
    } else {
        path
    };

    if file.contains('/') || !(file.ends_with(".yml") || file.ends_with(".yaml")) {
        return None;
    }

    Some(format!("{dir}/workflows/{file}"))
}
