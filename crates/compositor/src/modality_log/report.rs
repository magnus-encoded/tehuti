//! The keyboard report: reads the modality log and ranks the situations that still needed the keyboard.

use super::{KeyClass, Line, Modality, Record, SpeechOutcome, Surface};
use core::fmt::Write as _;
use std::collections::BTreeMap;

/// Keyboard presses of one class in one app closer together than this count as one occurrence.
pub const BURST_GAP_MS: u64 = 2_000;

/// One app and key class where the keyboard was used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Situation {
    pub app_id: Option<String>,
    pub key_class: KeyClass,
    /// Bursts of presses: what a person would call one use of the keyboard.
    pub occurrences: u64,
    pub presses: u64,
    /// Fallbacks: presses that came soon after an unmatched transcript.
    pub after_unmatched_speech: u64,
}

/// Wall time of the first and last parsed record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoveredSpan {
    pub first_unix_ms: u64,
    pub last_unix_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Ranked: most occurrences first, then most fallbacks.
    pub situations: Vec<Situation>,
    pub inputs: BTreeMap<Modality, u64>,
    pub speech: BTreeMap<SpeechOutcome, u64>,
    pub surfaces: BTreeMap<(Surface, Modality), u64>,
    pub sessions: u64,
    /// A session without an end record runs to its last record.
    pub session_ms: u64,
    pub covered: Option<CoveredSpan>,
    pub records: u64,
    /// Lines that did not parse, such as a line cut off by a crash.
    pub skipped: u64,
}

/// Parses log text, skipping lines that do not parse.
#[must_use]
pub fn parse(text: &str) -> (Vec<Line>, u64) {
    let mut skipped = 0_u64;
    let lines = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            serde_json::from_str::<Line>(line)
                .inspect_err(|_| skipped = skipped.saturating_add(1))
                .ok()
        })
        .collect();
    (lines, skipped)
}

type Key = (Option<String>, KeyClass);

#[derive(Default)]
struct Tally {
    occurrences: u64,
    presses: u64,
    fallbacks: u64,
}

/// Counts the lines, in file order, into a ranked report.
#[must_use]
pub fn build(lines: &[Line], skipped: u64) -> Report {
    let mut report = Report {
        skipped,
        ..Report::default()
    };
    let mut tallies: BTreeMap<Key, Tally> = BTreeMap::new();
    let mut last_press: Option<(Key, u64)> = None;
    let mut clock = SessionTimeTally::default();
    for line in lines {
        report.records = report.records.saturating_add(1);
        clock.observe(line);
        match &line.record {
            Record::SessionStart
            | Record::SessionEnd
            | Record::GuideChord { .. }
            | Record::LevelChanged { .. } => {}
            Record::Input {
                modality,
                app_id,
                key_class,
            } => {
                bump(report.inputs.entry(*modality).or_default());
                if let (Modality::Keyboard, Some(class)) = (modality, key_class) {
                    let key = (app_id.clone(), *class);
                    let continues = last_press.as_ref().is_some_and(|(last, when)| {
                        *last == key && line.time_unix_ms.saturating_sub(*when) <= BURST_GAP_MS
                    });
                    let tally = tallies.entry(key.clone()).or_default();
                    bump(&mut tally.presses);
                    if !continues {
                        bump(&mut tally.occurrences);
                    }
                    last_press = Some((key, line.time_unix_ms));
                }
            }
            Record::Speech { outcome, .. } => bump(report.speech.entry(*outcome).or_default()),
            Record::Fallback {
                app_id, key_class, ..
            } => bump(&mut tallies.entry((app_id.clone(), *key_class)).or_default().fallbacks),
            Record::SurfaceOpened {
                surface, modality, ..
            } => bump(report.surfaces.entry((*surface, *modality)).or_default()),
        }
    }
    clock.finish(&mut report);
    report.situations = ranked_situations(tallies);
    report
}

fn ranked_situations(tallies: BTreeMap<Key, Tally>) -> Vec<Situation> {
    let mut situations: Vec<_> = tallies
        .into_iter()
        .map(|((app_id, key_class), tally)| Situation {
            app_id,
            key_class,
            occurrences: tally.occurrences,
            presses: tally.presses,
            after_unmatched_speech: tally.fallbacks,
        })
        .collect();
    situations.sort_by(|left, right| {
        right
            .occurrences
            .cmp(&left.occurrences)
            .then(right.after_unmatched_speech.cmp(&left.after_unmatched_speech))
            .then_with(|| left.app_id.cmp(&right.app_id))
            .then(left.key_class.cmp(&right.key_class))
    });
    situations
}

#[derive(Default)]
struct SessionTimeTally {
    sessions: u64,
    covered: Option<CoveredSpan>,
    open_session_start_unix_ms: Option<u64>,
    session_ms: u64,
}

