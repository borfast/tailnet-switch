//! The reply texts posted after a trigger.

use crate::switcher::Outcome;

const SWITCHED: &str = "switched to home";
const ALREADY_HOME: &str = "already on home";
const FAILED_PREFIX: &str = "failed: ";
const STARTED_SUFFIX: &str = ", Tailscale started";

/// The reply text for a switch result.
pub fn text(result: &Result<Outcome, String>) -> String {
    match result {
        Ok(o) => {
            let base = if o.switched { SWITCHED } else { ALREADY_HOME };
            let suffix = if o.started { STARTED_SUFFIX } else { "" };
            format!("{base}{suffix}")
        }
        Err(reason) => format!("{FAILED_PREFIX}{reason}"),
    }
}

/// True if `s` could be one of our own replies.
pub fn is_reply(s: &str) -> bool {
    s.starts_with(SWITCHED)
        || s.starts_with(ALREADY_HOME)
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
        assert_eq!(text(&outcome(true, false)), "switched to home");
        assert_eq!(text(&outcome(false, false)), "already on home");
        assert_eq!(
            text(&outcome(true, true)),
            "switched to home, Tailscale started"
        );
        assert_eq!(
            text(&outcome(false, true)),
            "already on home, Tailscale started"
        );
        assert_eq!(text(&Err("boom".to_string())), "failed: boom");
    }

    #[test]
    fn every_text_is_a_reply() {
        for r in [
            outcome(true, false),
            outcome(false, false),
            outcome(true, true),
            outcome(false, true),
            Err("boom".to_string()),
        ] {
            assert!(is_reply(&text(&r)), "{}", text(&r));
        }
        assert!(!is_reply("switch home"));
    }
}
