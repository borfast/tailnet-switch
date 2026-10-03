# tailnet-switch Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A small Rust daemon that listens on an ntfy topic and runs `tailscale switch <home_account>` when the trigger message arrives.

**Architecture:** One blocking loop. `ntfy::listen_once` opens one streaming GET and handles lines until the stream ends. `main` wraps it in a reconnect loop with backoff. Pure logic (config, line parsing, backoff, `switch --list` parsing) lives in small modules with unit tests.

**Tech Stack:** Rust 1.99 (rustup), `ureq` 3.x (feature `rustls`), `serde` (derive), `serde_json`, `toml`. Dev: none beyond std.

**Spec:** `docs/superpowers/specs/2026-10-02-tailnet-switch-design.md`

## Global Constraints

- No async runtime. No crates beyond `ureq`, `serde`, `serde_json`, `toml`.
- Use `ureq` 3.x. It has no idle read timeout, so each stream gets a total body limit: `timeout_recv_body` = 300 s. 2.x is not used: no release since 2024-12.
- Config path: `$HOME/.config/tailnet-switch/config.toml`. Mode must have no group/other bits (`mode & 0o077 == 0`).
- Config fields, unknown fields rejected: `server`, `topic`, `reply_topic`, `trigger`, `home_account` (required), `reply_topic` and `token` (optional; `reply_topic` defaults to `topic`).
- Stream URL: `<server>/<topic>/json`, header `Authorization: Bearer <token>` only when `token` is set. Reply: POST body to `<server>/<reply_topic>`, same header rule.
- Reply texts, exact: `switched to home`, `already on home`, `failed: <reason>`.
- Backoff: 1 s, doubles, cap 60 s, reset to 1 s after any received line.
- HTTP 401/403: exit 1. Config errors: exit 1. All else: retry.
- Never print the token. Logs go to stderr.
- Code comments: at most 2 lines each.

## Review Focus

1. **Silent dead connection** (NAT or Wi-Fi drop, no FIN): the 300 s body limit must end the stream even while a read is blocked, then reconnect. Task 4 test `body_limit_ends_stream`.
2. **Server closes the stream cleanly** (ntfy restart): must reconnect with backoff, not exit and not loop fast. Task 4 test `clean_eof_returns_ended`; Task 2 backoff tests.
3. **Trigger sent during the reconnect gap** (every 5 min, and after errors): reconnect with `since=<last message id>`, or `since=<time of last event>` if no message came yet. First connect sends no `since` (do not replay old triggers at start). Task 2 test `open_event_gives_time`; Task 4 tests `reconnect_uses_since`, `since_from_event_time`.
4. **Token leak in logs:** `Config`'s `Debug` must print `token: "<redacted>"`. Task 1 test `debug_redacts_token`.
5. **`home_account` not in profile list** (typo, logged out): reply `failed: profile <name> not found`, do not run `tailscale switch`. Task 3 test `unknown_profile_fails`.

---

## File Structure

- `Cargo.toml`
- `src/lib.rs`: declares modules `config`, `stream`, `backoff`, `switcher`, `ntfy`.
- `src/config.rs`: load, check mode, parse.
- `src/stream.rs`: classify one ntfy JSON line.
- `src/backoff.rs`: wait sequence.
- `src/switcher.rs`: parse `switch --list`, run the switch.
- `src/ntfy.rs`: one streaming connection and the reply POST.
- `src/main.rs`: load config, reconnect loop, exit codes.
- `tests/listen.rs`: integration test with a fake ntfy server and a fake `tailscale` script.
- `contrib/tailnet-switch.service`, `README.md`.

---

### Task 1: Project setup and config

**Files:**
- Create: `Cargo.toml`, `.gitignore` (`/target`), `src/lib.rs`, `src/config.rs`, `src/main.rs` (stub: `fn main() {}`)

**Interfaces:**
- Produces:
  - `pub struct Config { pub server: String, pub topic: String, pub reply_topic: String, pub token: Option<String>, pub trigger: String, pub home_account: String }` with `#[derive(Deserialize)]`, `#[serde(deny_unknown_fields)]`, and a manual `Debug` that redacts `token`.
  - `pub enum ConfigError { Io(std::io::Error), Mode(u32), Parse(String) }` with `Display`.
  - `pub fn load(path: &Path) -> Result<Config, ConfigError>`: stat, check mode, read, `toml::from_str`. Trim a trailing `/` from `server`.
  - `pub fn default_path() -> Option<PathBuf>`: `$HOME/.config/tailnet-switch/config.toml`.

