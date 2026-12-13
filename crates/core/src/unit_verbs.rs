//! Reserved speech prefixes owned by core.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationKind {
    Application,
    Creation,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherRequest {
    pub kind: DestinationKind,
    pub query: String,
}

/// A canonical settings destination, independent of spoken aliases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsRoute {
    Microphone,
    CurrentContext { app_id: Option<String> },
}

#[derive(Clone, Copy)]
enum RouteId {
    Microphone,
    CurrentContext,
}

struct SettingsAliases {
    verb: &'static str,
    targets: &'static [(&'static str, RouteId)],
}

const SETTINGS_ALIASES: &[(&str, SettingsAliases)] = &[
    (
        "en",
        SettingsAliases {
            verb: "configure",
            targets: &[
                ("microphone", RouteId::Microphone),
                ("", RouteId::CurrentContext),
                ("this app", RouteId::CurrentContext),
                ("context", RouteId::CurrentContext),
            ],
        },
    ),
    (
        "nb",
        SettingsAliases {
            verb: "konfigurer",
            targets: &[
                ("mikrofon", RouteId::Microphone),
                ("", RouteId::CurrentContext),
                ("denne appen", RouteId::CurrentContext),
                ("kontekst", RouteId::CurrentContext),
            ],
        },
    ),
];

fn settings_alias(phrase: &str) -> Option<(&'static str, RouteId)> {
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    SETTINGS_ALIASES.iter().find_map(|(_, aliases)| {
        let target = if normalized == aliases.verb {
            ""
        } else {
            normalized.strip_prefix(aliases.verb)?.strip_prefix(' ')?
        };
        aliases
            .targets
            .iter()
            .find_map(|(alias, route)| (*alias == target).then_some((aliases.verb, *route)))
    })
}

/// Resolves only explicit aliases; the context destination names the focused window.
#[must_use]
pub fn settings_route(phrase: &str, app_id: Option<&str>) -> Option<SettingsRoute> {
    let (_, route) = settings_alias(phrase)?;
    Some(match route {
        RouteId::Microphone => SettingsRoute::Microphone,
        RouteId::CurrentContext => SettingsRoute::CurrentContext {
            app_id: app_id.map(str::to_owned),
        },
    })
}

/// Launcher verbs followed by a query, in match order.
const QUERY_VERBS: [(&str, DestinationKind); 4] = [
    ("open ", DestinationKind::Application),
    ("åpne ", DestinationKind::Application),
    ("work on ", DestinationKind::Project),
    ("work ", DestinationKind::Project),
];

/// The reserved launcher word a phrase starts with, when the core would take it before contexts.
#[must_use]
pub fn reserved_word(phrase: &str) -> Option<&'static str> {
    if let Some((verb, _)) = settings_alias(phrase) {
        return Some(verb);
    }
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    let request = launcher_request(phrase)?;
    if normalized == "new" {
        return Some("new");
    }
    QUERY_VERBS
        .iter()
        .find(|(verb, kind)| *kind == request.kind && normalized.starts_with(verb))
        .map(|(verb, _)| verb.trim_end())
}

/// The reserved phrase that undoes the last dictated phrase.
#[must_use]
pub fn is_scratch_that(phrase: &str) -> bool {
    tehuti_protocol::normalize_phrase(phrase) == "scratch that"
}

#[must_use]
pub fn reaches_contexts(phrase: &str) -> bool {
    reserved_word(phrase).is_none() && !is_scratch_that(phrase)
}

/// "new" followed by query words: a creation request that any focused context's own phrase outranks.
#[must_use]
pub fn new_request(phrase: &str) -> Option<LauncherRequest> {
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    let query = normalized.strip_prefix("new ")?;
    Some(LauncherRequest {
        kind: DestinationKind::Creation,
        query: query.into(),
    })
}

/// Recognizes a whole verb followed by one or more query words.
#[must_use]
pub fn launcher_request(phrase: &str) -> Option<LauncherRequest> {
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    if normalized == "new" {
        return Some(LauncherRequest {
            kind: DestinationKind::Creation,
            query: String::new(),
        });
    }
    let (kind, query) = QUERY_VERBS
        .into_iter()
        .find_map(|(verb, kind)| normalized.strip_prefix(verb).map(|query| (kind, query)))?;
    (!(query.is_empty() || kind == DestinationKind::Project && query == "on")).then(|| LauncherRequest {
        kind,
        query: query.into(),
    })
}
