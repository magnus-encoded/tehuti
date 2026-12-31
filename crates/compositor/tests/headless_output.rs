#![expect(
    clippy::unwrap_used,
    clippy::tests_outside_test_module,
    reason = "ticket acceptance names these tests at top level"
)]

use core::time::Duration;
use std::{ffi::OsStr, path::Path, process::Command as Process, time::Instant};

use smithay::reexports::wayland_server::Display;
use tehuti::{
    backend::{
        Backend,
        headless::{Mode, Pace, open_gpu, render_node},
    },
    ctl::{Command, Response},
    driver::Driver,
    state::Compositor,
};

fn mode(value: &str) -> Result<Mode, &'static str> {
    Mode::parse(Some(OsStr::new(value)))
}

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn refused_start(variables: &[(&str, &str)]) -> String {
    let root = tempfile::tempdir().unwrap();
    let output = Process::new("timeout")
        .arg("20")
        .arg(env!("CARGO_BIN_EXE_tehuti"))
        .arg(root.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_RUNTIME_DIR", root.path())
        .env("XDG_CONFIG_HOME", root.path())
        .env("XDG_DATA_HOME", root.path())
        .env("XDG_STATE_HOME", root.path())
        .env("XKB_DEFAULT_LAYOUT", "us")
        .envs(variables.iter().copied())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "the start is refused: {text}");
    text
}

fn status(compositor: &mut Compositor) -> serde_json::Value {
    let response = compositor.control(Command::Status, Path::new("/")).unwrap();
    assert!(matches!(response, Response::Ready(_)), "status answers at once");
    if let Response::Ready(value) = response {
        value
    } else {
        serde_json::Value::Null
    }
}

#[test]
fn headless_output_is_opt_in() {
    let host = Some(OsStr::new("wayland-1"));
    assert_eq!(
        Backend::choose(None, host, None),
        Ok(Backend::Nested),
        "a host display still nests"
    );
    assert_eq!(
        Backend::choose(None, None, None),
        Ok(Backend::Tty),
        "a login session still uses its display"
    );
    for wayland in [None, host] {
        assert_eq!(
            Backend::choose(Some(OsStr::new("headless")), wayland, None),
            Ok(Backend::Headless),
            "the request wins over the surroundings"
        );
    }
    for unknown in ["", "Headless", "drm"] {
        let error = Backend::choose(Some(OsStr::new(unknown)), host, None).unwrap_err();
        assert!(error.contains("TEHUTI_OUTPUT"), "names the variable: {error}");
    }
    let started = refused_start(&[("TEHUTI_OUTPUT", "drm")]);
    assert!(started.contains("TEHUTI_OUTPUT"), "{started}");
}

#[test]
fn render_node_choice_is_explicit() {
    let dri = tempfile::tempdir().unwrap();
    let first = dri.path().join("renderD128");
    let second = dri.path().join("renderD129");
    let missing = render_node(dri.path(), None).unwrap_err();
    assert!(missing.contains("TEHUTI_RENDER_NODE"), "{missing}");

    std::fs::write(&first, "").unwrap();
    std::fs::write(dri.path().join("card0"), "").unwrap();
    assert_eq!(
        render_node(dri.path(), None),
        Ok(first.clone()),
        "a display card is not a second choice"
    );

    std::fs::write(&second, "").unwrap();
    let ambiguous = render_node(dri.path(), None).unwrap_err();
    for node in [&first, &second] {
        assert!(
            ambiguous.contains(node.to_str().unwrap()),
            "lists every node: {ambiguous}"
        );
    }
    assert_eq!(render_node(dri.path(), Some(&second)), Ok(second));

    for refused in ["renderD200", "card0"] {
        let path = dri.path().join(refused);
        let error = render_node(dri.path(), Some(&path)).unwrap_err();
        assert!(
            error.contains(path.to_str().unwrap()),
            "names the request: {error}"
        );
    }

    let started = refused_start(&[
        ("TEHUTI_OUTPUT", "headless"),
        ("TEHUTI_RENDER_NODE", "/dev/dri/renderD999"),
    ]);
    assert!(started.contains("/dev/dri/renderD999"), "{started}");
}

