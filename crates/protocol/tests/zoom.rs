#![cfg(test)]

use tehuti_protocol::{
    KeyName, Modifier, SequenceStep, SequenceSteps, ZoomAction, ZoomConfig, parse_context,
};

fn assert_zoom_key_chords() {
    let with_chords = parse_context(
        "app_id = 'org.example.Reader'\n\
         [zoom]\n\
         in = { key = 'equal', mods = ['ctrl'] }\n\
         out = { key = 'minus', mods = ['ctrl'] }\n",
    )
    .expect("valid zoom chords must load");
    assert_eq!(
        with_chords.zoom(),
        &ZoomConfig {
            zoom_in: Some(ZoomAction::Key {
                key: KeyName::Equal,
                mods: vec![Modifier::Ctrl],
            }),
            zoom_out: Some(ZoomAction::Key {
                key: KeyName::Minus,
                mods: vec![Modifier::Ctrl],
            }),
        },
        "zoom in and out key chords must parse"
    );
}

fn assert_zoom_sequences() {
    let with_sequences = parse_context(
        "app_id = 'org.example.Term'\n\
         [zoom]\n\
         in = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'equal' }] }\n\
         out = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'minus' }] }\n",
    )
    .expect("valid zoom sequences must load");
    let seq = |second| {
        SequenceSteps::try_from(vec![
            SequenceStep::Key {
                key: KeyName::B,
                mods: vec![Modifier::Ctrl],
            },
            SequenceStep::Key {
                key: second,
                mods: vec![],
            },
        ])
        .expect("valid sequence")
    };
    assert_eq!(
        with_sequences.zoom(),
        &ZoomConfig {
            zoom_in: Some(ZoomAction::Sequence {
                steps: seq(KeyName::Equal),
            }),
            zoom_out: Some(ZoomAction::Sequence {
                steps: seq(KeyName::Minus),
            }),
        },
        "zoom sequences must parse"
    );
}

fn assert_invalid_zoom_values() {
    for field in ["in", "out"] {
        for invalid in [
            "{ text = '+' }",
            "{ launch = 'org.example.App.desktop' }",
            "{ close = 'focused' }",
            "{ notify = 'zoomed' }",
            "{ layout = 'toggle-fullscreen' }",
            "{ key = 'equal', hold = true }",
            "{ key = 'equal', hold = false }",
            "{ key = 'not_a_key' }",
            "{ sequence = [] }",
            "'ctrl+equal'",
            "42",
        ] {
            let source = format!("app_id = 'org.example.Bad'\n[zoom]\n{field} = {invalid}\n");
            let error =
                parse_context(&source).expect_err(&format!("zoom.{field} = {invalid} must be rejected"));
            assert!(
                error.contains(&format!("zoom.{field}")),
                "error for {field} = {invalid} must name the field, got: {error}"
            );
        }
    }
}

fn assert_global_and_unknown_rejected() {
    for global in [
        "app_id = '*'\n[zoom]\nin = { key = 'equal', mods = ['ctrl'] }\n",
        "app_id = '*'\n[zoom]\n",
    ] {
        let error = parse_context(global).expect_err("global [zoom] must be rejected");
        assert!(
            error.contains("global") || error.contains("zoom"),
            "global [zoom] error must explain the rejection, got: {error}"
        );
    }
    let unknown_field = parse_context(
        "app_id = 'org.example.Bad'\n\
         [zoom]\n\
         reset = { key = '0', mods = ['ctrl'] }\n",
    )
    .expect_err("unknown field in [zoom] must be rejected");
    assert!(
        unknown_field.contains("reset"),
        "unknown field error must name reset, got: {unknown_field}"
    );
}

#[test]
fn context_zoom_chords_parse_from_context_toml() {
    assert_zoom_key_chords();
    assert_zoom_sequences();

    let without_zoom =
        parse_context("app_id = 'org.example.Plain'\n[buttons]\n").expect("context without zoom must load");
    assert!(
        without_zoom.zoom().is_empty(),
        "context without [zoom] must have no zoom chords"
    );

    let only_in = parse_context(
        "app_id = 'org.example.OneWay'\n\
         [zoom]\n\
         in = { key = 'equal', mods = ['ctrl'] }\n",
    )
    .expect("context with only zoom.in must load");
    assert!(only_in.zoom().zoom_in.is_some(), "zoom.in must be set");
    assert!(only_in.zoom().zoom_out.is_none(), "zoom.out must be absent");

    assert_invalid_zoom_values();
    assert_global_and_unknown_rejected();
}

#[test]
fn malformed_button_error_does_not_blame_invalid_zoom_key() {
    let error = parse_context(
        "app_id = 'org.example.Bad'\n\
         [buttons]\n\
         south = { bogus = 'x' }\n\
         [zoom]\n\
         in = { key = 'nokey' }\n",
    )
    .expect_err("malformed button must be rejected");
    assert!(
        !error.contains("nokey"),
        "button MappingAction failure must not report an unrelated zoom key, got: {error}"
    );
}
