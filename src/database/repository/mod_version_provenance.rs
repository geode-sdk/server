use std::collections::HashMap;

use sqlx::PgConnection;

use crate::{auth::oidc::providers::ForgeKind, database::DatabaseError, types::models::trusted_publisher::ModVersionProvenance};

pub async fn get(
    version_id: i32,
    conn: &mut PgConnection
) -> Result<Option<ModVersionProvenance>, DatabaseError> {
    sqlx::query_as!(
        ModVersionProvenance,
        "SELECT
            repository, workflow_path, provider as \"provider: _\",
            git_ref, commit_sha, run_id, run_url
        FROM mod_version_provenance
        WHERE mod_version_id = $1",
        version_id
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn get_for_versions(
    version_ids: &[i32],
    conn: &mut PgConnection,
) -> Result<HashMap<i32, ModVersionProvenance>, DatabaseError> {
    let rows = sqlx::query!(
        "SELECT mod_version_id, repository, workflow_path,
            provider as \"provider: ForgeKind\", git_ref, commit_sha, run_id, run_url
        FROM mod_version_provenance
        WHERE mod_version_id = ANY($1)",
        version_ids
    )
    .fetch_all(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.mod_version_id,
                ModVersionProvenance {
                    repository: r.repository,
                    workflow_path: r.workflow_path,
                    provider: r.provider,
                    git_ref: r.git_ref,
                    commit_sha: r.commit_sha,
                    run_id: r.run_id,
                    run_url: r.run_url,
                },
            )
        })
        .collect())
}

pub async fn set(
    version_id: i32,
    provenance: Option<(i32, &ModVersionProvenance)>,
    conn: &mut PgConnection
) -> Result<Option<ModVersionProvenance>, DatabaseError> {
    sqlx::query!(
        "DELETE FROM mod_version_provenance
        WHERE mod_version_id = $1",
        version_id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    let mut provenance_res = None;

    if let Some((pid, provenance)) = provenance {
        provenance_res = Some(sqlx::query_as!(
            ModVersionProvenance,
            "INSERT INTO mod_version_provenance
                (mod_version_id, publisher_id, repository, workflow_path,
                provider, git_ref, commit_sha, run_id, run_url)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            RETURNING repository, workflow_path, provider as \"provider: _\",
                git_ref, commit_sha, run_id, run_url",
            version_id,
            pid,
            provenance.repository,
            provenance.workflow_path,
            provenance.provider as ForgeKind,
            provenance.git_ref,
            provenance.commit_sha,
            provenance.run_id,
            provenance.run_url,
        )
        .fetch_one(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?);
    }

    Ok(provenance_res)
}