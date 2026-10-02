//! Parses ntfy JSON lines into classified events.

use serde_json::Value;

#[derive(Debug, PartialEq)]
pub enum Line {
    Trigger { id: String },
    Message { id: String },
    Open { time: i64 },
    Keepalive { time: i64 },
    Other,
}

/// Classifies one ntfy JSON line against the configured trigger phrase.
pub fn classify(line: &str, trigger: &str) -> Line {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Line::Other;
    };
    let id = || {
        value
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };

    match value.get("event").and_then(Value::as_str) {
        Some("message") => {
            let message = value.get("message").and_then(Value::as_str).unwrap_or("");
            if message.trim() == trigger.trim() {
                Line::Trigger { id: id() }
            } else {
                Line::Message { id: id() }
            }
        }
        Some("open") => match value.get("time").and_then(Value::as_i64) {
            Some(time) => Line::Open { time },
            None => Line::Other,
        },
        Some("keepalive") => match value.get("time").and_then(Value::as_i64) {
            Some(time) => Line::Keepalive { time },
            None => Line::Other,
        },
        _ => Line::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIGGER: &str = "switch home";

    #[test]
    fn trigger_matches() {
        let line = r#"{"id":"a1","event":"message","message":"switch home"}"#;
        assert_eq!(
            classify(line, TRIGGER),
            Line::Trigger {
                id: "a1".to_string()
            }
        );
    }

    #[test]
    fn trigger_trims_whitespace() {
        let line = "{\"id\":\"a1\",\"event\":\"message\",\"message\":\"  switch home\\n\"}";
        assert_eq!(
            classify(line, TRIGGER),
            Line::Trigger {
                id: "a1".to_string()
            }
        );
    }

    #[test]
    fn configured_trigger_with_trailing_space_still_matches() {
        let line = r#"{"id":"a1","event":"message","message":"switch home"}"#;
        assert_eq!(
            classify(line, "switch home "),
            Line::Trigger {
                id: "a1".to_string()
            }
        );
    }

    #[test]
    fn near_match_is_message() {
        let line1 = r#"{"id":"a1","event":"message","message":"switch home now"}"#;
        assert_eq!(
            classify(line1, TRIGGER),
            Line::Message {
                id: "a1".to_string()
            }
        );

        let line2 = r#"{"id":"a2","event":"message","message":"Switch Home"}"#;
        assert_eq!(
            classify(line2, TRIGGER),
            Line::Message {
                id: "a2".to_string()
            }
        );
    }

    #[test]
    fn open_event_gives_time() {
        let line = r#"{"id":"x","time":1790000000,"event":"open"}"#;
        assert_eq!(classify(line, TRIGGER), Line::Open { time: 1790000000 });
    }

    #[test]
    fn keepalive_event_gives_time() {
        let line = r#"{"id":"x","time":1790000000,"event":"keepalive"}"#;
        assert_eq!(
            classify(line, TRIGGER),
            Line::Keepalive { time: 1790000000 }
        );
    }

    #[test]
    fn bad_json_is_other() {
        assert_eq!(classify("not json", TRIGGER), Line::Other);
        assert_eq!(classify("", TRIGGER), Line::Other);
    }
}
