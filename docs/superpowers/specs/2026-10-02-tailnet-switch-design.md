# tailnet-switch design

## Goal

The desktop stays at home. Sometimes it is left on the work tailnet. From
anywhere, I send an ntfy message, and the desktop switches to the home
tailnet. The desktop reaches ntfy on the homelab NUC through the home LAN,
so this works while it is on the work tailnet.

Since 0.2, the config has a list of targets, so the same message flow can
also switch to work (or any other profile). See
`2026-12-03-multiple-targets-design.md`.

## Constraints

- Rust. Low, steady RAM and CPU use. No async runtime.
- Runs as my user (systemd user service), not root. This needs
  `tailscale set --operator=$USER` on each Tailscale profile (done).
- Root service is the fallback only if the operator setting fails.

## Behaviour

1. Read `~/.config/tailnet-switch/config.toml` once at start.
2. Open a long GET to `<server>/<topic>/json` with header
   `Authorization: Bearer <token>` if a token is set. ntfy sends one JSON
   object per line.
3. For each line with `"event": "message"`, compare `message` (trimmed)
   with each target's `trigger`. Exact match only. Other lines and events
   are ignored.
4. On a match, with that target's `account`:
   - Run `tailscale switch --list`. If no profile has `account` as its
     account or ID, fail. If more than one has it, fail and ask for the
     profile ID. If the match is the current profile (row marked `*`),
     do nothing and reply "already on <name>".
   - Else run `tailscale switch <account>`.
   - Then read `BackendState` from `tailscale status --json` (the exit
     code is ignored if the output parses). `Running`: nothing to do.
     `NeedsLogin` or `NeedsMachineAuth`: fail, because a bare `up` would
     wait for a browser login or admin approval. Any other state: run a
     bare `tailscale up` (no flags, so settings stay unchanged). Kill it
     after 30 s. If `status` fails (tailscaled down), fail.
5. POST a short result to `<server>/<reply_topic>`: "switched to <name>",
   "already on <name>", either one followed by ", Tailscale started", or
   "failed: <reason>".
   Then close the stream and reconnect (wait 1 s), because the switch may
   have changed the route to ntfy. The HTTP agent keeps no idle
   connections, for the same reason.
6. If the connection drops, wait and reconnect. Waits double from 1 s up
   to 60 s. Any line received resets the wait to 1 s.
7. Each stream has a 5 minute body limit. Then it closes and reconnects.
   This also finds a connection that died without a signal (ureq 3 has
   no idle read timeout).
8. On reconnect, add `?since=<value>` so a trigger sent while
   disconnected is not lost. The value is the last message ID, or, if no
   message came yet, the `time` of the last event. The first connect has
   no `since`.

## Config

File mode must be 600. The program refuses to start if group or others
can read it.

```toml
server = "http://192.168.1.10:8080"
topic = "a-long-random-topic-name"
reply_topic = "a-long-random-topic-name-reply"   # optional, default: topic
token = "tk_..."             # optional; read on topic, write on reply_topic

[[target]]
name = "home"
account = "you@home.example"
# trigger = "switch home"    # optional, default "switch <name>"

[[target]]
name = "work"
account = "you@work.example"
```

At least one target. Names and triggers must be unique (trimmed). An old
0.1 file (with `trigger` or `home_account`) fails with a message that
points to the README.

`reply_topic` is optional. Without it, replies go to `topic`. The daemon
then also receives its own replies; they never match a trigger, because
`load` rejects a trigger that looks like a reply when the topics are the
same.

`token` is optional, for ntfy servers without login. Without it, no
`Authorization` header is sent and a warning is logged at start. The topic
name is then the only secret. All other fields are required. Unknown
fields are an error.

## Init command

`tailnet-switch init` asks for each setting on the terminal and writes the
config file. Defaults: topic `tailnet-switch-<12 random hex chars>`, reply
topic `<topic>-reply` (typing the topic again gives one shared topic), no
token. Then it asks for targets in a loop: name
(default `home` for the first), trigger (default `switch <name>`) and
profile, then "Add another target? [y/N]". It lists profiles from
`tailscale switch --list` and asks for a number; if that fails, it asks
for the account as text. It saves the email, or the profile ID if that
email is on more than one profile. It rejects a name or trigger that is
already used. The `curl` command uses the first target's trigger. A server URL must start with `http://` or
`https://`. It creates the file with mode 600 and fails if the file
exists. It then loads the file to check it and prints a `curl` test
command with the token shown as `<token>`. Any other argument prints
usage and exits 2.

## Errors

- Config missing, unreadable, wrong mode, or invalid: log and exit 1.
- HTTP 401 or 403: log and exit 1. Retrying does not help.
- Other HTTP or network errors: log and retry with the wait above.
- `tailscale` fails or is not found: log, send "failed" reply, keep
  listening.
- Reply POST fails: log only.
- Logs go to stderr. systemd puts them in the journal.

## Dependencies

`ureq` 3.x (blocking HTTP, rustls), `serde`, `serde_json`, `toml`.

## Code layout

- `config.rs`: load and check the config file.
- `stream.rs`: read ntfy lines and pick out trigger matches.
- `switcher.rs`: read the current profile, run the switch, and start
  Tailscale if needed. The
  `tailscale` binary path can be set, so tests use a fake script.
- `main.rs`: the reconnect loop and replies.

## Install

- `cargo build --release`, copy binary to `~/.local/bin/tailnet-switch`.
- `~/.config/systemd/user/tailnet-switch.service`, `Restart=on-failure`,
  enabled with `systemctl --user enable --now tailnet-switch`.
- `loginctl enable-linger $USER` so it runs without a login session.

## Tests

- Config: valid file, missing field, unknown field, wrong mode.
- Stream: trigger match, near match, non-message events, bad JSON.
- Switcher: parse `switch --list` output; already-home, switch ok, and
  switch fail cases with a fake `tailscale` script.
- Backoff: wait sequence and reset.

## Risky areas

Take care when you change these. Each one has tests.

1. **Dead connection with no signal** (NAT or Wi-Fi drop): the 5 minute
   body limit must end the stream even while a read is blocked. Test:
   `body_limit_ends_stream`.
2. **Server closes the stream cleanly** (ntfy restart): reconnect with
   backoff. Do not exit and do not loop fast. Tests:
   `clean_eof_returns_ended`, `backoff_sequence`, `backoff_reset`.
3. **Trigger sent while disconnected**: reconnect with `since`. The
   first connect sends no `since`, so old triggers do not run at start.
   Tests: `open_event_gives_time`, `reconnect_uses_since`,
   `since_from_event_time`.
4. **Token in logs**: the `Debug` output of `Config` must hide the token.
   Test: `debug_redacts_token`.
5. **A target's `account` not in the profile list** (typo, logged out): reply
   `failed: profile <account> not found` and do not run `tailscale switch`.
   Test: `unknown_profile_fails`.
6. **Route to ntfy changes after a switch** (ntfy reached through the old
   tailnet): reopen the stream after every trigger, never reuse a pooled
   connection. Tests: `trigger_ends_stream_so_it_reconnects`,
   `agent_keeps_no_idle_connections`.

## Out of scope

Automatic return to a target after some time. Tray icon.
