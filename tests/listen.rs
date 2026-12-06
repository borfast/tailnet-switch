//! Integration tests for the ntfy stream against a fake ntfy server and a
//! fake `tailscale` binary.

mod common;

use std::cell::Cell;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::{temp_dir, write_fake_tailscale};
use tailnet_switch::config::{Config, Target};
use tailnet_switch::ntfy::{End, Since, agent, agent_with_body_limit, listen_once};
use tailnet_switch::switcher::Switcher;

const WORK_CURRENT_LIST: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         work@example.com*\n\
     c5f6  Example Home Net    home@example.net\n";

fn test_config(server: String) -> Config {
    Config {
        server,
        topic: "t".to_string(),
        reply_topic: Some("t-reply".to_string()),
        token: Some("tok123".to_string()),
        targets: vec![
            Target {
                name: "home".to_string(),
                account: "home@example.net".to_string(),
                trigger: "switch home".to_string(),
            },
            Target {
                name: "work".to_string(),
                account: "work@example.com".to_string(),
                trigger: "switch work".to_string(),
            },
        ],
    }
}

fn open_line(id: &str, time: i64) -> String {
    format!(r#"{{"id":"{id}","time":{time},"event":"open"}}"#)
}

fn keepalive_line(id: &str, time: i64) -> String {
    format!(r#"{{"id":"{id}","time":{time},"event":"keepalive"}}"#)
}

fn message_line(id: &str, message: &str) -> String {
    format!(r#"{{"id":"{id}","event":"message","message":"{message}"}}"#)
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    authorization: Option<String>,
    body: Option<String>,
}

/// A fake ntfy server: answers GET per config (or hangs if `hang_secs` is
/// set) and POST with 200, recording every request.
struct FakeNtfy {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl FakeNtfy {
    fn start(get_status: u16, get_lines: Vec<String>, hang_secs: Option<u64>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_for_thread = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                handle_connection(
                    stream,
                    get_status,
                    &get_lines,
                    hang_secs,
                    &requests_for_thread,
                );
            }
        });
        FakeNtfy { addr, requests }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

fn handle_connection(
    mut stream: TcpStream,
    get_status: u16,
    get_lines: &[String],
    hang_secs: Option<u64>,
    requests: &Arc<Mutex<Vec<RecordedRequest>>>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    let mut authorization = None;
    let mut content_length = 0usize;
    loop {
        let mut header_line = String::new();
        if reader.read_line(&mut header_line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = header_line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(idx) = trimmed.find(':') {
            let value = trimmed[idx + 1..].trim();
            if lower.starts_with("authorization:") {
                authorization = Some(value.to_string());
            } else if lower.starts_with("content-length:") {
                content_length = value.parse().unwrap_or(0);
            }
        }
    }

    let body = if method == "POST" {
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf).ok();
        Some(String::from_utf8_lossy(&buf).to_string())
    } else {
        None
    };

    requests.lock().unwrap().push(RecordedRequest {
        method: method.clone(),
        path,
        authorization,
        body,
    });

    if method == "GET" {
        let status_line = match get_status {
            401 => "401 Unauthorized",
            403 => "403 Forbidden",
            _ => "200 OK",
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status_line}\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n"
        );
        if let Some(secs) = hang_secs {
            thread::sleep(Duration::from_secs(secs));
        } else {
            for line in get_lines {
                let _ = writeln!(stream, "{line}");
            }
        }
    } else {
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
}

#[test]
fn trigger_switches_and_replies() {
    let server = FakeNtfy::start(
        200,
        vec![
            open_line("o1", 1790000000),
            keepalive_line("k2", 1790000001),
            message_line("m1", "switch home"),
        ],
        None,
    );
    let cfg = test_config(server.url());
    let dir = temp_dir("trigger-switches");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);
    let sw = Switcher::new(bin);
    let a = agent();
    let mut since = Since::Start;
    let on_line_calls = Cell::new(0u32);
    let mut on_line = || on_line_calls.set(on_line_calls.get() + 1);

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert_eq!(result, End::Ended);
    assert_eq!(since, Since::Id("m1".to_string()));
    assert_eq!(on_line_calls.get(), 3);

    let requests = server.requests();
    let get = requests.iter().find(|r| r.method == "GET").unwrap();
    assert_eq!(get.path, "/t/json");
    assert_eq!(get.authorization.as_deref(), Some("Bearer tok123"));

    let post = requests.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post.path, "/t-reply");
    assert_eq!(post.body.as_deref(), Some("switched to home"));
}

#[test]
fn two_triggers_reply_in_order() {
    let server = FakeNtfy::start(
        200,
        vec![
            message_line("m1", "switch work"),
            message_line("m2", "switch home"),
        ],
        None,
    );
    let cfg = test_config(server.url());
    let dir = temp_dir("two-triggers");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);
    let sw = Switcher::new(bin);
    let mut since = Since::Start;

    listen_once(&agent(), &cfg, &sw, &mut since, &mut || {});

    let bodies: Vec<String> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST")
        .filter_map(|r| r.body)
        .collect();
    assert_eq!(bodies, ["already on work", "switched to home"]);
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.lines().any(|l| l == "switch home@example.net"));
    assert!(!log.lines().any(|l| l == "switch work@example.com"));
    assert_eq!(since, Since::Id("m2".to_string()));
}

