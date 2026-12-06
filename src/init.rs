//! `tailnet-switch init`: asks for the settings and writes a new config file.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::config::{Target, default_trigger};
use crate::reply;
use crate::switcher::Profile;

#[derive(Debug, PartialEq)]
pub struct Answers {
    pub server: String,
    pub topic: String,
    pub reply_topic: Option<String>,
    pub token: Option<String>,
    pub targets: Vec<Target>,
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
    for t in &a.targets {
        text += &format!(
            "\n[[target]]\nname = {}\naccount = {}\n",
            q(&t.name),
            q(&t.account)
        );
        if t.trigger != default_trigger(&t.name) {
            text += &format!("trigger = {}\n", q(&t.trigger));
        }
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
    let reply_topic = prompt(
        input,
        out,
        "Reply topic (type the topic again to use one topic)",
        Some(&format!("{topic}-reply")),
    )?;
    let reply_topic = (reply_topic != topic).then_some(reply_topic);
    let token = prompt(input, out, "ntfy token (empty = no login)", Some(""))?;
    let token = (!token.is_empty()).then_some(token);

    let shared_topic = reply_topic.is_none();
    let mut targets = Vec::new();
    loop {
        targets.push(ask_target(input, out, profiles, &targets, shared_topic)?);
        let more = prompt(input, out, "Add another target? [y/N]", Some(""))?;
        if !matches!(more.to_lowercase().as_str(), "y" | "yes") {
            break;
        }
    }

    Ok(Answers {
        server,
        topic,
        reply_topic,
        token,
        targets,
    })
}

/// Asks for one target. Rejects a name or trigger that `done` already uses.
fn ask_target(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    profiles: &[Profile],
    done: &[Target],
    shared_topic: bool,
) -> Result<Target, String> {
    let default_name = done.is_empty().then_some("home");
    let name = loop {
        let n = prompt(input, out, "Target name", default_name)?;
        if !done.iter().any(|t| t.name == n) {
            break n;
        }
        say(out, "That name is already used.")?;
    };
    let trigger = loop {
        let t = prompt(input, out, "Trigger message", Some(&default_trigger(&name)))?;
        if done.iter().any(|d| d.trigger == t) {
            say(out, "That trigger is already used.")?;
        } else if shared_topic && reply::is_reply(&t) {
            say(
                out,
                "That looks like a reply message. Pick another trigger.",
            )?;
        } else {
            break t;
        }
    };
    let account = pick_profile(input, out, profiles, &name)?;
    Ok(Target {
        name,
        account,
        trigger,
    })
}

fn pick_profile(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    profiles: &[Profile],
    name: &str,
) -> Result<String, String> {
    if profiles.is_empty() {
        let question = format!("Tailscale account for {name} (email or profile ID)");
        return prompt(input, out, &question, None);
    }
    say(out, "Tailscale profiles:")?;
    for (i, p) in profiles.iter().enumerate() {
        say(out, &format!("  {}) {} ({})", i + 1, p.account, p.id))?;
    }
    loop {
        let n = prompt(
            input,
            out,
            &format!("Number of the profile for {name}"),
            None,
        )?;
        match n.parse::<usize>() {
            Ok(i) if (1..=profiles.len()).contains(&i) => {
                let p = &profiles[i - 1];
                // An email on two profiles cannot pick one, so save the ID.
                let shared = profiles.iter().filter(|o| o.account == p.account).count() > 1;
                return Ok(if shared {
                    p.id.clone()
                } else {
                    p.account.clone()
                });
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
    let trigger = a.targets.first().map_or("", |t| t.trigger.as_str());
    format!("curl {auth}-d {trigger:?} {}/{}", a.server, a.topic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Target};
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

    fn target(name: &str, trigger: &str, account: &str) -> Target {
        Target {
            name: name.to_string(),
            trigger: trigger.to_string(),
            account: account.to_string(),
        }
    }

    // After the four server questions: name, trigger, profile, "add another".
    const ONE_HOME: &str = "\n\n2\n\n";

    #[test]
    fn defaults_are_used_for_empty_answers() {
        let input = format!("https://ntfy.example.com/\n\n\n\n{ONE_HOME}");
        let (result, _) = run_ask(&input, &profiles());
        assert_eq!(
            result.unwrap(),
            Answers {
                server: "https://ntfy.example.com".to_string(),
                topic: "tailnet-switch-abc123".to_string(),
                reply_topic: Some("tailnet-switch-abc123-reply".to_string()),
                token: None,
                targets: vec![target("home", "switch home", "home@example.net")],
            }
        );
    }

    #[test]
    fn all_answers_given() {
        let input = "http://h:80\nmy-topic\nmy-reply\ntk_1\nlab\ngo lab\n1\n\n";
        let a = run_ask(input, &profiles()).0.unwrap();
        assert_eq!(a.topic, "my-topic");
        assert_eq!(a.reply_topic.as_deref(), Some("my-reply"));
        assert_eq!(a.token.as_deref(), Some("tk_1"));
        assert_eq!(a.targets, vec![target("lab", "go lab", "work@example.com")]);
    }

    #[test]
    fn two_targets() {
        let input = "http://h\n\n\n\n\n\n2\ny\nwork\n\n1\nn\n";
        let a = run_ask(input, &profiles()).0.unwrap();
        assert_eq!(
            a.targets,
            vec![
                target("home", "switch home", "home@example.net"),
                target("work", "switch work", "work@example.com"),
            ]
        );
    }

    #[test]
    fn second_name_has_no_default() {
        let input = "http://h\n\n\n\n\n\n2\nY\n\nwork\n\n1\n\n";
        let (result, out) = run_ask(input, &profiles());
        assert_eq!(result.unwrap().targets[1].name, "work");
        assert_eq!(out.matches("Target name [home]: ").count(), 1);
    }

    #[test]
    fn duplicate_name_asks_again() {
        let input = "http://h\n\n\n\n\n\n2\nyes\nhome\nwork\n\n1\n\n";
        let (result, out) = run_ask(input, &profiles());
        assert_eq!(result.unwrap().targets[1].name, "work");
        assert!(out.contains("That name is already used."));
    }

    #[test]
    fn duplicate_trigger_asks_again() {
        let input = "http://h\n\n\n\n\n\n2\ny\nwork\nswitch home \n\n1\n\n";
        let (result, out) = run_ask(input, &profiles());
        assert_eq!(result.unwrap().targets[1].trigger, "switch work");
        assert!(out.contains("That trigger is already used."));
    }

    #[test]
    fn email_on_two_profiles_saves_id() {
        let same = vec![
            Profile {
                id: "5488".to_string(),
                account: "me@example.com".to_string(),
                current: true,
            },
            Profile {
                id: "c5f6".to_string(),
                account: "me@example.com".to_string(),
                current: false,
            },
        ];
        let a = run_ask(&format!("http://h\n\n\n\n{ONE_HOME}"), &same)
            .0
            .unwrap();
        assert_eq!(a.targets[0].account, "c5f6");
    }

    #[test]
    fn reply_like_trigger_allowed_with_default_reply_topic() {
        let input = "http://h\n\n\n\n\nalready on home\n1\n\n";
        let a = run_ask(input, &profiles()).0.unwrap();
        assert_eq!(a.targets[0].trigger, "already on home");
    }

    #[test]
    fn init_answers_load_as_config() {
        let inputs = [
            format!("http://h\n\n\n\n{ONE_HOME}"),
            format!("http://h\nt\nt\ntk\n{ONE_HOME}"),
            "http://h\nt\nt\n\n\n\n2\ny\nwork\nswitch home\n\n1\ny\nlab\n go lab \n1\n\n"
                .to_string(),
        ];
        for (i, input) in inputs.iter().enumerate() {
            let a = run_ask(input, &profiles()).0.unwrap();
            let dir = std::env::temp_dir().join(format!("ts-init-load-{}-{i}", std::process::id()));
            let path = dir.join("config.toml");
            write_new(&path, &render(&a)).unwrap();
            let cfg = crate::config::load(&path);
            fs::remove_dir_all(&dir).ok();
            assert_eq!(cfg.unwrap().targets, a.targets, "input {i}");
        }
    }

    #[test]
    fn reply_topic_equal_to_topic_is_left_out() {
        let a = run_ask(&format!("http://h\nt\nt\n\n{ONE_HOME}"), &profiles())
            .0
            .unwrap();
        assert_eq!(a.reply_topic, None);
    }

    #[test]
    fn bad_server_url_asks_again() {
        let input = format!("ntfy.example.com\nhttps://ok\n\n\n\n{ONE_HOME}");
        let (result, out) = run_ask(&input, &profiles());
        assert_eq!(result.unwrap().server, "https://ok");
        assert!(out.contains("must start with http://"));
    }

    #[test]
    fn bad_profile_number_asks_again() {
        let (result, out) = run_ask("http://h\n\n\n\n\n\n0\nx\n2\n\n", &profiles());
        assert_eq!(result.unwrap().targets[0].account, "home@example.net");
        assert!(out.contains("Type a number from 1 to 2."));
    }

    #[test]
    fn trigger_like_reply_on_shared_topic_asks_again() {
        let input = "http://h\nt\nt\n\n\nalready on home\nswitch\n1\n\n";
        let (result, out) = run_ask(input, &profiles());
        assert_eq!(result.unwrap().targets[0].trigger, "switch");
        assert!(out.contains("looks like a reply"));
    }

    #[test]
    fn no_profiles_asks_for_account() {
        let (result, out) = run_ask("http://h\n\n\n\n\n\nme@home\n\n", &[]);
        assert_eq!(result.unwrap().targets[0].account, "me@home");
        assert!(out.contains("Tailscale account for home"));
    }

    #[test]
    fn input_ending_early_fails() {
        assert!(run_ask("http://h\n", &profiles()).0.is_err());
        assert!(run_ask("http://h\n\n\n\n\n\n2\n", &profiles()).0.is_err());
    }

    #[test]
    fn render_round_trips_through_config() {
        let a = Answers {
            server: "https://h".to_string(),
            topic: "t \"q\"".to_string(),
            reply_topic: Some("r".to_string()),
            token: Some("tk".to_string()),
            targets: vec![
                target("home", "switch home", "me@home"),
                target("work", "go work", "me@work"),
            ],
        };
        let cfg: Config = toml::from_str(&render(&a)).unwrap();
        assert_eq!(cfg.topic, "t \"q\"");
        assert_eq!(cfg.reply_topic.as_deref(), Some("r"));
        assert_eq!(cfg.token.as_deref(), Some("tk"));
        assert_eq!(cfg.targets.len(), 2);
        assert_eq!(cfg.targets[1].account, "me@work");
        assert_eq!(cfg.targets[1].trigger, "go work");
    }

    #[test]
    fn render_writes_trigger_only_when_not_default() {
        let a = Answers {
            server: "https://h".to_string(),
            topic: "t".to_string(),
            reply_topic: None,
            token: None,
            targets: vec![
                target("home", "switch home", "me@home"),
                target("work", "go work", "me@work"),
            ],
        };
        let text = render(&a);
        assert_eq!(text.matches("trigger = \"go work\"").count(), 1);
        assert!(!text.contains("switch home"));
    }

    #[test]
    fn render_leaves_out_unset_fields() {
        let a = run_ask(&format!("http://h\nt\nt\n\n{ONE_HOME}"), &profiles())
            .0
            .unwrap();
        let text = render(&a);
        assert!(!text.contains("reply_topic"));
        assert!(!text.contains("token"));
    }

    #[test]
    fn test_command_hides_token() {
        let mut a = run_ask(&format!("http://h\nt\n\n\n{ONE_HOME}"), &profiles())
            .0
            .unwrap();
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
