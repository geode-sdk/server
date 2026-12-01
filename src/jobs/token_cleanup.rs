use crate::database::repository::{
    auth_tokens, email_change_requests, email_setup_requests, password_reset_requests,
    refresh_tokens,
};
use sqlx::PgConnection;

pub async fn token_cleanup(conn: &mut PgConnection) -> anyhow::Result<()> {
    auth_tokens::cleanup(conn).await?;
    refresh_tokens::cleanup(conn).await?;
    email_setup_requests::cleanup(conn).await?;
    email_change_requests::cleanup(conn).await?;
    password_reset_requests::cleanup(conn).await?;

    Ok(())
}
