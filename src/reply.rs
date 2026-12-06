//! The reply texts posted after a trigger.

use crate::switcher::Outcome;

const SWITCHED_PREFIX: &str = "switched to ";
const ALREADY_PREFIX: &str = "already on ";
const FAILED_PREFIX: &str = "failed: ";
const STARTED_SUFFIX: &str = ", Tailscale started";

/// The reply text for a switch to the target `name`.
pub fn text(name: &str, result: &Result<Outcome, String>) -> String {
    match result {
        Ok(o) => {
            let base = if o.switched {
                SWITCHED_PREFIX
            } else {
                ALREADY_PREFIX
            };
            let suffix = if o.started { STARTED_SUFFIX } else { "" };
            format!("{base}{name}{suffix}")
        }
        Err(reason) => format!("{FAILED_PREFIX}{reason}"),
    }
}

/// True if `s` could be one of our own replies.
pub fn is_reply(s: &str) -> bool {
    s.starts_with(SWITCHED_PREFIX)
        || s.starts_with(ALREADY_PREFIX)
        || s.starts_with(FAILED_PREFIX.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(switched: bool, started: bool) -> Result<Outcome, String> {
        Ok(Outcome { switched, started })
    }

    #[test]
    fn texts() {
        assert_eq!(text("work", &outcome(true, false)), "switched to work");
        assert_eq!(text("work", &outcome(false, false)), "already on work");
        assert_eq!(
            text("work", &outcome(true, true)),
            "switched to work, Tailscale started"
        );
        assert_eq!(
            text("work", &outcome(false, true)),
            "already on work, Tailscale started"
        );
        assert_eq!(text("work", &Err("boom".to_string())), "failed: boom");
    }

    #[test]
    fn every_text_is_a_reply() {
        for name in ["home", "work"] {
            for r in [
                outcome(true, false),
                outcome(false, false),
                outcome(true, true),
                outcome(false, true),
                Err("boom".to_string()),
            ] {
                assert!(is_reply(&text(name, &r)), "{}", text(name, &r));
            }
        }
        assert!(!is_reply("switch home"));
    }

    #[test]
    fn is_reply_prefixes() {
        assert!(is_reply("switched to lab"));
        assert!(is_reply("already on lab"));
        assert!(is_reply("failed:x"));
        assert!(!is_reply("switch work"));
        assert!(!is_reply("switched"));
    }
}
