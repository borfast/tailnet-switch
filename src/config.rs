//! Loads and validates the tailnet-switch config file.

use serde::Deserialize;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: String,
    pub topic: String,
    #[serde(default)]
    pub reply_topic: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(rename = "target", default)]
    pub targets: Vec<Target>,
}

/// A Tailscale profile to switch to, and the message that triggers it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub name: String,
    pub account: String,
    /// Empty in the file means "not set"; `load` fills in the default.
    #[serde(default)]
    pub trigger: String,
}

/// The trigger used when a target does not set one: `switch <name>`.
pub fn default_trigger(name: &str) -> String {
    format!("switch {name}")
}

/// Checks a target list. `shared_topic` is true when replies go to the trigger topic.
pub fn validate_targets(targets: &[Target], shared_topic: bool) -> Result<(), String> {
    if targets.is_empty() {
        return Err("no [[target]] in the config".to_string());
    }
    for (i, t) in targets.iter().enumerate() {
        let name = t.name.trim();
        if name.is_empty() {
            return Err(format!("target {}: name is empty", i + 1));
        }
        if t.account.trim().is_empty() {
            return Err(format!("target {name}: account is empty"));
        }
        if shared_topic && crate::reply::is_reply(t.trigger.trim()) {
            return Err(format!(
                "target {name}: trigger looks like a reply, and replies go to the same topic"
            ));
        }
        for other in &targets[..i] {
            if other.name.trim() == name {
                return Err(format!("two targets are named {name}"));
            }
            if other.trigger.trim() == t.trigger.trim() {
                return Err(format!(
                    "targets {} and {name} have the same trigger",
                    other.name.trim()
                ));
            }
        }
    }
    Ok(())
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("server", &self.server)
            .field("topic", &self.topic)
            .field("reply_topic", &self.reply_topic())
            .field("token", &"<redacted>")
            .field("targets", &self.targets)
            .finish()
    }
}

impl Config {
    /// The topic for replies: `reply_topic` if set, else `topic`.
    pub fn reply_topic(&self) -> &str {
        self.reply_topic.as_deref().unwrap_or(&self.topic)
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Mode(u32),
    Parse(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "config io error: {e}"),
            ConfigError::Mode(m) => write!(f, "config file mode {m:o} allows group/other access"),
            ConfigError::Parse(e) => write!(f, "config parse error: {e}"),
        }
    }
}

const OLD_FORMAT: &str = "the config format changed in 0.2.0: replace trigger and \
     home_account with [[target]] blocks (see the README)";

/// Reads, checks the mode, and parses the config file at `path`.
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let mut file = File::open(path).map_err(ConfigError::Io)?;
    let metadata = file.metadata().map_err(ConfigError::Io)?;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(ConfigError::Mode(mode));
    }
    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .map_err(ConfigError::Io)?;
    let parse = |e: &dyn fmt::Display| ConfigError::Parse(e.to_string());
    let table: toml::Table = toml::from_str(&contents).map_err(|e| parse(&e))?;
    if table.contains_key("trigger") || table.contains_key("home_account") {
        return Err(parse(&OLD_FORMAT));
    }
    let mut cfg: Config = table.try_into().map_err(|e| parse(&e))?;
    cfg.server = cfg.server.trim_end_matches('/').to_string();
    for t in &mut cfg.targets {
        t.name = t.name.trim().to_string();
        t.account = t.account.trim().to_string();
        t.trigger = match t.trigger.trim() {
            "" => default_trigger(&t.name),
            trigger => trigger.to_string(),
        };
    }
    validate_targets(&cfg.targets, cfg.reply_topic() == cfg.topic).map_err(|e| parse(&e))?;
    Ok(cfg)
}

