//! Parses `tailscale switch --list` output and switches to a profile.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const UP_TIMEOUT: Duration = Duration::from_secs(30);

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

/// What `switch_to` did: switched profile, and/or started Tailscale.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub switched: bool,
    pub started: bool,
}

pub struct Switcher {
    bin: PathBuf,
    up_timeout: Duration,
}

impl Switcher {
    pub fn new(bin: impl Into<PathBuf>) -> Self {
        Switcher {
            bin: bin.into(),
            up_timeout: UP_TIMEOUT,
        }
    }

    /// Sets how long `tailscale up` may run before it is killed.
    pub fn with_up_timeout(mut self, timeout: Duration) -> Self {
        self.up_timeout = timeout;
        self
    }

    /// Runs `switch --list` and parses its output.
    pub fn list(&self) -> Result<Vec<Profile>, String> {
        let out = Command::new(&self.bin)
            .args(["switch", "--list"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(command_error(&out));
        }
        Ok(parse_list(&String::from_utf8_lossy(&out.stdout)))
    }

    /// Switches to `account` unless it is already current, then starts
    /// Tailscale if it is not running.
    pub fn switch_to(&self, account: &str) -> Result<Outcome, String> {
        let switched = self.switch_profile(account)?;
        let started = self.ensure_running()?;
        Ok(Outcome { switched, started })
    }

    /// Returns false if `account` is already the current profile.
    fn switch_profile(&self, account: &str) -> Result<bool, String> {
        let profiles = self.list()?;
        let matches: Vec<&Profile> = profiles
            .iter()
            .filter(|p| p.account == account || p.id == account)
            .collect();
        let profile = match matches.as_slice() {
            [] => return Err(format!("profile {account} not found")),
            [one] => one,
            _ => {
                return Err(format!(
                    "profile {account} matches more than one profile, use the profile ID"
                ));
            }
        };
        if profile.current {
            return Ok(false);
        }

        let out = Command::new(&self.bin)
            .args(["switch", account])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(command_error(&out));
        }
        Ok(true)
    }

    /// Runs a bare `tailscale up` unless the backend is already running.
    /// Returns true if it started Tailscale.
    fn ensure_running(&self) -> Result<bool, String> {
        match self.backend_state()?.as_str() {
            "Running" => Ok(false),
            // A bare `up` would wait for an interactive login or admin approval.
            "NeedsLogin" => Err("Tailscale needs login".to_string()),
            "NeedsMachineAuth" => Err("Tailscale needs machine approval".to_string()),
            _ => self.up().map(|()| true),
        }
    }

    /// The `BackendState` from `status --json`. The exit code is ignored
    /// when the output still parses, since a stopped backend may exit non-zero.
    fn backend_state(&self) -> Result<String, String> {
        let out = Command::new(&self.bin)
            .args(["status", "--json"])
            .output()
            .map_err(|e| e.to_string())?;
        serde_json::from_slice::<serde_json::Value>(&out.stdout)
            .ok()
            .and_then(|v| v.get("BackendState")?.as_str().map(str::to_string))
            .ok_or_else(|| command_error(&out))
    }

    /// Runs a bare `tailscale up` (no flags, so settings stay as they are),
    /// killing it if it runs longer than `up_timeout`.
    fn up(&self) -> Result<(), String> {
        let mut child = Command::new(&self.bin)
            .arg("up")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + self.up_timeout;
        while child.try_wait().map_err(|e| e.to_string())?.is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "tailscale up did not finish within {:?}",
                    self.up_timeout
                ));
            }
            sleep(Duration::from_millis(50));
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("tailscale up failed: {}", command_error(&out)));
        }
        Ok(())
    }
}

/// Trimmed stderr if there is any, else `exit status <code>`.
fn command_error(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        let code = output.status.code().unwrap_or(-1);
        format!("exit status {code}")
    } else {
        stderr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL_LIST: &str = "ID    Tailnet             Account\n\
         5488  vpn.example         work@example.com\n\
         c5f6  Example Home Net    home@example.net*\n";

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
}
