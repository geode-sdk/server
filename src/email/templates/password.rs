use maud::{Markup, html};

use crate::email::partials;

pub fn reset_request(username: &str, endpoint: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "Someone (hopefully you) requested a password reset for the Geode SDK developer account " (username) "."
        }
        p {
            "If you didn't request this, you can safely ignore this email. Your password will not change."
        }
        p {
            "Visit "
            a href=(endpoint) { (endpoint) }
            " to choose a new password."
        }
        p {
            "This link expires in 30 minutes."
        }
        (partials::footer())
    }
}

pub fn changed(username: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "The password for your Geode SDK developer account " (username) " was changed, and you were logged out everywhere."
        }
        p {
            "If you didn't do this, please contact an index admin immediately."
        }
        (partials::footer())
    }
}
