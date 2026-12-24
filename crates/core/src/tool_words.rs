//! Built-in tool words: spoken in any context, matched before plugin routing.

/// A built-in tool a spoken word opens or toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolWord {
    /// Opens the on-screen keyboard.
    Keyboard,
    /// Toggles pointer mode.
    MouseMode,
}

pub const TOOL_WORDS: [(&str, ToolWord); 2] = [
    (crate::phrases::KEYBOARD.primary, ToolWord::Keyboard),
    (crate::phrases::MOUSE.primary, ToolWord::MouseMode),
];

/// The tool a whole transcript names, if any.
#[must_use]
pub fn tool_word(text: &str) -> Option<ToolWord> {
    let normalized = tehuti_protocol::normalize_phrase(text);
    TOOL_WORDS
        .iter()
        .find_map(|(word, tool)| (*word == normalized).then_some(*tool))
}
