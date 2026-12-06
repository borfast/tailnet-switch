//! Parses ntfy JSON lines into classified events.

use serde_json::Value;

use crate::config::Target;

#[derive(Debug, PartialEq)]
pub enum Line {
    /// `target` is the index of the matched target.
    Trigger {
        id: String,
        target: usize,
    },
    Message {
        id: String,
    },
    Open {
        time: i64,
    },
    Keepalive {
        time: i64,
    },
    Other,
}

/// Classifies one ntfy JSON line against the targets' trigger phrases.
pub fn classify(line: &str, targets: &[Target]) -> Line {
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
            match targets
                .iter()
                .position(|t| t.trigger.trim() == message.trim())
            {
                Some(target) => Line::Trigger { id: id(), target },
                None => Line::Message { id: id() },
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

    fn targets() -> Vec<Target> {
        vec![
            Target {
                name: "home".to_string(),
                account: "me@home".to_string(),
                trigger: "switch home".to_string(),
            },
            Target {
                name: "work".to_string(),
                account: "me@work".to_string(),
                trigger: "go work".to_string(),
            },
        ]
    }

    #[test]
    fn trigger_matches() {
        let line = r#"{"id":"a1","event":"message","message":"switch home"}"#;
        assert_eq!(
            classify(line, &targets()),
            Line::Trigger {
                id: "a1".to_string(),
                target: 0
            }
        );
    }

    #[test]
    fn trigger_trims_whitespace() {
        let line = "{\"id\":\"a1\",\"event\":\"message\",\"message\":\"  switch home\\n\"}";
        assert_eq!(
            classify(line, &targets()),
            Line::Trigger {
                id: "a1".to_string(),
                target: 0
            }
        );
    }

    #[test]
    fn second_target_matches() {
        let line = r#"{"id":"b2","event":"message","message":"go work"}"#;
        assert_eq!(
            classify(line, &targets()),
            Line::Trigger {
                id: "b2".to_string(),
                target: 1
            }
        );
    }

    #[test]
    fn near_match_is_message() {
        let line1 = r#"{"id":"a1","event":"message","message":"switch home now"}"#;
        assert_eq!(
            classify(line1, &targets()),
            Line::Message {
                id: "a1".to_string()
            }
        );

        let line2 = r#"{"id":"a2","event":"message","message":"Switch Home"}"#;
        assert_eq!(
            classify(line2, &targets()),
            Line::Message {
                id: "a2".to_string()
            }
        );
    }

    #[test]
    fn open_event_gives_time() {
        let line = r#"{"id":"x","time":1790000000,"event":"open"}"#;
        assert_eq!(classify(line, &targets()), Line::Open { time: 1790000000 });
    }

    #[test]
    fn keepalive_event_gives_time() {
        let line = r#"{"id":"x","time":1790000000,"event":"keepalive"}"#;
        assert_eq!(
            classify(line, &targets()),
            Line::Keepalive { time: 1790000000 }
        );
    }

    #[test]
    fn bad_json_is_other() {
        assert_eq!(classify("not json", &targets()), Line::Other);
        assert_eq!(classify("", &targets()), Line::Other);
    }
}
