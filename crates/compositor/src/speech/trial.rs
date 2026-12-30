use super::{SpeechReply, SpeechRun};
use serde::{Deserialize, Serialize, Serializer};
use tehuti_core::{
    SpeechContext, SpeechPreview, preview_speech,
    speech::{SpeechFailure, SpeechInput},
};
use tehuti_protocol::normalize_phrase;

#[derive(Debug, Deserialize)]
pub struct Sample {
    pub name: String,
    pub file: String,
    pub language: String,
    pub text: String,
    pub expect: Expectation,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Expectation {
    Runs { phrase: String },
    Text { max_word_errors: f64 },
    Nothing,
}

#[derive(Debug, Serialize)]
pub struct SpeechTrial {
    pub expected: Option<Expectation>,
    pub transcript: String,
    #[serde(serialize_with = "serialize_preview")]
    pub preview: SpeechPreview,
    pub run: Option<SpeechRun>,
    pub passed: bool,
    pub error: Option<String>,
}

impl SpeechTrial {
    #[must_use]
    pub fn new(state: &impl SpeechContext, sample: Option<&Sample>, reply: &SpeechReply) -> Self {
        let (transcript, error) = match &reply.input {
            SpeechInput::Transcript { text, .. } => (text.as_str(), None),
            SpeechInput::Failed {
                reason: SpeechFailure::Silent,
                ..
            } => ("", None),
            SpeechInput::Failed { reason, .. } => ("", Some(format!("{reason:?}"))),
            SpeechInput::Press
            | SpeechInput::Release
            | SpeechInput::Tap
            | SpeechInput::Cancel
            | SpeechInput::Disconnected
            | SpeechInput::Available
            | SpeechInput::Unavailable
            | SpeechInput::Interim { .. } => ("", Some("missing final reply".into())),
        };
        let preview = preview_speech(state, transcript);
        let passed = error.is_none()
            && sample.map_or_else(
                || !transcript.is_empty(),
                |sample| match &sample.expect {
                    Expectation::Runs { phrase } => {
                        matches!(preview, SpeechPreview::Runs(_)) && preview == preview_speech(state, phrase)
                    }
                    Expectation::Text { max_word_errors } => {
                        within_word_errors(&sample.text, transcript, *max_word_errors)
                    }
                    Expectation::Nothing => transcript.is_empty(),
                },
            );
        Self {
            expected: sample.map(|sample| sample.expect.clone()),
            transcript: transcript.into(),
            preview,
            run: reply.run.clone(),
            passed,
            error,
        }
    }
}

fn serialize_preview<Output: Serializer>(
    preview: &SpeechPreview,
    serializer: Output,
) -> Result<Output::Ok, Output::Error> {
    let value = match preview {
        SpeechPreview::Runs(command) => serde_json::json!({"kind": "runs", "label": command.label}),
        SpeechPreview::Types => serde_json::json!({"kind": "types"}),
        SpeechPreview::Plugin(name) => serde_json::json!({"kind": "plugin", "name": name}),
        SpeechPreview::Nothing => serde_json::json!({"kind": "nothing"}),
    };
    value.serialize(serializer)
}

#[expect(
    clippy::float_arithmetic,
    reason = "word error rate is a fraction of reference words"
)]
fn within_word_errors(reference: &str, transcript: &str, maximum: f64) -> bool {
    let reference = normalize_phrase(reference);
    let transcript = normalize_phrase(transcript);
    let words: Vec<_> = reference.split_whitespace().collect();
    let Ok(count) = u32::try_from(words.len()) else {
        return false;
    };
    if count == 0 {
        return transcript.is_empty();
    }
    let mut costs: Vec<_> = (0..=count).collect();
    for heard in transcript.split_whitespace() {
        let Some((first, rest)) = costs.split_first_mut() else {
            return false;
        };
        let mut diagonal = *first;
        *first = first.saturating_add(1);
        let mut left = *first;
        for (word, cost) in words.iter().zip(rest) {
            let replace = diagonal.saturating_add(u32::from(*word != heard));
            let edit = left.min(*cost).saturating_add(1);
            diagonal = *cost;
            left = replace.min(edit);
            *cost = left;
        }
    }
    costs
        .last()
        .is_some_and(|errors| f64::from(*errors) / f64::from(count) <= maximum)
}
