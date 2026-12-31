#![cfg(test)]

use core::time::Duration;
use std::{
    path::Path,
    process::{Child, Command},
};

use proptest::prelude::*;
use tehuti::process_priority::{current_nice, warning};

struct ChildGuard {
    child: Child,
    socket: std::path::PathBuf,
}

impl Drop for ChildGuard {
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn drop(&mut self) {
        let _stopped = Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
            .arg("--socket")
            .arg(&self.socket)
            .arg("stop")
            .output();
        let _killed = self.child.kill();
        let _waited = self.child.wait();
    }
}

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn wait_for_scene(child: &mut Child, socket: &Path, log_path: &Path) {
    let deadline = std::time::Instant::now()
        .checked_add(Duration::from_secs(10))
        .unwrap();
    loop {
        assert!(
            child.try_wait().unwrap().is_none(),
            "compositor exited early: {}",
            std::fs::read_to_string(log_path).unwrap()
        );
        let ready = Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
            .arg("--socket")
            .arg(socket)
            .args(["scene", "--json"])
            .output()
            .unwrap()
            .status
            .success();
        if ready {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "session did not start in time: {}",
            std::fs::read_to_string(log_path).unwrap()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn run_headless_session(nice_increment: Option<i32>) -> String {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    let log_path = root.path().join("session.log");
    let log = std::fs::File::create(&log_path).unwrap();

    let mut command = nice_increment.map_or_else(
        || Command::new(env!("CARGO_BIN_EXE_tehuti")),
        |increment| {
            let mut cmd = Command::new("nice");
            let _arg = cmd
                .arg("-n")
                .arg(increment.to_string())
                .arg(env!("CARGO_BIN_EXE_tehuti"));
            cmd
        },
    );
    let child = command
        .arg("--test-driver")
        .arg(&config)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_RUNTIME_DIR", root.path())
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("TEHUTI_TEST_SIZE", "320x240")
        .env("XKB_DEFAULT_LAYOUT", "us")
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();

    let socket = root.path().join("tehuti-drive.sock");
    let mut guard = ChildGuard {
        child,
        socket: socket.clone(),
    };
    wait_for_scene(&mut guard.child, &socket, &log_path);
    drop(guard);
    std::fs::read_to_string(&log_path).unwrap()
}

#[test]
fn a_niced_compositor_warns_at_startup() {
    for nice in [1, 5, 16, 19] {
        let message = warning(nice).unwrap();
        assert!(
            message.contains(&format!("nice {nice}")),
            "warning must name the nice value {nice}: {message}"
        );
        assert!(
            message.contains("held keys can repeat in clients under load"),
            "warning must explain key repeat under load: {message}"
        );
        assert!(
            message.contains("dist/README.md"),
            "warning must point to dist/README.md: {message}"
        );
    }
    for nice in [-20, -1, 0] {
        assert_eq!(
            warning(nice),
            None,
            "nice value {nice} must not produce a warning"
        );
    }

    let base_nice = current_nice().unwrap();
    let target_nice = base_nice.max(16);
    let increment = target_nice.saturating_sub(base_nice);
    let niced_log = run_headless_session(Some(increment));
    let expected = warning(target_nice).unwrap();
    assert_eq!(
        niced_log.matches(&expected).count(),
        1,
        "expected exactly one startup nice warning in log:\n{niced_log}"
    );

    if base_nice <= 0 {
        let normal_log = run_headless_session(None);
        assert!(
            !normal_log.contains("compositor is running at nice"),
            "unexpected nice warning at nice {base_nice}:\n{normal_log}"
        );
    }
}

proptest! {
    #[test]
    fn warning_fires_if_and_only_if_nice_is_above_zero(nice in -20_i32..=19_i32) {
        let result = warning(nice);
        if nice > 0 {
            let message = result.expect("positive nice values must produce a warning");
            let label = format!("nice {nice}");
            prop_assert!(message.contains(&label));
            prop_assert!(message.contains("held keys can repeat in clients under load"));
            prop_assert!(message.contains("dist/README.md"));
        } else {
            prop_assert_eq!(result, None);
        }
    }
}

#[test]
fn dist_readme_exists_for_warning_target() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(
        root.join("dist/README.md").is_file(),
        "dist/README.md referenced by the warning must exist"
    );
}
