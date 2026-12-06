//! Integration tests for `Switcher` against a fake `tailscale` binary.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{FakeTailscale, temp_dir, write_fake_tailscale, write_fake_tailscale_list_fails};
use tailnet_switch::switcher::{Outcome, Switcher};

const REAL_LIST: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         work@example.com\n\
     c5f6  Example Home Net    home@example.net*\n";

const WORK_CURRENT_LIST: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         work@example.com*\n\
     c5f6  Example Home Net    home@example.net\n";

const NOTHING_TO_DO: Outcome = Outcome {
    switched: false,
    started: false,
};
const SWITCHED_ONLY: Outcome = Outcome {
    switched: true,
    started: false,
};

/// True if the fake logged a bare `tailscale up` call.
fn called_up(log_path: &Path) -> bool {
    std::fs::read_to_string(log_path)
        .unwrap_or_default()
        .lines()
        .any(|l| l == "up")
}

#[test]
fn already_home() {
    let dir = temp_dir("already-home");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(REAL_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Ok(NOTHING_TO_DO));
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(!log.contains("switch home@example.net"));
    assert!(!called_up(&log_path));
}

#[test]
fn switches_when_on_work() {
    let dir = temp_dir("switches-when-on-work");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Ok(SWITCHED_ONLY));
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("switch home@example.net"));
    assert!(!called_up(&log_path));
}

#[test]
fn match_by_id() {
    let dir = temp_dir("match-by-id");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("c5f6");

    assert_eq!(outcome, Ok(SWITCHED_ONLY));
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("switch c5f6"));
}

#[test]
fn unknown_profile_fails() {
    let dir = temp_dir("unknown-profile");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(REAL_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("nobody@x");

    assert_eq!(outcome, Err("profile nobody@x not found".to_string()));
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(!log.contains("switch nobody@x"));
}

#[test]
fn switch_failure_reports_stderr() {
    let dir = temp_dir("switch-failure");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 1, "boom", &log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("boom".to_string()));
    assert!(!called_up(&log_path));
}

#[test]
fn switch_failure_empty_stderr_reports_status() {
    let dir = temp_dir("switch-failure-empty-stderr");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 3, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("exit status 3".to_string()));
}

#[test]
fn list_failure_reports_stderr() {
    let dir = temp_dir("list-failure");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale_list_fails(1, "boom", &log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("boom".to_string()));
}

#[test]
fn list_failure_empty_stderr_reports_status() {
    let dir = temp_dir("list-failure-empty-stderr");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale_list_fails(2, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("exit status 2".to_string()));
}

#[test]
fn missing_binary_fails() {
    let dir = temp_dir("missing-binary");
    let bin = dir.join("no-such-tailscale");

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert!(outcome.is_err());
}

#[test]
fn stopped_after_switch_is_started() {
    let dir = temp_dir("stopped-after-switch");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("Stopped"),
        ..FakeTailscale::new(WORK_CURRENT_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(
        outcome,
        Ok(Outcome {
            switched: true,
            started: true
        })
    );
    let log = std::fs::read_to_string(&log_path).unwrap();
    let switch_at = log.find("switch home@example.net").unwrap();
    let up_at = log.find("\nup\n").unwrap();
    assert!(switch_at < up_at, "up must run after the switch:\n{log}");
}

#[test]
fn stopped_when_already_home_is_started() {
    let dir = temp_dir("stopped-already-home");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("Stopped"),
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(
        outcome,
        Ok(Outcome {
            switched: false,
            started: true
        })
    );
    assert!(called_up(&log_path));
}

#[test]
fn stopped_status_with_nonzero_exit_still_starts() {
    let dir = temp_dir("stopped-nonzero-status");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("Stopped"),
        status_exit_code: 1,
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome.map(|o| o.started), Ok(true));
}

#[test]
fn needs_login_fails_without_up() {
    let dir = temp_dir("needs-login");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("NeedsLogin"),
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("Tailscale needs login".to_string()));
    assert!(!called_up(&log_path));
}

#[test]
fn needs_machine_auth_fails_without_up() {
    let dir = temp_dir("needs-machine-auth");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("NeedsMachineAuth"),
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("Tailscale needs machine approval".to_string()));
    assert!(!called_up(&log_path));
}

#[test]
fn tailscaled_down_fails_without_up() {
    let dir = temp_dir("tailscaled-down");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: None,
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(
        outcome,
        Err("failed to connect to local tailscaled".to_string())
    );
    assert!(!called_up(&log_path));
}

#[test]
fn up_failure_reports_stderr() {
    let dir = temp_dir("up-failure");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("Stopped"),
        up_exit_code: 1,
        up_stderr: "nope",
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);

    let outcome = Switcher::new(bin).switch_to("home@example.net");

    assert_eq!(outcome, Err("tailscale up failed: nope".to_string()));
}

#[test]
fn up_that_hangs_times_out() {
    let dir = temp_dir("up-hangs");
    let log_path = dir.join("log");
    let bin = FakeTailscale {
        state: Some("Stopped"),
        up_sleep_secs: 5,
        ..FakeTailscale::new(REAL_LIST)
    }
    .write(&log_path);
    let started = Instant::now();

    let outcome = Switcher::new(bin)
        .with_up_timeout(Duration::from_millis(500))
        .switch_to("home@example.net");

    assert_eq!(
        outcome,
        Err("tailscale up did not finish within 500ms".to_string())
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

const SAME_EMAIL_TWICE: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         me@example.com*\n\
     c5f6  Example Home Net    me@example.com\n";

#[test]
fn account_on_two_profiles_fails() {
    let dir = temp_dir("ambiguous");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(SAME_EMAIL_TWICE, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_to("me@example.com");

    assert_eq!(
        outcome,
        Err("profile me@example.com matches more than one profile, use the profile ID".to_string())
    );
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    let switches: Vec<&str> = log.lines().filter(|l| l.starts_with("switch")).collect();
    assert_eq!(switches, ["switch --list"]);
}

#[test]
fn id_picks_one_of_two_profiles_with_same_email() {
    let dir = temp_dir("ambiguous-by-id");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(SAME_EMAIL_TWICE, 0, "", &log_path);

    assert_eq!(Switcher::new(bin).switch_to("c5f6"), Ok(SWITCHED_ONLY));
}
