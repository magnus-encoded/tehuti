//! Deterministic plugin decisions and their fallback deadlines.

use core::time::Duration;
use tehuti_protocol::{Action, Event, Permission};

use crate::{AppIdentity, State};

#[must_use]
pub fn matches_app(manifest: &tehuti_protocol::Manifest, app_id: Option<&str>) -> bool {
    app_id.is_some_and(|name| AppIdentity::new(name).find_in(&manifest.app_ids).is_some())
}

pub const BUTTON_BUDGET: Duration = Duration::from_millis(100);
pub const BUTTON_LATENCY_BUDGET: Duration = Duration::from_millis(250);
pub const SPEECH_BUDGET: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestKey {
    pub plugin: usize,
    pub request_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Request {
        key: RequestKey,
        event: Event,
        permissions: Vec<Permission>,
    },
    Reply {
        key: RequestKey,
        result: Result<Vec<Action>, String>,
    },
    /// The plugin completed the request itself: nothing runs and no fallback shows.
    Handled {
        key: RequestKey,
    },
    Exited {
        plugin: usize,
    },
    Tick {
        elapsed: Duration,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub key: RequestKey,
    pub reason: String,
}

/// How a pending plugin request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The plugin answered with actions or completed the request itself.
    Took { plugin: usize },
    /// The plugin declined, failed, timed out or exited; the context's fallback ran.
    Fell { actions: Vec<Action> },
}

/// A request's end with the transcript it settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ended {
    pub(crate) transcript: crate::dispatch::transcript::Held,
    pub(crate) ending: Ending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pending {
    pub(crate) transcript: crate::dispatch::transcript::Held,
    key: RequestKey,
    remaining: Duration,
    fallback: Option<crate::Mapping>,
    permissions: Vec<Permission>,
    speech: bool,
    bar_generation: u64,
}

impl Pending {
    pub(crate) fn holds(&self, key: &RequestKey) -> bool {
        self.key == *key
    }
}

fn run_fallback(
    mapping: Option<crate::Mapping>,
    confirmation: &mut Option<crate::Confirmation>,
) -> Vec<Action> {
    mapping
        .and_then(|mapping| mapping.dispatch(confirmation))
        .into_iter()
        .collect()
}

pub(crate) fn cancel_confirmations(state: &mut State) {
    state.confirmation = None;
    for pending in &mut state.pending {
        if matches!(pending.fallback, Some(crate::Mapping::Ask(_))) {
            pending.fallback = None;
        }
    }
}

/// Advances plugin routing using only supplied inputs.
#[must_use]
pub fn step(mut state: State, input: Input) -> (State, Vec<Action>, Option<Rejection>) {
    match input {
        Input::Request {
            key,
            event,
            permissions,
        } => {
            let fallback = crate::active_context(&state, &event);
            if state.pending.iter().any(|pending| pending.key == key) {
                return (state, Vec::new(), None);
            }
            if state
                .pending
                .iter()
                .filter(|pending| pending.key.plugin == key.plugin)
                .count()
                >= 256
            {
                let fallback = run_fallback(fallback, &mut state.confirmation);
                if matches!(event, Event::Speech { .. }) {
                    state.bar.resolve(&fallback);
                }
                return (state, fallback, None);
            }
            let remaining = if matches!(event, Event::Speech { .. }) {
                SPEECH_BUDGET
            } else {
                BUTTON_BUDGET
            };
            state.pending.push(Pending {
                transcript: crate::dispatch::transcript::Held::default(),
                key,
                remaining,
                fallback,
                permissions,
                speech: matches!(event, Event::Speech { .. }),
                bar_generation: state.bar.generation,
            });
            (state, Vec::new(), None)
        }
        Input::Reply { key, result } => reply(state, key, result),
        Input::Handled { key } => handled(state, key),
        Input::Exited { plugin } => {
            let actions = exit(&mut state, plugin);
            (state, actions, None)
        }
        Input::Tick { elapsed } => {
            let actions = expire(&mut state, elapsed);
            (state, actions, None)
        }
    }
}

/// The one reducer for a plugin's exit: its pending requests fall back and its claims on the state
/// (invoke words) clear together, so no exit path can leave one behind.
fn exit(state: &mut State, plugin: usize) -> Vec<Action> {
    state.plugin_invoke_words.retain(|(owner, _)| *owner != plugin);
    let mut actions = Vec::new();
    state.pending.retain_mut(|pending| {
        if pending.key.plugin == plugin {
            let fallback = run_fallback(pending.fallback.take(), &mut state.confirmation);
            if pending.speech && pending.bar_generation == state.bar.generation {
                state.bar.resolve(&fallback);
            }
            state.ended.push(Ended {
                transcript: core::mem::take(&mut pending.transcript),
                ending: Ending::Fell {
                    actions: fallback.clone(),
                },
            });
            actions.extend(fallback);
            false
        } else {
            true
        }
    });
    actions
}

