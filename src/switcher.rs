//! Parses `tailscale switch --list` output and switches to the home profile.

use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub account: String,
    pub current: bool,
}

/// Parses `tailscale switch --list` output, skipping the header and blank lines.
pub fn parse_list(out: &str) -> Vec<Profile> {
    out.lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let mut tokens = line.split_whitespace();
            let id = tokens.next()?.to_string();
            let last = tokens.next_back()?;
            let current = last.ends_with('*');
            let account = last.trim_end_matches('*').to_string();
            Some(Profile {
                id,
                account,
                current,
            })
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Switched,
    AlreadyHome,
}

pub struct Switcher {
    bin: PathBuf,
}

impl Switcher {
    pub fn new(bin: impl Into<PathBuf>) -> Self {
        Switcher { bin: bin.into() }
    }

    /// Lists profiles, then switches to `home` unless it is already current.
    pub fn switch_home(&self, home: &str) -> Result<Outcome, String> {
        let list_out = Command::new(&self.bin)
            .args(["switch", "--list"])
            .output()
            .map_err(|e| e.to_string())?;
        let stdout = String::from_utf8_lossy(&list_out.stdout);
        let profiles = parse_list(&stdout);

        let profile = profiles
            .iter()
            .find(|p| p.account == home || p.id == home)
            .ok_or_else(|| format!("profile {home} not found"))?;

        if profile.current {
            return Ok(Outcome::AlreadyHome);
        }

        let switch_out = Command::new(&self.bin)
            .args(["switch", home])
            .output()
            .map_err(|e| e.to_string())?;

        if switch_out.status.success() {
            return Ok(Outcome::Switched);
        }

        let stderr = String::from_utf8_lossy(&switch_out.stderr)
            .trim()
            .to_string();
        if stderr.is_empty() {
            let code = switch_out.status.code().unwrap_or(-1);
            Err(format!("exit status {code}"))
        } else {
            Err(stderr)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    const REAL_LIST: &str = "ID    Tailnet             Account\n\
         5488  vpn.example         work@example.com\n\
         c5f6  Example Home Net    home@example.net*\n";

    const WORK_CURRENT_LIST: &str = "ID    Tailnet             Account\n\
         5488  vpn.example         work@example.com*\n\
         c5f6  Example Home Net    home@example.net\n";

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
        fs::create_dir_all(&dir).unwrap();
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
        fs::write(&script_path, script).unwrap();
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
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
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("fake tailscale probe failed: {e}"),
            }
        }
        panic!("fake tailscale script still busy after {MAX_TRIES} probes");
    }

    #[test]
    fn parse_list_real_output() {
        let profiles = parse_list(REAL_LIST);
        assert_eq!(profiles.len(), 2);
        assert_eq!(
            profiles[1],
            Profile {
                id: "c5f6".to_string(),
                account: "home@example.net".to_string(),
                current: true,
            }
        );
    }

    #[test]
    fn already_home() {
        let dir = temp_dir("already-home");
        let log_path = dir.join("log");
        let bin = write_fake_tailscale(REAL_LIST, 0, "", &log_path);

        let outcome = Switcher::new(bin).switch_home("home@example.net");

        assert_eq!(outcome, Ok(Outcome::AlreadyHome));
        let log = fs::read_to_string(&log_path).unwrap_or_default();
        assert!(!log.contains("switch home@example.net"));
    }

    #[test]
    fn switches_when_on_work() {
        let dir = temp_dir("switches-when-on-work");
        let log_path = dir.join("log");
        let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);

        let outcome = Switcher::new(bin).switch_home("home@example.net");

        assert_eq!(outcome, Ok(Outcome::Switched));
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("switch home@example.net"));
    }

    #[test]
    fn match_by_id() {
        let dir = temp_dir("match-by-id");
        let log_path = dir.join("log");
        let bin = write_fake_tailscale(WORK_CURRENT_LIST, 0, "", &log_path);

        let outcome = Switcher::new(bin).switch_home("c5f6");

        assert_eq!(outcome, Ok(Outcome::Switched));
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("switch c5f6"));
    }

    #[test]
    fn unknown_profile_fails() {
        let dir = temp_dir("unknown-profile");
        let log_path = dir.join("log");
        let bin = write_fake_tailscale(REAL_LIST, 0, "", &log_path);

        let outcome = Switcher::new(bin).switch_home("nobody@x");

        assert_eq!(outcome, Err("profile nobody@x not found".to_string()));
        let log = fs::read_to_string(&log_path).unwrap_or_default();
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
    fn missing_binary_fails() {
        let dir = temp_dir("missing-binary");
        let bin = dir.join("no-such-tailscale");

        let outcome = Switcher::new(bin).switch_home("home@example.net");

        assert!(outcome.is_err());
    }
}