/// Returns `$HOME/.config/tailnet-switch/config.toml`, or `None` if `$HOME` is unset.
pub fn default_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut path = PathBuf::from(home);
    path.push(".config");
    path.push("tailnet-switch");
    path.push("config.toml");
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "tailnet-switch-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        p
    }

    fn write_with_mode(contents: &str, mode: u32) -> PathBuf {
        let path = temp_path("cfg");
        fs::write(&path, contents).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    const VALID: &str = r#"
        server = "http://h:80"
        topic = "a-topic"
        reply_topic = "a-topic-reply"
        token = "tk_secret"

        [[target]]
        name = "home"
        account = "me@home.example"

        [[target]]
        name = "work"
        account = "me@work.example"
        trigger = " go work "
    "#;

    fn load_str(contents: &str) -> Result<Config, ConfigError> {
        let path = write_with_mode(contents, 0o600);
        let result = load(&path);
        fs::remove_file(&path).ok();
        result
    }

    fn assert_parse_error(contents: &str) -> String {
        match load_str(contents) {
            Err(ConfigError::Parse(msg)) => msg,
            other => panic!("expected a parse error, got {other:?}"),
        }
    }

    #[test]
    fn valid_file_loads() {
        let cfg = load_str(VALID).unwrap();
        assert_eq!(cfg.targets.len(), 2);
        assert_eq!(cfg.targets[0].name, "home");
        assert_eq!(cfg.targets[0].account, "me@home.example");
        assert_eq!(cfg.targets[0].trigger, "switch home");
        assert_eq!(cfg.targets[1].trigger, "go work");
    }

    #[test]
    fn server_trailing_slash_trimmed() {
        let contents = VALID.replace(r#"server = "http://h:80""#, r#"server = "http://h:80/""#);
        assert_eq!(load_str(&contents).unwrap().server, "http://h:80");
    }

    #[test]
    fn missing_field_fails() {
        assert_parse_error(&VALID.replace(r#"account = "me@work.example""#, ""));
    }

    #[test]
    fn unknown_field_fails() {
        assert_parse_error(&VALID.replace("token =", "foo = 1\ntoken ="));
    }

    #[test]
    fn unknown_target_field_fails() {
        assert_parse_error(&VALID.replace(r#"name = "work""#, "name = \"work\"\nfoo = 1"));
    }

    #[test]
    fn no_target_fails() {
        let contents = r#"
            server = "http://h:80"
            topic = "a-topic"
        "#;
        assert_parse_error(contents);
    }

    #[test]
    fn empty_name_fails() {
        assert_parse_error(&VALID.replace(r#"name = "work""#, r#"name = "  ""#));
    }

    #[test]
    fn empty_account_fails() {
        assert_parse_error(&VALID.replace(r#"account = "me@work.example""#, r#"account = """#));
    }

    #[test]
    fn duplicate_name_fails() {
        assert_parse_error(&VALID.replace(r#"name = "work""#, r#"name = "home""#));
    }

    #[test]
    fn duplicate_trigger_after_trim_fails() {
        assert_parse_error(
            &VALID.replace(r#"trigger = " go work ""#, r#"trigger = "switch home ""#),
        );
    }

    #[test]
    fn trigger_equal_to_later_default_fails() {
        let contents = VALID
            .replace(
                r#"account = "me@home.example""#,
                "account = \"me@home.example\"\ntrigger = \"switch work\"",
            )
            .replace(r#"trigger = " go work ""#, "");
        assert_parse_error(&contents);
    }

    #[test]
    fn default_trigger_clashes_with_explicit_fails() {
        assert_parse_error(
            &VALID.replace(r#"trigger = " go work ""#, r#"trigger = "switch home""#),
        );
    }

    #[test]
    fn old_format_fails_with_hint() {
        let old = r#"
            server = "http://h:80"
            topic = "a-topic"
            trigger = "switch home"
            home_account = "me@home.example"
        "#;
        let msg = assert_parse_error(old);
        assert!(msg.contains("README"), "{msg}");
    }

    #[test]
    fn group_readable_fails() {
        let path = write_with_mode(VALID, 0o640);
        let result = load(&path);
        assert!(matches!(result, Err(ConfigError::Mode(0o640))));
        fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_file_fails() {
        let path = temp_path("missing");
        let result = load(&path);
        assert!(matches!(result, Err(ConfigError::Io(_))));
    }

    #[test]
    fn reply_topic_defaults_to_topic() {
        let contents = VALID.replace(r#"reply_topic = "a-topic-reply""#, "");
        assert_eq!(load_str(&contents).unwrap().reply_topic(), "a-topic");
    }

    #[test]
    fn reply_topic_when_set() {
        assert_eq!(load_str(VALID).unwrap().reply_topic(), "a-topic-reply");
    }

    #[test]
    fn trigger_like_reply_on_shared_topic_fails() {
        for trigger in ["switched to x", "already on x", "failed: x"] {
            let contents = VALID
                .replace(r#"reply_topic = "a-topic-reply""#, "")
                .replace(
                    r#"trigger = " go work ""#,
                    &format!("trigger = \"{trigger}\""),
                );
            assert_parse_error(&contents);
        }
    }

    #[test]
    fn trigger_like_reply_on_own_reply_topic_is_fine() {
        let contents = VALID.replace(r#"trigger = " go work ""#, r#"trigger = "already on home""#);
        assert!(load_str(&contents).is_ok());
    }

    #[test]
    fn token_is_optional() {
        let contents = VALID.replace(r#"token = "tk_secret""#, "");
        assert_eq!(load_str(&contents).unwrap().token, None);
    }

    #[test]
    fn debug_redacts_token() {
        let debug = format!("{:?}", load_str(VALID).unwrap());
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("tk_secret"));
    }
}
