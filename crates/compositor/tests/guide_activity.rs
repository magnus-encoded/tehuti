#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#![cfg(test)]

use proptest::prelude::*;
use smithay::reexports::wayland_server::Display;
use tehuti::{
    display_mode_store::Store,
    input::{SyntheticPad, route},
    modality_log::{GuideOutcome, PadLevel, Record, report},
    state::Compositor,
    volume::Backend,
};
use tehuti_protocol::{
    ButtonName::{self, DpadRight, Guide, LeftBumper, Paddle1, South, West},
    ButtonState::{self, Pressed, Released},
    Event, Text, parse_context,
};

fn pad_log(buttons: &[(ButtonName, ButtonState)]) -> String {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("activity.jsonl");
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    compositor.use_driver_clock();
    compositor.set_volume_backend(Backend::with_command(|_| Ok("Volume: 0.50".into())).unwrap());
    compositor.set_contexts(vec![
        parse_context("app_id = 'editor'\n[buttons.left_bumper]\ntext = 'private typing'").unwrap(),
    ]);
    compositor.load_modality_log(Store::new(root.path().join("switch")), path.clone());
    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: "private title".into(),
    });
    compositor.handle(&Event::Speech {
        text: Text::new("private transcript".into()).unwrap(),
    });
    let mut pad = SyntheticPad::default();
    for &(name, state) in buttons {
        pad.push(Event::Button { name, state });
    }
    route(&mut compositor, &mut pad).unwrap();
    drop(compositor.end_modality_log());
    std::fs::read_to_string(path).unwrap()
}

fn pad_records(text: &str) -> Vec<Record> {
    let (lines, skipped) = report::parse(text);
    assert_eq!(skipped, 0, "{text}");
    lines
        .into_iter()
        .map(|line| line.record)
        .filter(|record| matches!(record, Record::GuideChord { .. } | Record::LevelChanged { .. }))
        .collect()
}

fn chord(button: ButtonName, outcome: GuideOutcome) -> Record {
    Record::GuideChord {
        modifier: Guide,
        button,
        level: PadLevel::App,
        outcome,
    }
}

#[test]
fn a_guide_action_is_logged_with_its_outcome() {
    let log = pad_log(&[
        (Guide, Pressed),
        (DpadRight, Pressed),
        (DpadRight, Released),
        (Paddle1, Pressed),
        (Paddle1, Released),
        (Guide, Released),
    ]);
    assert_eq!(
        pad_records(&log),
        [
            chord(DpadRight, GuideOutcome::Ran),
            chord(Paddle1, GuideOutcome::NoAction),
        ]
    );
}

#[test]
fn a_chord_at_columns_level_names_that_level() {
    let log = pad_log(&[
        (Guide, Pressed),
        (Guide, Released),
        (Guide, Pressed),
        (DpadRight, Pressed),
        (DpadRight, Released),
        (Guide, Released),
    ]);
    assert_eq!(
        pad_records(&log),
        [
            Record::LevelChanged {
                level: PadLevel::Columns
            },
            Record::GuideChord {
                modifier: Guide,
                button: DpadRight,
                level: PadLevel::Columns,
                outcome: GuideOutcome::Ran,
            },
        ]
    );
}

#[test]
fn the_capture_choice_blocks_the_same_sound_chord_that_just_ran() {
    let log = pad_log(&[
        (Guide, Pressed),
        (West, Pressed),
        (West, Released),
        (South, Pressed),
        (South, Released),
        (West, Pressed),
        (West, Released),
        (Guide, Released),
    ]);
    assert_eq!(
        pad_records(&log),
        [
            chord(West, GuideOutcome::Ran),
            chord(South, GuideOutcome::Ran),
            chord(West, GuideOutcome::NoAction),
        ]
    );
}

#[test]
fn a_level_change_is_logged() {
    let log = pad_log(&[
        (Guide, Pressed),
        (Guide, Released),
        (Guide, Pressed),
        (Guide, Released),
    ]);
    assert_eq!(
        pad_records(&log),
        [
            Record::LevelChanged {
                level: PadLevel::Columns
            },
            Record::LevelChanged { level: PadLevel::App },
        ]
    );
}

#[test]
fn a_preview_pick_logs_its_action_and_the_return_to_app_level() {
    let log = pad_log(&[
        (Guide, Pressed),
        (Guide, Released),
        (South, Pressed),
        (South, Released),
    ]);
    assert_eq!(
        pad_records(&log),
        [
            Record::LevelChanged {
                level: PadLevel::Columns
            },
            chord(South, GuideOutcome::Ran),
            Record::LevelChanged { level: PadLevel::App },
        ]
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn pad_records_hold_no_content(sequence in prop::collection::vec(
        (any::<ButtonName>(), any::<ButtonState>()), 0..40
    )) {
        let mut presses = vec![(Guide, Pressed), (LeftBumper, Pressed), (LeftBumper, Released), (Guide, Released)];
        presses.extend(sequence);
        let log = pad_log(&presses);
        prop_assert!(!log.contains("private"), "{log}");
        prop_assert!(pad_records(&log).contains(&chord(LeftBumper, GuideOutcome::Ran)), "{log}");
        for row in log.lines() {
            let raw: serde_json::Value = serde_json::from_str(row).unwrap();
            if raw["name"] == "guide_chord" || raw["name"] == "level_changed" {
                let parsed: tehuti::modality_log::Line = serde_json::from_str(row).unwrap();
                let fields = raw.as_object().unwrap();
                prop_assert!(fields.keys().all(|key| matches!(
                    key.as_str(), "name" | "time_unix_ms" | "modifier" | "button" | "level" | "outcome"
                )), "{row}");
                prop_assert_eq!(serde_json::to_value(parsed).unwrap(), raw);
            }
        }
    }
}

#[test]
fn older_activity_logs_are_still_read() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("activity.jsonl");
    std::fs::write(
        &path,
        r#"{"time_unix_ms":0,"name":"session_start"}
{"time_unix_ms":100,"name":"input","modality":"pad","app_id":"editor"}
{"time_unix_ms":200,"name":"speech","outcome":"unmatched","app_id":"editor"}
{"time_unix_ms":300,"name":"input","modality":"keyboard","app_id":"editor","key_class":"shortcut"}
{"time_unix_ms":300,"name":"fallback","app_id":"editor","key_class":"shortcut","after_ms":100}
{"time_unix_ms":400,"name":"surface_opened","modality":"pad","surface":"launcher","app_id":"editor"}
{"time_unix_ms":3600000,"name":"session_end"}
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .arg("--keyboard-report")
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "Top keyboard-requiring situations (1 sessions, 7 records, 0 skipped)
Covers: 1970-01-01 to 1970-01-01 (UTC), 1.0 h in sessions
rank  app                      kind          times per hour  presses after failed say
   1  editor                   shortcut          1      1.0        1                1
Inputs: keyboard 1, pad 1
Speech: unmatched 1
Opened: launcher by pad 1
"
    );
}
