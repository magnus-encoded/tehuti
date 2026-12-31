//! Session packaging is exercised with a fake compositor in a temporary home.

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn launcher_sets_session_environment_and_ends_on_logout() -> Result<(), Box<dyn core::error::Error>> {
        let home = tempfile::tempdir()?;
        let fake = home.path().join("fake compositor");
        fs::write(
            &fake,
            "#!/bin/sh\nprintf '%s\\n' \"$XDG_CURRENT_DESKTOP\" \"$XDG_SESSION_DESKTOP\" \"$XDG_SESSION_TYPE\" \"${WAYLAND_DISPLAY-unset}\" \"${DISPLAY-unset}\" \"$1\" \"$2\"\nexit 21\n",
        )?;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755))?;
        std::os::unix::fs::symlink("/bin/mkdir", home.path().join("mkdir"))?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let status = Command::new(root.join("dist/tehuti-session"))
            .env_clear()
            .env("PATH", home.path())
            .env("HOME", home.path())
            .env("TEHUTI_BINARY", fake)
            .env("WAYLAND_DISPLAY", "host")
            .env("DISPLAY", ":0")
            .arg("application with spaces")
            .status()?;
        assert_eq!(status.code(), Some(0), "only explicit logout ends the login");
        let log = fs::read_to_string(home.path().join(".local/state/tehuti/session.log"))?;
        let expected = format!(
            "Tehuti\nTehuti\nwayland\nunset\nunset\n{}/.config/tehuti\napplication with spaces\nTehuti exited with status 21\n",
            home.path().display()
        );
        assert_eq!(log, expected, "session environment, arguments and log location");
        Ok(())
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn launcher_keeps_only_the_previous_log() -> Result<(), Box<dyn core::error::Error>> {
        let home = tempfile::tempdir()?;
        for tool in ["mkdir", "mv"] {
            let found = ["/bin", "/usr/bin"]
                .iter()
                .map(|dir| Path::new(dir).join(tool))
                .find(|path| path.exists());
            std::os::unix::fs::symlink(found.ok_or("tool missing")?, home.path().join(tool))?;
        }
        let state = home.path().join(".local/state/tehuti");
        fs::create_dir_all(&state)?;
        fs::write(state.join("session.log"), "earlier login\n")?;
        fs::write(state.join("session.log.1"), "older login\n")?;
        let fake = home.path().join("fake");
        fs::write(&fake, "#!/bin/sh\nexit 21\n")?;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755))?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let status = Command::new(root.join("dist/tehuti-session"))
            .env_clear()
            .env("PATH", home.path())
            .env("HOME", home.path())
            .env("TEHUTI_BINARY", fake)
            .status()?;
        assert_eq!(status.code(), Some(0));
        assert_eq!(
            fs::read_to_string(state.join("session.log.1"))?,
            "earlier login\n"
        );
        assert!(!fs::read_to_string(state.join("session.log"))?.contains("earlier"));
        Ok(())
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn launcher_respects_user_config_and_state_directories() -> Result<(), Box<dyn core::error::Error>> {
        let home = tempfile::tempdir()?;
        std::os::unix::fs::symlink("/bin/mkdir", home.path().join("mkdir"))?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fake = home.path().join("fake");
        fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$1\"\nexit 21\n")?;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755))?;
        let output = Command::new(root.join("dist/tehuti-session"))
            .env_clear()
            .env("PATH", home.path())
            .env("HOME", home.path())
            .env("TEHUTI_BINARY", fake)
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .output()?;
        assert!(output.status.success(), "fake compositor exits successfully");
        assert_eq!(
            fs::read_to_string(home.path().join("state/tehuti/session.log"))?,
            format!(
                "{}/config/tehuti\nTehuti exited with status 21\n",
                home.path().display()
            ),
            "XDG directories determine context and log paths"
        );
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "compositor output goes to the log"
        );
        Ok(())
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn installer_copies_only_the_launcher_and_session_entry() -> Result<(), Box<dyn core::error::Error>> {
        let destination = tempfile::tempdir()?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = Command::new(root.join("scripts/install-session"))
            .env("DESTDIR", destination.path())
            .output()?;
        assert!(output.status.success(), "temporary session install succeeds");
        for relative in [
            "usr/local/bin/tehuti-session",
            "usr/share/wayland-sessions/tehuti.desktop",
        ] {
            assert_eq!(
                fs::read(destination.path().join(relative))?,
                fs::read(root.join(if relative.ends_with(".desktop") {
                    "dist/tehuti.desktop"
                } else {
                    "dist/tehuti-session"
                }))?,
                "installed file matches repository"
            );
        }
        let repeat = Command::new(root.join("scripts/install-session"))
            .env("DESTDIR", destination.path())
            .output()?;
        assert!(!repeat.status.success(), "existing session files are preserved");
        assert!(
            String::from_utf8(output.stdout)?.contains("Remove with:"),
            "owner gets removal instructions"
        );
        Ok(())
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn stubbed_launcher(
        exit_status: u8,
        with_systemctl: bool,
    ) -> Result<String, Box<dyn core::error::Error>> {
        let home = tempfile::tempdir()?;
        let bin = home.path().join("bin");
        fs::create_dir(&bin)?;
        std::os::unix::fs::symlink("/bin/mkdir", bin.join("mkdir"))?;
        let trace = home.path().join("trace");
        if with_systemctl {
            let stub = bin.join("systemctl");
            fs::write(&stub, "#!/bin/sh\necho \"systemctl $*\" >>\"$TRACE\"\nexit 1\n")?;
            fs::set_permissions(&stub, fs::Permissions::from_mode(0o755))?;
        }
        let fake = bin.join("fake");
        fs::write(
            &fake,
            format!("#!/bin/sh\necho tehuti >>\"$TRACE\"\nexit {exit_status}\n"),
        )?;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755))?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let status = Command::new(root.join("dist/tehuti-session"))
            .env_clear()
            .env("PATH", &bin)
            .env("HOME", home.path())
            .env("TRACE", &trace)
            .env("TEHUTI_BINARY", fake)
            .status()?;
        assert_eq!(status.code(), Some(0));
        Ok(fs::read_to_string(&trace).unwrap_or_default())
    }

    #[test]
    fn launcher_deregisters_the_session_after_tehuti_exits() -> Result<(), Box<dyn core::error::Error>> {
        let trace = stubbed_launcher(21, true)?;
        assert_eq!(
            trace,
            "tehuti\nsystemctl --user stop tehuti-session.target\n\
             systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_DESKTOP\n",
            "the target stops and the names are cleared before Plasma could register"
        );
        Ok(())
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn installer_copies_the_session_target_unit() -> Result<(), Box<dyn core::error::Error>> {
        let destination = tempfile::tempdir()?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = Command::new(root.join("scripts/install-session"))
            .env("DESTDIR", destination.path())
            .output()?;
        assert!(output.status.success());
        let unit = fs::read_to_string(
            destination
                .path()
                .join("usr/local/lib/systemd/user/tehuti-session.target"),
        )?;
        assert!(unit.contains("BindsTo=graphical-session.target"));
        assert!(unit.contains("After=graphical-session-pre.target"));
        Ok(())
    }
}
