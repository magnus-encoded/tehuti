mod microphone;

use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::FileTypeExt as _,
    path::{Path, PathBuf},
    process::ExitCode,
};

use rustix::fs::{Access, access};

use crate::{backend, controller, xwayland};

/// # Errors
/// Returns the write error if the report cannot reach the caller.
pub fn check(root: &Path, mut output: impl Write) -> io::Result<ExitCode> {
    let directories: Vec<_> =
        env::var_os("PATH").map_or_else(Vec::new, |path| env::split_paths(&path).collect());
    let mut code = ExitCode::SUCCESS;
    for (part, result) in [
        ("pad", pad(root)),
        (
            "microphone",
            microphone::check(&directories).map_err(str::to_owned),
        ),
        ("speech", speech(&directories).map_err(str::to_owned)),
        ("display", display(root)),
        ("X11 applications", x11(&directories).map_err(str::to_owned)),
    ] {
        match result {
            Ok(()) => writeln!(output, "{part}: ok")?,
            Err(problem) => {
                code = ExitCode::FAILURE;
                writeln!(output, "{part}: {problem}")?;
            }
        }
    }
    Ok(code)
}

fn executable(path: &Path) -> bool {
    path.is_file() && access(path, Access::EXEC_OK).is_ok()
}

fn installed(program: &Path, directories: &[PathBuf]) -> bool {
    if program.as_os_str().as_encoded_bytes().contains(&b'/') {
        executable(program)
    } else {
        directories.iter().any(|dir| executable(&dir.join(program)))
    }
}

fn speech(directories: &[PathBuf]) -> Result<(), &'static str> {
    if env::var_os("TEHUTI_SPEECH_SIDECAR").is_some_and(|program| installed(Path::new(&program), directories))
    {
        Ok(())
    } else {
        Err("no executable speech program. Install tehuti-speech and set TEHUTI_SPEECH_SIDECAR to its path.")
    }
}

fn x11(directories: &[PathBuf]) -> Result<(), &'static str> {
    xwayland::find_binary(directories, executable)
        .map(|_| ())
        .ok_or("missing xwayland-satellite. Install xwayland-satellite on PATH.")
}

fn pad(root: &Path) -> Result<(), String> {
    let virtual_pad = env::var("TEHUTI_VIRTUAL_PAD").ok();
    let mut found = false;
    let mut ignored = None;
    for entry in fs::read_dir(root.join("dev/input"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let node = entry.file_name();
        if !node.as_encoded_bytes().starts_with(b"event") || access(entry.path(), Access::READ_OK).is_err() {
            continue;
        }
        let Ok(event) = fs::canonicalize(root.join("sys/class/input").join(node)) else {
            continue;
        };
        if controller::has_south_button(&event) != Some(true) {
            continue;
        }
        let name = fs::read_to_string(event.join("device/name")).unwrap_or_default();
        let sysfs = Path::new("/").join(event.strip_prefix(root).unwrap_or(&event));
        if !controller::accepts_pad(
            evdev::BusType::BUS_VIRTUAL,
            Some(&sysfs),
            Some(name.trim()),
            virtual_pad.as_deref(),
        ) {
            if name.trim() != controller::VIRTUAL_PAD_NAME {
                ignored = Some(name.trim().replace(char::is_control, " "));
            }
            continue;
        }
        found = true;
        let siblings = controller::hidraw_siblings(&event);
        if let Some(risk) = controller::hidraw_risk(&siblings, |sibling| {
            access(root.join("dev").join(sibling), Access::READ_OK).is_ok()
        }) {
            let message = format!("{} {risk}", name.trim());
            return Err(message.replace(char::is_control, " "));
        }
    }
    if found {
        Ok(())
    } else if let Some(name) = ignored {
        Err(format!(
            "no physical pad. Connect a gamepad. If \"{name}\" is your streamed pad, set TEHUTI_VIRTUAL_PAD=\"{name}\"."
        ))
    } else {
        Err("no readable pad. Connect a gamepad and check read access to /dev/input/event*.".into())
    }
}

fn display(root: &Path) -> Result<(), String> {
    let wayland = env::var_os("WAYLAND_DISPLAY").filter(|value| !value.is_empty());
    let x11 = env::var_os("DISPLAY").filter(|value| !value.is_empty());
    match backend::Backend::choose(
        env::var_os("TEHUTI_OUTPUT").as_deref(),
        wayland.as_deref(),
        x11.as_deref(),
    )? {
        backend::Backend::Headless => {
            let _mode = backend::headless::Mode::parse(env::var_os("TEHUTI_MODE").as_deref())?;
            let node = backend::headless::render_node(
                &root.join("dev/dri"),
                env::var_os("TEHUTI_RENDER_NODE").as_deref().map(Path::new),
            )?;
            headless_card(root, &node)
        }
        backend::Backend::Nested => {
            if wayland
                .as_deref()
                .is_some_and(|name| wayland_socket(Path::new(name)))
                || x11
                    .as_deref()
                    .and_then(std::ffi::OsStr::to_str)
                    .is_some_and(|value| x_display(root, value))
            {
                Ok(())
            } else {
                Err("no display socket. Run from a desktop and check WAYLAND_DISPLAY or DISPLAY.".into())
            }
        }
        backend::Backend::Tty => {
            if connected_output(root) {
                Ok(())
            } else {
                Err(
                    "no connected DRM display. Connect a monitor or run from a Wayland or X11 desktop."
                        .into(),
                )
            }
        }
    }
}

fn headless_card(root: &Path, node: &Path) -> Result<(), String> {
    let Some(name) = node.file_name() else {
        return Ok(());
    };
    let devices = root.join("sys/class/drm").join(name).join("device/drm");
    for entry in fs::read_dir(devices).into_iter().flatten().flatten() {
        let filename = entry.file_name();
        let Some(card) = filename.to_str() else {
            continue;
        };
        if card
            .strip_prefix("card")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()))
            && !node.with_file_name(card).exists()
        {
            return Err(format!(
                "missing /dev/dri/{card}. Applications may not be able to use the GPU."
            ));
        }
    }
    Ok(())
}

fn connected_output(root: &Path) -> bool {
    fs::read_dir(root.join("sys/class/drm"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name();
            let Some((card, _)) = name.to_str().and_then(|name| name.split_once('-')) else {
                return false;
            };
            card.starts_with("card")
                && root.join("dev/dri").join(card).exists()
                && fs::read_to_string(entry.path().join("status"))
                    .is_ok_and(|status| status.trim() == "connected")
        })
}

fn wayland_socket(path: &Path) -> bool {
    if path.is_absolute() {
        return is_socket(path);
    }
    env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| is_socket(&Path::new(&dir).join(path)))
}

fn x_display(root: &Path, display: &str) -> bool {
    let Some((host, identifier)) = display.rsplit_once(':') else {
        return false;
    };
    let number = identifier
        .split('.')
        .next()
        .and_then(|number| number.parse::<u16>().ok());
    number.is_some_and(|number| {
        !matches!(host, "" | "unix") || is_socket(&root.join(format!("tmp/.X11-unix/X{number}")))
    })
}

fn is_socket(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
}
