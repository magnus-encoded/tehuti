//! Session restore: capture, store and paced relaunch.
#![cfg(test)]

#[path = "session_restore/client.rs"]
mod client;
pub mod harness;

use smithay::reexports::wayland_server::Display;
use std::{
    env, fs,
    os::unix::{fs::PermissionsExt as _, net::UnixListener},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};
use tehuti::{
    session_restore::{PLACEMENT_LIFETIME, Saved, Store, take_for_start},
    state::{ClientState, Compositor},
};
use tehuti_core::layout::Command as LayoutCommand;

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn restore_probe(entries: &[&str]) -> (tempfile::TempDir, Command) {
    let root = tempfile::tempdir().unwrap();
    let applications = root.path().join("applications");
    fs::create_dir(&applications).unwrap();
    for entry in entries {
        fs::write(
            applications.join(entry),
            "[Desktop Entry]\nType=Application\nName=Restore stub\nExec=foot\n",
        )
        .unwrap();
    }
    let mut probe = Command::new(env::current_exe().unwrap());
    let _configured = probe
        .env_clear()
        .current_dir(root.path())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("XDG_RUNTIME_DIR", root.path())
        .env("XDG_DATA_HOME", root.path())
        .env("XDG_DATA_DIRS", root.path())
        .env("TEHUTI_TEST_DATA_ROOT", root.path())
        .env("PATH", root.path());
    (root, probe)
}

fn executable(root: &Path, name: &str, script: &str) {
    let path = root.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

const TERMINAL: &str = "org.example.Terminal.desktop";
const EDITOR: &str = "org.example.Editor.desktop";
const FAILED: &str = "org.example.Failed.desktop";
const WINDOWS: [&str; 6] = ["=work", EDITOR, FAILED, "=build", EDITOR, "=notes"];
const RETURNING: [usize; 5] = [1, 0, 3, 5, 4];

fn arguments(window: &str) -> Vec<&str> {
    if window.starts_with('=') {
        vec![
            "--app-id",
            TERMINAL,
            "tmux",
            "-L",
            "restore-tests",
            "attach-session",
            "-t",
            window,
        ]
    } else {
        vec![window]
    }
}

fn isolated_restart() -> bool {
    if env::var_os("RESTART_CLIENT").is_some() {
        return false;
    }
    let (root, mut probe) = restore_probe(&[TERMINAL, EDITOR, FAILED]);
    for program in ["foot", "gtk-launch"] {
        executable(
            root.path(),
            program,
            &format!(
                r#"#!/bin/bash
exec -a {program} "$RESTART_CLIENT" --ignored --exact client::stub -- "$@"
"#
            ),
        );
    }
    executable(
        root.path(),
        "systemd-run",
        r#"#!/bin/sh
while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
    case "$1" in --setenv=*) export "${1#--setenv=}" ;; esac
    shift
done
shift
echo "$TEHUTI_RESTORE_TOKEN" >> launches
"$@" &
"#,
    );
    executable(root.path(), "tmux", "#!/bin/sh\necho \"$@\" >> input\nexit 1\n");
    let output = probe
        .env("RESTART_CLIENT", env::current_exe().unwrap())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{stderr}"
    );
    true
}

struct Desktop {
    name: &'static str,
    display: Display<Compositor>,
    compositor: Compositor,
    sockets: Vec<UnixListener>,
    harness: harness::Harness,
}

impl Desktop {
    fn new(name: &'static str) -> Self {
        let display = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        compositor.set_launch_socket(name.into());
        let sockets = (0..WINDOWS.len())
            .map(|token| {
                let socket = UnixListener::bind(format!("{name}-{token}")).unwrap();
                socket.set_nonblocking(true).unwrap();
                socket
            })
            .collect();
        Self {
            name,
            display,
            compositor,
            sockets,
            harness: harness::Harness::new(),
        }
    }

    fn map(&mut self, token: usize) {
        let mut handle = self.display.handle();
        let socket = &self.sockets[token];
        let mapped = format!("{}-{token}-mapped", self.name);
        self.harness
            .serve_polled(&mut self.display, &mut self.compositor, |_| {
                match socket.accept() {
                    Ok((stream, _)) => {
                        let _client = handle
                            .insert_client(stream, Arc::new(ClientState::default()))
                            .unwrap();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => panic!("window {token}: {error}"),
                }
                Path::new(&mapped).exists()
            });
    }
}

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn save_desktop() -> Saved {
    let mut desktop = Desktop::new("before");
    let mut clients = Vec::new();
    for (token, window) in WINDOWS.iter().copied().enumerate() {
        if token == 3 {
            desktop
                .compositor
                .apply_layout_command(LayoutCommand::FocusWorkspaceDown);
        }
        let program = if window.starts_with('=') {
            "foot"
        } else {
            "gtk-launch"
        };
        clients.push(
            Command::new(program)
                .args(arguments(window))
                .env("WAYLAND_DISPLAY", "before")
                .env("STUB_WINDOW", token.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        desktop.map(token);
    }
    desktop
        .compositor
        .apply_layout_command(LayoutCommand::FocusColumnFirst);
    let saved = desktop.compositor.session_to_save();
    assert_eq!(saved.windows().len(), WINDOWS.len());
    assert_eq!(saved.focused(), Some(&saved.windows()[3]));
    Store::for_restart_from_env().unwrap().save(&saved).unwrap();
    drop(desktop);
    let started = std::time::Instant::now();
    for mut child in clients {
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "original client failed");
                break;
            }
            assert!(
                started.elapsed() < harness::SUBPROCESS_LIMIT,
                "client did not disconnect"
            );
            std::thread::yield_now();
        }
    }
    saved
}

