use maud::{Markup, html};

use crate::email::partials;

pub fn linked(username: &str, github_username: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "The GitHub account " (github_username) " was linked to your Geode SDK developer account " (username) ". You can now log in with it."
        }
        p {
            "If you didn't do this, please contact an index admin immediately."
        }
        (partials::footer())
    }
}

pub fn unlinked(username: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "Your GitHub account was unlinked from your Geode SDK developer account " (username) ". You can still log in using your email address and password."
        }
        p {
            "Logging in with that GitHub account again will create a new, separate developer account."
        }
        p {
            "If you didn't do this, please contact an index admin immediately."
        }
        (partials::footer())
    }
}
