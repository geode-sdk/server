use utoipa::OpenApi;

use crate::http::endpoints;

/// Routes served under the `/v1` scope. Their paths are relative to it, like the actix macros.
#[derive(OpenApi)]
#[openapi(paths(
    endpoints::mods::index,
    endpoints::mods::get,
    endpoints::mods::create,
    endpoints::mods::update_mod,
    endpoints::mods::get_logo,
    endpoints::mods::get_mod_updates,
    endpoints::mod_versions::get_version_index,
    endpoints::mod_versions::get_one,
    endpoints::mod_versions::download_version,
    endpoints::mod_versions::create_version,
    endpoints::mod_versions::update_version,
    endpoints::mod_version_submissions::get_submission,
    endpoints::mod_version_submissions::update_submission,
    endpoints::mod_version_submissions::get_comments,
    endpoints::mod_version_submissions::create_comment,
    endpoints::mod_version_submissions::update_comment,
    endpoints::mod_version_submissions::delete_comment,
    endpoints::mod_version_submissions::get_attachments,
    endpoints::mod_version_submissions::upload_attachments,
    endpoints::mod_version_submissions::delete_attachment,
    endpoints::deprecations::index,
    endpoints::deprecations::store,
    endpoints::deprecations::update,
    endpoints::deprecations::delete,
    endpoints::deprecations::clear_all,
    endpoints::developers::developer_index,
    endpoints::developers::get_developer,
    endpoints::developers::add_developer_to_mod,
    endpoints::developers::remove_dev_from_mod,
    endpoints::developers::delete_token,
    endpoints::developers::delete_tokens,
    endpoints::developers::update_profile,
    endpoints::developers::get_own_mods,
    endpoints::developers::get_me,
    endpoints::developers::update_developer,
    endpoints::developers::setup_email,
    endpoints::developers::verify_email_setup,
    endpoints::developers::ban_developer,
    endpoints::developers::unban_developer,
    endpoints::developers::get_developer_ban,
    endpoints::email_change_requests::start_email_change,
    endpoints::email_change_requests::finalize_email_change,
    endpoints::auth::github::start_github_link,
    endpoints::auth::github::github_link_callback,
    endpoints::auth::github::unlink_github,
    endpoints::trusted_publishers::get_trusted_publishers,
    endpoints::trusted_publishers::add_trusted_publisher,
    endpoints::trusted_publishers::delete_trusted_publisher,
    endpoints::tags::index,
    endpoints::tags::detailed_index,
    endpoints::stats::get_stats,
    endpoints::loader::get_one,
    endpoints::loader::create_version,
    endpoints::loader::get_many,
    endpoints::auth::refresh_token,
    endpoints::auth::database::login,
    endpoints::auth::database::login_mfa,
    endpoints::auth::registration::register,
    endpoints::auth::registration::verify_registration,
    endpoints::passwords::forgot_password,
    endpoints::passwords::reset_password,
    endpoints::passwords::change_password,
    endpoints::totp::start_setup,
    endpoints::totp::confirm_setup,
    endpoints::totp::disable_totp,
    endpoints::totp::refresh_recovery_codes,
    endpoints::auth::github::start_github_login,
    endpoints::auth::github::start_github_web_login,
    endpoints::auth::github::github_web_callback,
    endpoints::auth::github::poll_github_login,
    endpoints::auth::oidc::exchange_oidc_token,
    endpoints::auth::oidc::get_oidc_providers,
))]
struct V1Api;

#[derive(OpenApi)]
#[openapi(
    paths(endpoints::health::health),
    nest((path = "/v1", api = V1Api)),
    tags(
        (name = "mods", description = "Mod management endpoints"),
        (name = "mod_versions", description = "Mod version management endpoints"),
        (name = "mod_version_submissions", description = "Mod version submission and review endpoints"),
        (name = "deprecations", description = "Mod deprecation management endpoints"),
        (name = "developers", description = "Developer management endpoints"),
        (name = "tags", description = "Tag management endpoints"),
        (name = "stats", description = "Statistics endpoints"),
        (name = "loader", description = "Geode loader version endpoints"),
        (name = "auth", description = "Authentication endpoints"),
        (name = "totp", description = "Two-factor authentication (TOTP) endpoints"),
        (name = "trusted_publishers", description = "Trusted publishing (GitHub Actions OIDC) configuration endpoints"),
        (name = "health", description = "Health check endpoint"),
    ),
    info(
        title = "Geode Index API",
        description = "API for the Geode mod index",
        contact(
            name = "Geode Team",
            url = "https://geode-sdk.org"
        )
    ),
    servers(
        (url = "https://api.geode-sdk.org", description = "Geode index")
    )
)]
pub struct ApiDoc;
