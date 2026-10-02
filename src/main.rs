//! The reconnect loop: load config once, then stream ntfy and switch.

use std::process::exit;
use std::thread::sleep;

use tailnet_switch::backoff::Backoff;
use tailnet_switch::config;
use tailnet_switch::ntfy::{self, End, Since};
use tailnet_switch::switcher::Switcher;

fn main() {
    let path = match config::default_path() {
        Some(path) => path,
        None => {
            eprintln!("tailnet-switch: cannot find config path: $HOME is not set");
            stop();
        }
    };

    let cfg = match config::load(&path) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("tailnet-switch: {}: {e}", path.display());
            stop();
        }
    };

    eprintln!(
        "tailnet-switch: listening on {} topic {}",
        cfg.server, cfg.topic
    );
    if cfg.token.is_none() {
        eprintln!("tailnet-switch: no token set, using topic name only");
    }

    let agent = ntfy::agent();
    let switcher = Switcher::new("tailscale");
    let mut since = Since::Start;
    let mut backoff = Backoff::new();

    loop {
        let end = ntfy::listen_once(&agent, &cfg, &switcher, &mut since, &mut || {
            backoff.reset();
        });
        match end {
            End::Fatal(msg) => {
                eprintln!("tailnet-switch: {msg}");
                stop();
            }
            End::Ended => {
                let wait = backoff.next();
                eprintln!("tailnet-switch: reconnecting in {}s", wait.as_secs());
                sleep(wait);
            }
        }
    }
}

/// Exits with status 1, which the systemd unit does not restart.
fn stop() -> ! {
    eprintln!(
        "tailnet-switch: stopping. Fix the problem, then run: systemctl --user restart tailnet-switch"
    );
    exit(1);
}
