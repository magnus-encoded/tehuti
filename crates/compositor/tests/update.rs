use core::time::Duration;
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::Display,
    utils::Transform,
};
use tehuti::{
    state::Compositor,
    update::{Config, DEFAULT_CHECK_INTERVAL, Manager},
};
use tehuti_core::{
    dispatch::{Page, UpdatesRow},
    overlay::Overlay,
    update::{Channel, ReleaseInfo},
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

struct ReleaseFixture {
    _dir: tempfile::TempDir,
    lib_dir: PathBuf,
    state_dir: PathBuf,
    log_path: PathBuf,
    script: PathBuf,
}

impl ReleaseFixture {
    fn new(with_previous: bool) -> Result<Self, Box<dyn core::error::Error>> {
        let dir = tempfile::tempdir()?;
        let lib_dir = dir.path().join("lib");
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&lib_dir)?;
        fs::create_dir_all(&state_dir)?;
        write_executable(&lib_dir.join("tehuti"), "#!/bin/sh\nexit 0\n")?;
        fs::write(lib_dir.join("tehuti.version"), "v0.148.2\n")?;
        if with_previous {
            write_executable(&lib_dir.join("tehuti.prev"), "#!/bin/sh\nexit 0\n")?;
            fs::write(lib_dir.join("tehuti.prev.version"), "v0.148.1\n")?;
        }
        let log_path = dir.path().join("calls.log");
        let script = stub_update_script(dir.path(), &log_path)?;
        Ok(Self {
            _dir: dir,
            lib_dir,
            state_dir,
            log_path,
            script,
        })
    }

    fn manager(&self) -> Manager {
        Manager::new(Config {
            script: Some(self.script.clone()),
            lib_dir: self.lib_dir.clone(),
            state_dir: self.state_dir.clone(),
            channel: None,
            check_interval: DEFAULT_CHECK_INTERVAL,
        })
    }
}

fn write_executable(path: &Path, body: &str) -> Result<(), Box<dyn core::error::Error>> {
    fs::write(path, body)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn stub_update_script(directory: &Path, log_path: &Path) -> Result<PathBuf, Box<dyn core::error::Error>> {
    let script = directory.join("tehuti-update");
    let body = format!(
        "#!/bin/sh\nset -eu\nlib=${{TEHUTI_LIB:?}}\nprintf '%s %s\\n' \"${{TEHUTI_CHANNEL:-default}}\" \"$*\" >> '{}'\ncase \"${{1:-}}\" in\n  --check)\n    installed=$(cat \"$lib/tehuti.version\" 2>/dev/null || echo unknown)\n    fallback=$(cat \"$lib/tehuti.prev.version\" 2>/dev/null || echo unknown)\n    echo \"channel latest: installed $installed, fallback $fallback, newest v0.149.0 (https://example.test/tehuti.tar.gz)\"\n    ;;\n  --rollback)\n    bad=$(cat \"$lib/tehuti.version\")\n    good=$(cat \"$lib/tehuti.prev.version\")\n    mv \"$lib/tehuti\" \"$lib/tehuti.tmp\"\n    mv \"$lib/tehuti.prev\" \"$lib/tehuti\"\n    mv \"$lib/tehuti.tmp\" \"$lib/tehuti.prev\"\n    printf '%s\\n' \"$good\" > \"$lib/tehuti.version\"\n    printf '%s\\n' \"$bad\" > \"$lib/tehuti.prev.version\"\n    printf '%s\\n' \"$bad\" > \"$lib/tehuti.skip\"\n    ;;\n  '')\n    old=$(cat \"$lib/tehuti.version\")\n    mv \"$lib/tehuti\" \"$lib/tehuti.prev\"\n    printf '%s\\n' \"$old\" > \"$lib/tehuti.prev.version\"\n    printf '#!/bin/sh\\nexit 0\\n' > \"$lib/tehuti\"\n    chmod 755 \"$lib/tehuti\"\n    printf 'v0.149.0\\n' > \"$lib/tehuti.version\"\n    ;;\nesac\n",
        log_path.display()
    );
    write_executable(&script, &body)?;
    Ok(script)
}

fn tap(compositor: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        compositor.handle(&Event::Button { name, state });
    }
}

fn poll_until(
    compositor: &mut Compositor,
    condition: impl Fn(&Compositor) -> bool,
) -> Result<(), Box<dyn core::error::Error>> {
    for _ in 0..200 {
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(10),
        });
        if condition(compositor) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("timed out waiting for background update worker".into())
}

fn test_output() -> Output {
    let output = Output::new(
        "update-test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Tehuti".into(),
            model: "Test".into(),
        },
    );
    output.change_current_state(
        Some(Mode {
            size: (1280, 720).into(),
            refresh: 60_000,
        }),
        Some(Transform::Normal),
        Some(Scale::Integer(1)),
        Some((0, 0).into()),
    );
    output
}

