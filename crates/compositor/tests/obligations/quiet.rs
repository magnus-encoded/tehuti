#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
use std::process::{Command, Stdio};

const QUIET: &str = "TEHUTI_OBLIGATION_QUIET";

pub(super) fn quietly(case: &str, body: impl FnOnce()) {
    // libwayland logs each protocol error to stderr, which splits the `test <case> ... ok` line: https://gitlab.freedesktop.org/wayland/wayland/-/blob/main/src/wayland-util.c
    if std::env::var_os(QUIET).is_some() {
        body();
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([case, "--exact", "--test-threads=1"])
        .env(QUIET, "1")
        .stderr(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(&format!("test {case} ... ok")),
        "{stdout}"
    );
}