#[test]
fn headless_mode_parses_size_and_refresh() {
    let default = Mode::parse(None).unwrap();
    assert_eq!((default.size(), default.refresh()), ((1920, 1080), 60));
    let chosen = mode("2560x1440@120").unwrap();
    assert_eq!((chosen.size(), chosen.refresh()), ((2560, 1440), 120));
    let largest = mode("8192x8192@1000").unwrap();
    assert_eq!((largest.size(), largest.refresh()), ((8192, 8192), 1000));
    for refused in [
        "",
        "1920x1080",
        "1920@60",
        "x@",
        "0x1080@60",
        "1920x0@60",
        "1920x1080@0",
        "8193x1080@60",
        "1920x8193@60",
        "1920x1080@1001",
        "99999999999x1080@60",
        "-1920x1080@60",
        "+1920x1080@60",
        "1920x1080@59.94",
        "1920x1080@60 ",
    ] {
        assert!(mode(refused).is_err(), "{refused:?} must be refused");
    }
    let started = refused_start(&[("TEHUTI_OUTPUT", "headless"), ("TEHUTI_MODE", "0x0@60")]);
    assert!(started.contains("TEHUTI_MODE"), "{started}");
}

#[test]
fn headless_frames_follow_the_refresh_rate() {
    for refresh in [60_u32, 144] {
        let epoch = Instant::now();
        let mut pace = Pace::new(mode(&format!("1920x1080@{refresh}")).unwrap(), epoch);
        let mut now = epoch;
        for frame in 1..=600_u32 {
            assert!(pace.ready(now), "frame {frame} is due");
            let next = pace.finish(now, true).unwrap();
            assert!(!pace.ready(now), "one frame in each interval");
            assert!(
                !pace.ready(next.checked_sub(Duration::from_nanos(1)).unwrap()),
                "never early"
            );
            let ideal = Duration::from_secs(u64::from(frame))
                .checked_div(refresh)
                .unwrap();
            assert!(
                next.duration_since(epoch).abs_diff(ideal) <= Duration::from_nanos(2),
                "frame {frame} at {refresh} Hz drifted"
            );
            now = next;
        }
    }

    let epoch = Instant::now();
    let mut pace = Pace::new(mode("1920x1080@50").unwrap(), epoch);
    let late = epoch.checked_add(Duration::from_millis(47)).unwrap();
    assert_eq!(
        pace.finish(late, true),
        epoch.checked_add(Duration::from_millis(60)),
        "a late frame rejoins the schedule without a burst"
    );
    let idle = epoch.checked_add(Duration::from_secs(5)).unwrap();
    assert_eq!(
        pace.finish(idle, false),
        None,
        "an unchanged scene asks for no further frame"
    );
    assert!(pace.ready(idle), "a change after an idle time is drawn at once");
}

#[test]
fn headless_refuses_a_software_renderer() {
    let node = Path::new("/dev/dri/renderD128");
    assert_eq!(open_gpu(node, |_| Ok((7, false))), Ok(7));
    let software = open_gpu(node, |_| Ok(((), true))).unwrap_err();
    assert!(
        software.contains("renderD128") && software.contains("software"),
        "{software}"
    );
    let unopenable = open_gpu::<()>(node, |_| Err("permission denied".into())).unwrap_err();
    assert!(
        unopenable.contains("renderD128") && unopenable.contains("permission denied"),
        "{unopenable}"
    );
}

#[test]
fn headless_is_a_full_session() {
    let runtime = tempfile::tempdir().unwrap();
    assert!(
        Driver::for_backend(Backend::Headless, Some(runtime.path()))
            .unwrap()
            .is_none(),
        "no test driver takes the place of real input"
    );
    assert!(
        std::fs::read_dir(runtime.path()).unwrap().next().is_none(),
        "no driver socket"
    );

    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    assert!(
        status(&mut compositor).get("output").is_none(),
        "a display session is unchanged"
    );
    compositor.set_headless_output("/dev/dri/renderD128".into(), true);
    let shown = status(&mut compositor);
    assert_eq!(shown.pointer("/output").unwrap(), "headless");
    assert_eq!(shown.pointer("/render_node").unwrap(), "/dev/dri/renderD128");
    assert_eq!(shown.pointer("/hardware_input").unwrap(), true);
}

#[test]
fn headless_runs_without_a_seat() {
    let no_seat = || Err::<(), _>("no seat".to_owned());
    assert_eq!(Backend::Headless.join_seat(no_seat()), Ok(None));
    assert_eq!(Backend::Headless.join_seat(Ok::<_, String>(3)), Ok(Some(3)));
    assert!(
        Backend::Tty.join_seat(no_seat()).is_err(),
        "a display session cannot start without its seat"
    );

    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    compositor.set_headless_output("/dev/dri/renderD128".into(), false);
    assert_eq!(status(&mut compositor).pointer("/hardware_input").unwrap(), false);
}
