#![cfg(test)]

use tehuti_protocol::{
    ClipboardAction, ClipboardConfig, KeyName, Modifier, SequenceStep, SequenceSteps, parse_context,
};

fn assert_clipboard_key_chords() {
    let with_chords = parse_context(
        "app_id = 'org.example.App'\n\
         [clipboard]\n\
         copy = { key = 'c', mods = ['ctrl', 'shift'] }\n\
         cut = { key = 'x', mods = ['ctrl', 'shift'] }\n\
         paste = { key = 'v', mods = ['ctrl', 'shift'] }\n\
         select_all = { key = 'a', mods = ['ctrl', 'shift'] }\n",
    )
    .expect("valid clipboard chords must load");
    let ctrl_shift = vec![Modifier::Ctrl, Modifier::Shift];
    assert_eq!(
        with_chords.clipboard(),
        &ClipboardConfig {
            copy: Some(ClipboardAction::Key {
                key: KeyName::C,
                mods: ctrl_shift.clone(),
            }),
            cut: Some(ClipboardAction::Key {
                key: KeyName::X,
                mods: ctrl_shift.clone(),
            }),
            paste: Some(ClipboardAction::Key {
                key: KeyName::V,
                mods: ctrl_shift.clone(),
            }),
            select_all: Some(ClipboardAction::Key {
                key: KeyName::A,
                mods: ctrl_shift,
            }),
        }
    );
}

fn assert_clipboard_sequences() {
    let with_sequences = parse_context(
        "app_id = 'org.example.Term'\n\
         [clipboard]\n\
         copy = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'y' }] }\n\
         paste = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'p' }] }\n",
    )
    .expect("valid clipboard sequences must load");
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
        with_sequences.clipboard(),
        &ClipboardConfig {
            copy: Some(ClipboardAction::Sequence {
                steps: seq(KeyName::Y),
            }),
            cut: None,
            paste: Some(ClipboardAction::Sequence {
                steps: seq(KeyName::P),
            }),
            select_all: None,
        }
    );
}

fn assert_invalid_clipboard_values() {
    for field in ["copy", "cut", "paste", "select_all"] {
        for invalid in [
            "{ text = 'copied' }",
            "{ launch = 'org.example.App.desktop' }",
            "{ close = 'focused' }",
            "{ notify = 'copied' }",
            "{ layout = 'toggle-fullscreen' }",
            "{ key = 'c', hold = true }",
            "{ key = 'c', hold = false }",
            "{ key = 'not_a_key' }",
            "{ sequence = [] }",
            "'ctrl+c'",
            "42",
        ] {
            let source = format!("app_id = 'org.example.Bad'\n[clipboard]\n{field} = {invalid}\n");
            let error =
                parse_context(&source).expect_err(&format!("clipboard.{field} = {invalid} must be rejected"));
            assert!(
                error.contains(&format!("clipboard.{field}")),
                "error for {field} = {invalid} must name the field, got: {error}"
            );
        }
    }
}

fn assert_global_and_unknown_rejected() {
    for global in [
        "app_id = '*'\n[clipboard]\ncopy = { key = 'c', mods = ['ctrl'] }\n",
        "app_id = '*'\n[clipboard]\n",
    ] {
        let error = parse_context(global).expect_err("global [clipboard] must be rejected");
        assert!(
            error.contains("global") || error.contains("clipboard"),
            "global [clipboard] error must explain the rejection, got: {error}"
        );
    }
    let unknown_field = parse_context(
        "app_id = 'org.example.Bad'\n\
         [clipboard]\n\
         clear = { key = 'c', mods = ['ctrl'] }\n",
    )
    .expect_err("unknown field in [clipboard] must be rejected");
    assert!(
        unknown_field.contains("clear"),
        "unknown field error must name clear, got: {unknown_field}"
    );
}

#[test]
fn context_clipboard_chords_parse_from_context_toml() {
    assert_clipboard_key_chords();
    assert_clipboard_sequences();

    let without_clipboard = parse_context("app_id = 'org.example.Plain'\n[buttons]\n")
        .expect("context without clipboard must load");
    assert!(without_clipboard.clipboard().is_empty());

    let only_copy = parse_context(
        "app_id = 'org.example.OneKey'\n\
         [clipboard]\n\
         copy = { key = 'y', mods = ['ctrl', 'alt'] }\n",
    )
    .expect("context with only clipboard.copy must load");
    assert!(only_copy.clipboard().copy.is_some());
    assert!(only_copy.clipboard().cut.is_none());
    assert!(only_copy.clipboard().paste.is_none());
    assert!(only_copy.clipboard().select_all.is_none());

    assert_invalid_clipboard_values();
    assert_global_and_unknown_rejected();
}

#[test]
fn malformed_button_error_does_not_blame_invalid_clipboard_key() {
    let error = parse_context(
        "app_id = 'org.example.Bad'\n\
         [buttons]\n\
         south = { bogus = 'x' }\n\
         [clipboard]\n\
         copy = { key = 'nokey' }\n",
    )
    .expect_err("malformed button must be rejected");
    assert!(
        !error.contains("nokey"),
        "button MappingAction failure must not report an unrelated clipboard key, got: {error}"
    );
}

#[test]
fn shipped_kitty_context_declares_clipboard_chords() {
    let kitty = parse_context(include_str!("../../../dist/contexts/kitty/context.toml"))
        .expect("shipped kitty context must load");
    assert_eq!(kitty.keyboard().terminal, Some(true));
    let ctrl_shift = vec![Modifier::Ctrl, Modifier::Shift];
    assert_eq!(
        kitty.clipboard(),
        &ClipboardConfig {
            copy: Some(ClipboardAction::Key {
                key: KeyName::C,
                mods: ctrl_shift.clone(),
            }),
            cut: None,
            paste: Some(ClipboardAction::Key {
                key: KeyName::V,
                mods: ctrl_shift,
            }),
            select_all: None,
        }
    );
}
