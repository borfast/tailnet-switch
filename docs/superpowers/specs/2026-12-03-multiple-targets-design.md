# Multiple targets design

## Why

Today the daemon can only switch the desktop to the home tailnet. Sometimes
an agent runs on the desktop and needs the work tailnet while the owner is
away. The owner wants to send a message from the phone to switch to work,
and later another message to switch back to home.

## Goals

- Switch to any configured Tailscale profile by an ntfy message.
- Support any number of targets, not only home and work, because the repo
  will be public and other users may have more tailnets.
- Keep all current behaviour for each switch: the "already on" check,
  starting Tailscale if it is stopped, the reply, reconnect and `since`.

## Non-goals

- Automatic return to home after some time. The desktop stays on a target
  until another trigger arrives. An automatic return could cut off an
  agent while it works.
- Support for the old config format.

## Approaches

1. A fixed work pair (`work_trigger`, `work_account`) next to the home
   fields. Smallest change, old configs keep working, but only two
   tailnets.
2. A general list of targets. Any number of tailnets, but the config
   format changes. **Chosen** by the owner, for other users of the public
   repo.

For the old format, the owner chose to remove it (not to accept both),
because only the owner uses the tool today.

## Config

```toml
server = "http://192.168.1.10:8080"
topic = "a-long-random-topic-name"
reply_topic = "a-long-random-topic-name-reply"   # optional
token = "tk_..."                                 # optional

[[target]]
name = "home"
account = "you@home.example"
# trigger = "switch home"    # optional, default "switch <name>"

[[target]]
name = "work"
account = "you@work.example"
```

- `trigger` and `home_account` at the top level are removed.
- Each `[[target]]` has `name` and `account` (required) and `trigger`
  (optional, default `switch <name>`). Unknown fields are an error.
- `account` is a Tailscale account or profile ID, as `home_account` was.
- `load` fails with `Parse` if:
  - there is no target;
  - a `name` or `account` is empty after trimming;
  - two targets have the same name, or the same trigger (compared after
    trimming);
  - replies go to `topic` and a trigger looks like a reply.
- An old file (with `trigger` or `home_account`) fails to load. Builder
  call: the error says the format changed and points to the README, not
  only "unknown field".

## Behaviour

- Each `message` event is compared (trimmed, exact) with each target's
  trigger. On a match, the daemon switches to that target's `account`
  with the same steps as today's switch to home.
- Replies: `switched to <name>`, `already on <name>`, either one followed
  by `, Tailscale started`, or `failed: <reason>`.
- If a target's `account` matches more than one profile (one login in
  two tailnets), the switch fails with
  `failed: profile <account> matches more than one profile, use the profile ID`.
  Builder call.
- `is_reply` matches any text that starts with `switched to `,
  `already on ` or `failed:`.
- The start log line also lists the target names.

## Init

- Asks for server, topic, reply topic and token as today.
- Then asks for targets in a loop: name (default `home` for the first,
  no default after that), trigger (default `switch <name>`), and the
  profile (pick by number from `tailscale switch --list`, or type it if
  the list fails). It saves the account email, or the profile ID if that
  email is on more than one profile. Builder call.
- After each target: `Add another target? [y/N]`.
- Rejects a name or trigger that is already used, and a trigger that
  looks like a reply when the topics are the same. It then asks again.
- `render` writes `trigger` only when it is not the default.
- The `curl` test command uses the first target's trigger.

## Other changes

- `README.md`: new config example, replies, and a short note on how to
  change an old config file. Also a warning: the daemon must reach ntfy
  on every target tailnet (for example over the home LAN). An exit node or
  a subnet route on a target can cut it off, and then no trigger can switch
  it back. No check in code. Builder call; the owner's setup reaches ntfy
  over the home LAN, so it is not affected.
- `docs/superpowers/specs/2026-10-02-tailnet-switch-design.md`: update
  config, behaviour and init. Remove "Switching back to work" from
  "Out of scope". Add "automatic return" to "Out of scope".
- Version in `Cargo.toml`: `0.2.0`, because the config format changes
  and `v0.1.0` is already released.

## Left to the builder

- How to pass the targets into `classify` and `listen_once`, and the
  rename of `switch_home`.
- Test names and test data.
