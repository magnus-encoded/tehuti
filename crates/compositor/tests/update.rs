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
    directory: tempfile::TempDir,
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
            directory: dir,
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
    mut condition: impl FnMut(&Compositor) -> bool,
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

fn menu_pixels(text: &str, marker: Option<usize>) -> Vec<u8> {
    let mut notice = tehuti::notice::marked_notice_buffer(text, marker);
    let mut pixels = Vec::new();
    let Ok(()) = notice.render().draw::<_, core::convert::Infallible>(|data| {
        pixels = data.to_vec();
        Ok(Vec::new())
    });
    pixels
}

fn menu_width(text: &str, pixels: &[u8]) -> usize {
    (pixels.len() / 4 / 32)
        .checked_div(text.lines().take(10).count())
        .unwrap_or_default()
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn the_marked_menu_line_keeps_its_dot() -> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = new_compositor(&display)?;
    compositor.set_release_info(fixture_release());
    open_menu(&mut compositor);
    let text = compositor.visible_notice_text().ok_or("menu missing")?;
    let marker = compositor.visible_notice_marker().ok_or("menu marker missing")?;
    let plain = menu_pixels(&text, None);
    let with_dot = menu_pixels(&text, Some(marker));
    let plain_rows = plain.as_chunks::<4>().0.chunks_exact(menu_width(&text, &plain));
    let dotted_rows = with_dot
        .as_chunks::<4>()
        .0
        .chunks_exact(menu_width(&text, &with_dot));
    let mut last_ink = None;
    let mut first_dot = None;
    for (y, (before, after)) in plain_rows.zip(dotted_rows).enumerate() {
        let on_line = y / 30 == marker;
        for (x, pixel) in before.iter().enumerate() {
            if *pixel != [32, 32, 32, 255] {
                assert_eq!(after[x], *pixel, "the dot leaves all text intact");
                if on_line {
                    last_ink = last_ink.max(Some(x));
                }
            }
        }
        if let Some(x) = after.iter().position(|pixel| *pixel == [56, 184, 255, 255]) {
            assert!(on_line, "the dot belongs to the with_dot line");
            first_dot = Some(first_dot.map_or(x, |left: usize| left.min(x)));
        }
    }
    assert!(first_dot.ok_or("missing dot")? > last_ink.ok_or("missing label")?);
    Ok(())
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
            .any(|line| line.trim_end() == "latest"),
        "the press that opened confirmation never runs the update"
    );
    tap(&mut compositor, ButtonName::East);
    tap(&mut compositor, ButtonName::South);
    assert_eq!(
        compositor.visible_notice().map(|notice| notice.0),
        Some(Overlay::UpdateConfirmation),
        "Install acts on the first A after cancelling"
    );
    tap(&mut compositor, ButtonName::South);
    poll_until(&mut compositor, |state| {
        !state.voice_bar().update_marker() && state.settings().updates.previous.as_deref() == Some("v0.148.2")
    })?;
    assert_eq!(
        fs::read_to_string(fixture.lib_dir.join("tehuti.version"))?.trim(),
        "v0.149.0"
    );
    assert!(
        compositor
            .visible_notice_text()
            .is_some_and(|notice| notice.contains("UPDATED TO V0.149.0"))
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
        compositor.choice().map(|choice| choice.choice().kind()),
        Some(tehuti_core::choice::Kind::Confirm),
        "Restart opens a Confirmation Choice"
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

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn switching_channel_supersedes_a_blocked_check() -> Result<(), Box<dyn core::error::Error>> {
        let fixture = ReleaseFixture::new(false)?;
        let gate = fixture.directory.path().join("release-old");
        let started = fixture.directory.path().join("old-started");
        write_executable(
            &fixture.script,
            &format!(
                "#!/bin/sh\nif [ \"$TEHUTI_CHANNEL\" = latest ]; then\n touch '{}'\n while [ ! -f '{}' ]; do sleep 0.01; done\n newest=v9.0.0\nelse\n newest=v0.150.0\nfi\necho \"installed v0.148.2, fallback unknown, newest $newest\"\n",
                started.display(),
                gate.display()
            ),
        )?;
        let mut manager = fixture.manager();
        manager.start_check();
        let display = Display::<Compositor>::new()?;
        let mut compositor = new_compositor(&display)?;
        let started_result = poll_until(&mut compositor, |_| started.exists());
        if started_result.is_err() {
            fs::write(&gate, "")?;
        }
        started_result?;
        assert!(manager.switch_channel(Channel::Prerelease));
        let mut result = None;
        let checked = poll_until(&mut compositor, |_| {
            result = manager.poll_check();
            result.is_some()
        });
        fs::write(&gate, "")?;
        checked?;
        assert_eq!(result.and_then(|info| info.available), Some("v0.150.0".into()));
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(10));
            assert_eq!(
                manager.poll_check(),
                None,
                "the old result cannot replace the new one"
            );
        }
        Ok(())
    }

    #[test]
    fn unknown_channel_uses_latest_on_page_and_in_checks() -> Result<(), Box<dyn core::error::Error>> {
        let fixture = ReleaseFixture::new(false)?;
        let manager = Manager::new(Config {
            channel: Some("unknown-channel".into()),
            script: Some(fixture.script.clone()),
            lib_dir: fixture.lib_dir.clone(),
            state_dir: fixture.state_dir.clone(),
            check_interval: DEFAULT_CHECK_INTERVAL,
        });
        assert_eq!(manager.channel(), Some(Channel::Latest));
        let display = Display::<Compositor>::new()?;
        let mut compositor = new_compositor(&display)?;
        compositor.set_update_manager(manager);
        assert_eq!(compositor.settings().updates.channel, Channel::Latest);
        compositor.check_for_updates();
        poll_until(&mut compositor, |state| state.voice_bar().update_marker())?;
        assert!(fs::read_to_string(&fixture.log_path)?.contains("latest --check"));
        Ok(())
    }

    #[test]
    fn restart_choice_requires_release_and_cancel_returns_to_updates()
    -> Result<(), Box<dyn core::error::Error>> {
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
        let press = Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        };
        compositor.handle(&press);
        compositor.handle(&press);
        assert!(!compositor.quit_requested());
        compositor.handle(&Event::Button {
            name: ButtonName::South,
            state: ButtonState::Released,
        });
        tap(&mut compositor, ButtonName::East);
        assert!(!compositor.quit_requested());
        assert!(compositor.settings().open);
        assert_eq!(compositor.settings().page, Page::Updates);
        assert_eq!(compositor.settings().updates.row, UpdatesRow::Restart);
        tap(&mut compositor, ButtonName::South);
        assert!(
            compositor
                .choice()
                .is_some_and(tehuti_core::choice::Open::is_open)
        );
        tap(&mut compositor, ButtonName::South);
        assert!(compositor.update_restart_requested());
        Ok(())
    }

    fn amber_count(pixels: &[u8]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == [56, 184, 255, 255])
            .count()
    }

    fn save_artwork(name: &str, width: u32, pixels: &[u8]) -> Result<(), Box<dyn core::error::Error>> {
        if let Some(directory) = std::env::var_os("SHOT_DIR") {
            fs::create_dir_all(&directory)?;
            let mut rgba = pixels.to_vec();
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            image::save_buffer(
                PathBuf::from(directory).join(name),
                &rgba,
                width,
                u32::try_from(pixels.len())?
                    .checked_div(width.saturating_mul(4))
                    .ok_or("invalid artwork width")?,
                image::ColorType::Rgba8,
            )?;
        }
        Ok(())
    }

    #[test]
    fn update_markers_render_in_amber_on_clock_settings_and_updates()
    -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = new_compositor(&display)?;
        let output = test_output();
        let mut bar = tehuti::bar::Buffer::default();
        let plain_bar = bar_pixels(&mut bar, &output, &compositor)?;
        compositor.set_release_info(fixture_release());
        let marked_bar = bar_pixels(&mut bar, &output, &compositor)?;
        assert!(amber_count(&marked_bar) > amber_count(&plain_bar));
        save_artwork("pr1109-powerline.png", 1280, &marked_bar)?;
        open_menu(&mut compositor);
        let text = compositor.visible_notice_text().ok_or("menu missing")?;
        let marker = compositor.visible_notice_marker().ok_or("menu marker missing")?;
        assert!(
            text.lines()
                .nth(marker)
                .is_some_and(|line| line.contains("SETTINGS"))
        );
        let pixels = menu_pixels(&text, Some(marker));
        assert!(amber_count(&pixels) > 20);
        let width = menu_width(&text, &pixels);
        save_artwork("pr1109-menu.png", u32::try_from(width)?, &pixels)?;
        tap(&mut compositor, ButtonName::East);
        say(&mut compositor, "Pop the hood.")?;
        let marked_settings = settings_pixels(&compositor)?;
        compositor.set_release_info(ReleaseInfo {
            available: None,
            ..fixture_release()
        });
        let plain_settings = settings_pixels(&compositor)?;
        assert!(amber_count(&marked_settings) > amber_count(&plain_settings));
        save_artwork("pr1109-categories.png", 1280, &marked_settings)?;
        compositor.set_release_info(fixture_release());
        for _ in 0..3 {
            tap(&mut compositor, ButtonName::DpadDown);
        }
        tap(&mut compositor, ButtonName::South);
        save_artwork("pr1109-updates.png", 1280, &settings_pixels(&compositor)?)?;
        Ok(())
    }

    #[test]
    fn saying_update_without_an_offer_opens_updates() -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = new_compositor(&display)?;
        say(&mut compositor, "update")?;
        assert!(compositor.settings().open);
        assert_eq!(compositor.settings().page, Page::Updates);
        Ok(())
    }
}
