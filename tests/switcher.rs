//! Integration tests for `Switcher` against a fake `tailscale` binary.

mod common;

use common::{temp_dir, write_fake_tailscale, write_fake_tailscale_list_fails};
use tailnet_switch::switcher::{Outcome, Switcher};

const REAL_LIST: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         work@example.com\n\
     c5f6  Example Home Net    home@example.net*\n";

const WORK_CURRENT_LIST: &str = "ID    Tailnet             Account\n\
     5488  vpn.example         work@example.com*\n\
     c5f6  Example Home Net    home@example.net\n";

#[test]
fn already_home() {
    let dir = temp_dir("already-home");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(REAL_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert_eq!(outcome, Ok(Outcome::AlreadyHome));
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(!log.contains("switch home@example.net"));
}

#[test]
fn switches_when_on_work() {
    let dir = temp_dir("switches-when-on-work");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert_eq!(outcome, Ok(Outcome::Switched));
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("switch home@example.net"));
}

#[test]
fn match_by_id() {
    let dir = temp_dir("match-by-id");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_home("c5f6");

    assert_eq!(outcome, Ok(Outcome::Switched));
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("switch c5f6"));
}

#[test]
fn unknown_profile_fails() {
    let dir = temp_dir("unknown-profile");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(REAL_LIST, 0, "", &log_path);

    let outcome = Switcher::new(bin).switch_home("nobody@x");

    assert_eq!(outcome, Err("profile nobody@x not found".to_string()));
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(!log.contains("switch nobody@x"));
}

#[test]
fn switch_failure_reports_stderr() {
    let dir = temp_dir("switch-failure");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 1, "boom", &log_path);

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert_eq!(outcome, Err("boom".to_string()));
}

#[test]
fn switch_failure_empty_stderr_reports_status() {
    let dir = temp_dir("switch-failure-empty-stderr");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale(WORK_CURRENT_LIST, 3, "", &log_path);

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert_eq!(outcome, Err("exit status 3".to_string()));
}

#[test]
fn list_failure_reports_stderr() {
    let dir = temp_dir("list-failure");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale_list_fails(1, "boom", &log_path);

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert_eq!(outcome, Err("boom".to_string()));
}

#[test]
fn list_failure_empty_stderr_reports_status() {
    let dir = temp_dir("list-failure-empty-stderr");
    let log_path = dir.join("log");
    let bin = write_fake_tailscale_list_fails(2, "", &log_path);

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert_eq!(outcome, Err("exit status 2".to_string()));
}

#[test]
fn missing_binary_fails() {
    let dir = temp_dir("missing-binary");
    let bin = dir.join("no-such-tailscale");

    let outcome = Switcher::new(bin).switch_home("home@example.net");

    assert!(outcome.is_err());
}
