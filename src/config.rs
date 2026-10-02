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
    pub trigger: String,
    pub home_account: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("server", &self.server)
            .field("topic", &self.topic)
            .field("reply_topic", &self.reply_topic())
            .field("token", &"<redacted>")
            .field("trigger", &self.trigger)
            .field("home_account", &self.home_account)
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
    let mut cfg: Config =
        toml::from_str(&contents).map_err(|e| ConfigError::Parse(e.to_string()))?;
    cfg.server = cfg.server.trim_end_matches('/').to_string();
    if cfg.reply_topic() == cfg.topic && crate::reply::is_reply(cfg.trigger.trim()) {
        return Err(ConfigError::Parse(
            "trigger looks like a reply, and replies go to the same topic".to_string(),
        ));
    }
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
        trigger = "switch home"
        home_account = "me@home.example"
    "#;

    #[test]
    fn valid_file_loads() {
        let path = write_with_mode(VALID, 0o600);
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.trigger, "switch home");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn server_trailing_slash_trimmed() {
        let contents = VALID.replace(r#"server = "http://h:80""#, r#"server = "http://h:80/""#);
        let path = write_with_mode(&contents, 0o600);
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.server, "http://h:80");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_field_fails() {
        let contents = VALID.replace(r#"home_account = "me@home.example""#, "");
        let path = write_with_mode(&contents, 0o600);
        let result = load(&path);
        assert!(matches!(result, Err(ConfigError::Parse(_))));
        fs::remove_file(&path).ok();
    }

    #[test]
    fn unknown_field_fails() {
        let contents = format!("{VALID}\nfoo = 1\n");
        let path = write_with_mode(&contents, 0o600);
        let result = load(&path);
        assert!(matches!(result, Err(ConfigError::Parse(_))));
        fs::remove_file(&path).ok();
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
        let path = write_with_mode(&contents, 0o600);
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.reply_topic(), "a-topic");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn reply_topic_when_set() {
        let path = write_with_mode(VALID, 0o600);
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.reply_topic(), "a-topic-reply");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn trigger_like_reply_on_shared_topic_fails() {
        for trigger in ["switched to home", "already on home", "failed: x"] {
            let contents = VALID
                .replace(r#"reply_topic = "a-topic-reply""#, "")
                .replace(
                    r#"trigger = "switch home""#,
                    &format!("trigger = \"{trigger}\""),
                );
            let path = write_with_mode(&contents, 0o600);
            assert!(
                matches!(load(&path), Err(ConfigError::Parse(_))),
                "{trigger}"
            );
            fs::remove_file(&path).ok();
        }
    }

    #[test]
    fn trigger_like_reply_on_own_reply_topic_is_fine() {
        let contents = VALID.replace(
            r#"trigger = "switch home""#,
            r#"trigger = "already on home""#,
        );
        let path = write_with_mode(&contents, 0o600);
        assert!(load(&path).is_ok());
        fs::remove_file(&path).ok();
    }

    #[test]
    fn token_is_optional() {
        let contents = VALID.replace(r#"token = "tk_secret""#, "");
        let path = write_with_mode(&contents, 0o600);
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.token, None);
        fs::remove_file(&path).ok();
    }

    #[test]
    fn debug_redacts_token() {
        let path = write_with_mode(VALID, 0o600);
        let cfg = load(&path).unwrap();
        let debug = format!("{cfg:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("tk_secret"));
        fs::remove_file(&path).ok();
    }
}