impl SessionTimeTally {
    fn observe(&mut self, line: &Line) {
        let now = line.time_unix_ms;
        if matches!(line.record, Record::SessionStart) {
            self.close_open_session_at_last_record();
            self.sessions = self.sessions.saturating_add(1);
            self.open_session_start_unix_ms = Some(now);
        }
        self.covered = Some(CoveredSpan {
            first_unix_ms: self.covered.map_or(now, |span| span.first_unix_ms),
            last_unix_ms: now,
        });
        if matches!(line.record, Record::SessionEnd) {
            self.close_open_session_at_last_record();
        }
    }

    const fn close_open_session_at_last_record(&mut self) {
        if let (Some(start), Some(span)) = (self.open_session_start_unix_ms.take(), self.covered) {
            self.session_ms = self
                .session_ms
                .saturating_add(span.last_unix_ms.saturating_sub(start));
        }
    }

    const fn finish(mut self, report: &mut Report) {
        self.close_open_session_at_last_record();
        report.sessions = self.sessions;
        report.session_ms = self.session_ms;
        report.covered = self.covered;
    }
}

const fn bump(count: &mut u64) {
    *count = count.saturating_add(1);
}

const fn app_name(app_id: Option<&str>) -> &str {
    match app_id {
        Some(name) => name,
        None => "(desktop)",
    }
}

/// The report as text, with at most `top` situations.
#[must_use]
pub fn render(report: &Report, top: usize) -> String {
    let mut text = String::new();
    let _sessions = writeln!(
        text,
        "Top keyboard-requiring situations ({} sessions, {} records, {} skipped)",
        report.sessions, report.records, report.skipped
    );
    let _covers = writeln!(text, "{}", coverage_line(report));
    let _header = writeln!(
        text,
        "{:>4}  {:<24} {:<12} {:>6} {:>8} {:>8} {:>16}",
        "rank", "app", "kind", "times", "per hour", "presses", "after failed say"
    );
    for (rank, situation) in report.situations.iter().take(top).enumerate() {
        let _row = writeln!(
            text,
            "{:>4}  {:<24} {:<12} {:>6} {:>8} {:>8} {:>16}",
            rank.saturating_add(1),
            app_name(situation.app_id.as_deref()),
            situation.key_class.as_str(),
            situation.occurrences,
            occurrences_per_session_hour(situation.occurrences, report.session_ms),
            situation.presses,
            situation.after_unmatched_speech
        );
    }
    if report.situations.is_empty() {
        let _none = writeln!(text, "      no keyboard use recorded");
    }
    let inputs: Vec<String> = report
        .inputs
        .iter()
        .map(|(modality, count)| format!("{} {count}", modality.as_str()))
        .collect();
    let _inputs = writeln!(text, "Inputs: {}", or_none(&inputs));
    let speech: Vec<String> = report
        .speech
        .iter()
        .map(|(outcome, count)| format!("{} {count}", outcome_name(*outcome)))
        .collect();
    let _speech = writeln!(text, "Speech: {}", or_none(&speech));
    let surfaces: Vec<String> = report
        .surfaces
        .iter()
        .map(|((surface, modality), count)| format!("{} by {} {count}", surface.as_str(), modality.as_str()))
        .collect();
    let _surfaces = writeln!(text, "Opened: {}", or_none(&surfaces));
    text
}

const MS_PER_HOUR: u64 = 3_600_000;

fn coverage_line(report: &Report) -> String {
    let Some(span) = report.covered else {
        return "Covers: no records".to_owned();
    };
    format!(
        "Covers: {} to {} (UTC), {} h in sessions",
        utc_date(span.first_unix_ms),
        utc_date(span.last_unix_ms),
        ratio_to_one_decimal(report.session_ms, MS_PER_HOUR)
    )
}

fn utc_date(unix_ms: u64) -> String {
    i64::try_from(unix_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(|| "?".to_owned(), |time| time.format("%Y-%m-%d").to_string())
}

/// `-` when the log holds no session time.
fn occurrences_per_session_hour(occurrences: u64, session_ms: u64) -> String {
    if session_ms == 0 {
        return "-".to_owned();
    }
    ratio_to_one_decimal(occurrences.saturating_mul(MS_PER_HOUR), session_ms)
}

/// Integer arithmetic, rounding half up.
fn ratio_to_one_decimal(numerator: u64, denominator: u64) -> String {
    let tenths = u128::from(numerator)
        .saturating_mul(10)
        .saturating_add(u128::from(denominator) / 2)
        .checked_div(u128::from(denominator))
        .unwrap_or(0);
    format!("{}.{}", tenths / 10, tenths % 10)
}

fn or_none(parts: &[String]) -> String {
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(", ")
    }
}

const fn outcome_name(outcome: SpeechOutcome) -> &'static str {
    match outcome {
        SpeechOutcome::Matched => "matched",
        SpeechOutcome::Unmatched => "unmatched",
        SpeechOutcome::Dictated => "dictated",
    }
}

/// Reads the rotated file and then the current one, oldest first; a missing file reads as empty.
///
/// # Errors
/// A file exists but could not be read.
pub fn read_log(path: &std::path::Path) -> std::io::Result<String> {
    let mut text = String::new();
    for file in [super::FileSink::rotated(path), path.to_path_buf()] {
        match std::fs::read_to_string(&file) {
            Ok(part) => text.push_str(&part),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(text)
}
