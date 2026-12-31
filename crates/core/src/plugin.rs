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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    Took {
        plugin: usize,
    },
    Fell {
        actions: Vec<Action>,
        launcher: Option<crate::unit_verbs::LauncherRequest>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ended {
    pub(crate) transcript: crate::dispatch::transcript::Held,
    pub(crate) ending: Ending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fallback {
    Mappings(Vec<crate::Mapping>),
    Launcher(crate::unit_verbs::LauncherRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pending {
    pub(crate) transcript: crate::dispatch::transcript::Held,
    key: RequestKey,
    remaining: Duration,
    fallback: Fallback,
    permissions: Vec<Permission>,
    speech: bool,
    bar_generation: u64,
}

impl Pending {
    pub(crate) fn holds(&self, key: &RequestKey) -> bool {
        self.key == *key
    }
}

impl Fallback {
    fn for_event(state: &State, event: &Event) -> Self {
        crate::dispatch::unmapped_new_request(state, event)
            .map_or_else(|| Self::Mappings(crate::unclaimed(state, event)), Self::Launcher)
    }
}

fn fall(state: &mut State, pending: Pending) -> Vec<Action> {
    let (mappings, launcher) = match pending.fallback {
        Fallback::Mappings(mappings) => (mappings, None),
        Fallback::Launcher(request) => (Vec::new(), Some(request)),
    };
    let actions = crate::dispatch_mappings(mappings, &mut state.confirmation);
    let actions = state.track_actions(pending.speech, actions);
    if pending.speech && pending.bar_generation == state.bar.generation {
        state.bar.resolve(&actions);
    }
    state.ended.push(Ended {
        transcript: pending.transcript,
        ending: Ending::Fell {
            actions: actions.clone(),
            launcher,
        },
    });
    actions
}

fn fall_where(state: &mut State, ends: impl Fn(&Pending) -> bool) -> Vec<Action> {
    let (ended, kept) = core::mem::take(&mut state.pending).into_iter().partition(ends);
    state.pending = kept;
    let ended: Vec<Pending> = ended;
    ended
        .into_iter()
        .flat_map(|pending| fall(state, pending))
        .collect()
}

pub(crate) fn cancel_confirmations(state: &mut State) {
    state.confirmation = None;
    for pending in &mut state.pending {
        if let Fallback::Mappings(mappings) = &mut pending.fallback {
            mappings.retain(|mapping| !matches!(mapping, crate::Mapping::Ask(_)));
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
            if state.pending.iter().any(|pending| pending.key == key) {
                return (state, Vec::new(), None);
            }
            let remaining = if matches!(event, Event::Speech { .. }) {
                SPEECH_BUDGET
            } else {
                BUTTON_BUDGET
            };
            let request = Pending {
                transcript: crate::dispatch::transcript::Held::default(),
                key,
                remaining,
                fallback: Fallback::for_event(&state, &event),
                permissions,
                speech: matches!(event, Event::Speech { .. }),
                bar_generation: state.bar.generation,
            };
            let waiting = state
                .pending
                .iter()
                .filter(|pending| pending.key.plugin == key.plugin)
                .count();
            if waiting >= 256 {
                let actions = fall(&mut state, request);
                return (state, actions, None);
            }
            state.pending.push(request);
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
    fall_where(state, |pending| pending.key.plugin == plugin)
}

pub(crate) fn expire(state: &mut State, elapsed: Duration) -> Vec<Action> {
    for pending in &mut state.pending {
        pending.remaining = pending.remaining.saturating_sub(elapsed);
    }
    fall_where(state, |pending| pending.remaining.is_zero())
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
    let pending = state.pending.remove(index);
    match result.and_then(|actions| validate_actions(actions, &pending.permissions)) {
        Ok(actions) if !actions.is_empty() => {
            if pending.speech && pending.bar_generation == state.bar.generation {
                state.bar.resolve(&actions);
            }
            state.ended.push(Ended {
                transcript: pending.transcript,
                ending: Ending::Took { plugin: key.plugin },
            });
            (state, actions, None)
        }
        Ok(_) => {
            let actions = fall(&mut state, pending);
            (state, actions, None)
        }
        Err(reason) => {
            let actions = fall(&mut state, pending);
            (state, actions, Some(Rejection { key, reason }))
        }
    }
}
