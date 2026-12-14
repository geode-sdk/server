use maud::{Markup, html};

use crate::email::partials;

pub fn enabled(username: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "Two-factor authentication was enabled for your Geode SDK developer account " (username) "."
        }
        p {
            "If you didn't do this, please contact an index admin immediately."
        }
        (partials::footer())
    }
}

pub fn disabled(username: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "Two-factor authentication was disabled for your Geode SDK developer account " (username) "."
        }
        p {
            "If you didn't do this, please contact an index admin immediately."
        }
        (partials::footer())
    }
}

pub fn recovery_codes_regenerated(username: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "New two-factor recovery codes were generated for your Geode SDK developer account " (username) ". Your previous recovery codes no longer work."
        }
        p {
            "If you didn't do this, please contact an index admin immediately."
        }
        (partials::footer())
    }
}
