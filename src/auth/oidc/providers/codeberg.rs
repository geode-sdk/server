use chrono::{DateTime, Utc};
use reqwest::Client;
use serde::Deserialize;

use crate::{auth::oidc::{OidcError, claims::{OidcClaims, OwnerId, RepositoryId, WorkflowRef, parse_id}, providers::{ForgeKind, ForgeProvider, ForgeResolveError, ResolveBoxFuture, ResolvedRepository}}, types::models::trusted_publisher::ModVersionProvenance};

#[derive(Deserialize)]
struct ForgejoOwnerData {
    id: i64,
}

#[derive(Deserialize)]
struct ForgejoRepositoryData {
    id: i64,
    full_name: String,
    owner: ForgejoOwnerData,
}

#[derive(Deserialize)]
struct ForgejoOidcClaims {
    pub iss: String,
    pub repository: String,
    pub repository_id: String,
    pub repository_owner_id: String,
    pub workflow_ref: String,
    pub event_name: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub sha: String,
    pub run_id: String,
    pub run_number: String,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub exp: DateTime<Utc>,
}

pub struct CodebergOidcProvider {
    http_client: Client,
    token: Option<String>,
}

impl CodebergOidcProvider {
    pub fn new(
        http_client: Client,
        token: Option<String>,
    ) -> Self {
        CodebergOidcProvider {
            http_client,
            token,
        }
    }
}

impl ForgeProvider for CodebergOidcProvider {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Codeberg
    }

    fn name(&self) -> &str {
        "codeberg"
    }

    fn display_name(&self) -> &str {
        "Codeberg"
    }

    fn workflow_dir(&self) -> &str {
        ".forgejo"
    }

    fn supports_environments(&self) -> bool {
        false
    }

    fn issuer(&self) -> &str {
        "https://codeberg.org/api/actions"
    }

    fn jwks_url(&self) -> &str {
        "https://codeberg.org/api/actions/.well-known/keys"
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
                .get(format!("https://codeberg.org/api/v1/repos/{owner}/{repo}"))
                .header("Accept", "application/json")
                .header("User-Agent", "geode_index");

            if let Some(token) = &self.token {
                req = req.bearer_auth(token);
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
                        "Failed to fetch repository from Codeberg: {s}"
                    )));
                }
            };
            
            let forgejo_repository = res.json::<ForgejoRepositoryData>().await.map_err(|_| {
                ForgeResolveError::InternalError("Invalid repository format".into())
            })?;

            Ok(ResolvedRepository {
                repository: RepositoryId(forgejo_repository.id),
                owner: OwnerId(forgejo_repository.owner.id),
                full_name: forgejo_repository.full_name,
            })
        })
    }

    fn valid_events(&self) -> &[&str] {
        &[
            "push",
            "release",
            "workflow_dispatch",
            "schedule",
        ]
    }

    fn parse_claims(&self, raw: serde_json::Value) -> Result<OidcClaims, OidcError> {
        serde_json::from_value::<ForgejoOidcClaims>(raw)
            .map_err(|e| OidcError::InvalidPayload(e.to_string()))?
            .try_into()
    }
}

impl TryFrom<ForgejoOidcClaims> for OidcClaims {
    type Error = OidcError;
    fn try_from(value: ForgejoOidcClaims) -> Result<Self, Self::Error> {
        let workflow = WorkflowRef::parse(&value.workflow_ref, ".forgejo")?;

        Ok(Self {
            provider: ForgeKind::Codeberg,
            issuer: value.iss,
            repository_id: RepositoryId(parse_id("repository_id", &value.repository_id)?),
            repository_owner_id: OwnerId(parse_id(
                "repository_owner_id",
                &value.repository_owner_id,
            )?),
            provenance: ModVersionProvenance {
                repository: workflow.repository,
                workflow_path: workflow.path,
                provider: ForgeKind::Codeberg,
                git_ref: value.git_ref.clone(),
                commit_sha: value.sha,
                run_id: value.run_id,
                run_url: format!(
                    "https://codeberg.org/{}/actions/runs/{}",
                    value.repository, value.run_number,
                ),
            },
            jti: "".to_owned(), // Forgejo doesn't support JTIs
            expires_at: value.exp,
            repository: value.repository,
            git_ref: value.git_ref,
            event: value.event_name,
            environment: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codeberg_claims() {
        let json = r#"{
            "repository": "owner/repo", "iss": "https://codeberg.org/api/actions",
            "repository_id": "123", "repository_owner_id": "456",
            "workflow_ref": "owner/repo/.forgejo/workflows/publish.yml@refs/tags/v1.0.0",
            "event_name": "release", "ref": "refs/tags/v1.0.0",
            "sha": "deadbeef", "run_id": "789", "run_number": "1", "exp": 1797295610
        }"#;
        let raw: ForgejoOidcClaims = serde_json::from_str(json).unwrap();
        let claims = OidcClaims::try_from(raw).unwrap();
        assert_eq!(claims.repository_id.0, 123);
        assert_eq!(claims.provenance.workflow_path, ".forgejo/workflows/publish.yml");
        assert_eq!(claims.expires_at.timestamp(), 1797295610);
    }
}
