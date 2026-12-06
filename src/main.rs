//! The reconnect loop: load config once, then stream ntfy and switch.

use std::process::exit;
use std::thread::sleep;

use tailnet_switch::backoff::Backoff;
use tailnet_switch::config;
use tailnet_switch::init;
use tailnet_switch::ntfy::{self, End, Since};
use tailnet_switch::switcher::Switcher;

const USAGE: &str = "usage: tailnet-switch [init]\n\n  (no command)  run the daemon\n  init          ask for the settings and write a new config file";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => daemon(),
        ["init"] => init(),
        ["-h" | "--help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            exit(2);
        }
    }
}

fn config_path() -> std::path::PathBuf {
    match config::default_path() {
        Some(path) => path,
        None => {
            eprintln!("tailnet-switch: cannot find config path: $HOME is not set");
            stop();
        }
    }
}

fn init() {
    let path = config_path();
    if path.exists() {
        eprintln!(
            "tailnet-switch: {} already exists. Remove it first to make a new one.",
            path.display()
        );
        exit(1);
    }
    let profiles = Switcher::new("tailscale").list().unwrap_or_else(|e| {
        eprintln!("tailnet-switch: could not list Tailscale profiles: {e}");
        Vec::new()
    });
    let suffix = init::random_suffix().unwrap_or_else(|e| {
        eprintln!("tailnet-switch: cannot read /dev/urandom: {e}");
        exit(1);
    });
    let answers = init::ask(
        &mut std::io::stdin().lock(),
        &mut std::io::stdout(),
        &profiles,
        &suffix,
    )
    .unwrap_or_else(|e| {
        eprintln!("tailnet-switch: {e}");
        exit(1);
    });
    if let Err(e) = init::write_new(&path, &init::render(&answers)) {
        eprintln!("tailnet-switch: cannot write {}: {e}", path.display());
        exit(1);
    }
    if let Err(e) = config::load(&path) {
        eprintln!(
            "tailnet-switch: wrote {}, but it does not load: {e}",
            path.display()
        );
        exit(1);
    }
    println!("Wrote {} (mode 600).", path.display());
    println!(
        "Start the service, then test with:\n  {}",
        init::test_command(&answers)
    );
}

fn daemon() {
    let path = config_path();
    let cfg = match config::load(&path) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("tailnet-switch: {}: {e}", path.display());
            stop();
        }
    };

    let names: Vec<&str> = cfg.targets.iter().map(|t| t.name.as_str()).collect();
    eprintln!(
        "tailnet-switch: listening on {} topic {}, targets: {}",
        cfg.server,
        cfg.topic,
        names.join(", ")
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
