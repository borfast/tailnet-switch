//! Shared test helpers: a scratch temp dir and a fake `tailscale` script.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a fresh temp dir unique to this test invocation.
pub fn temp_dir(name: &str) -> PathBuf {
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
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a fake `tailscale` script that logs invocations, answers `switch --list`
/// with `list_output`, and otherwise exits with `switch_exit_code`/`switch_stderr`.
pub fn write_fake_tailscale(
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
    std::fs::write(&script_path, script).unwrap();
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&script_path);
    script_path
}

/// Writes a fake `tailscale` script whose `switch --list` step itself fails,
/// exiting with `list_exit_code` and printing `list_stderr` to stderr.
#[allow(dead_code)] // only used from tests/switcher.rs, a separate test binary
pub fn write_fake_tailscale_list_fails(
    list_exit_code: i32,
    list_stderr: &str,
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
         echo '{list_stderr}' >&2\n\
         exit {list_exit_code}\n",
        log = log_path.display(),
    );
    std::fs::write(&script_path, script).unwrap();
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&script_path);
    script_path
}

/// Probe-execs the script (a no-op `--probe` arg) until exec stops racing
/// ETXTBSY: once our probe succeeds, no later fork can still hold our write fd.
pub fn wait_until_executable(script_path: &Path) {
    const MAX_TRIES: u32 = 200;
    for _ in 0..MAX_TRIES {
        match Command::new(script_path).arg("--probe").output() {
            Ok(_) => return,
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("fake tailscale probe failed: {e}"),
        }
    }
    panic!("fake tailscale script still busy after {MAX_TRIES} probes");
}
