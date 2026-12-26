use crate::database::repository::developers;
use sqlx::PgConnection;

pub async fn logout_user(username: &str, conn: &mut PgConnection) -> anyhow::Result<()> {
    let dev = developers::get_one_by_username(username, conn)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Developer {username} not found"))?;

    developers::revoke_sessions(dev.id, conn).await?;

    Ok(())
}
