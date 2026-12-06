//! `tailnet-switch init`: asks for the settings and writes a new config file.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::reply;
use crate::switcher::Profile;

#[derive(Debug, PartialEq)]
pub struct Answers {
    pub server: String,
    pub topic: String,
    pub reply_topic: Option<String>,
    pub token: Option<String>,
    pub trigger: String,
    pub home_account: String,
}

/// The config file text for `a`. Unset optional fields are left out.
pub fn render(a: &Answers) -> String {
    let q = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut text = format!("server = {}\ntopic = {}\n", q(&a.server), q(&a.topic));
    if let Some(reply_topic) = &a.reply_topic {
        text += &format!("reply_topic = {}\n", q(reply_topic));
    }
    if let Some(token) = &a.token {
        text += &format!("token = {}\n", q(token));
    }
    text += &format!(
        "\n[[target]]\nname = \"home\"\naccount = {}\n",
        q(&a.home_account)
    );
    if a.trigger != crate::config::default_trigger("home") {
        text += &format!("trigger = {}\n", q(&a.trigger));
    }
    text
}

/// Asks each question on `out` and reads the answers from `input`.
/// `suffix` is the random part of the default topic name.
pub fn ask(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    profiles: &[Profile],
    suffix: &str,
) -> Result<Answers, String> {
    let server = loop {
        let s = prompt(
            input,
            out,
            "ntfy server URL (for example https://ntfy.example.com)",
            None,
        )?;
        if s.starts_with("http://") || s.starts_with("https://") {
            break s.trim_end_matches('/').to_string();
        }
        say(out, "The URL must start with http:// or https://.")?;
    };

    let default_topic = format!("tailnet-switch-{suffix}");
    let topic = prompt(input, out, "Topic", Some(&default_topic))?;
    let reply_topic = prompt(input, out, "Reply topic (empty = same as topic)", Some(""))?;
    let reply_topic = (!reply_topic.is_empty() && reply_topic != topic).then_some(reply_topic);
    let token = prompt(input, out, "ntfy token (empty = no login)", Some(""))?;
    let token = (!token.is_empty()).then_some(token);

    let trigger = loop {
        let t = prompt(input, out, "Trigger message", Some("switch home"))?;
        if reply_topic.is_some() || !reply::is_reply(&t) {
            break t;
        }
        say(
            out,
            "That looks like a reply message. Pick another trigger.",
        )?;
    };

    let home_account = pick_profile(input, out, profiles)?;

    Ok(Answers {
        server,
        topic,
        reply_topic,
        token,
        trigger,
        home_account,
    })
}

fn pick_profile(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    profiles: &[Profile],
) -> Result<String, String> {
    if profiles.is_empty() {
        return prompt(
            input,
            out,
            "Home Tailscale account (email or profile ID)",
            None,
        );
    }
    say(out, "Tailscale profiles:")?;
    for (i, p) in profiles.iter().enumerate() {
        say(out, &format!("  {}) {} ({})", i + 1, p.account, p.id))?;
    }
    loop {
        let n = prompt(input, out, "Number of your home profile", None)?;
        match n.parse::<usize>() {
            Ok(i) if (1..=profiles.len()).contains(&i) => {
                return Ok(profiles[i - 1].account.clone());
            }
            _ => say(out, &format!("Type a number from 1 to {}.", profiles.len()))?,
        }
    }
}

/// Asks one question. Empty input gives `default`; with no default, asks again.
fn prompt(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    question: &str,
    default: Option<&str>,
) -> Result<String, String> {
    loop {
        match default {
            Some(d) if !d.is_empty() => write!(out, "{question} [{d}]: "),
            _ => write!(out, "{question}: "),
        }
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())?;

        let mut line = String::new();
        let n = input.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("input ended before all questions were answered".to_string());
        }
        let answer = line.trim();
        if !answer.is_empty() {
            return Ok(answer.to_string());
        }
        if let Some(d) = default {
            return Ok(d.to_string());
        }
    }
}

fn say(out: &mut dyn Write, text: &str) -> Result<(), String> {
    writeln!(out, "{text}").map_err(|e| e.to_string())
}

