//! How `unmatched_speech = "type"` types a phrase into the focused field: docs/contexts.md#dictation

use crate::keyboard::FieldLines;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Field {
    /// `None` when the field reports no surrounding text: docs/contexts.md#dictation
    pub after_word: Option<bool>,
    pub lines: FieldLines,
    pub terminal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub field: Field,
    pub terminal: bool,
    pub single_line: bool,
}

const FINAL_PUNCTUATION: &[char] = &['.', ',', '!', '?', ';', ':', '…'];

impl Target {
    #[must_use]
    pub fn typed(self, phrase: &str) -> String {
        if self.terminal || self.field.terminal {
            return format!("{phrase} ");
        }
        let phrase = if self.single_line_field() {
            let trimmed = phrase.trim_end();
            let stripped = trimmed.trim_end_matches(FINAL_PUNCTUATION);
            if stripped.trim().is_empty() {
                trimmed
            } else {
                stripped
            }
        } else {
            phrase
        };
        match self.field.after_word {
            None => format!("{phrase} "),
            Some(true) => format!(" {}", phrase.trim()),
            Some(false) => phrase.trim().to_owned(),
        }
    }

    const fn single_line_field(self) -> bool {
        match self.field.lines {
            FieldLines::Single => true,
            FieldLines::Multi => false,
            FieldLines::Unknown => self.single_line,
        }
    }
}
