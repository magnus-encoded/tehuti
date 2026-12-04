//! Local speech takes and their correction window.
use super::{Line, Record};
use core::fmt::Write as _;
use std::collections::BTreeMap;

pub const WINDOW_MS: u64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolver {
    Phrase,
    Ranker,
    Frontier,
    Text,
    Plugin,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionKind {
    Repeated,
    Cancel,
    Undo,
    #[serde(alias = "osk_edit")]
    OskCharacterEdit,
    OskWordEdit,
    CloseReopen,
    PadAction,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Correction {
    pub kind: CorrectionKind,
    pub followed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Take {
    #[serde(rename = "at")]
    pub time_unix_ms: u64,
    pub app: Option<String>,
    pub target: Option<String>,
    pub context: Option<String>,
    pub pad_layer: String,
    pub locale: String,
    pub transcript: String,
    pub resolved_by: Resolver,
    pub offered: Vec<(String, Option<u16>)>,
    #[serde(default)]
    pub ranked: Vec<(String, Option<u16>)>,
    #[serde(default)]
    pub held_buttons: Vec<tehuti_protocol::ButtonName>,
    #[serde(default)]
    pub hints: Vec<String>,
    #[serde(default)]
    pub verbs: Vec<tehuti_protocol::Verb>,
    pub chosen: Option<String>,
    pub outcome: String,
    pub backend: String,
    pub decode_ms: Option<u64>,
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub correction: Option<Correction>,
    #[serde(default)]
    pub confirmed: bool,
}

/// Completed takes only. A recent window is never counted as success.
#[must_use]
pub fn takes(lines: &[Line], since: Option<u64>) -> Vec<Take> {
    let mut takes: BTreeMap<(u64, u64), Take> = BTreeMap::new();
    let mut session = 0_u64;
    for line in lines {
        match &line.record {
            Record::Take { take_id, take } => {
                let _previous = takes.insert((session, *take_id), take.as_ref().clone());
            }
            Record::Correction { take_id, correction } => {
                if let Some(take) = takes.get_mut(&(session, *take_id)) {
                    take.correction = Some(correction.clone());
                }
            }
            Record::Confirmation { take_id } => {
                if let Some(take) = takes.get_mut(&(session, *take_id)) {
                    take.confirmed = true;
                }
            }
            Record::SessionStart => session = session.saturating_add(1),
            Record::TakeSkipped { .. }
            | Record::SessionEnd
            | Record::Input { .. }
            | Record::Speech { .. }
            | Record::Fallback { .. }
            | Record::SurfaceOpened { .. } => {}
        }
    }
    takes
        .into_values()
        .filter(|take| {
            since.is_none_or(|since| take.time_unix_ms >= since)
                && (take.correction.is_some() || take.confirmed)
        })
        .collect()
}

fn rate(takes: &[&Take]) -> String {
    let good = takes.iter().filter(|take| take.correction.is_none()).count();
    format!("{good}/{} first_try_ok", takes.len())
}

/// First-try counts, decode percentiles and the twenty most frequent misses.
#[must_use]
pub fn render(takes: &[Take]) -> String {
    let mut text = format!("Overall: {}\n", rate(&takes.iter().collect::<Vec<_>>()));
    let mut apps: BTreeMap<&str, Vec<&Take>> = BTreeMap::new();
    let mut resolvers: BTreeMap<String, Vec<&Take>> = BTreeMap::new();
    let mut decode: Vec<u64> = takes.iter().filter_map(|take| take.decode_ms).collect();
    decode.sort_unstable();
    for take in takes {
        apps.entry(take.app.as_deref().unwrap_or("(desktop)"))
            .or_default()
            .push(take);
        resolvers
            .entry(format!("{:?}", take.resolved_by).to_lowercase())
            .or_default()
            .push(take);
    }
    for (app, group) in apps {
        let _row = writeln!(text, "App {app}: {}", rate(&group));
    }
    for (resolver, group) in resolvers {
        let _row = writeln!(text, "Resolver {resolver}: {}", rate(&group));
    }
    let percentile = |percent: usize| {
        decode
            .get(
                decode
                    .len()
                    .saturating_mul(percent)
                    .div_ceil(100)
                    .saturating_sub(1),
            )
            .copied()
    };
    let _decode = writeln!(
        text,
        "Decode ms p50: {:?}, p95: {:?}",
        percentile(50),
        percentile(95)
    );
    text.push_str(&render_misses(takes));
    text
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Miss<'a> {
    context: &'a str,
    transcript: &'a str,
    ran: Option<&'a str>,
    followed: Option<&'a str>,
}

fn render_misses(takes: &[Take]) -> String {
    let mut text = String::new();
    let mut misses: BTreeMap<Miss<'_>, usize> = BTreeMap::new();
    for take in takes {
        if let Some(correction) = &take.correction {
            let count = misses
                .entry(Miss {
                    context: take.context.as_deref().unwrap_or("(desktop)"),
                    transcript: &take.transcript,
                    ran: take.chosen.as_deref(),
                    followed: correction.followed.as_deref(),
                })
                .or_default();
            *count = count.saturating_add(1);
        }
    }
    let mut misses: Vec<_> = misses.into_iter().collect();
    misses.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
    let mut contexts: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for (
        Miss {
            context,
            transcript,
            ran,
            followed,
        },
        count,
    ) in misses
    {
        contexts
            .entry(context)
            .or_default()
            .push((transcript, ran, followed, count));
    }
    for (context, group) in contexts {
        let _heading = writeln!(text, "Context {context}:");
        for (transcript, ran, followed, count) in group.into_iter().take(20) {
            let _row = writeln!(text, "{count} {transcript:?}: ran {ran:?}; followed {followed:?}");
        }
    }
    text
}

/// Completed gold cases retain unknown correction labels as null.
/// # Errors
/// A case could not be serialized.
pub fn export(takes: &[Take]) -> Result<String, serde_json::Error> {
    let mut text = String::new();
    for take in takes
        .iter()
        .filter(|take| take.confirmed || take.correction.is_some())
    {
        let expected = take
            .correction
            .as_ref()
            .map_or(take.chosen.as_deref(), |correction| {
                correction.followed.as_deref()
            });
        let case = serde_json::json!({
            "app": take.app, "transcript": take.transcript, "expected_action": expected,
            "source": "real", "difficulty": if expected.is_some() { "paraphrase" } else { "none" }
        });
        text.push_str(&serde_json::to_string(&case)?);
        text.push('\n');
    }
    Ok(text)
}

/// Runs a local report or export without starting the compositor.
/// # Errors
/// Arguments, date, log reads or JSON serialization failed.
pub fn command(
    path: &std::path::Path,
    arguments: &[std::ffi::OsString],
    export_cases: bool,
) -> Result<String, Box<dyn core::error::Error>> {
    let since = match arguments {
        [] => None,
        [option, date] if option == "--since" && !export_cases => {
            let date =
                chrono::NaiveDate::parse_from_str(date.to_str().ok_or("date is not UTF-8")?, "%Y-%m-%d")?;
            let timestamp = date
                .and_hms_opt(0, 0, 0)
                .ok_or("invalid date")?
                .and_utc()
                .timestamp_millis();
            Some(u64::try_from(timestamp)?)
        }
        _ => return Err("usage: tehuti --speech-report [--since DATE] | --intent-export".into()),
    };
    let (lines, _) = super::report::parse(&super::report::read_log(path)?);
    let takes = takes(&lines, since);
    if export_cases {
        Ok(export(&takes)?)
    } else {
        Ok(render(&takes))
    }
}
