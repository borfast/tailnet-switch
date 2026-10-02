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

    /// Lists profiles, then switches to `home` unless it is already current.
    pub fn switch_home(&self, home: &str) -> Result<Outcome, String> {
        let profiles = self.list()?;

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

        Err(command_error(&switch_out))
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
