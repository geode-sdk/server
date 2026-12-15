use crate::{auth::oidc::providers::ForgeKind, types::serde::chrono_dt_secs};
use serde::Serialize;
use sqlx::types::chrono::{DateTime, Utc};
use utoipa::ToSchema;

#[derive(Serialize, Debug, Clone, sqlx::FromRow, ToSchema)]
pub struct TrustedPublisher {
    pub id: i32,
    pub mod_id: String,
    pub repository_id: i64,
    pub repository_owner_id: i64,
    pub repository_name: String,
    pub workflow_path: String,
    pub provider: ForgeKind,
    pub environment: Option<String>,
    pub allowed_events: Vec<String>,
    pub allowed_ref_patterns: Option<Vec<String>>,
    pub created_by: i32,
    pub created_by_display_name: String,
    #[serde(with = "chrono_dt_secs")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono_dt_secs::option")]
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, Debug, Clone, sqlx::FromRow, ToSchema)]
pub struct PublishToken {
    pub token_hash: String,
    pub publisher_id: i32,
    #[serde(flatten)]
    pub provenance: ModVersionProvenance,
    #[serde(with = "chrono_dt_secs")]
    pub expires_at: DateTime<Utc>,
}

#[derive(Serialize, Debug, Clone, sqlx::FromRow, ToSchema)]
pub struct ModVersionProvenance {
    pub repository: String,
    pub workflow_path: String,
    pub provider: ForgeKind,
    pub git_ref: String,
    pub commit_sha: String,
    pub run_id: String,
    pub run_url: String,
}