- [ ] **Step 1: `cargo init --lib --name tailnet-switch`, add deps** (`ureq = { version = "3", default-features = false, features = ["rustls"] }`, `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`, `toml = "0.9"` or latest). Add `src/main.rs` stub. Run `cargo build`. Expected: builds.

- [ ] **Step 2: Write failing tests in `src/config.rs`** (`#[cfg(test)]`, write temp files under `std::env::temp_dir()` with a unique name, set mode with `std::os::unix::fs::PermissionsExt`):
  - `valid_file_loads`: all six fields, mode 600 → `Ok`, `cfg.trigger == "switch home"`.
  - `server_trailing_slash_trimmed`: `server = "http://h:80/"` → `cfg.server == "http://h:80"`.
  - `missing_field_fails`: no `home_account` → `Err(ConfigError::Parse(_))`.
  - `unknown_field_fails`: extra `foo = 1` → `Err(ConfigError::Parse(_))`.
  - `group_readable_fails`: mode 640 → `Err(ConfigError::Mode(0o640))`.
  - `missing_file_fails`: → `Err(ConfigError::Io(_))`.
  - `token_is_optional`: no `token` line → `Ok`, `cfg.token == None`.
  - `debug_redacts_token`: `format!("{cfg:?}")` contains `<redacted>` and not the token value.

- [ ] **Step 3: Run `cargo test config`.** Expected: FAIL (does not compile).
- [ ] **Step 4: Implement `config.rs`.** Mode check uses `metadata.permissions().mode() & 0o777`.
- [ ] **Step 5: Run `cargo test config`.** Expected: 7 passed.
- [ ] **Step 6: Commit** `feat: add config loading`.

---

### Task 2: Line parsing and backoff

**Files:**
- Create: `src/stream.rs`, `src/backoff.rs`

**Interfaces:**
- Produces:
  - `pub enum Line { Trigger { id: String }, Message { id: String }, Event { time: i64 }, Other }` in `stream.rs`.
  - `pub fn classify(line: &str, trigger: &str) -> Line`: parse with `serde_json::from_str::<serde_json::Value>`. `event == "message"` and `message.trim() == trigger` → `Trigger`. Other `message` events → `Message`. Other valid events with a numeric `time` (`open`, `keepalive`) → `Event { time }`. Anything else, including bad JSON → `Other`. `id` is the event's `id` string.
  - `pub struct Backoff` in `backoff.rs`: `pub fn new() -> Self`, `pub fn next(&mut self) -> Duration`, `pub fn reset(&mut self)`.

- [ ] **Step 1: Write failing tests:**
  - `trigger_matches`: `{"id":"a1","event":"message","message":"switch home"}` → `Trigger{id:"a1"}`.
  - `trigger_trims_whitespace`: message `"  switch home\n"` → `Trigger`.
  - `near_match_is_message`: `"switch home now"` and `"Switch Home"` → `Message`.
  - `open_event_gives_time`: `{"id":"x","time":1790000000,"event":"open"}` and the same with `keepalive` → `Event{time:1790000000}`.
  - `bad_json_is_other`: `"not json"` and `""` → `Other`.
  - `backoff_sequence`: `next()` six times then twice more → 1, 2, 4, 8, 16, 32, 60, 60 seconds.
  - `backoff_reset`: two `next()`, `reset()`, `next()` → 1 s.
- [ ] **Step 2: Run `cargo test stream backoff`.** Expected: FAIL.
- [ ] **Step 3: Implement both modules.**
- [ ] **Step 4: Run tests.** Expected: 7 passed.
- [ ] **Step 5: Commit** `feat: add line parsing and backoff`.

---

### Task 3: Switcher

**Files:**
- Create: `src/switcher.rs`

