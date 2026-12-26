use crate::{auth::oidc::{OidcError, providers::ForgeKind}, types::models::trusted_publisher::ModVersionProvenance};
use chrono::{DateTime, Utc};

pub struct RepositoryId(pub i64);
pub struct OwnerId(pub i64);

/// Generic OIDC claims
pub struct OidcClaims {
    pub provider: ForgeKind,
    pub issuer: String,
    pub jti: String,
    pub expires_at: DateTime<Utc>,
    pub repository: String,
    pub repository_id: RepositoryId,
    pub repository_owner_id: OwnerId,
    pub event: String,
    pub environment: Option<String>,
    pub git_ref: String,
    pub provenance: ModVersionProvenance,
}

#[derive(Clone)]
pub struct WorkflowRef {
    pub repository: String,
    pub path: String,
}

impl WorkflowRef {
    pub fn parse(s: &str, dir: &str) -> Result<Self, OidcError> {
        // owner/repo/dir/workflows/publish.yml@refs/tags/v1.0.0
        let (repository, rest) = s
            .split_once(&format!("/{dir}/workflows/"))
            .ok_or_else(|| Self::error("no workflow path"))?;
        let (file, _git_ref) = rest.split_once("@").ok_or_else(|| Self::error("no ref"))?;

        if repository.matches('/').count() != 1 {
            return Err(Self::error("bad repository"));
        }

        if file.contains('/') || !(file.ends_with(".yml") || file.ends_with(".yaml")) {
            return Err(Self::error("bad workflow file"));
        }

        Ok(Self {
            repository: repository.to_owned(),
            path: format!("{dir}/workflows/{file}"),
        })
    }

    fn error(r: &str) -> OidcError {
        OidcError::InvalidClaim {
            claim: "job_workflow_ref",
            reason: r.into(),
        }
    }
}

pub fn parse_id(claim: &'static str, id: &str) -> Result<i64, OidcError> {
    id.parse().map_err(|_| OidcError::InvalidClaim {
        claim,
        reason: "not a numeric id".into(),
    })
}
