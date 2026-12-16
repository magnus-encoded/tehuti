use crate::modality_log::{Sink, Stamp};
use core::time::Duration;
use std::{io, path::PathBuf};

pub mod report;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Gpu,
    Cpu,
    Remote,
}

#[derive(
    Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Context {
    pub app_id: Option<String>,
    pub context: Option<String>,
    pub pad_layer: Option<String>,
    pub held_buttons: Vec<String>,
    pub hints_offered: u32,
    pub verbs_offered: u32,
    pub backend: Option<Backend>,
    pub decode_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Verb { verb: String },
    Plugin { plugin: String },
    Typed,
    Failed,
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Correction {
    Repeated,
    Undone,
    Cancelled,
    Reopened,
    OskCharacterEdit { edits: u64 },
    OskWordEdit { edits: u64 },
    PadVerb { verb: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    SecretField,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum Record {
    Take {
        take: u64,
        context: Context,
        outcome: Outcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript_skipped: Option<SkipReason>,
    },
    Correction {
        take: u64,
        correction: Correction,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Line {
    pub time_unix_ms: u64,
    #[serde(flatten)]
    pub record: Record,
}

#[derive(Clone, Debug)]
struct Pending {
    take: u64,
    target: Option<String>,
    words: Option<String>,
    outcome: Outcome,
    resolved_action: Option<tehuti_protocol::Action>,
    said_at: Duration,
}

#[derive(Debug)]
pub struct TakeLog<S: Sink> {
    sink: S,
    next_take: u64,
    pending: Vec<Pending>,
    failing: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub transcript: Option<&'a str>,
    pub secret_field: bool,
    pub resolved_action: Option<&'a tehuti_protocol::Action>,
}

impl<S: Sink> TakeLog<S> {
    pub const WINDOW: Duration = Duration::from_secs(10);

    #[must_use]
    pub const fn new(sink: S, first_take: u64) -> Self {
        Self {
            sink,
            next_take: first_take,
            pending: Vec::new(),
            failing: false,
        }
    }

    pub const fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }

    #[must_use]
    pub fn into_sink(self) -> S {
        self.sink
    }

    pub fn take(
        &mut self,
        context: Context,
        outcome: Outcome,
        said: Said<'_>,
        undoes: bool,
        when: Stamp,
    ) -> u64 {
        self.expire(when.elapsed);
        let target = context.app_id.clone();
        let kept_outcome = outcome.clone();
        let words = said.transcript.filter(|_| !said.secret_field).map(normalized);
        if let Some(words) = &words
            && !words.is_empty()
            && let Some(earlier) = self
                .pending
                .iter()
                .rev()
                .find(|pending| pending.target == target && pending.words.as_ref() == Some(words))
                .map(|pending| pending.take)
        {
            self.write_correction(earlier, Correction::Repeated, when);
        }
        if undoes {
            let _undone = self.correct(target.as_deref(), Correction::Undone, when);
        }
        let take = self.next_take;
        self.next_take = self.next_take.saturating_add(1);
        let (transcript, transcript_skipped) = match said.transcript {
            Some(_) if said.secret_field => (None, Some(SkipReason::SecretField)),
            Some(transcript) => (Some(transcript.to_owned()), None),
            None => (None, None),
        };
        self.write(
            when,
            Record::Take {
                take,
                context,
                outcome,
                transcript,
                transcript_skipped,
            },
        );
        if !undoes {
            self.pending.push(Pending {
                take,
                target,
                words,
                outcome: kept_outcome,
                resolved_action: said.resolved_action.cloned(),
                said_at: when.elapsed,
            });
        }
        take
    }

    pub fn correct(&mut self, target: Option<&str>, correction: Correction, when: Stamp) -> Option<u64> {
        self.correct_if(target, correction, when, |_| true)
    }

    pub fn correct_if(
        &mut self,
        target: Option<&str>,
        correction: Correction,
        when: Stamp,
        accepts: impl Fn(&Outcome) -> bool,
    ) -> Option<u64> {
        self.correct_pending(target, correction, when, |pending| accepts(&pending.outcome))
    }

    pub fn correct_pad_verb(
        &mut self,
        target: Option<&str>,
        verb: String,
        action: &tehuti_protocol::Action,
        when: Stamp,
    ) -> Option<u64> {
        self.correct_pending(target, Correction::PadVerb { verb }, when, |pending| {
            pending
                .resolved_action
                .as_ref()
                .is_some_and(|spoken| spoken != action)
        })
    }

    fn correct_pending(
        &mut self,
        target: Option<&str>,
        correction: Correction,
        when: Stamp,
        accepts: impl Fn(&Pending) -> bool,
    ) -> Option<u64> {
        self.expire(when.elapsed);
        let index = self.pending.iter().rposition(|pending| {
            pending.target.as_deref() == target && fits(&correction, &pending.outcome) && accepts(pending)
        })?;
        let take = self.pending.get(index)?.take;
        if matches!(
            correction,
            Correction::Undone | Correction::Cancelled | Correction::Reopened | Correction::PadVerb { .. }
        ) {
            let _settled = self.pending.remove(index);
        }
        self.write_correction(take, correction, when);
        Some(take)
    }

    fn expire(&mut self, now: Duration) {
        self.pending.retain(|pending| {
            now.checked_sub(pending.said_at)
                .is_some_and(|since| since <= Self::WINDOW)
        });
    }

    fn write_correction(&mut self, take: u64, correction: Correction, when: Stamp) {
        self.write(when, Record::Correction { take, correction });
    }

    fn write(&mut self, when: Stamp, record: Record) {
        let line = Line {
            time_unix_ms: when.unix_ms,
            record,
        };
        let result = serde_json::to_string(&line)
            .map_err(io::Error::other)
            .and_then(|text| self.sink.append(&text));
        match result {
            Ok(()) => self.failing = false,
            Err(error) => {
                if !self.failing {
                    self.failing = true;
                    tracing::warn!(%error, "speech take log not written");
                }
            }
        }
    }
}

fn fits(correction: &Correction, outcome: &Outcome) -> bool {
    match correction {
        Correction::OskCharacterEdit { .. } | Correction::OskWordEdit { .. } => *outcome == Outcome::Typed,
        Correction::PadVerb { verb } => matches!(outcome, Outcome::Verb { verb: said } if said != verb),
        Correction::Repeated | Correction::Undone | Correction::Cancelled | Correction::Reopened => true,
    }
}

#[must_use]
pub fn normalized(transcript: &str) -> String {
    transcript
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|character| character.is_alphanumeric() || *character == '\'')
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[must_use]
pub fn enabled(switch: &crate::display_mode_store::Store) -> bool {
    matches!(switch.read(), Ok(Some(value)) if value == "on")
}

pub const DEFAULT_RETENTION_DAYS: u32 = 7;

#[must_use]
pub fn retention_days(setting: &crate::display_mode_store::Store) -> u32 {
    match setting.read() {
        Ok(Some(value)) => value.parse().unwrap_or(DEFAULT_RETENTION_DAYS),
        _ => DEFAULT_RETENTION_DAYS,
    }
}

/// # Errors
/// Neither the config directory nor home is available.
pub fn retention_from_env() -> io::Result<crate::display_mode_store::Store> {
    Ok(crate::display_mode_store::Store::new(
        crate::display_mode_store::config_root()?.join("tehuti/modality-log-retention-days"),
    ))
}

/// # Errors
/// Neither the state directory nor home is available.
pub fn default_path() -> io::Result<PathBuf> {
    crate::modality_log::default_path().map(|path| path.with_file_name("speech.jsonl"))
}

const MS_PER_DAY: u64 = 86_400_000;

/// # Errors
/// A file exists but could not be read or replaced.
pub fn prune(path: &std::path::Path, days: u32, now_unix_ms: u64) -> io::Result<u64> {
    let cutoff = now_unix_ms.saturating_sub(u64::from(days).saturating_mul(MS_PER_DAY));
    let mut next_take = 1_u64;
    for file in [crate::modality_log::FileSink::rotated(path), path.to_path_buf()] {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let mut kept = String::with_capacity(text.len());
        let mut dropped = false;
        for raw in text.lines() {
            let Ok(line) = serde_json::from_str::<Line>(raw) else {
                kept.push_str(raw);
                kept.push('\n');
                continue;
            };
            if let Record::Take { take, .. } = &line.record {
                next_take = next_take.max(take.saturating_add(1));
            }
            if line.time_unix_ms >= cutoff {
                kept.push_str(raw);
                kept.push('\n');
            } else {
                dropped = true;
            }
        }
        if dropped {
            let mut temporary = file.clone().into_os_string();
            temporary.push(".tmp");
            let temporary = PathBuf::from(temporary);
            write_private(&temporary, kept.as_bytes())?;
            std::fs::rename(&temporary, &file)?;
        }
    }
    Ok(next_take)
}

fn write_private(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    use std::{
        io::Write as _,
        os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    };
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(crate::modality_log::FileSink::PRIVATE_MODE)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(
        crate::modality_log::FileSink::PRIVATE_MODE,
    ))?;
    file.write_all(bytes)
}

pub type SessionTakeLog = TakeLog<crate::modality_log::FileSink>;
