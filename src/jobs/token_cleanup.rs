use crate::database::repository::{
    auth_tokens, email_change_requests, email_setup_requests, github_link_requests, github_login_attempts,
    password_reset_requests, refresh_tokens, registration_requests,
};
use sqlx::PgConnection;

pub async fn token_cleanup(conn: &mut PgConnection) -> anyhow::Result<()> {
    auth_tokens::cleanup(conn).await?;
    refresh_tokens::cleanup(conn).await?;
    email_setup_requests::cleanup(conn).await?;
    email_change_requests::cleanup(conn).await?;
    password_reset_requests::cleanup(conn).await?;
    github_login_attempts::cleanup(conn).await?;
    registration_requests::cleanup(conn).await?;
    github_link_requests::cleanup(conn).await?;

    Ok(())
}