fn settings_pixels(compositor: &Compositor) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    let mut artwork = compositor
        .settings_buffer((1280, 720))
        .ok_or("settings artwork missing")?;
    let mut copy = Vec::new();
    artwork.render().draw(|pixels| {
        copy = pixels.to_vec();
        Ok::<_, std::io::Error>(Vec::new())
    })?;
    Ok(copy)
}

fn new_compositor(display: &Display<Compositor>) -> Result<Compositor, Box<dyn core::error::Error>> {
    Ok(Compositor::new(&display.handle())?)
}

fn say(compositor: &mut Compositor, words: &str) -> Result<(), Box<dyn core::error::Error>> {
    compositor.handle(&Event::Speech {
        text: Text::new(words.into())?,
    });
    Ok(())
}

fn open_updates_page(compositor: &mut Compositor) -> Result<(), Box<dyn core::error::Error>> {
    say(compositor, "Pop the hood.")?;
    for _ in 0..3 {
        tap(compositor, ButtonName::DpadDown);
    }
    tap(compositor, ButtonName::South);
    assert_eq!(
        compositor.settings().page,
        Page::Updates,
        "the fourth category opens Updates"
    );
    Ok(())
}

fn focus_row(compositor: &mut Compositor, row: UpdatesRow) {
    for _ in 0..UpdatesRow::ALL.len() {
        tap(compositor, ButtonName::DpadUp);
    }
    let steps = UpdatesRow::ALL.iter().position(|each| *each == row).unwrap_or(0);
    for _ in 0..steps {
        tap(compositor, ButtonName::DpadDown);
    }
    assert_eq!(
        compositor.settings().updates.row,
        row,
        "D-pad steps reach the row"
    );
}

fn fixture_release() -> ReleaseInfo {
    ReleaseInfo {
        installed: Some("v0.148.2".into()),
        previous: Some("v0.148.1".into()),
        available: Some("v0.149.0".into()),
    }
}

fn open_menu(compositor: &mut Compositor) {
    compositor.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Pressed,
    });
    compositor.handle(&Event::Tick {
        elapsed: Duration::from_millis(500),
    });
    compositor.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Released,
    });
}

fn bar_pixels(
    bar_buffer: &mut tehuti::bar::Buffer,
    output: &Output,
    compositor: &Compositor,
) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    let mut rendered = bar_buffer
        .update(output, &compositor.voice_bar(), "12:00")
        .ok_or("bar buffer missing")?
        .0
        .clone();
    let mut copy = Vec::new();
    rendered.render().draw(|pixels| {
        copy = pixels.to_vec();
        Ok::<_, std::io::Error>(Vec::new())
    })?;
    Ok(copy)
}

