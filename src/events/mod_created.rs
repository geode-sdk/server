use crate::types::models::developer::Developer;
use crate::webhook::discord::{DiscordMessage, DiscordWebhook};

pub struct NewUnverifiedModVersionCreated {
    pub id: String,
    pub name: String,
    pub version: String,
    pub owner: Developer,
}

pub struct NewModAcceptedEvent {
    pub id: String,
    pub name: String,
    pub version: String,
    pub owner: Developer,
    pub verified_by: Developer,
    pub base_url: String,
}

pub enum NewModVersionVerification {
    VerifiedDev,
    Admin(Developer),
}

pub struct NewModVersionAcceptedEvent {
    pub id: String,
    pub name: String,
    pub version: String,
    pub owner: Developer,
    pub verified: NewModVersionVerification,
    pub base_url: String,
}

impl DiscordWebhook for NewModAcceptedEvent {
    fn to_discord_webhook(&self) -> DiscordMessage {
        DiscordMessage::new().embed(
            &format!("✅ New mod: {} {}", self.name, self.version),
            Some(&format!("https://geode-sdk.org/mods/{}\n\nOwned by [{}](https://geode-sdk.org/developers/{})\nAccepted by [{}](https://geode-sdk.org/developers/{})",
                          self.id, self.owner.display_name, self.owner.username, self.verified_by.display_name, self.verified_by.username)),
            Some(&format!("{}/v1/mods/{}/logo", self.base_url, self.id)),
        )
    }
}

impl DiscordWebhook for NewModVersionAcceptedEvent {
    fn to_discord_webhook(&self) -> DiscordMessage {
        let accepted_msg = match &self.verified {
            NewModVersionVerification::VerifiedDev => String::from("Developer is verified"),
            NewModVersionVerification::Admin(admin) => format!(
                "Accepted by [{}](https://geode-sdk.org/developers/{})",
                admin.display_name, admin.username
            ),
        };

        DiscordMessage::new().embed(
            &format!("⬆️ Updated {} to {}", self.name, self.version),
            Some(&format!(
                "https://geode-sdk.org/mods/{}\n\nOwned by [{}](https://geode-sdk.org/developers/{})\n{}",
                self.id, self.owner.display_name, self.owner.username, accepted_msg
            )),
            Some(&format!(
                "{}/v1/mods/{}/logo?version={}",
                self.base_url, self.id, self.version
            )),
        )
    }
}

impl DiscordWebhook for NewUnverifiedModVersionCreated {
    fn to_discord_webhook(&self) -> DiscordMessage {
        DiscordMessage::new().embed(
            &format!("✅ New mod version pending: {} {}", self.name, self.version),
            Some(&format!(
                "https://geode-sdk.org/mods/{}?version={}\n\nOwned by [{}](https://geode-sdk.org/developers/{})",
                self.id, self.version, self.owner.display_name, self.owner.username
            )),
            None,
        )
    }
}
