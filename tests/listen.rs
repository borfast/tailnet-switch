//! Integration tests for the ntfy stream against a fake ntfy server and a
//! fake `tailscale` binary.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tailnet_switch::config::Config;
use tailnet_switch::ntfy::{End, Since, agent, agent_with_body_limit, listen_once};
use tailnet_switch::switcher::Switcher;

const WORK_CURRENT_LIST: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         work@example.com*\n\
     c5f6  Example Home Net    home@example.net\n";

fn test_config(server: String) -> Config {
    Config {
        server,
        topic: "t".to_string(),
        reply_topic: "t-reply".to_string(),
        token: "tok123".to_string(),
        trigger: "switch home".to_string(),
        home_account: "home@example.net".to_string(),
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

/// A fake ntfy server: answers every GET with `get_status`/`get_lines` (or
/// hangs after headers if `hang_secs` is set) and every POST with 200,
/// recording each request it sees.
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

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a fresh temp dir unique to this test invocation.
fn temp_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut dir = std::env::temp_dir();
    dir.push(format!(
        "tailnet-switch-test-{name}-{}-{}-{n}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a fake `tailscale` script that logs invocations, answers `switch --list`
/// with `list_output`, and otherwise exits with `switch_exit_code`/`switch_stderr`.
fn write_fake_tailscale(
    list_output: &str,
    switch_exit_code: i32,
    switch_stderr: &str,
    log_path: &Path,
) -> PathBuf {
    let dir = log_path.parent().unwrap();
    let script_path = dir.join("tailscale");
    let script = format!(
        "#!/bin/sh\n\
         if [ \"$1\" = --probe ]; then\n\
         exit 0\n\
         fi\n\
         echo \"$@\" >> '{log}'\n\
         if [ \"$1\" = switch ] && [ \"$2\" = --list ]; then\n\
         cat <<'TAILNET_SWITCH_LIST_EOF'\n\
         {list_output}\n\
         TAILNET_SWITCH_LIST_EOF\n\
         exit 0\n\
         fi\n\
         echo '{switch_stderr}' >&2\n\
         exit {switch_exit_code}\n",
        log = log_path.display(),
    );
    std::fs::write(&script_path, script).unwrap();
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&script_path);
    script_path
}

/// Probe-execs the script (a no-op `--probe` arg) until exec stops racing
/// ETXTBSY: once our probe succeeds, no later fork can still hold our write fd.
fn wait_until_executable(script_path: &Path) {
    const MAX_TRIES: u32 = 200;
    for _ in 0..MAX_TRIES {
        match Command::new(script_path).arg("--probe").output() {
            Ok(_) => return,
            Err(e) if e.raw_os_error() == Some(26) => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("fake tailscale probe failed: {e}"),
        }
    }
    panic!("fake tailscale script still busy after {MAX_TRIES} probes");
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
    let mut on_line = || {};

    let result = listen_once(&a, &cfg, &sw, &mut since, &mut on_line);

    assert_eq!(result, End::Ended);
    assert_eq!(since, Since::Id("m1".to_string()));

    let requests = server.requests();
    let get = requests.iter().find(|r| r.method == "GET").unwrap();
    assert_eq!(get.authorization.as_deref(), Some("Bearer tok123"));

    let post = requests.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post.path, "/t-reply");
    assert_eq!(post.body.as_deref(), Some("switched to home"));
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
    let lines = vec![
        open_line("o1", 1790000000),
        keepalive_line("k1", 1790000000),
    ];
    let server = FakeNtfy::start(200, lines, None);
    let cfg = test_config(server.url());
    let sw = Switcher::new("/nonexistent/tailscale-should-not-run");
    let a = agent();

    let mut since = Since::Start;
    listen_once(&a, &cfg, &sw, &mut since, &mut || {});
    assert_eq!(since, Since::Time(1790000000));

    let mut since = Since::Id("m1".to_string());
    listen_once(&a, &cfg, &sw, &mut since, &mut || {});
    assert_eq!(since, Since::Id("m1".to_string()));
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
