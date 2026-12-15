use std::sync::Arc;
use jsonwebtoken::{Algorithm, Validation};
use reqwest::Client;
use serde::Deserialize;

use crate::{
    auth::oidc::{
        OidcError, claims::OidcClaims, providers::{ForgeKind, ForgeProvider, ForgeResolveError, ResolvedRepository, normalize_workflow_path}, registry::ForgeRegistry,
    }, http::error::ApiError, types::models::trusted_publisher::TrustedPublisher,
};

#[derive(Debug, Deserialize)]
struct UnverifiedClaims {
    iss: String,
}

#[derive(Clone)]
pub struct OidcVerifier {
    oidc_audience: String,
    registry: ForgeRegistry,
}

impl OidcVerifier {
    pub fn new(oidc_audience: String, providers: Vec<Arc<dyn ForgeProvider>>, http_client: Client) -> Self {
        OidcVerifier {
            oidc_audience,
            registry: ForgeRegistry::new(http_client.clone(), providers),
        }
    }

    pub async fn verify(&self, token: String) -> Result<OidcClaims, OidcError> {
        let decoded = jsonwebtoken::decode_header(&token)?;
        let kid = decoded.kid.ok_or_else(|| OidcError::MissingKeyId)?;
        
        let insecure_claims = jsonwebtoken::dangerous::insecure_decode_claims::<UnverifiedClaims>(token.clone())?;
        let issuer = self.registry
            .lookup(&insecure_claims.iss)
            .ok_or(OidcError::InvalidIssuer)?;
        
        let cache = &issuer.1;
        let key = cache.get_key(kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[issuer.0.issuer()]);
        validation.set_audience(&[self.oidc_audience.to_owned()]);
        validation.set_required_spec_claims(&["exp", "iat", "nbf", "iss", "aud"]);
        validation.validate_nbf = true;
        validation.leeway = 30;

        let claims = jsonwebtoken::decode::<serde_json::Value>(token.clone(), &key, &validation)?;

        let mut claims = issuer.0.parse_claims(claims.claims)?;
        // OIDC provider doesn't provide JTI
        if claims.jti.is_empty() {
            claims.jti = sha256::digest(token.as_str());
        }

        Ok(claims)
    }

    pub fn check(&self, p: &TrustedPublisher, c: &OidcClaims) -> Result<(), &'static str> {
        if c.provider != p.provider {
            return Err("provider");
        }
        if c.repository_id.0 != p.repository_id {
            return Err("repository_id");
        }
        if c.repository_owner_id.0 != p.repository_owner_id {
            return Err("owner_id");
        }
        let provenance = &c.provenance;
        if !provenance.repository.eq_ignore_ascii_case(&c.repository) {
            return Err("cross-repo workflow");
        }
        if provenance.workflow_path != p.workflow_path {
            return Err("workflow_path");
        }
        if !p.allowed_events.contains(&c.event) {
            return Err("event");
        }
        if let Some(env) = &p.environment {
            if !c
                .environment
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(env))
            {
                return Err("environment");
            }
        }
        if let Some(patterns) = &p.allowed_ref_patterns {
            let ok = patterns.iter().any(|pat| match pat.strip_suffix('*') {
                Some(prefix) => c.git_ref.starts_with(prefix),
                None => c.git_ref == *pat,
            });
            if !ok {
                return Err("ref");
            }
        }

        Ok(())
    }

    pub async fn resolve_repository(
        &self,
        repository: &str,
        provider: ForgeKind,
    ) -> Result<ResolvedRepository, ForgeResolveError> {
        self.registry
            .lookup_kind(provider)
            .ok_or(ForgeResolveError::UnknownIssuer)?
            .0
            .resolve_repository(repository)
            .await
    }

    pub fn resolve_workflow_path(
        &self,
        path: &str,
        provider: ForgeKind,
    ) -> Option<String> {
        let provider = &self.registry
            .lookup_kind(provider)?
            .0;

        normalize_workflow_path(path, provider.workflow_dir())
    }

    pub fn invalid_events<'a>(
        &self,
        allowed_events: &'a [String],
        provider: ForgeKind,
    ) -> Result<Vec<&'a str>, ApiError> {
        let events = self.registry
            .lookup_kind(provider)
            .ok_or(ApiError::BadRequest("OIDC provider not found".to_owned()))?
            .0
            .valid_events();

        Ok(allowed_events
            .iter()
            .map(String::as_str)
            .filter(|e| !events.contains(e))
            .collect())
    }

    pub fn registry(&self) -> &ForgeRegistry {
        &self.registry
    }
}
