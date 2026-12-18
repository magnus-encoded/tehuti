use super::{Line, Outcome, Record};
use core::fmt::Write as _;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedTake {
    pub take: u64,
    pub time_unix_ms: u64,
    pub transcript: Option<String>,
    pub outcome: Outcome,
    pub corrections: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextGroup {
    pub app_id: Option<String>,
    pub context: Option<String>,
    pub takes: u64,
    pub corrected_takes: u64,
    pub ranked: Vec<RankedTake>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub groups: Vec<ContextGroup>,
    pub takes: u64,
    pub skipped: u64,
}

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

type GroupKey = (Option<String>, Option<String>);

#[must_use]
pub fn build(lines: &[Line], skipped: u64) -> Report {
    let mut report = Report {
        skipped,
        ..Report::default()
    };
    let mut takes: BTreeMap<u64, (GroupKey, RankedTake)> = BTreeMap::new();
    for line in lines {
        match &line.record {
            Record::Take {
                take,
                context,
                outcome,
                transcript,
                ..
            } => {
                report.takes = report.takes.saturating_add(1);
                let _replaced = takes.insert(
                    *take,
                    (
                        (context.app_id.clone(), context.context.clone()),
                        RankedTake {
                            take: *take,
                            time_unix_ms: line.time_unix_ms,
                            transcript: transcript.clone(),
                            outcome: outcome.clone(),
                            corrections: 0,
                        },
                    ),
                );
            }
            Record::Correction { take, .. } => match takes.get_mut(take) {
                Some((_, ranked)) => ranked.corrections = ranked.corrections.saturating_add(1),
                None => report.skipped = report.skipped.saturating_add(1),
            },
        }
    }
    report.groups = ranked_groups(takes);
    report
}

fn ranked_groups(takes: BTreeMap<u64, (GroupKey, RankedTake)>) -> Vec<ContextGroup> {
    let mut groups: BTreeMap<GroupKey, ContextGroup> = BTreeMap::new();
    for ((app_id, context), ranked) in takes.into_values() {
        let group = groups
            .entry((app_id.clone(), context.clone()))
            .or_insert_with(|| ContextGroup {
                app_id,
                context,
                takes: 0,
                corrected_takes: 0,
                ranked: Vec::new(),
            });
        group.takes = group.takes.saturating_add(1);
        if ranked.corrections > 0 {
            group.corrected_takes = group.corrected_takes.saturating_add(1);
            group.ranked.push(ranked);
        }
    }
    let mut groups: Vec<ContextGroup> = groups.into_values().collect();
    for group in &mut groups {
        group.ranked.sort_by(|left, right| {
            right
                .corrections
                .cmp(&left.corrections)
                .then(right.time_unix_ms.cmp(&left.time_unix_ms))
                .then(right.take.cmp(&left.take))
        });
    }
    groups.sort_by(|left, right| {
        let corrections =
            |group: &ContextGroup| group.ranked.iter().map(|take| take.corrections).sum::<u64>();
        corrections(right)
            .cmp(&corrections(left))
            .then_with(|| left.app_id.cmp(&right.app_id))
            .then_with(|| left.context.cmp(&right.context))
    });
    groups
}

fn outcome_name(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Verb { verb } => format!("verb {verb}"),
        Outcome::Plugin { plugin } => format!("plugin {plugin}"),
        Outcome::Typed => "typed".to_owned(),
        Outcome::Failed => "failed".to_owned(),
        Outcome::Dropped => "dropped".to_owned(),
    }
}

#[must_use]
pub fn render(report: &Report, top: usize) -> String {
    let mut text = String::new();
    let _header = writeln!(
        text,
        "Most corrected speech takes by context ({} takes, {} skipped)",
        report.takes, report.skipped
    );
    for group in &report.groups {
        let _group = writeln!(
            text,
            "{} / {}: {} of {} takes corrected",
            group.app_id.as_deref().unwrap_or("(desktop)"),
            group.context.as_deref().unwrap_or("(no context)"),
            group.corrected_takes,
            group.takes
        );
        for (rank, take) in group.ranked.iter().take(top).enumerate() {
            let _row = writeln!(
                text,
                "{:>4}  {:>3} corrections  {:<16} {}",
                rank.saturating_add(1),
                take.corrections,
                outcome_name(&take.outcome),
                take.transcript.as_deref().unwrap_or("(not stored)")
            );
        }
    }
    if report.groups.is_empty() {
        let _none = writeln!(text, "      no speech takes recorded");
    }
    text
}
