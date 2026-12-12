use crate::{auth::oidc::OidcError, types::models::trusted_publisher::ModVersionProvenance};
use chrono::{DateTime, Utc};
use serde::Deserialize;

pub struct RepositoryId(pub i64);
pub struct OwnerId(pub i64);

#[derive(Deserialize)]
pub struct GithubOidcClaims {
    pub jti: String,
    pub repository: String,
    pub repository_id: String,
    pub repository_owner_id: String,
    pub job_workflow_ref: String,
    pub event_name: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub sha: String,
    pub run_id: String,
    pub environment: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub exp: DateTime<Utc>,
}

pub struct OidcClaims {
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
    pub fn parse(s: &str) -> Result<Self, OidcError> {
        // owner/repo/.github/workflows/publish.yml@refs/tags/v1.0.0
        let (repository, rest) = s
            .split_once("/.github/workflows/")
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
            path: format!(".github/workflows/{file}"),
        })
    }

    fn error(r: &str) -> OidcError {
        OidcError::InvalidClaim {
            claim: "job_workflow_ref",
            reason: r.into(),
        }
    }
}

fn parse_id(claim: &'static str, id: &str) -> Result<i64, OidcError> {
    id.parse().map_err(|_| OidcError::InvalidClaim {
        claim,
        reason: "not a numeric id".into(),
    })
}

impl TryFrom<GithubOidcClaims> for OidcClaims {
    type Error = OidcError;
    fn try_from(value: GithubOidcClaims) -> Result<Self, Self::Error> {
        let workflow = WorkflowRef::parse(&value.job_workflow_ref)?;
        
        Ok(Self {
            repository_id: RepositoryId(parse_id("repository_id", &value.repository_id)?),
            repository_owner_id: OwnerId(parse_id(
                "repository_owner_id",
                &value.repository_owner_id,
            )?),
            provenance: ModVersionProvenance {
                repository: workflow.repository,
                workflow_path: workflow.path,
                git_ref: value.git_ref.clone(),
                commit_sha: value.sha,
                run_id: value.run_id,
            },
            jti: value.jti,
            expires_at: value.exp,
            repository: value.repository,
            git_ref: value.git_ref,
            event: value.event_name,
            environment: value.environment,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_claims() {
        let json = r#"{
            "jti": "abc", "repository": "owner/repo",
            "repository_id": "123", "repository_owner_id": "456",
            "job_workflow_ref": "owner/repo/.github/workflows/publish.yml@refs/tags/v1.0.0",
            "event_name": "release", "ref": "refs/tags/v1.0.0",
            "sha": "deadbeef", "run_id": "789", "exp": 1797113164
        }"#;
        let raw: GithubOidcClaims = serde_json::from_str(json).unwrap();
        let claims = OidcClaims::try_from(raw).unwrap();
        assert_eq!(claims.repository_id.0, 123);
        assert_eq!(claims.provenance.workflow_path, ".github/workflows/publish.yml");
        assert_eq!(claims.expires_at.timestamp(), 1797113164);
    }
}
