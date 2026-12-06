# tailnet-switch

A small daemon that listens on an ntfy topic. You configure one or more
targets: a name, a Tailscale profile and a trigger message. When it sees
a target's trigger, it runs `tailscale switch` to that target's profile.
If Tailscale is not running, it starts it with a plain `tailscale up`. It
replies on ntfy with the result.

Replies: `switched to <name>`, `already on <name>`, either one followed by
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

It asks for each setting, then for each target. For each target it shows
your Tailscale profiles so you can pick one. It writes
`~/.config/tailnet-switch/config.toml` with mode 600. It does not change a file that already exists. At the end it prints
a `curl` command to test with.

To write the file by hand, create `~/.config/tailnet-switch/config.toml`:

```toml
server = "http://192.168.1.10:8080"
topic = "a-long-random-topic-name"
reply_topic = "a-long-random-topic-name-reply"   # optional
token = "<token>"   # optional, see below

[[target]]
name = "home"
account = "you@home.example"
# trigger = "switch home"   # optional, default "switch <name>"

[[target]]
name = "work"
account = "you@work.example"
```

You need at least one `[[target]]`. Each one has a `name` and an
`account` (the Account or ID column of `tailscale switch --list`).
`trigger` is optional and defaults to `switch <name>`. Two targets cannot
have the same name or the same trigger. If one email is on two profiles,
use the profile ID as `account`.

`reply_topic` and `token` are optional. Unknown fields are an error.

Without `reply_topic`, replies go to `topic`. Then your phone sees the
trigger and the reply on one topic. In that case the trigger must not
look like a reply (text that starts with `switched to `, `already on `,
or `failed:`).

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

The daemon must reach ntfy on every target tailnet, for example over the
home LAN. If a target uses an exit node or a subnet route that cuts off
ntfy, the daemon cannot see triggers there, and no trigger can switch it
back.

### Upgrading from 0.1

Version 0.2 removed `trigger` and `home_account`. An old file does not
load. Move them into one `[[target]]` block. Before:

```toml
trigger = "switch home"
home_account = "you@home.example"
```

After:

```toml
[[target]]
name = "home"
account = "you@home.example"
```

If your old trigger was not `switch home`, add it as `trigger` in the
block.

## Tailscale setup

Run this once for each Tailscale profile, so the daemon can switch
profiles as your normal user, without root:

```sh
sudo tailscale set --operator=$USER
```

## Install

There are two parts: the binary, and a systemd user service that runs it.

### The binary

Pick one of these.

**With mise.** Add this to your mise config (for example
`~/.config/mise/config.toml`), then run `mise install`:

```toml
[tool_alias]
tailnet-switch = "github:borfast/tailnet-switch"

[tools]
tailnet-switch = "latest"
```

To get a new release, run `mise upgrade tailnet-switch`. mise installs
only the binary, not the service.

**From a release.** Download the `.tar.gz` file for Linux x86_64 from the
[releases page](https://github.com/borfast/tailnet-switch/releases). It is
built on Ubuntu 24.04. It holds the binary and the service unit file. Then:

```sh
tar -xzf tailnet-switch-v*-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 tailnet-switch ~/.local/bin/tailnet-switch
mkdir -p ~/.config/systemd/user
sed "s|^ExecStart=.*|ExecStart=%h/.local/bin/tailnet-switch|" \
  tailnet-switch.service > ~/.config/systemd/user/tailnet-switch.service
```

**From source.** You need Rust. In a clone of this repo:

```sh
cargo build --release
install -Dm755 target/release/tailnet-switch ~/.local/bin/tailnet-switch
mkdir -p ~/.config/systemd/user
sed "s|^ExecStart=.*|ExecStart=%h/.local/bin/tailnet-switch|" \
  contrib/tailnet-switch.service > ~/.config/systemd/user/tailnet-switch.service
```

### The service

The unit file in `contrib/` runs the mise shim
(`%h/.local/share/mise/shims/tailnet-switch`), which keeps working after
upgrades. The release and source steps above install it with `ExecStart`
changed to `~/.local/bin/tailnet-switch`. With mise, download it as is:

```sh
mkdir -p ~/.config/systemd/user
curl -fsSL -o ~/.config/systemd/user/tailnet-switch.service \
  https://raw.githubusercontent.com/borfast/tailnet-switch/master/contrib/tailnet-switch.service
```

Write the config file first (see Config), then start the service:

```sh
systemctl --user daemon-reload
systemctl --user enable --now tailnet-switch
loginctl enable-linger $USER
```

`loginctl enable-linger` lets the service run without an active login
session.

After an upgrade, restart it with `systemctl --user restart tailnet-switch`.

## Testing

Send a trigger message:

```sh
curl -H "Authorization: Bearer <token>" -d "switch home" <server>/<topic>
curl -H "Authorization: Bearer <token>" -d "switch work" <server>/<topic>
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