/// Writes `text` to a new file at `path` with mode 600. Fails if it exists.
pub fn write_new(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

/// 12 random hex characters from /dev/urandom.
pub fn random_suffix() -> io::Result<String> {
    let mut bytes = [0u8; 6];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The command to send a test trigger. The token is shown as a placeholder.
pub fn test_command(a: &Answers) -> String {
    let auth = if a.token.is_some() {
        "-H \"Authorization: Bearer <token>\" "
    } else {
        ""
    };
    format!("curl {auth}-d {:?} {}/{}", a.trigger, a.server, a.topic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::io::Cursor;
    use std::os::unix::fs::PermissionsExt;

    fn profiles() -> Vec<Profile> {
        vec![
            Profile {
                id: "5488".to_string(),
                account: "work@example.com".to_string(),
                current: true,
            },
            Profile {
                id: "c5f6".to_string(),
                account: "home@example.net".to_string(),
                current: false,
            },
        ]
    }

    fn run_ask(input: &str, profiles: &[Profile]) -> (Result<Answers, String>, String) {
        let mut out = Vec::new();
        let result = ask(&mut Cursor::new(input), &mut out, profiles, "abc123");
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn defaults_are_used_for_empty_answers() {
        let (result, _) = run_ask("https://ntfy.example.com/\n\n\n\n\n2\n", &profiles());
        assert_eq!(
            result.unwrap(),
            Answers {
                server: "https://ntfy.example.com".to_string(),
                topic: "tailnet-switch-abc123".to_string(),
                reply_topic: None,
                token: None,
                trigger: "switch home".to_string(),
                home_account: "home@example.net".to_string(),
            }
        );
    }

    #[test]
    fn all_answers_given() {
        let input = "http://h:80\nmy-topic\nmy-reply\ntk_1\ngo home\n1\n";
        let a = run_ask(input, &profiles()).0.unwrap();
        assert_eq!(a.topic, "my-topic");
        assert_eq!(a.reply_topic.as_deref(), Some("my-reply"));
        assert_eq!(a.token.as_deref(), Some("tk_1"));
        assert_eq!(a.trigger, "go home");
        assert_eq!(a.home_account, "work@example.com");
    }

    #[test]
    fn reply_topic_equal_to_topic_is_left_out() {
        let a = run_ask("http://h\nt\nt\n\n\n1\n", &profiles()).0.unwrap();
        assert_eq!(a.reply_topic, None);
    }

    #[test]
    fn bad_server_url_asks_again() {
        let (result, out) = run_ask("ntfy.example.com\nhttps://ok\n\n\n\n\n1\n", &profiles());
        assert_eq!(result.unwrap().server, "https://ok");
        assert!(out.contains("must start with http://"));
    }

    #[test]
    fn bad_profile_number_asks_again() {
        let (result, out) = run_ask("http://h\n\n\n\n\n0\nx\n2\n", &profiles());
        assert_eq!(result.unwrap().home_account, "home@example.net");
        assert!(out.contains("Type a number from 1 to 2."));
    }

    #[test]
    fn trigger_like_reply_on_shared_topic_asks_again() {
        let (result, out) = run_ask("http://h\n\n\n\nalready on home\nswitch\n1\n", &profiles());
        assert_eq!(result.unwrap().trigger, "switch");
        assert!(out.contains("looks like a reply"));
    }

    #[test]
    fn no_profiles_asks_for_account() {
        let a = run_ask("http://h\n\n\n\n\nme@home\n", &[]).0.unwrap();
        assert_eq!(a.home_account, "me@home");
    }

    #[test]
    fn input_ending_early_fails() {
        assert!(run_ask("http://h\n", &profiles()).0.is_err());
    }

    #[test]
    fn render_round_trips_through_config() {
        let a = Answers {
            server: "https://h".to_string(),
            topic: "t \"q\"".to_string(),
            reply_topic: Some("r".to_string()),
            token: Some("tk".to_string()),
            trigger: "switch home".to_string(),
            home_account: "me@home".to_string(),
        };
        let cfg: Config = toml::from_str(&render(&a)).unwrap();
        assert_eq!(cfg.topic, "t \"q\"");
        assert_eq!(cfg.reply_topic.as_deref(), Some("r"));
        assert_eq!(cfg.token.as_deref(), Some("tk"));
        assert_eq!(cfg.targets[0].account, "me@home");
    }

    #[test]
    fn render_leaves_out_unset_fields() {
        let a = run_ask("http://h\n\n\n\n\n1\n", &profiles()).0.unwrap();
        let text = render(&a);
        assert!(!text.contains("reply_topic"));
        assert!(!text.contains("token"));
    }

    #[test]
    fn test_command_hides_token() {
        let mut a = run_ask("http://h\nt\n\n\n\n1\n", &profiles()).0.unwrap();
        assert_eq!(test_command(&a), "curl -d \"switch home\" http://h/t");
        a.token = Some("tk_secret".to_string());
        let cmd = test_command(&a);
        assert!(cmd.contains("Bearer <token>"));
        assert!(!cmd.contains("tk_secret"));
    }

    #[test]
    fn write_new_sets_mode_and_refuses_existing() {
        let dir = std::env::temp_dir().join(format!("ts-init-{}", std::process::id()));
        let path = dir.join("sub").join("config.toml");
        write_new(&path, "a = 1\n").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let err = write_new(&path, "b = 2\n").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).unwrap(), "a = 1\n");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn random_suffix_is_12_hex_chars() {
        let s = random_suffix().unwrap();
        assert_eq!(s.len(), 12);
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