fn restart(repeat: bool, check: impl FnOnce(&Saved, &Saved, &str)) {
    if isolated_restart() {
        return;
    }
    let before = save_desktop();
    let mut desktop = Desktop::new("after");
    let saved = take_for_start(Store::for_restart_from_env(), Store::from_env(), false)
        .unwrap()
        .unwrap();
    assert_eq!(saved, before);
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Mutex::new(fs::File::create("report").unwrap()))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut clock = harness::FakeClock::install(&mut desktop.compositor);
    desktop.compositor.begin_session_restore(&saved);
    if repeat {
        desktop.compositor.begin_session_restore(&saved);
    }
    for token in RETURNING {
        desktop.map(token);
    }
    desktop
        .harness
        .serve_polled(&mut desktop.display, &mut desktop.compositor, |_| {
            fs::read_to_string("failed").is_ok_and(|line| line.trim() == FAILED)
        });
    clock.advance(&mut desktop.compositor, PLACEMENT_LIFETIME);
    desktop.compositor.advance_time();
    let report = fs::read_to_string("report").unwrap();
    assert!(report.contains("session partially restored"), "{report}");
    if repeat {
        desktop.compositor.begin_session_restore(&saved);
    }
    fs::write("settled", []).unwrap();
    desktop
        .harness
        .serve_polled(&mut desktop.display, &mut desktop.compositor, |_| {
            fs::read_to_string("alive").is_ok_and(|lines| lines.lines().count() >= RETURNING.len())
        });
    check(&before, &desktop.compositor.session_to_save(), &report);
}

fn records(path: &str) -> Vec<String> {
    let mut lines: Vec<_> = fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

#[test]
fn a_restarted_desktop_returns_with_its_terminals() {
    restart(false, |before, after, _| {
        let places: Vec<_> = before
            .windows()
            .iter()
            .map(|window| (window.workspace, window.column))
            .collect();
        assert_eq!(places, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)]);
        for (token, target) in [(0, "work"), (3, "build"), (5, "notes")] {
            let terminal = serde_json::to_value(&before.windows()[token]).unwrap();
            assert_eq!(terminal["terminal"]["target"], target);
            assert_eq!(terminal["terminal"]["socket"], "restore-tests");
        }
        let returning: Vec<_> = before
            .windows()
            .iter()
            .filter(|window| window.app_id != FAILED)
            .cloned()
            .collect();
        assert_eq!(after.windows(), returning);
        assert_eq!(after.focused(), before.focused());
        assert!(
            records("alive").iter().any(|line| line == "after-3 true"),
            "keyboard focus did not return"
        );
    });
}

#[test]
fn restoring_twice_opens_nothing_twice() {
    restart(true, |_, _, _| {
        assert_eq!(records("launches"), ["0", "1", "2", "3", "4", "5"]);
        assert_eq!(records("after-starts"), records("before-starts"));
    });
}

#[test]
fn one_failed_application_does_not_stop_the_restore() {
    restart(false, |_, after, report| {
        assert!(
            report
                .lines()
                .any(|line| line.contains("session partially restored")
                    && line.contains("restored=5")
                    && line.contains(&format!("failed=[\"{FAILED}\"]"))),
            "{report}"
        );
        let apps: Vec<_> = after
            .windows()
            .iter()
            .map(|window| window.app_id.as_str())
            .collect();
        assert_eq!(apps, [TERMINAL, EDITOR, TERMINAL, EDITOR, TERMINAL]);
    });
}

#[test]
fn restored_applications_outlive_the_restore() {
    restart(false, |_, _, _| {
        let clients: Vec<_> = records("alive")
            .into_iter()
            .map(|line| line.split_once(' ').unwrap().0.to_owned())
            .collect();
        assert_eq!(clients, ["after-0", "after-1", "after-3", "after-4", "after-5"]);
    });
}

#[test]
fn a_restored_terminal_receives_no_input() {
    restart(false, |_, _, _| {
        let expected: Vec<_> = WINDOWS
            .iter()
            .enumerate()
            .map(|(token, window)| format!("{token} {}", arguments(window).join(" ")))
            .collect();
        assert_eq!(records("after-starts"), expected);
        assert!(
            !Path::new("input").exists(),
            "unexpected input: {:?}",
            records("input")
        );
    });
}

