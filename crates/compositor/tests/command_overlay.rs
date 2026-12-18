use core::time::Duration;
use smithay::reexports::wayland_server::Display;
use tehuti::{
    driver::{Driver, Request},
    quick_info::Source,
    state::Compositor,
};
use tehuti_core::{pad::PadFamily, ticker};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};

fn press_button(compositor: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        compositor.handle(&Event::Button { name, state });
    }
}

fn say(compositor: &mut Compositor, phrase: &str) -> Result<(), Box<dyn core::error::Error>> {
    compositor.handle(&Event::Speech {
        text: Text::new(phrase.into())?,
    });
    Ok(())
}

fn focus_app(compositor: &mut Compositor, app_id: &str) {
    compositor.handle(&Event::Focus {
        app_id: Some(app_id.into()),
        title: String::new(),
    });
}

type TestFixture = (Display<Compositor>, Compositor, Driver, tempfile::TempDir);

fn compositor_with_context(context_toml: &str) -> Result<TestFixture, Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let context = parse_context(context_toml)?;
    compositor.set_contexts(vec![context]);
    let dir = tempfile::tempdir()?;
    compositor.set_quick_info_source(Source::with_paths_and_clock(dir.path().to_path_buf(), || {
        ("14:35".into(), "Wed 2026-11-25".into())
    }));
    let driver = Driver::bind(dir.path(), tehuti::backend::Backend::Nested)?;
    Ok((display, compositor, driver, dir))
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn saying_what_can_i_say_opens_the_command_overlay() {
    let (_display, mut compositor, mut driver, _dir) = compositor_with_context(
        "app_id = 'kitty'\n[buttons]\nwest = { key = 'r', mods = ['ctrl'] }\n[speech]\n'new tab' = { key = 't', mods = ['ctrl', 'shift'] }\n",
    )
    .unwrap();
    focus_app(&mut compositor, "kitty");

    say(&mut compositor, "what can I say").unwrap();

    let scene = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(scene["overlays"]["command_overlay"], true);
    let groups = scene["command_overlay"]["groups"].as_array().unwrap();
    assert!(
        groups
            .iter()
            .any(|group| group["kind"] == "global" && !group["entries"].as_array().unwrap().is_empty()),
        "expected non-empty global group in {scene}"
    );
    assert!(
        groups.iter().any(|group| group["kind"] == "context"
            && group["title"] == "kitty"
            && !group["entries"].as_array().unwrap().is_empty()),
        "expected non-empty focused context group in {scene}"
    );

    let overlay = compositor.command_overlay().unwrap();
    let pixels = tehuti::command_overlay::raster(overlay, (1920, 1080)).unwrap();
    assert!(
        pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0),
        "rendered command overlay should draw visible pixels"
    );
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn command_overlay_lists_the_focused_contexts_ticker_entries() {
    let toml = concat!(
        "app_id = 'browser'\n",
        "[buttons]\n",
        "west = { key = 'r', mods = ['ctrl'] }\n",
        "left_bumper = { key = 'tab', mods = ['ctrl', 'shift'] }\n",
        "[speech]\n",
        "'reload' = { key = 'r', mods = ['ctrl'] }\n",
        "'new tab' = { key = 't', mods = ['ctrl'] }\n",
    );
    let context = parse_context(toml).unwrap();
    let ticker_texts: Vec<String> = ticker::entries(
        core::slice::from_ref(&context),
        Some("browser"),
        PadFamily::Letters,
        tehuti_core::Level::App,
    )
    .into_iter()
    .map(|entry| entry.text(|_| false))
    .collect();

    let (_display, mut compositor, mut driver, _dir) = compositor_with_context(toml).unwrap();
    focus_app(&mut compositor, "browser");
    say(&mut compositor, "what can I say").unwrap();

    let scene = driver.execute(&mut compositor, Request::Scene).unwrap();
    let context_group = scene["command_overlay"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["kind"] == "context")
        .unwrap();
    let entries = context_group["entries"].as_array().unwrap();

    let reload_entry = entries
        .iter()
        .find(|entry| entry["voice"] == "reload")
        .expect("reload entry should appear in context group");
    assert_eq!(reload_entry["pad"], "X");
    assert_eq!(reload_entry["result"], "[Ctrl] + [R]");
    assert!(
        ticker_texts.iter().any(|text| text == "X -> [Ctrl] + [R]"),
        "ticker should contain the same button mapping: {ticker_texts:?}"
    );
    assert!(
        ticker_texts
            .iter()
            .any(|text| text == "\"reload\" -> [Ctrl] + [R]"),
        "ticker should contain the same speech mapping: {ticker_texts:?}"
    );

    let tab_entry = entries
        .iter()
        .find(|entry| entry["pad"] == "LB")
        .expect("LB entry should appear in context group");
    assert_eq!(tab_entry["result"], "[Ctrl] + [Shift] + [Tab]");

    let new_tab_entry = entries
        .iter()
        .find(|entry| entry["voice"] == "new tab")
        .expect("new tab entry should appear in context group");
    assert_eq!(new_tab_entry["result"], "[Ctrl] + [T]");
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn guide_menu_entry_opens_the_command_overlay() {
    let (_display, mut compositor, mut driver, _dir) =
        compositor_with_context("app_id = 'kitty'\n[buttons]\nwest = { key = 'r', mods = ['ctrl'] }\n")
            .unwrap();
    focus_app(&mut compositor, "kitty");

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

    let menu_scene = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(menu_scene["overlays"]["menu"], true);
    let menu_text = menu_scene["menu_text"].as_str().unwrap();
    assert!(
        menu_text.contains("WHAT CAN I SAY"),
        "Guide menu should list WHAT CAN I SAY: {menu_text}"
    );

    let mut steps = 0usize;
    while !driver.execute(&mut compositor, Request::Scene).unwrap()["menu_text"]
        .as_str()
        .unwrap()
        .contains("\n> WHAT CAN I SAY")
    {
        press_button(&mut compositor, ButtonName::DpadDown);
        steps += 1;
        assert!(steps <= 20, "failed to reach WHAT CAN I SAY in Guide menu");
    }

    press_button(&mut compositor, ButtonName::South);

    let scene = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(scene["overlays"]["menu"], false);
    assert_eq!(scene["overlays"]["command_overlay"], true);
    let groups = scene["command_overlay"]["groups"].as_array().unwrap();
    assert!(groups.iter().any(|group| group["kind"] == "global"));
    assert!(groups.iter().any(|group| group["kind"] == "context"));
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn command_overlay_dpad_moves_and_a_runs_the_entry() {
    let (_display, mut compositor, mut driver, _dir) = compositor_with_context(
        "app_id = 'kitty'\n[buttons]\nwest = { key = 'r', mods = ['ctrl'] }\nnorth = { quick_info = 'cycle' }\n",
    )
    .unwrap();
    focus_app(&mut compositor, "kitty");
    say(&mut compositor, "what can I say").unwrap();

    let initial = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(initial["command_overlay"]["selected_group"], 0);
    assert_eq!(initial["command_overlay"]["selected_entry"], 0);

    press_button(&mut compositor, ButtonName::DpadDown);
    let moved = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(moved["command_overlay"]["selected_group"], 0);
    assert_eq!(moved["command_overlay"]["selected_entry"], 1);

    press_button(&mut compositor, ButtonName::South);
    let after = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(after["overlays"]["command_overlay"], false);
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("what time is it: 14:35")
    );
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn command_overlay_b_closes_without_running() {
    let (_display, mut compositor, mut driver, _dir) = compositor_with_context(
        "app_id = 'kitty'\n[buttons]\nwest = { key = 'r', mods = ['ctrl'] }\nnorth = { quick_info = 'cycle' }\n",
    )
    .unwrap();
    focus_app(&mut compositor, "kitty");
    say(&mut compositor, "what can I say").unwrap();

    press_button(&mut compositor, ButtonName::DpadDown);
    press_button(&mut compositor, ButtonName::East);

    let after = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(after["overlays"]["command_overlay"], false);
    assert_eq!(compositor.visible_notice_text(), None);
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn overlay_labels_render_without_a_missing_glyph() {
    let seeded = [
        include_str!("../../../dist/contexts/firefox/context.toml"),
        include_str!("../../../dist/contexts/kitty/context.toml"),
    ];
    let contexts: Vec<_> = seeded.iter().map(|toml| parse_context(toml).unwrap()).collect();
    let mut focuses: Vec<Option<String>> = vec![None];
    focuses.extend(contexts.iter().map(|context| Some(context.app_id().to_owned())));
    let mut shown = Vec::new();
    for family in [
        PadFamily::Letters,
        PadFamily::Symbols,
        PadFamily::Nintendo,
        PadFamily::Remote,
        PadFamily::RemotePaired,
    ] {
        for focus in &focuses {
            let display = Display::<Compositor>::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            compositor.set_contexts(contexts.clone());
            compositor.set_pad_family(family);
            if let Some(app_id) = focus {
                focus_app(&mut compositor, app_id);
            }
            say(&mut compositor, "what can I say").unwrap();
            let overlay = compositor.command_overlay().unwrap();
            for label in tehuti::command_overlay::labels(&overlay) {
                let missing = tehuti::command_overlay::missing_glyphs(&label);
                assert!(
                    missing.is_empty(),
                    "{family:?} overlay focused on {focus:?} draws {missing:?} as a missing glyph in {label:?}"
                );
                shown.push(label);
            }
        }
    }
    assert!(
        shown.iter().any(|label| label.contains('\u{23ce}')),
        "the built-in Global entries should show the Enter symbol: {shown:?}"
    );
}
