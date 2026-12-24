//! The dictation rules of `unmatched_speech`, as docs/contexts.md states them.
use crate::keyboard::FieldKind;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldLines {
    #[default]
    Unknown,
    Single,
    Multiple,
    Unhinted,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DictationField {
    pub kind: FieldKind,
    pub lines: FieldLines,
    pub after_word: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextMarks {
    pub terminal: bool,
    pub single_line: bool,
}

pub(super) const FINAL_PUNCTUATION: &[char] = &['.', ',', '!', '?', ';', ':', '…'];

#[must_use]
pub fn after_word(text: &str, cursor: usize, anchor: usize) -> Option<bool> {
    let start = cursor.min(anchor);
    text.get(..start).map(|before| {
        before
            .chars()
            .next_back()
            .is_some_and(|last| !last.is_whitespace())
    })
}

#[must_use]
pub fn typed(phrase: &str, field: DictationField, marks: ContextMarks) -> String {
    if field.kind == FieldKind::Terminal || marks.terminal {
        return format!("{phrase} ");
    }
    let single_line = match (field.lines, field.kind) {
        (FieldLines::Multiple, _) => false,
        (FieldLines::Single, _)
        | (FieldLines::Unknown | FieldLines::Unhinted, FieldKind::Url | FieldKind::Email) => true,
        (
            FieldLines::Unknown | FieldLines::Unhinted,
            FieldKind::Normal | FieldKind::Password | FieldKind::Terminal,
        ) => marks.single_line,
    };
    let body = if single_line {
        let dropped = phrase.trim_end().trim_end_matches(FINAL_PUNCTUATION);
        if dropped.trim().is_empty() {
            phrase
        } else {
            dropped
        }
    } else {
        phrase
    };
    match field.after_word {
        None if single_line || field.lines == FieldLines::Unhinted => body.trim().to_owned(),
        None => format!("{body} "),
        Some(true) => format!(" {}", body.trim()),
        Some(false) => body.trim().to_owned(),
    }
}