fn markers(compositor: &mut Compositor) -> (bool, bool, bool) {
    open_menu(compositor);
    let menu = compositor
        .system_menu()
        .is_some_and(|menu| menu.settings_marker_line().is_some());
    tap(compositor, ButtonName::East);
    (
        compositor.voice_bar().update_marker(),
        menu,
        compositor.settings().updates.marked(),
    )
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn updates_page_lists_installed_available_and_previous_versions() -> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    open_updates_page(&mut compositor)?;
    let empty = settings_pixels(&compositor)?;
    compositor.set_release_info(fixture_release());
    let updates = &compositor.settings().updates;
    assert_eq!(updates.installed.as_deref(), Some("v0.148.2"));
    assert_eq!(updates.available.as_deref(), Some("v0.149.0"));
    assert_eq!(updates.previous.as_deref(), Some("v0.148.1"));
    assert_ne!(
        empty,
        settings_pixels(&compositor)?,
        "the page draws the versions it lists"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn updates_channel_switch_persists_and_triggers_a_check() -> Result<(), Box<dyn core::error::Error>> {
    let fixture = ReleaseFixture::new(false)?;
    let config = tempfile::tempdir()?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.load_input_choices(tehuti::input_choice_store::Store::new(config.path().to_owned()));
    compositor.set_update_manager(fixture.manager());
    open_updates_page(&mut compositor)?;
    assert_eq!(compositor.settings().updates.channel, Channel::Latest);
    tap(&mut compositor, ButtonName::DpadRight);
    assert_eq!(compositor.settings().updates.channel, Channel::Prerelease);
    assert_eq!(
        tehuti::input_choice_store::Store::new(config.path().to_owned()).update_channel()?,
        Some(Channel::Prerelease),
        "the choice is stored with the input choices"
    );
    poll_until(&mut compositor, |_| {
        fs::read_to_string(&fixture.log_path).is_ok_and(|log| log.contains("prerelease --check"))
    })?;

    let mut reloaded = new_compositor(&display)?;
    reloaded.load_input_choices(tehuti::input_choice_store::Store::new(config.path().to_owned()));
    assert_eq!(
        reloaded.settings().updates.channel,
        Channel::Prerelease,
        "the stored channel survives a restart"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn updates_install_row_needs_a_fresh_confirm_press() -> Result<(), Box<dyn core::error::Error>> {
    let fixture = ReleaseFixture::new(false)?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.set_update_manager(fixture.manager());
    compositor.check_for_updates();
    poll_until(&mut compositor, |state| state.voice_bar().update_marker())?;
    open_updates_page(&mut compositor)?;
    focus_row(&mut compositor, UpdatesRow::Install);

    compositor.handle(&Event::Button {
        name: ButtonName::South,
        state: ButtonState::Pressed,
    });
    let Some((layer, prompt)) = compositor.visible_notice() else {
        return Err("expected update confirmation notice".into());
    };
    assert_eq!(layer, Overlay::UpdateConfirmation);
    assert!(
        prompt.contains("UPDATE TO V0.149.0?"),
        "names the target: {prompt}"
    );
    compositor.handle(&Event::Button {
        name: ButtonName::South,
        state: ButtonState::Released,
    });
    assert!(
        !fs::read_to_string(&fixture.log_path)?
            .lines()
            .any(|line| line.trim_end() == "default"),
        "the press that opened confirmation never runs the update"
    );
    tap(&mut compositor, ButtonName::South);
    poll_until(&mut compositor, |state| {
        !state.voice_bar().update_marker() && state.settings().updates.previous.as_deref() == Some("v0.148.2")
    })?;
    assert_eq!(
        fs::read_to_string(fixture.lib_dir.join("tehuti.version"))?.trim(),
        "v0.149.0"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn updates_restart_row_is_disabled_until_a_new_binary_is_installed() -> Result<(), Box<dyn core::error::Error>>
{
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.set_release_info(fixture_release());
    open_updates_page(&mut compositor)?;
    focus_row(&mut compositor, UpdatesRow::Restart);
    assert!(!compositor.settings().updates.restart_ready);
    tap(&mut compositor, ButtonName::South);
    tap(&mut compositor, ButtonName::South);
    assert!(
        !compositor.quit_requested() && compositor.settings().open,
        "Restart is inert while the running version is installed"
    );
    assert_eq!(compositor.settings().updates.pending, None);
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn updates_restart_confirm_exits_with_the_restart_status() -> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.set_release_info(fixture_release());
    compositor.set_release_info(ReleaseInfo {
        installed: Some("v0.149.0".into()),
        previous: Some("v0.148.2".into()),
        available: None,
    });
    open_updates_page(&mut compositor)?;
    focus_row(&mut compositor, UpdatesRow::Restart);
    assert!(compositor.settings().updates.restart_ready);
    tap(&mut compositor, ButtonName::South);
    assert_eq!(
        compositor.settings().updates.pending,
        Some(UpdatesRow::Restart),
        "the first press asks for confirmation"
    );
    assert!(!compositor.quit_requested());
    tap(&mut compositor, ButtonName::South);
    assert!(
        compositor.quit_requested()
            && compositor.restart_requested()
            && compositor.update_restart_requested()
    );
    assert!(
        tehuti::session_restore::restart_save_due(
            true,
            compositor.quit_requested(),
            compositor.update_restart_requested()
        ),
        "the restart saves the session even with Session Restore off"
    );
    assert_eq!(
        tehuti::shutdown::session_exit_status(
            false,
            compositor.quit_requested(),
            compositor.restart_requested()
        ),
        75
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn saying_update_opens_the_updates_page_on_install() -> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.set_release_info(fixture_release());
    say(&mut compositor, "update")?;
    let settings = compositor.settings();
    assert!(settings.open);
    assert_eq!(settings.page, Page::Updates);
    assert_eq!(settings.updates.row, UpdatesRow::Install);
    assert!(
        compositor.visible_notice().is_none(),
        "the phrase opens the page, not a confirmation"
    );
    tap(&mut compositor, ButtonName::East);
    tap(&mut compositor, ButtonName::East);
    say(&mut compositor, "previous version")?;
    assert_eq!(compositor.settings().page, Page::Updates);
    assert_eq!(compositor.settings().updates.row, UpdatesRow::PreviousVersion);
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn bar_shows_no_update_chip_and_marks_settings_when_newer_release_exists()
-> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    let output = test_output();
    let mut bar_buffer = tehuti::bar::Buffer::default();
    compositor.set_release_info(ReleaseInfo {
        installed: Some("v0.148.2".into()),
        previous: None,
        available: None,
    });
    assert_eq!(markers(&mut compositor), (false, false, false));
    let plain = bar_pixels(&mut bar_buffer, &output, &compositor)?;

    compositor.set_release_info(fixture_release());
    assert!(
        !compositor
            .voice_bar()
            .segments()
            .iter()
            .any(|segment| segment.text.eq_ignore_ascii_case("update")),
        "the bar has no Update chip"
    );
    assert_eq!(markers(&mut compositor), (true, true, true));
    assert_ne!(
        plain,
        bar_pixels(&mut bar_buffer, &output, &compositor)?,
        "the bar draws the marker"
    );

    compositor.set_release_info(ReleaseInfo {
        installed: Some("v0.149.0".into()),
        previous: Some("v0.148.2".into()),
        available: None,
    });
    assert_eq!(markers(&mut compositor), (false, false, false));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_checks_use_six_hour_interval() -> Result<(), Box<dyn core::error::Error>> {
        let manager = Manager::from_env().ok_or("update manager unavailable")?;
        assert_eq!(manager.check_interval(), Duration::from_hours(6));
        Ok(())
    }

    #[test]
    fn settings_previous_version_row_renders_and_runs_rollback_script()
    -> Result<(), Box<dyn core::error::Error>> {
        let fixture = ReleaseFixture::new(true)?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.set_update_manager(fixture.manager());

        open_updates_page(&mut compositor)?;
        focus_row(&mut compositor, UpdatesRow::PreviousVersion);
        let before_pixels = settings_pixels(&compositor)?;

        tap(&mut compositor, ButtonName::South);
        assert_eq!(
            compositor.settings().updates.pending,
            Some(UpdatesRow::PreviousVersion),
            "first Confirm highlights rollback confirmation"
        );
        let confirming_pixels = settings_pixels(&compositor)?;
        assert_ne!(
            before_pixels, confirming_pixels,
            "confirmation state changes the rendered Settings page"
        );

        tap(&mut compositor, ButtonName::South);
        poll_until(&mut compositor, |state| {
            state.settings().updates.previous.as_deref() == Some("v0.148.2")
        })?;

        assert_eq!(
            fs::read_to_string(fixture.lib_dir.join("tehuti.version"))?.trim(),
            "v0.148.1"
        );
        assert_eq!(
            fs::read_to_string(fixture.lib_dir.join("tehuti.skip"))?.trim(),
            "v0.148.2"
        );
        assert!(
            fs::read_to_string(&fixture.log_path)?.contains("--rollback"),
            "rollback reused tehuti-update --rollback"
        );
        Ok(())
    }

    #[test]
    fn repeated_failed_starts_auto_offer_rollback_and_confirm_executes_script()
    -> Result<(), Box<dyn core::error::Error>> {
        let fixture = ReleaseFixture::new(true)?;
        fs::write(fixture.state_dir.join("rollback-offer"), "1000\n")?;

        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.enable_invitation();
        compositor.set_update_manager(fixture.manager());

        let Some((layer, prompt)) = compositor.visible_notice() else {
            return Err("expected auto-offered rollback confirmation".into());
        };
        assert_eq!(layer, Overlay::UpdateConfirmation);
        assert!(
            prompt.contains("REPEATED FAILED STARTS") && prompt.contains("PREVIOUS VERSION V0.148.1?"),
            "auto-offer prompt names repeated failures and previous version: {prompt}"
        );

        tap(&mut compositor, ButtonName::South);
        poll_until(&mut compositor, |state| {
            state.settings().updates.previous.as_deref() == Some("v0.148.2")
        })?;
        assert_eq!(
            fs::read_to_string(fixture.lib_dir.join("tehuti.version"))?.trim(),
            "v0.148.1"
        );
        Ok(())
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "matches the acceptance tests beside it"
)]
fn switching_channel_drops_the_old_release_and_keeps_one_check_running()
-> Result<(), Box<dyn core::error::Error>> {
    let fixture = ReleaseFixture::new(false)?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.set_update_manager(fixture.manager());
    compositor.check_for_updates();
    poll_until(&mut compositor, |state| state.voice_bar().update_marker())?;
    open_updates_page(&mut compositor)?;
    tap(&mut compositor, ButtonName::DpadRight);
    assert_eq!(compositor.settings().updates.available, None);
    assert!(
        !compositor.voice_bar().update_marker(),
        "the old channel's release is not offered on the new one"
    );
    tap(&mut compositor, ButtonName::DpadLeft);
    tap(&mut compositor, ButtonName::DpadRight);
    poll_until(&mut compositor, |state| state.voice_bar().update_marker())?;
    let log = fs::read_to_string(&fixture.log_path)?;
    let checks: Vec<&str> = log.lines().filter(|line| line.ends_with("--check")).collect();
    assert_eq!(
        checks,
        ["default --check", "prerelease --check"],
        "toggling while a check runs waits for it, then checks the channel left chosen"
    );
    Ok(())
}
