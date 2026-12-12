use sqlx::PgConnection;

use crate::{database::DatabaseError, types::models::trusted_publisher::ModVersionProvenance};

pub async fn get(
    version_id: i32,
    conn: &mut PgConnection
) -> Result<Option<ModVersionProvenance>, DatabaseError> {
    sqlx::query_as!(
        ModVersionProvenance,
        "SELECT
            repository, workflow_path,
            git_ref, commit_sha, run_id
        FROM mod_version_provenance
        WHERE mod_version_id = $1",
        version_id
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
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
                (mod_version_id, publisher_id, repository,
                workflow_path, git_ref, commit_sha, run_id)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING repository, workflow_path, git_ref, commit_sha, run_id",
            version_id,
            pid,
            provenance.repository,
            provenance.workflow_path,
            provenance.git_ref,
            provenance.commit_sha,
            provenance.run_id,
        )
        .fetch_one(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?);
    }

    Ok(provenance_res)
}