mod tests {
    use core::time::Duration;
    use proptest::prelude::*;
    use std::time::Instant;

    use tehuti::session_restore::{
        Claim, MAX_ENVIRON_BYTES, MAX_FILE_BYTES, MAX_WINDOWS, Placements, Saved, Store, TOKEN_VARIABLE,
        parse_enabled, restart_save_due, save_due, token_from_environment, token_from_reader,
    };
    use tehuti_core::layout::{
        Command, Layout, LayoutConfig, OpenAt, OutputGeometry, OutputId, Rect, WindowId, WindowRules,
    };

    fn layout_with(windows: &[(u64, &str)], workspace_breaks: &[u64]) -> (Layout, Vec<(u64, String)>) {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let mut layout = Layout::new(LayoutConfig::default());
        layout
            .add_output(OutputId(0), OutputGeometry { area, usable: area }, None)
            .expect("output");
        let mut names = Vec::new();
        for (identity, app_id) in windows {
            if workspace_breaks.contains(identity) {
                layout.apply(Command::FocusWorkspaceDown);
            }
            layout
                .add_window(WindowId(*identity), WindowRules::default())
                .expect("window");
            names.push((*identity, (*app_id).to_owned()));
        }
        (layout, names)
    }

    fn capture(layout: &Layout, names: &[(u64, String)], installed: &[&str]) -> Saved {
        let installed: Vec<String> = installed.iter().map(|entry| (*entry).to_owned()).collect();
        Saved::capture(
            &layout.snapshot(),
            |window| {
                names
                    .iter()
                    .find(|(identity, _)| *identity == window.0)
                    .map(|(_, name)| name.clone())
            },
            &installed,
        )
    }

    #[test]
    fn capture_records_app_workspace_and_column_in_layout_order() {
        let (layout, names) = layout_with(
            &[
                (1, "org.example.Alpha"),
                (2, "org.example.Beta"),
                (3, "org.example.Gamma"),
            ],
            &[3],
        );
        let saved = capture(
            &layout,
            &names,
            &["org.example.Alpha", "org.example.Beta", "org.example.Gamma"],
        );
        let places: Vec<_> = saved
            .windows()
            .iter()
            .map(|window| (window.app_id.as_str(), window.workspace, window.column))
            .collect();
        assert_eq!(
            places,
            vec![
                ("org.example.Alpha", 0, 0),
                ("org.example.Beta", 0, 1),
                ("org.example.Gamma", 1, 0)
            ]
        );
    }

    #[test]
    fn capture_skips_apps_without_an_installed_desktop_entry() {
        let (layout, names) = layout_with(&[(1, "org.example.Alpha"), (2, "unknown-class")], &[]);
        let saved = capture(&layout, &names, &["org.example.Alpha"]);
        assert_eq!(saved.windows().len(), 1);
    }

    #[test]
    fn text_round_trips() {
        let (layout, names) = layout_with(&[(1, "org.example.Alpha"), (2, "org.example.Alpha")], &[]);
        let saved = capture(&layout, &names, &["org.example.Alpha"]);
        assert_eq!(Saved::parse(&saved.to_text()).expect("parse"), saved);
    }

