//! The reply texts posted after a trigger.

use crate::switcher::Outcome;

const SWITCHED: &str = "switched to home";
const ALREADY_HOME: &str = "already on home";
const FAILED_PREFIX: &str = "failed: ";

/// The reply text for a switch result.
pub fn text(result: &Result<Outcome, String>) -> String {
    match result {
        Ok(Outcome::Switched) => SWITCHED.to_string(),
        Ok(Outcome::AlreadyHome) => ALREADY_HOME.to_string(),
        Err(reason) => format!("{FAILED_PREFIX}{reason}"),
    }
}

/// True if `s` could be one of our own replies.
pub fn is_reply(s: &str) -> bool {
    s == SWITCHED || s == ALREADY_HOME || s.starts_with(FAILED_PREFIX.trim_end())
}
