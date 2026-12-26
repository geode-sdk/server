use crate::database::repository::{
    auth_tokens, email_change_requests, email_setup_requests, github_link_requests,
    github_login_attempts, mfa_login_challenges, password_reset_requests, refresh_tokens,
    registration_requests, totp, trusted_publishers,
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
    mfa_login_challenges::cleanup(conn).await?;
    totp::cleanup(conn).await?;
    trusted_publishers::cleanup_publish_tokens(conn).await?;
    trusted_publishers::cleanup_oidc_jtis(conn).await?;

    Ok(())
}