#[test]
fn no_token_sends_no_auth_header() {
    let server = FakeNtfy::start(200, vec![message_line("m1", "switch home")], None);
    let mut cfg = test_config(server.url());
    cfg.token = None;
    let dir = temp_dir("no-token");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &dir.join("log"));
    let sw = Switcher::new(bin);
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert_eq!(result, End::Ended);
    let requests = server.requests();
    let get = requests.iter().find(|r| r.method == "GET").unwrap();
    assert_eq!(get.authorization, None);
    let post = requests.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post.authorization, None);
    assert_eq!(post.body.as_deref(), Some("switched to home"));
}

#[test]
fn shared_topic_replies_on_topic() {
    let server = FakeNtfy::start(200, vec![message_line("m1", "switch home")], None);
    let mut cfg = test_config(server.url());
    cfg.reply_topic = None;
    let dir = temp_dir("shared-topic");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &dir.join("log"));
    let sw = Switcher::new(bin);
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    let requests = server.requests();
    let post = requests.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post.path, "/t");
}

#[test]
fn non_trigger_does_nothing() {
    let server = FakeNtfy::start(200, vec![message_line("m2", "hello")], None);
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert_eq!(result, End::Ended);
    let requests = server.requests();
    assert!(requests.iter().all(|r| r.method != "POST"));
}

#[test]
fn switch_failure_replies_failed() {
    let server = FakeNtfy::start(200, vec![message_line("m3", "switch home")], None);
    let cfg = test_config(server.url());
    let dir = temp_dir("switch-failure");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 1, "boom", &log_path);
    let sw = Switcher::new(bin);
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert_eq!(result, End::Ended);
    let requests = server.requests();
    let post = requests.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post.body.as_deref(), Some("failed: boom"));
}

#[test]
fn unauthorized_is_fatal() {
    let server = FakeNtfy::start(401, vec![], None);
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert!(matches!(result, End::Fatal(_)));
}

#[test]
fn forbidden_is_fatal() {
    let server = FakeNtfy::start(403, vec![], None);
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert!(matches!(result, End::Fatal(_)));
}

#[test]
fn clean_eof_returns_ended() {
    let server = FakeNtfy::start(200, vec![], None);
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();
    let mut since = Since::Start;
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert_eq!(result, End::Ended);
}

#[test]
fn reconnect_uses_since() {
    let server = FakeNtfy::start(200, vec![], None);
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();
    let mut since = Since::Id("m1".to_string());
    let mut on_line = || {};

    listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    let requests = server.requests();
    let get = requests.iter().find(|r| r.method == "GET").unwrap();
    assert_eq!(get.path, "/t/json?since=m1");
}

#[test]
fn since_from_event_time() {
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();

    // open alone must not set Since::Time: it is sent before cached messages,
    // so a drop right after it could skip a gap message.
    let server = FakeNtfy::start(200, vec![open_line("o1", 1790000000)], None);
    let cfg = test_config(server.url());
    let mut since = Since::Start;
    listen_once(&a, &cfg, &sw, &mut since, &mut || {});
    assert_eq!(since, Since::Start);

    // keepalive does set Since::Time.
    let server = FakeNtfy::start(200, vec![keepalive_line("k1", 1790000001)], None);
    let cfg = test_config(server.url());
    let mut since = Since::Start;
    listen_once(&a, &cfg, &sw, &mut since, &mut || {});
    assert_eq!(since, Since::Time(1790000001));

    // an id already seen wins over a later open/keepalive.
    let server = FakeNtfy::start(
        200,
        vec![
            open_line("o2", 1790000002),
            keepalive_line("k2", 1790000002),
        ],
        None,
    );
    let cfg = test_config(server.url());
    let mut since = Since::Id("m1".to_string());
    listen_once(&a, &cfg, &sw, &mut since, &mut || {});
    assert_eq!(since, Since::Id("m1".to_string()));
}

/// Accepts one connection, writes ntfy response headers then `raw` with no
/// trailing newline, then keeps the socket open for `keep_open_for` so the
/// client cannot see this as a clean EOF.
fn start_oversized_line_server(raw: Vec<u8>, keep_open_for: Duration) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        let _ = reader.read_line(&mut request_line);
        loop {
            let mut header_line = String::new();
            if reader.read_line(&mut header_line).unwrap_or(0) == 0 || header_line.trim().is_empty()
            {
                break;
            }
        }
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(&raw);
        let _ = stream.flush();
        thread::sleep(keep_open_for);
    });
    addr
}

#[test]
fn overlong_line_ends_stream() {
    let overlong = vec![b'x'; 64 * 1024 + 10];
    let addr = start_oversized_line_server(overlong, Duration::from_secs(5));
    let cfg = test_config(format!("http://{addr}"));
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent_with_body_limit(Duration::from_secs(3));
    let mut since = Since::Start;
    let mut on_line = || {};

    let start = Instant::now();
    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);
    let elapsed = start.elapsed();

    assert_eq!(result, End::Ended);
    assert!(elapsed < Duration::from_secs(2), "elapsed = {elapsed:?}");
}

#[test]
fn body_limit_ends_stream() {
    let server = FakeNtfy::start(200, vec![], Some(5));
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent_with_body_limit(Duration::from_secs(1));
    let mut since = Since::Start;
    let mut on_line = || {};

    let start = Instant::now();
    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);
    let elapsed = start.elapsed();

    assert_eq!(result, End::Ended);
    assert!(elapsed < Duration::from_secs(3), "elapsed = {elapsed:?}");
}