**Interfaces:**
- Produces:
  - `pub struct Profile { pub id: String, pub account: String, pub current: bool }`.
  - `pub fn parse_list(out: &str) -> Vec<Profile>`: skip the header line and blank lines. For each row: first whitespace token is `id`, last token is `account`. A trailing `*` on `account` means `current = true` and is removed. The Tailnet column can contain spaces, so do not rely on it.
  - `pub enum Outcome { Switched, AlreadyHome }`.
  - `pub struct Switcher { bin: PathBuf }`: `pub fn new(bin: impl Into<PathBuf>) -> Self`, `pub fn switch_home(&self, home: &str) -> Result<Outcome, String>`.
  - `switch_home`: run `<bin> switch --list`. Find the profile whose `account` or `id` equals `home`. None → `Err(format!("profile {home} not found"))`. Found and `current` → `AlreadyHome`. Else run `<bin> switch <home>`; non-zero exit → `Err` with trimmed stderr (or `exit status N` if empty). Spawn error → `Err` with the io error text.

Real output to use in tests:
```
ID    Tailnet             Account
5488  vpn.example         work@example.com
c5f6  Example Home Net    home@example.net*
```

- [ ] **Step 1: Write failing tests.** Fake binary: a shell script written to a temp dir, mode 755, that prints a fixed list for `switch --list`, appends its args to a log file, and exits with a code set when the script is written.
  - `parse_list_real_output`: the text above → 2 profiles; second has `id "c5f6"`, `account "home@example.net"`, `current true`.
  - `already_home`: home is current → `Ok(AlreadyHome)`, log has no `switch home@...` call.
  - `switches_when_on_work`: work is current → `Ok(Switched)`, log has `switch home@example.net`.
  - `match_by_id`: `home = "c5f6"` works the same.
  - `unknown_profile_fails`: `home = "nobody@x"` → `Err("profile nobody@x not found")`, no switch call.
  - `switch_failure_reports_stderr`: switch exits 1 with stderr `boom` → `Err("boom")`.
  - `missing_binary_fails`: bin path does not exist → `Err(_)`.
- [ ] **Step 2: Run `cargo test switcher`.** Expected: FAIL.
- [ ] **Step 3: Implement with `std::process::Command`.**
- [ ] **Step 4: Run tests.** Expected: 7 passed.
- [ ] **Step 5: Commit** `feat: add tailscale switcher`.

---

### Task 4: ntfy connection

**Files:**
- Create: `src/ntfy.rs`, `tests/listen.rs`

**Interfaces:**
- Consumes: `Config` (Task 1), `classify`/`Line` (Task 2), `Switcher`/`Outcome` (Task 3).
- Produces:
  - `pub fn agent() -> ureq::Agent`: calls `agent_with_body_limit(300 s)`.
  - `pub fn agent_with_body_limit(d: Duration) -> ureq::Agent`: `Agent::config_builder().timeout_connect(Some(10 s)).timeout_recv_response(Some(30 s)).timeout_recv_body(Some(d)).build().into()`.
  - `pub enum End { Ended, Fatal(String) }`.
  - `#[derive(Debug, PartialEq)] pub enum Since { Start, Time(i64), Id(String) }`. `Start` = no query param.
  - `pub fn listen_once(agent: &ureq::Agent, cfg: &Config, sw: &Switcher, since: &mut Since, on_line: &mut dyn FnMut()) -> End`.
    - GET `<server>/<topic>/json`, plus `?since=<id>` for `Id`, `?since=<time>` for `Time`.
    - `Err(ureq::Error::StatusCode(401|403))` → `Fatal("unauthorized (HTTP N)")`. Other errors → log, `Ended`.
    - Read `resp.into_body().into_reader()` with `BufReader::lines()`. For each line call `on_line()` (main uses it to reset backoff). `Trigger`/`Message` set `*since = Since::Id(id)`. `Event { time }` sets `*since = Since::Time(time)` unless `since` is already `Id`. On `Trigger`: call `sw.switch_home(&cfg.home_account)`, map to the reply text, call `reply`.
    - Read error or EOF → `Ended`.
  - `pub fn reply(agent: &ureq::Agent, cfg: &Config, text: &str)`: POST, log on failure, never panic.