    #[test]
    fn garbage_does_not_parse() {
        for text in [
            "",
            "not json",
            "{\"version\":99,\"windows\":[]}",
            "{\"version\":1,\"windows\":[{\"app_id\":\"-rf\",\"workspace\":0,\"column\":0}]}",
        ] {
            assert!(Saved::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn store_takes_the_file_once_and_discards_a_bad_one() {
        let directory = tempfile::tempdir().expect("dir");
        let store = Store::new(directory.path().join("state/session.json"));
        assert!(store.take().expect("missing is fine").is_none());
        let (layout, names) = layout_with(&[(1, "org.example.Alpha")], &[]);
        let saved = capture(&layout, &names, &["org.example.Alpha"]);
        store.save(&saved).expect("save");
        assert_eq!(store.take().expect("take"), Some(saved));
        assert!(store.take().expect("taken").is_none());
        std::fs::write(directory.path().join("state/session.json"), "garbage").expect("write");
        assert!(store.take().is_err());
        assert!(store.take().expect("bad file removed").is_none());
    }

    #[test]
    fn restart_session_is_consumed_with_restore_off_and_bad_restart_falls_back() {
        let directory = tempfile::tempdir().expect("dir");
        let restart_path = directory.path().join("restart-session.json");
        let regular_path = directory.path().join("session.json");
        let restart = Store::new(restart_path.clone());
        let regular = Store::new(regular_path.clone());
        let (layout, names) = layout_with(&[(1, "org.example.Alpha")], &[]);
        let saved = capture(&layout, &names, &["org.example.Alpha"]);
        restart.save(&saved).expect("save restart");
        regular.save(&saved).expect("save regular");
        let take = |enabled| {
            tehuti::session_restore::take_for_start(
                Ok(Store::new(restart_path.clone())),
                Ok(Store::new(regular_path.clone())),
                enabled,
            )
        };
        assert_eq!(take(false).expect("restore restart"), Some(saved.clone()));
        assert!(!restart_path.exists());
        assert!(regular_path.exists());
        assert_eq!(take(false).expect("consumed"), None);
        std::fs::write(&restart_path, "invalid").expect("bad restart");
        assert_eq!(take(true).expect("regular fallback"), Some(saved));
        assert!(!restart_path.exists());
        assert!(!regular_path.exists());
        assert_eq!(take(true).expect("consumed both"), None);
    }

    fn two_of_one_and_one_other() -> Saved {
        let (layout, names) = layout_with(
            &[
                (1, "org.example.Alpha"),
                (2, "org.example.Alpha"),
                (3, "org.example.Beta"),
            ],
            &[],
        );
        capture(&layout, &names, &["org.example.Alpha", "org.example.Beta"])
    }

    #[test]
    fn a_window_claims_the_place_of_its_launch_token_once() {
        let now = Instant::now();
        let mut placements = Placements::<u64>::new(&two_of_one_and_one_other(), now, None);
        let second = placements.claim(Some(1), now, &11).expect("second");
        let first = placements.claim(Some(0), now, &10).expect("first");
        let column = |claim| match claim {
            Claim::Column { column, .. } => column,
            Claim::Under { .. } => panic!("stacked, not a plain column"),
        };
        assert_eq!((column(first), column(second)), (0, 1));
        assert!(placements.claim(Some(1), now, &12).is_none());
        assert!(placements.claim(Some(7), now, &12).is_none());
    }

    #[test]
    fn a_hand_opened_window_cannot_take_a_saved_place() {
        let now = Instant::now();
        let mut placements = Placements::<u64>::new(&two_of_one_and_one_other(), now, None);
        assert!(placements.claim(None, now, &10).is_none());
        assert!(!placements.is_empty());
        assert!(placements.claim(Some(0), now, &10).is_some());
    }

    #[test]
    fn the_launch_token_is_read_from_a_process_environment() {
        let token = format!("{TOKEN_VARIABLE}=2");
        let environ = format!("HOME=/home/x\0{token}\0PATH=/bin\0");
        assert_eq!(token_from_environment(environ.as_bytes()), Some(2));
        assert_eq!(token_from_environment(b"HOME=/home/x\0"), None);
        let bad = format!("{TOKEN_VARIABLE}=abc\0");
        assert_eq!(token_from_environment(bad.as_bytes()), None);
        let lookalike = format!("X{TOKEN_VARIABLE}=1\0");
        assert_eq!(token_from_environment(lookalike.as_bytes()), None);
    }

    #[test]
    fn the_environment_is_read_only_up_to_the_cap() {
        let padding = "P=x\0".repeat(usize::try_from(MAX_ENVIRON_BYTES).expect("fits") / 4);
        let early = format!("{TOKEN_VARIABLE}=3\0{padding}");
        assert_eq!(token_from_reader(early.as_bytes()), Some(3));
        let late = format!("{padding}{TOKEN_VARIABLE}=3\0");
        assert_eq!(token_from_reader(late.as_bytes()), None);
    }

    #[test]
    fn a_slow_launch_still_lands_in_its_saved_place() {
        let now = Instant::now();
        let mut placements = Placements::<u64>::new(&two_of_one_and_one_other(), now, None);
        let late = now.checked_add(Duration::from_secs(30)).expect("time");
        assert!(placements.claim(Some(2), late, &10).is_some());
    }

    #[test]
    fn unclaimed_places_expire() {
        let now = Instant::now();
        let mut placements = Placements::<u64>::new(&two_of_one_and_one_other(), now, None);
        let late = now.checked_add(Duration::from_secs(3600)).expect("time");
        assert!(placements.claim(Some(2), late, &10).is_none());
        let _report = placements.report(late);
        assert!(placements.is_empty());
    }

    #[test]
    fn the_session_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir().expect("dir");
        let path = directory.path().join("state/session.json");
        let store = Store::new(path.clone());
        let (layout, names) = layout_with(&[(1, "org.example.Alpha")], &[]);
        let saved = capture(&layout, &names, &["org.example.Alpha"]);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path.with_extension("tmp"), "stale").expect("stale");
        std::fs::set_permissions(path.with_extension("tmp"), std::fs::Permissions::from_mode(0o644))
            .expect("mode");
        store.save(&saved).expect("save");
        let mode = std::fs::metadata(&path).expect("file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn an_empty_session_keeps_the_earlier_good_one() {
        let directory = tempfile::tempdir().expect("dir");
        let store = Store::new(directory.path().join("session.json"));
        let (layout, names) = layout_with(&[(1, "org.example.Alpha")], &[]);
        let good = capture(&layout, &names, &["org.example.Alpha"]);
        store.save(&good).expect("save");
        let empty = capture(&layout, &names, &[]);
        assert_eq!(empty.windows().len(), 0);
        store.save(&empty).expect("empty save is not an error");
        assert_eq!(store.take().expect("take"), Some(good));
    }

    #[test]
    fn placed_windows_land_in_their_place_and_leave_focus_alone() {
        let (mut layout, _) = layout_with(&[(1, "a"), (2, "b")], &[]);
        let focused = layout.snapshot().focused_window;
        let active = layout.snapshot().outputs[0].active_workspace;
        let place = |workspace, column| WindowRules {
            open_at: Some(OpenAt::Column { workspace, column }),
            ..WindowRules::default()
        };
        layout.add_window(WindowId(10), place(0, 0)).expect("first");
        layout.add_window(WindowId(11), place(1, 0)).expect("second");
        let snapshot = layout.snapshot();
        assert_eq!(snapshot.focused_window, focused);
        assert_eq!(snapshot.outputs[0].active_workspace, active);
        let columns = |workspace: usize| -> Vec<u64> {
            snapshot.outputs[0].workspaces[workspace]
                .columns
                .iter()
                .map(|column| column.tiles[0].window.0)
                .collect()
        };
        assert_eq!(columns(0), vec![10, 1, 2]);
        assert!(columns(1).contains(&11));
    }

    #[test]
    fn the_file_is_capped_in_size_and_window_count() {
        let directory = tempfile::tempdir().expect("dir");
        let path = directory.path().join("session.json");
        let store = Store::new(path.clone());
        std::fs::write(
            &path,
            vec![b' '; usize::try_from(MAX_FILE_BYTES).expect("fits") + 1],
        )
        .expect("write");
        assert!(store.take().is_err());
        assert!(!path.exists());
        let many: Vec<String> = (0..=MAX_WINDOWS)
            .map(|index| {
                format!("{{\"app_id\":\"org.example.A{index}\",\"workspace\":0,\"column\":{index}}}")
            })
            .collect();
        let text = format!("{{\"version\":1,\"windows\":[{}]}}", many.join(","));
        assert!(Saved::parse(&text).is_err());
    }

    #[test]
    fn capture_stops_at_the_window_cap() {
        let count = u64::try_from(MAX_WINDOWS).expect("fits");
        let names: Vec<(u64, &str)> = (0..=count)
            .map(|identity| (identity, "org.example.Alpha"))
            .collect();
        let (layout, names) = layout_with(&names, &[]);
        assert_eq!(
            capture(&layout, &names, &["org.example.Alpha"]).windows().len(),
            MAX_WINDOWS
        );
    }

    #[test]
    fn saves_only_on_a_clean_quit_with_the_setting_on() {
        assert!(save_due(true, true, true));
        assert!(!save_due(false, true, true));
        assert!(!save_due(true, false, true));
        assert!(!save_due(true, true, false));
    }

    #[test]
    fn a_clean_restart_saves_whatever_the_setting() {
        assert!(restart_save_due(true, true, true));
        assert!(!restart_save_due(false, true, true));
        assert!(!restart_save_due(true, true, false));
        assert!(!restart_save_due(true, false, false));
    }

    #[test]
    fn the_setting_defaults_to_off() {
        assert_eq!(parse_enabled(""), Ok(false));
        assert_eq!(parse_enabled("restore_session = true"), Ok(true));
        assert_eq!(parse_enabled("restore_session = false"), Ok(false));
        assert!(parse_enabled("restore_session = 3").is_err());
        assert!(parse_enabled("[[").is_err());
    }

    fn stacked_pair() -> (Layout, Saved) {
        let (mut layout, names) = layout_with(
            &[
                (1, "org.example.Alpha"),
                (2, "org.example.Beta"),
                (3, "org.example.Gamma"),
            ],
            &[],
        );
        layout.apply(Command::FocusColumnFirst);
        layout.apply(Command::ConsumeWindowIntoColumn);
        let saved = capture(
            &layout,
            &names,
            &["org.example.Alpha", "org.example.Beta", "org.example.Gamma"],
        );
        (layout, saved)
    }

    #[test]
    fn a_stacked_tile_falls_back_to_its_saved_column() {
        let (_, saved) = stacked_pair();
        let now = Instant::now();
        let mut placements = Placements::<u64>::new(&saved, now, None);
        let _anchor = placements.claim(Some(0), now, &10).expect("anchor");
        let Some(Claim::Under {
            anchor,
            workspace,
            column,
        }) = placements.claim(Some(1), now, &11)
        else {
            panic!("not stacked");
        };
        assert_eq!(anchor, 10);
        assert_eq!((workspace, column), (0, 0));
    }

    fn focused_trio(focus: u64) -> Saved {
        let (mut layout, names) = layout_with(
            &[
                (1, "org.example.Alpha"),
                (2, "org.example.Beta"),
                (3, "org.example.Gamma"),
            ],
            &[],
        );
        layout.focus_window(WindowId(focus)).expect("focus");
        capture(
            &layout,
            &names,
            &["org.example.Alpha", "org.example.Beta", "org.example.Gamma"],
        )
    }

    #[test]
    fn capture_records_the_focused_window_and_it_round_trips() {
        for focus in 1..=3 {
            let saved = focused_trio(focus);
            let index = usize::try_from(focus - 1).expect("index");
            assert_eq!(saved.focused(), saved.windows().get(index));
            assert_eq!(Saved::parse(&saved.to_text()).expect("parse"), saved);
        }
    }

    #[test]
    fn a_focus_index_outside_the_list_does_not_parse() {
        let text = "{\"version\":1,\"windows\":[],\"focused\":0}";
        assert!(Saved::parse(text).is_err());
        let old = "{\"version\":1,\"windows\":[]}";
        assert_eq!(Saved::parse(old).expect("old file").focused(), None);
    }

    #[test]
    fn focus_returns_only_after_the_last_launch_opens_whatever_the_order() {
        let saved = focused_trio(2);
        let now = Instant::now();
        for order in [[0, 1, 2], [1, 0, 2], [2, 1, 0], [1, 2, 0]] {
            let mut placements = Placements::<usize>::new(&saved, now, None);
            for (step, token) in order.into_iter().enumerate() {
                let _claim = placements.claim(Some(token), now, &(token + 10));
                let due = placements.settled_focus(now);
                if step < 2 {
                    assert_eq!(due, None, "{order:?}");
                } else {
                    assert_eq!(due, Some(11), "{order:?}");
                }
            }
            assert_eq!(placements.settled_focus(now), None);
            let _report = placements.report(now);
            assert!(placements.is_empty());
        }
    }

    #[test]
    fn a_focus_change_before_the_first_window_opens_ends_the_focus_restore() {
        let saved = focused_trio(1);
        let now = Instant::now();
        let mut placements = Placements::<usize>::new(&saved, now, Some(&5));
        // The user moves focus before any restored window opened or any tick noted it.
        placements.cancel_focus_if_moved(Some(&6));
        for token in 0..3 {
            let _claim = placements.claim(Some(token), now, &(token + 10));
        }
        assert_eq!(placements.settled_focus(now), None);
    }

    #[test]
    fn focus_left_where_the_restore_began_is_not_a_user_change() {
        let saved = focused_trio(1);
        let now = Instant::now();
        let mut placements = Placements::<usize>::new(&saved, now, Some(&5));
        placements.cancel_focus_if_moved(Some(&5));
        for token in 0..3 {
            let _claim = placements.claim(Some(token), now, &(token + 10));
        }
        assert_eq!(placements.settled_focus(now), Some(10));
    }

    #[test]
    fn focus_waits_for_expiry_and_is_dropped_if_its_window_never_opens() {
        let saved = focused_trio(1);
        let start = Instant::now();
        let late = start + Duration::from_secs(61);
        let mut placements = Placements::<usize>::new(&saved, start, None);
        let _claim = placements.claim(Some(0), start, &10);
        assert_eq!(placements.settled_focus(start), None);
        assert_eq!(placements.settled_focus(late), Some(10));

        let mut missing = Placements::<usize>::new(&saved, start, None);
        let _other = missing.claim(Some(1), start, &11);
        assert_eq!(missing.settled_focus(late), None);
        let _report = missing.report(late);
        assert!(missing.is_empty());
    }

    #[test]
    fn report_names_the_applications_that_never_opened_once_the_rest_settled() {
        let saved = focused_trio(1);
        let names: Vec<String> = saved
            .windows()
            .iter()
            .map(|window| window.app_id.clone())
            .collect();
        let start = Instant::now();
        let late = start + Duration::from_secs(61);
        let mut placements = Placements::<usize>::new(&saved, start, None);
        let _claim = placements.claim(Some(0), start, &10);
        let _third = placements.claim(Some(2), start, &12);
        assert_eq!(placements.report(start), None, "one launch is still pending");
        let report = placements.report(late).expect("settled after expiry");
        assert_eq!(report.restored, 2);
        assert_eq!(report.failed, vec![names[1].clone()]);
        assert_eq!(placements.report(late), None, "given out once");
        assert_eq!(placements.settled_focus(late), Some(10));
        assert!(placements.is_empty());
    }

    #[test]
    fn a_failed_launch_is_reported_without_waiting_for_expiry() {
        let saved = focused_trio(1);
        let names: Vec<String> = saved
            .windows()
            .iter()
            .map(|window| window.app_id.clone())
            .collect();
        let start = Instant::now();
        let mut placements = Placements::<usize>::new(&saved, start, None);
        placements.launch_failed(1);
        let _claim = placements.claim(Some(0), start, &10);
        let _third = placements.claim(Some(2), start, &12);
        let report = placements.report(start).expect("nothing pending");
        assert_eq!(report.restored, 2);
        assert_eq!(report.failed, vec![names[1].clone()]);
    }

    #[test]
    fn a_token_claimed_after_its_launch_failed_or_expired_is_not_restored() {
        let saved = focused_trio(1);
        let start = Instant::now();
        let late = start + Duration::from_secs(61);
        let mut failed = Placements::<usize>::new(&saved, start, None);
        failed.launch_failed(1);
        assert_eq!(failed.claim(Some(1), start, &11), None);
        let _first = failed.claim(Some(0), start, &10);
        let _third = failed.claim(Some(2), start, &12);
        assert_eq!(failed.report(start).expect("settled").restored, 2);

        let mut expired = Placements::<usize>::new(&saved, start, None);
        let _opened_a = expired.claim(Some(0), start, &10);
        let _opened_c = expired.claim(Some(2), start, &12);
        assert_eq!(expired.claim(Some(1), late, &11), None);
        let report = expired.report(late).expect("settled");
        assert_eq!((report.restored, report.failed.len()), (2, 1));
    }

    #[test]
    fn beginning_a_restore_fails_every_window_whose_launch_did_not_start() {
        let saved = focused_trio(1);
        let start = Instant::now();
        let mut placements = Placements::<usize>::begin(&saved, start, None, |token, _| token != 1);
        let _first = placements.claim(Some(0), start, &10);
        let _third = placements.claim(Some(2), start, &12);
        let report = placements.report(start).expect("nothing left pending");
        assert_eq!(report.restored, 2);
        assert_eq!(report.failed, vec![saved.windows()[1].app_id.clone()]);

        let mut none = Placements::<usize>::begin(&saved, start, None, |_, _| false);
        assert_eq!(none.report(start).expect("settled").failed.len(), 3);
    }

    #[test]
    fn a_fully_restored_session_reports_no_failures() {
        let saved = focused_trio(1);
        let start = Instant::now();
        let mut placements = Placements::<usize>::new(&saved, start, None);
        for token in 0..3 {
            let _claim = placements.claim(Some(token), start, &(token + 10));
        }
        let report = placements.report(start).expect("settled");
        assert_eq!((report.restored, report.failed.len()), (3, 0));
    }
    #[test]
    fn capture_resolves_window_app_ids_to_installed_desktop_entries() {
        let (layout, names) = layout_with(&[(1, "org.example.Terminal")], &[]);
        let saved = capture(&layout, &names, &["org.example.Terminal.desktop"]);
        assert_eq!(saved.windows().len(), 1);
        assert_eq!(saved.windows()[0].app_id, "org.example.Terminal.desktop");
    }

    #[test]
    fn capture_keeps_the_installed_spelling_and_ignores_only_one_ending() {
        let (layout, names) = layout_with(&[(1, "editor.desktop"), (2, "reader.desktop.desktop")], &[]);
        let saved = capture(&layout, &names, &["editor", "reader.desktop"]);
        let loaded = Saved::parse(&saved.to_text()).unwrap();
        assert_eq!(loaded.windows().len(), 1);
        assert_eq!(loaded.windows()[0].app_id, "editor");
    }

    #[test]
    fn persistent_terminal_identity_survives_the_session_file() {
        let text = r#"{"version":1,"windows":[{"app_id":"org.example.Terminal.desktop","workspace":0,"column":0,"terminal":{"emulator":"foot","target":"work","socket":"restore-tests"}}]}"#;
        let saved = Saved::parse(text).expect("terminal session");
        let value: serde_json::Value = serde_json::from_str(&saved.to_text()).unwrap();
        assert_eq!(value["windows"][0]["terminal"]["target"], "work");
        assert_eq!(value["windows"][0]["terminal"]["socket"], "restore-tests");
    }

    #[test]
    fn terminal_restore_rejects_commands_and_ambiguous_targets() {
        for target in [
            "",
            "-other",
            "work:1",
            "work.1",
            "work; command",
            "#{session_name}",
        ] {
            let text = serde_json::json!({"version":1,"windows":[{
                "app_id":"org.example.Terminal.desktop", "workspace":0, "column":0,
                "terminal":{"emulator":"foot","target":target,"socket":null}
            }]})
            .to_string();
            assert!(Saved::parse(&text).is_err(), "{target:?}");
        }
    }
    fn terminal_session_file(count: usize, identity: &str) -> Saved {
        let windows: Vec<_> = (0..count)
            .map(|column| {
                serde_json::json!({
                    "app_id": "org.example.Terminal.desktop",
                    "workspace": 0,
                    "column": column,
                    "terminal": {
                        "emulator": "foot",
                        "target": "work",
                        "socket": "restore-tests",
                        "app_id": identity
                    }
                })
            })
            .collect();
        Saved::parse(&serde_json::json!({"version": 1, "windows": windows}).to_string())
            .expect("valid terminal identities")
    }

    fn check_terminal_save(count: usize, identity: &str) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("session.json");
        let store = Store::new(path.clone());
        let prior = terminal_session_file(1, "org.example.Terminal");
        store.save(&prior).unwrap();
        let prior_bytes = std::fs::read(&path).unwrap();
        let next = terminal_session_file(count, identity);
        let result = store.save(&next);
        if u64::try_from(next.to_text().len()).unwrap() > MAX_FILE_BYTES {
            assert!(result.is_err(), "oversized save must report failure");
            assert_eq!(std::fs::read(&path).unwrap(), prior_bytes);
            assert_eq!(store.take().unwrap(), Some(prior));
        } else {
            result.unwrap();
            assert_eq!(store.take().unwrap(), Some(next));
        }
        assert!(store.take().unwrap().is_none(), "restore is consumed once");
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn oversized_terminal_identities_preserve_the_last_restorable_session() {
        check_terminal_save(MAX_WINDOWS, &"a".repeat(1024));
    }

    #[test]
    fn terminal_saves_accept_the_size_cap_and_reject_one_byte_more() {
        let cap = usize::try_from(MAX_FILE_BYTES).unwrap();
        let overhead = terminal_session_file(1, "a").to_text().len() - 1;
        let identity = "a".repeat(cap - overhead);
        assert_eq!(terminal_session_file(1, &identity).to_text().len(), cap);
        check_terminal_save(1, &identity);
        check_terminal_save(1, &(identity + "a"));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn terminal_saves_round_trip_or_preserve_the_previous_session(
            count in 1..=MAX_WINDOWS,
            identity in "[a-zA-Z0-9_.]{1,2048}",
        ) {
            check_terminal_save(count, &identity);
        }
    }

    #[test]
    fn terminal_restore_only_attaches_and_receives_no_input() {
        const PROBE: &str = "TEHUTI_TERMINAL_RESTORE_PROBE";
        if std::env::var_os(PROBE).is_none() {
            terminal_restore_probe();
            return;
        }
        let display =
            smithay::reexports::wayland_server::Display::<tehuti::state::Compositor>::new().unwrap();
        let mut compositor = tehuti::state::Compositor::new(&display.handle()).unwrap();
        compositor.set_launch_socket("restore-test".into());
        let saved = Saved::parse(r#"{"version":1,"windows":[{"app_id":"org.example.Terminal.desktop","workspace":0,"column":0,"terminal":{"emulator":"foot","target":"work","socket":"restore-tests"}},{"app_id":"org.example.Terminal.desktop","workspace":0,"column":1,"terminal":{"emulator":"foot","target":null}},{"app_id":"foot.desktop","workspace":0,"column":2,"terminal":{"emulator":"foot","target":null}},{"app_id":"org.example.kitty.desktop","workspace":0,"column":3}]}"#).unwrap();
        compositor.begin_session_restore(&saved);
        compositor.begin_session_restore(&saved);
        let trace = std::env::var_os("TEHUTI_TERMINAL_TRACE").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if std::fs::read_to_string(&trace).is_ok_and(|text| text.ends_with("eof\n"))
                && std::fs::read_to_string(std::env::var_os("TEHUTI_APPLICATION_TRACE").unwrap())
                    .is_ok_and(|text| text == "relaunch\n")
            {
                break;
            }
            assert!(Instant::now() < deadline, "terminal did not attach");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    const FOOT_ATTACHMENT: [&str; 9] = [
        "--app-id",
        "org.example.Terminal.desktop",
        "tmux",
        "-L",
        "restore-tests",
        "attach-session",
        "-t",
        "=work",
        "eof",
    ];

    fn terminal_restore_probe() {
        let (root, mut probe) = super::restore_probe(&[
            "org.example.Terminal.desktop",
            "foot.desktop",
            "org.example.kitty.desktop",
        ]);
        super::executable(
            root.path(),
            "gtk-launch",
            "#!/bin/sh\necho relaunch >>\"$TEHUTI_APPLICATION_TRACE\"\n",
        );
        super::executable(
            root.path(),
            "foot",
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >>\"$TEHUTI_TERMINAL_TRACE\"\nif read -r input; then echo input >>\"$TEHUTI_TERMINAL_TRACE\"; else echo eof >>\"$TEHUTI_TERMINAL_TRACE\"; fi\n",
        );
        super::executable(
            root.path(),
            "systemd-run",
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >\"$TEHUTI_SCOPE_TRACE\"\nwhile [ \"$1\" != -- ]; do shift; done\nshift\n\"$@\" &\n",
        );
        let scope_trace = root.path().join("scope-trace");
        let trace = root.path().join("trace");
        let application_trace = root.path().join("application-trace");
        let status = probe
            .env("TEHUTI_TERMINAL_RESTORE_PROBE", "1")
            .env("TEHUTI_TERMINAL_TRACE", &trace)
            .env("TEHUTI_APPLICATION_TRACE", &application_trace)
            .env("TEHUTI_SCOPE_TRACE", &scope_trace)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(application_trace).unwrap(), "relaunch\n");
        let scope_args = std::fs::read_to_string(scope_trace).unwrap();
        assert!(
            scope_args
                .starts_with("--user\n--collect\n--quiet\n--service-type=exec\n--expand-environment=no\n")
        );
        assert_eq!(
            std::fs::read_to_string(trace)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            FOOT_ATTACHMENT
        );
    }
}
