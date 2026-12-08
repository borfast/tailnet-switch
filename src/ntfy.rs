//! Connects to the ntfy stream, classifies lines, and triggers switches.

use std::io::{self, BufRead, BufReader, Read};
use std::time::Duration;

use crate::config::Config;
use crate::stream::{Line, classify};
use crate::switcher::Switcher;

/// Longest line read from the ntfy stream. A server that sends more bytes
/// than this with no newline is treated as misbehaving, and we reconnect
/// rather than let the line buffer grow without bound.
const MAX_LINE_BYTES: u64 = 64 * 1024;

/// One capped read of a line from the ntfy stream.
enum CappedLine {
    Line(String),
    /// Clean end of stream: no more bytes.
    Eof,
    /// `MAX_LINE_BYTES` were read with no newline in them.
    TooLong,
}

/// Reads one line, capping the read at `MAX_LINE_BYTES` with no newline found.
fn read_capped_line(reader: &mut impl BufRead) -> io::Result<CappedLine> {
    let mut buf = Vec::new();
    let n = reader
        .by_ref()
        .take(MAX_LINE_BYTES)
        .read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(CappedLine::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        return Ok(CappedLine::Line(String::from_utf8_lossy(&buf).into_owned()));
    }
    if buf.len() as u64 >= MAX_LINE_BYTES {
        return Ok(CappedLine::TooLong);
    }
    Ok(CappedLine::Eof)
}

/// True if `e` is ureq's recv-timeout wrapped as an `io::Error` (the 5 minute
/// body limit expiring), not a real connection failure.
fn is_timeout(e: &io::Error) -> bool {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<ureq::Error>())
        .is_some_and(|ue| matches!(ue, ureq::Error::Timeout(_)))
}

/// Builds the default agent: a 300 second total body-read limit.
pub fn agent() -> ureq::Agent {
    agent_with_body_limit(Duration::from_secs(300))
}

/// Builds an agent with connect/response timeouts, the given body-read limit
/// and no connection pool.
pub fn agent_with_body_limit(d: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(d))
        // A switch can change routes, so never reuse an old connection.
        .max_idle_connections(0)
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
    let mut request = agent.get(&url);
    if let Some(token) = &cfg.token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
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

    let mut reader = BufReader::new(response.into_body().into_reader());
    loop {
        let line = match read_capped_line(&mut reader) {
            Ok(CappedLine::Line(l)) => l,
            Ok(CappedLine::Eof) => return End::Ended,
            Ok(CappedLine::TooLong) => {
                eprintln!(
                    "tailnet-switch: ntfy stream line exceeded {MAX_LINE_BYTES} bytes, reconnecting"
                );
                return End::Ended;
            }
            Err(e) if is_timeout(&e) => {
                eprintln!("tailnet-switch: ntfy stream limit reached, reconnecting");
                return End::Ended;
            }
            Err(e) => {
                eprintln!("tailnet-switch: ntfy stream read failed: {e}");
                return End::Ended;
            }
        };
        on_line();
        match classify(&line, &cfg.targets) {
            Line::Trigger { id, target } => {
                *since = Since::Id(id);
                let t = &cfg.targets[target];
                let text = crate::reply::text(&t.name, &sw.switch_to(&t.account));
                reply(agent, cfg, &text);
                // The switch may have changed routes: reopen the stream now.
                return End::Ended;
            }
            Line::Message { id } => {
                *since = Since::Id(id);
            }
            // `open` is sent before any cached messages, so it must not set
            // Since::Time: a drop right after it could then skip a gap message.
            Line::Open { .. } => {}
            Line::Keepalive { time } => {
                if !matches!(since, Since::Id(_)) {
                    *since = Since::Time(time);
                }
            }
            Line::Other => {}
        }
    }
}

/// Posts `text` as a reply. Logs on failure; never panics.
pub fn reply(agent: &ureq::Agent, cfg: &Config, text: &str) {
    let url = format!("{}/{}", cfg.server, cfg.reply_topic());
    let mut request = agent.post(&url);
    if let Some(token) = &cfg.token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let result = request.send(text);
    if let Err(e) = result {
        eprintln!("tailnet-switch: ntfy reply failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_timeout_detects_ureq_recv_body_timeout() {
        let e = ureq::Error::Timeout(ureq::Timeout::RecvBody).into_io();
        assert!(is_timeout(&e));
    }

    #[test]
    fn agent_keeps_no_idle_connections() {
        assert_eq!(agent().config().max_idle_connections(), 0);
    }

    #[test]
    fn is_timeout_false_for_other_io_errors() {
        let e = io::Error::new(io::ErrorKind::ConnectionReset, "boom");
        assert!(!is_timeout(&e));
    }
}
