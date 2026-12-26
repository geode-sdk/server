use maud::{Markup, html};

use crate::email::partials;

pub fn verify(username: &str, endpoint: &str) -> Markup {
    html! {
        (partials::salute())
        p {
            "Your Geode developer account, " (username) ", is almost ready. All you need to do is verify it."
        }
        p {
            "If you didn't request this, you can safely ignore this email. No account will be created."
        }
        p {
            "Visit "
            a href=(endpoint) { (endpoint) }
            " to confirm your email address and finish creating your account."
        }
        p {
            "This link expires in 30 minutes."
        }
        (partials::footer())
    }
}
