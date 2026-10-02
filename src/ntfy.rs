//! Connects to the ntfy stream, classifies lines, and triggers switches.

use std::io::BufRead;
use std::io::BufReader;
use std::time::Duration;

use crate::config::Config;
use crate::stream::{Line, classify};
use crate::switcher::{Outcome, Switcher};

/// Builds the default agent: a 300 second total body-read limit.
pub fn agent() -> ureq::Agent {
    agent_with_body_limit(Duration::from_secs(300))
}

/// Builds an agent with connect/response timeouts and the given body-read limit.
pub fn agent_with_body_limit(d: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(d))
        .build()
        .into()
}

/// How a `listen_once` call ended.
#[derive(Debug, PartialEq)]
pub enum End {
    Ended,
    Fatal(String),
}

/// Where to resume the ntfy stream from on reconnect.
#[derive(Debug, PartialEq)]
pub enum Since {
    Start,
    Time(i64),
    Id(String),
}

/// Opens the ntfy stream once, dispatching lines until it ends or errors.
pub fn listen_once(
    agent: &ureq::Agent,
    cfg: &Config,
    sw: &Switcher,
    since: &mut Since,
    on_line: &mut dyn FnMut(),
) -> End {
    let url = format!("{}/{}/json", cfg.server, cfg.topic);
    let auth = format!("Bearer {}", cfg.token);
    let request = agent.get(&url).header("Authorization", auth.as_str());
    let request = match since {
        Since::Start => request,
        Since::Id(id) => request.query("since", id.as_str()),
        Since::Time(time) => request.query("since", time.to_string()),
    };

    let response = match request.call() {
        Ok(resp) => resp,
        Err(ureq::Error::StatusCode(code @ (401 | 403))) => {
            return End::Fatal(format!("unauthorized (HTTP {code})"));
        }
        Err(e) => {
            eprintln!("tailnet-switch: ntfy request failed: {e}");
            return End::Ended;
        }
    };

    let reader = BufReader::new(response.into_body().into_reader());
    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                eprintln!("tailnet-switch: ntfy stream read failed: {e}");
                return End::Ended;
            }
        };
        on_line();
        match classify(&line, &cfg.trigger) {
            Line::Trigger { id } => {
                *since = Since::Id(id);
                let text = match sw.switch_home(&cfg.home_account) {
                    Ok(Outcome::Switched) => "switched to home".to_string(),
                    Ok(Outcome::AlreadyHome) => "already on home".to_string(),
                    Err(reason) => format!("failed: {reason}"),
                };
                reply(agent, cfg, &text);
            }
            Line::Message { id } => {
                *since = Since::Id(id);
            }
            Line::Event { time } => {
                if !matches!(since, Since::Id(_)) {
                    *since = Since::Time(time);
                }
            }
            Line::Other => {}
        }
    }
    End::Ended
}

/// Posts `text` as a reply. Logs on failure; never panics.
pub fn reply(agent: &ureq::Agent, cfg: &Config, text: &str) {
    let url = format!("{}/{}", cfg.server, cfg.reply_topic);
    let auth = format!("Bearer {}", cfg.token);
    let result = agent
        .post(&url)
        .header("Authorization", auth.as_str())
        .send(text);
    if let Err(e) = result {
        eprintln!("tailnet-switch: ntfy reply failed: {e}");
    }
}