pub(crate) fn expire(state: &mut State, elapsed: Duration) -> Vec<Action> {
    let mut actions = Vec::new();
    state.pending.retain_mut(|pending| {
        pending.remaining = pending.remaining.saturating_sub(elapsed);
        if pending.remaining.is_zero() {
            let fallback = run_fallback(pending.fallback.take(), &mut state.confirmation);
            if pending.speech && pending.bar_generation == state.bar.generation {
                state.bar.resolve(&fallback);
            }
            state.ended.push(Ended {
                transcript: core::mem::take(&mut pending.transcript),
                ending: Ending::Fell {
                    actions: fallback.clone(),
                },
            });
            actions.extend(fallback);
            false
        } else {
            true
        }
    });
    actions
}

/// Checks the whole batch before any action can be applied.
///
/// # Errors
/// An action is reserved for the core or lacks its manifest permission.
pub fn validate_actions(actions: Vec<Action>, permissions: &[Permission]) -> Result<Vec<Action>, String> {
    for (index, action) in actions.iter().enumerate() {
        let (name, permission) = match action {
            Action::Key { .. } => ("key", Some(Permission::Key)),
            Action::KeyDown { .. } => ("key_down", None),
            Action::KeyUp { .. } => ("key_up", None),
            Action::Text { .. } => ("text", Some(Permission::Text)),
            Action::Quit => ("quit", Some(Permission::Quit)),
            Action::SecretRequest { .. } => ("secret_request", None),
            Action::Launch { .. } => ("launch", None),
            Action::Close => ("close", None),
            Action::Restart => ("restart", None),
            Action::Notice { .. } => ("notice", None),
            Action::Layout { .. } => ("layout", None),
            Action::ToggleTicker => ("toggle_ticker", None),
            Action::UndoDictation => ("undo_dictation", None),
            Action::CycleInfo => ("cycle_info", None),
            Action::Sequence { .. } => ("sequence", None),
        };
        match permission {
            Some(permission) if permissions.contains(&permission) => {}
            Some(_) => return Err(format!("action {index} ({name}): missing {name} permission")),
            None => return Err(format!("action {index} ({name}): reserved for the core")),
        }
    }
    Ok(actions)
}

fn handled(mut state: State, key: RequestKey) -> (State, Vec<Action>, Option<Rejection>) {
    let Some(index) = state.pending.iter().position(|pending| pending.key == key) else {
        return (state, Vec::new(), None);
    };
    let mut pending = state.pending.remove(index);
    if pending.speech && pending.bar_generation == state.bar.generation {
        state.bar.resolve(&[]);
    }
    state.ended.push(Ended {
        transcript: core::mem::take(&mut pending.transcript),
        ending: Ending::Took { plugin: key.plugin },
    });
    (state, Vec::new(), None)
}

fn reply(
    mut state: State,
    key: RequestKey,
    result: Result<Vec<Action>, String>,
) -> (State, Vec<Action>, Option<Rejection>) {
    let Some(index) = state.pending.iter().position(|pending| pending.key == key) else {
        return (state, Vec::new(), None);
    };
    let mut pending = state.pending.remove(index);
    let transcript = core::mem::take(&mut pending.transcript);
    let (mut next, actions, rejection, took) =
        match result.and_then(|actions| validate_actions(actions, &pending.permissions)) {
            Ok(actions) if !actions.is_empty() => (state, actions, None, true),
            Ok(_) => {
                let fallback = run_fallback(pending.fallback, &mut state.confirmation);
                (state, fallback, None, false)
            }
            Err(reason) => {
                let fallback = run_fallback(pending.fallback, &mut state.confirmation);
                (state, fallback, Some(Rejection { key, reason }), false)
            }
        };
    if pending.speech && pending.bar_generation == next.bar.generation {
        next.bar.resolve(&actions);
    }
    next.ended.push(Ended {
        transcript,
        ending: if took {
            Ending::Took { plugin: key.plugin }
        } else {
            Ending::Fell {
                actions: actions.clone(),
            }
        },
    });
    (next, actions, rejection)
}
