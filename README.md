# tailnet-switch

A small daemon that listens on an ntfy topic. When it sees a trigger
message, it runs `tailscale switch` to your home Tailscale profile. If
Tailscale is not running, it starts it with a plain `tailscale up`. It
replies on ntfy with the result.

Replies: `switched to home`, `already on home`, either one followed by
`, Tailscale started`, or `failed: <reason>`.

It cannot start Tailscale when it needs a new login or admin approval, or
when the `tailscaled` service itself is down (that needs root). Then it
replies `failed`.

It uses no async runtime and holds one long HTTP connection. It
reconnects with a growing wait if the connection drops.

For the design, the reasons behind it and the risky areas to take care
with, see
[docs/superpowers/specs/2026-10-02-tailnet-switch-design.md](docs/superpowers/specs/2026-10-02-tailnet-switch-design.md).

## Config

The simple way: after you install the binary (see Install), run:

```sh
tailnet-switch init
```

It asks for each setting, shows your Tailscale profiles so you can pick
the home one, and writes `~/.config/tailnet-switch/config.toml` with mode
600. It does not change a file that already exists. At the end it prints
a `curl` command to test with.

To write the file by hand, create `~/.config/tailnet-switch/config.toml`:

```toml
server = "http://192.168.1.10:8080"
topic = "a-long-random-topic-name"
reply_topic = "a-long-random-topic-name-reply"   # optional
token = "<token>"   # optional, see below
trigger = "switch home"
home_account = "you@home.example"
```

`reply_topic` and `token` are optional. All other fields are required.
Unknown fields are an error.

Without `reply_topic`, replies go to `topic`. Then your phone sees the
trigger and the reply on one topic. In that case the trigger must not
look like a reply (text that starts with `switched to home`,
`already on home`, or `failed:`).

Set the file mode to 600. The daemon refuses to start if group or
others can read it:

```sh
chmod 600 ~/.config/tailnet-switch/config.toml
```

If your ntfy server uses login, set `token`. The token needs read access
on `topic` and write access on `reply_topic`. To make one on the ntfy
server:

```sh
ntfy user add tailnet-switch
ntfy access tailnet-switch <topic> read-only
ntfy access tailnet-switch <reply_topic> write-only
ntfy token add tailnet-switch
```

If your ntfy server has no login, leave `token` out. The daemon then
sends no `Authorization` header and logs a warning at start. Anyone who
can reach ntfy and knows the topic name can then trigger a switch, so
use a long, random topic name.

## Tailscale setup

Run this once for each Tailscale profile, so the daemon can switch
profiles as your normal user, without root:

```sh
sudo tailscale set --operator=$USER
```

## Install

```sh
cargo build --release
install -Dm755 target/release/tailnet-switch ~/.local/bin/tailnet-switch
install -Dm644 contrib/tailnet-switch.service ~/.config/systemd/user/tailnet-switch.service
systemctl --user daemon-reload
systemctl --user enable --now tailnet-switch
loginctl enable-linger $USER
```

`loginctl enable-linger` lets the service run without an active login
session.

## Testing

Send a trigger message:

```sh
curl -H "Authorization: Bearer <token>" -d "switch home" <server>/<topic>
```

Without a token, leave out the `-H` part.

The daemon should switch Tailscale profiles and post a reply on
`reply_topic`.

## Logs

```sh
journalctl --user -u tailnet-switch -f
```

## If the service stops and does not restart

A config error or an unauthorised ntfy token (HTTP 401 or 403) makes the
daemon exit with status 1. systemd will not restart it on that status.
Check the logs, fix the config file or token, then run:

```sh
systemctl --user restart tailnet-switch
```