- [ ] **Step 1: Write failing tests in `tests/listen.rs`.** Fake ntfy: a `std::net::TcpListener` on `127.0.0.1:0` in a thread. It reads each request's head, records method, path and `Authorization` header, and for the GET returns `HTTP/1.1 200 OK`, `Content-Type: application/x-ndjson`, `Connection: close`, then given lines, then closes. For the POST it reads the body (by `Content-Length`), records it, returns `200`. Use the fake `tailscale` script approach from Task 3 (copy the helper; tests cannot share private test code across crates).
  - `trigger_switches_and_replies`: lines `open`, `keepalive`, trigger message (id `m1`), work current → recorded POST to `/<reply_topic>` with body `switched to home`; GET had `Authorization: Bearer <token>`; `since == Since::Id("m1")`; returns `Ended`.
  - `no_token_sends_no_auth_header`: `cfg.token = None`, trigger message → GET and POST have no `Authorization` header; reply body `switched to home`.
  - `non_trigger_does_nothing`: message `hello` → no POST, no switch call.
  - `switch_failure_replies_failed`: switch exits 1, stderr `boom` → body `failed: boom`.
  - `unauthorized_is_fatal`: server returns `401` → `Fatal(_)`.
  - `clean_eof_returns_ended`: no lines, close → `Ended`.
  - `reconnect_uses_since`: call with `Since::Id("m1")` → GET path is `/<topic>/json?since=m1`.
  - `since_from_event_time`: lines `open` (time 1790000000), keepalive, close, starting with `Since::Start` → `Since::Time(1790000000)`; a second run starting from `Since::Id("m1")` with the same lines keeps `Id("m1")`.
  - `body_limit_ends_stream`: `agent_with_body_limit(1 s)`, server sends headers then nothing for 5 s → returns `Ended` in under 3 s.
- [ ] **Step 2: Run `cargo test --test listen`.** Expected: FAIL.
- [ ] **Step 3: Implement `ntfy.rs`.**
- [ ] **Step 4: Run `cargo test`.** Expected: all pass.
- [ ] **Step 5: Commit** `feat: add ntfy stream and reply`.

---

### Task 5: Main loop, service file, docs

**Files:**
- Modify: `src/main.rs`
- Create: `contrib/tailnet-switch.service`, `README.md`

**Interfaces:**
- Consumes: `config::{default_path, load}`, `ntfy::{agent, listen_once, End, Since}` (start with `Since::Start`), `Switcher::new("tailscale")`, `Backoff`.

- [ ] **Step 1: Implement `main`.** Load config; on error `eprintln!` and `exit(1)`. Loop: `listen_once` with `on_line` calling `backoff.reset()`. `Fatal(msg)` → log, `exit(1)`. `Ended` → `sleep(backoff.next())`, log the wait. Log one line at start (server and topic, never the token). If `token` is `None`, also log `no token set, using topic name only`.
- [ ] **Step 2: Write `contrib/tailnet-switch.service`:**
```ini
[Unit]
Description=Switch Tailscale to home tailnet on ntfy message
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=%h/.local/bin/tailnet-switch
Restart=on-failure
RestartSec=30
MemoryMax=32M

[Install]
WantedBy=default.target
```
- [ ] **Step 3: Write `README.md`:** what it does; config example from the spec with `chmod 600`; `token` is optional; with login, the token needs read on `topic` and write on `reply_topic` (show the `ntfy user add` / `ntfy access` / `ntfy token add` commands); without login, leave it out and use a long random topic name; `sudo tailscale set --operator=$USER` on each profile; install steps: `cargo build --release`, `install -Dm755 target/release/tailnet-switch ~/.local/bin/tailnet-switch`, `install -Dm644 contrib/tailnet-switch.service ~/.config/systemd/user/tailnet-switch.service`, `systemctl --user daemon-reload`, `systemctl --user enable --now tailnet-switch`, `loginctl enable-linger $USER`; how to test: `curl -H "Authorization: Bearer <token>" -d "switch home" <server>/<topic>`; logs: `journalctl --user -u tailnet-switch -f`.
- [ ] **Step 4: Verify.** Run `cargo test` (all pass), `cargo clippy -- -D warnings` (no warnings), `cargo build --release`. Run the release binary with no config file present: `HOME=$(mktemp -d) target/release/tailnet-switch; echo $?` → error message, `1`.
- [ ] **Step 5: Commit** `feat: add main loop, service file and README`.

---

### Task 6: Init command and optional reply topic (added after Task 5)

