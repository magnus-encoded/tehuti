//! Default voice phrases for layout actions (ADR 0008).
//!
//! Voice names whole units (a destination workspace, a layout state or a column move)
//! and never steps relatively.

use core::num::NonZeroU8;

use tehuti_protocol::LayoutAction;

const WORDS: [&str; 20] = [
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
];

fn workspace_number(word: &str) -> Option<NonZeroU8> {
    if let Some(index) = WORDS.iter().position(|known| *known == word) {
        return u8::try_from(index.saturating_add(1))
            .ok()
            .and_then(NonZeroU8::new);
    }
    if !word.is_empty() && !word.starts_with('0') && word.as_bytes().iter().all(u8::is_ascii_digit) {
        return word.parse::<u8>().ok().and_then(NonZeroU8::new);
    }
    None
}

/// Parses a default voice phrase that names a layout unit or destination.
///
/// Relative steps such as "next workspace" or "wider" never match; those belong to the pad.
#[must_use]
pub fn parse(phrase: &str) -> Option<LayoutAction> {
    use crate::phrases::{FULL_WIDTH, FULLSCREEN, MOVE_LEFT, MOVE_RIGHT, SEND, SEND_STAY, WORKSPACE};
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    for (entry, action) in [
        (&FULLSCREEN, LayoutAction::ToggleFullscreen),
        (&FULL_WIDTH, LayoutAction::MaximizeColumn),
        (&MOVE_LEFT, LayoutAction::MoveColumnLeft),
        (&MOVE_RIGHT, LayoutAction::MoveColumnRight),
    ] {
        if entry.matches(&normalized) {
            return Some(action);
        }
    }
    if let Some(rest) = WORKSPACE.argument(&normalized) {
        return workspace_number(rest).map(LayoutAction::FocusWorkspace);
    }
    if let Some(rest) = SEND.argument(&normalized) {
        if let Some(number) = rest.strip_suffix(" and stay") {
            return workspace_number(number).map(LayoutAction::MoveColumnToWorkspaceStay);
        }
        return workspace_number(rest).map(LayoutAction::MoveColumnToWorkspace);
    }
    if let Some(rest) = SEND_STAY.argument(&normalized) {
        return workspace_number(rest).map(LayoutAction::MoveColumnToWorkspaceStay);
    }
    None
}

#[must_use]
pub const fn voice_name(action: LayoutAction) -> Option<&'static str> {
    match action {
        LayoutAction::ToggleFullscreen => Some(crate::phrases::FULLSCREEN.primary),
        LayoutAction::MaximizeColumn => Some(crate::phrases::FULL_WIDTH.primary),
        LayoutAction::MoveColumnLeft => Some(crate::phrases::MOVE_LEFT.primary),
        LayoutAction::MoveColumnRight => Some(crate::phrases::MOVE_RIGHT.primary),
        LayoutAction::FocusColumnLeft
        | LayoutAction::FocusColumnRight
        | LayoutAction::FocusWindowUp
        | LayoutAction::FocusWindowDown
        | LayoutAction::SwitchPresetColumnWidth
        | LayoutAction::SwitchPresetColumnWidthBack
        | LayoutAction::FocusWorkspaceDown
        | LayoutAction::FocusWorkspaceUp
        | LayoutAction::FocusWorkspace(_)
        | LayoutAction::MoveColumnToWorkspaceDown
        | LayoutAction::MoveColumnToWorkspaceUp
        | LayoutAction::MoveColumnToWorkspace(_)
        | LayoutAction::MoveColumnToWorkspaceStay(_) => None,
    }
}
