use chrono::{DateTime, Utc};
use reqwest::Client;
use serde::Deserialize;

use crate::{auth::oidc::{OidcError, claims::{OidcClaims, OwnerId, RepositoryId, WorkflowRef, parse_id}, providers::{ForgeKind, ForgeProvider, ForgeResolveError, ResolveBoxFuture, ResolvedRepository}}, types::models::trusted_publisher::ModVersionProvenance};

#[derive(Deserialize)]
struct GithubOwnerData {
    id: i64,
}

#[derive(Deserialize)]
struct GithubRepositoryData {
    id: i64,
    full_name: String,
    owner: GithubOwnerData,
}

#[derive(Deserialize)]
struct GithubOidcClaims {
    pub iss: String,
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
    pub run_attempt: String,
    pub environment: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub exp: DateTime<Utc>,
}

pub struct GithubOidcProvider {
    http_client: Client,
    client_id: Option<String>,
    client_secret: Option<String>,
}

impl GithubOidcProvider {
    pub fn new(
        http_client: Client,
        client_id: Option<String>,
        client_secret: Option<String>,
    ) -> Self {
        GithubOidcProvider {
            http_client,
            client_id,
            client_secret,
        }
    }
}

impl ForgeProvider for GithubOidcProvider {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    fn name(&self) -> &str {
        "github"
    }

    fn display_name(&self) -> &str {
        "GitHub"
    }

    fn workflow_dir(&self) -> &str {
        ".github"
    }

    fn supports_environments(&self) -> bool {
        true
    }
    
    fn issuer(&self) -> &str {
        "https://token.actions.githubusercontent.com"
    }

    fn jwks_url(&self) -> &str {
        "https://token.actions.githubusercontent.com/.well-known/jwks"
    }
    
    fn resolve_repository<'a>(&'a self, repository: &'a str) -> ResolveBoxFuture<'a> {
        Box::pin(async move {
            let mut parts = repository.split('/');
            let owner = parts.next().unwrap_or("");
            let repo = parts.next().unwrap_or("");

            if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
                return Err(ForgeResolveError::InvalidFormat(
                    repository.to_owned(),
                ));
            }

            let mut req = self
                .http_client
                .get(format!("https://api.github.com/repos/{owner}/{repo}"))
                .header("Accept", "application/json")
                .header("User-Agent", "geode_index");

            if let (Some(client_id), Some(client_secret)) = (&self.client_id, &self.client_secret) {
                req = req.basic_auth(client_id, Some(client_secret));
            }

            let res = req.send().await?;

            match res.status() {
                s if s.is_success() => {}
                reqwest::StatusCode::NOT_FOUND => {
                    return Err(ForgeResolveError::NotFound(
                        repository.to_owned(),
                    ));
                }
                s => {
                    return Err(ForgeResolveError::InternalError(format!(
                        "Failed to fetch repository from GitHub: {s}"
                    )));
                }
            };
            
            let github_repository = res.json::<GithubRepositoryData>().await.map_err(|_| {
                ForgeResolveError::InternalError("Invalid repository format".into())
            })?;

            Ok(ResolvedRepository {
                repository: RepositoryId(github_repository.id),
                owner: OwnerId(github_repository.owner.id),
                full_name: github_repository.full_name,
            })
        })
    }
    
    fn valid_events(&self) ->  &[&str] {
        &[
            "push",
            "release",
            "workflow_dispatch",
            "schedule",
            "repository_dispatch",
        ]
    }

    fn parse_claims(&self, raw: serde_json::Value) -> Result<OidcClaims, OidcError> {
        serde_json::from_value::<GithubOidcClaims>(raw)
            .map_err(|e| OidcError::InvalidPayload(e.to_string()))?
            .try_into()
    }
}

impl TryFrom<GithubOidcClaims> for OidcClaims {
    type Error = OidcError;
    fn try_from(value: GithubOidcClaims) -> Result<Self, Self::Error> {
        let workflow = WorkflowRef::parse(&value.job_workflow_ref, ".github")?;
        
        Ok(Self {
            provider: ForgeKind::GitHub,
            issuer: value.iss,
            repository_id: RepositoryId(parse_id("repository_id", &value.repository_id)?),
            repository_owner_id: OwnerId(parse_id(
                "repository_owner_id",
                &value.repository_owner_id,
            )?),
            provenance: ModVersionProvenance {
                repository: workflow.repository,
                workflow_path: workflow.path,
                provider: ForgeKind::GitHub,
                git_ref: value.git_ref.clone(),
                commit_sha: value.sha,
                run_url: format!(
                    "https://github.com/{}/actions/runs/{}/attempts/{}",
                    value.repository, value.run_id, value.run_attempt,
                ),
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
            "jti": "abc", "repository": "owner/repo", "iss": "https://token.actions.githubusercontent.com",
            "repository_id": "123", "repository_owner_id": "456",
            "job_workflow_ref": "owner/repo/.github/workflows/publish.yml@refs/tags/v1.0.0",
            "event_name": "release", "ref": "refs/tags/v1.0.0",
            "sha": "deadbeef", "run_id": "789", "run_attempt": "1", "exp": 1797113164
        }"#;
        let raw: GithubOidcClaims = serde_json::from_str(json).unwrap();
        let claims = OidcClaims::try_from(raw).unwrap();
        assert_eq!(claims.repository_id.0, 123);
        assert_eq!(claims.provenance.workflow_path, ".github/workflows/publish.yml");
        assert_eq!(claims.expires_at.timestamp(), 1797113164);
    }
}