**Files:**
- Create: `src/reply.rs`, `src/init.rs`
- Modify: `src/config.rs`, `src/switcher.rs`, `src/ntfy.rs`, `src/main.rs`, `README.md`

**Interfaces:**
- `reply::text(&Result<Outcome, String>) -> String`, `reply::is_reply(&str) -> bool`.
- `Config.reply_topic: Option<String>`; `Config::reply_topic(&self) -> &str` returns it or `topic`. `load` returns `Parse` if the topics match and `is_reply(trigger.trim())`.
- `Switcher::list(&self) -> Result<Vec<Profile>, String>`; `switch_home` uses it.
- `init::Answers { server, topic, reply_topic: Option, token: Option, trigger, home_account }`.
- `init::ask(&mut dyn BufRead, &mut dyn Write, &[Profile], suffix: &str) -> Result<Answers, String>`, `init::render(&Answers) -> String`, `init::write_new(&Path, &str) -> io::Result<()>` (create_new, mode 600), `init::random_suffix() -> io::Result<String>`, `init::test_command(&Answers) -> String`.
- `main`: no args → daemon; `init` → init; `-h`/`--help` → usage; else usage on stderr, exit 2.

- [ ] **Step 1: Tests.** config: `reply_topic_defaults_to_topic`, `reply_topic_when_set`, `trigger_like_reply_on_shared_topic_fails`, `trigger_like_reply_on_own_reply_topic_is_fine`. listen: `shared_topic_replies_on_topic` (POST path `/t`). init: defaults, all answers, reply topic equal to topic left out, bad URL asks again, bad profile number asks again, trigger like reply asks again, no profiles asks for account, early end of input fails, render round trip through `Config`, render leaves out unset fields, test command hides token, `write_new` mode 600 and refuses existing, random suffix is 12 hex chars.
- [ ] **Step 2: Implement.** As in the interfaces above.
- [ ] **Step 3: Verify.** `cargo test`, `cargo clippy --all-targets -- -D warnings`. Run `init` with a temp `HOME` and piped answers; run it again (exit 1, file unchanged); run with an unknown argument (exit 2).
- [ ] **Step 4: Commit.**

---

### Task 7: Start Tailscale when it is down (added after Task 6)

**Files:**
- Modify: `src/switcher.rs`, `src/reply.rs`, `tests/common/mod.rs`, `tests/switcher.rs`, `README.md`

**Interfaces:**
- `Outcome` becomes `pub struct Outcome { pub switched: bool, pub started: bool }`.
- `Switcher::with_up_timeout(self, Duration) -> Self`; default 30 s.
- `switch_home`: switch step as before, then `BackendState` from `status --json` (parse stdout, ignore exit code if it parses, else `command_error`). `Running` → no-op; `NeedsLogin` → `Err("Tailscale needs login")`; `NeedsMachineAuth` → `Err("Tailscale needs machine approval")`; else bare `tailscale up`, killed after the timeout → `Err("tailscale up did not finish within <Duration:?>")`; non-zero → `Err("tailscale up failed: <stderr or exit status>")`.
- `reply::text`: base `switched to home` / `already on home`, plus `, Tailscale started` when `started`. `is_reply` uses `starts_with` for both bases.
- Test helper `FakeTailscale { list_output, switch_exit_code, switch_stderr, state: Option<&str>, status_exit_code, up_exit_code, up_stderr, up_sleep_secs }` with `new(list)` (state `Running`) and `write(&log)`; `write_fake_tailscale` wraps it.

- [ ] **Step 1: Tests.** switcher: already home and running → no `up`; switch failure → no `up`; `stopped_after_switch_is_started` (`up` logged after `switch`); `stopped_when_already_home_is_started`; `stopped_status_with_nonzero_exit_still_starts`; `needs_login_fails_without_up`; `needs_machine_auth_fails_without_up`; `tailscaled_down_fails_without_up`; `up_failure_reports_stderr`; `up_that_hangs_times_out` (500 ms timeout, under 3 s). reply: all five texts; every text passes `is_reply`.
- [ ] **Step 2: Implement.**
- [ ] **Step 3: Verify.** `cargo test`, clippy, switcher tests 5 times with `--test-threads=16`.
- [ ] **Step 4: Commit.**
