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

/// Resolves only explicit aliases; the context destination names the focused window.
#[must_use]
pub fn settings_route(phrase: &str, app_id: Option<&str>) -> Option<SettingsRoute> {
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    if crate::phrases::CONFIGURE_MIC.matches(&normalized) {
        return Some(SettingsRoute::Microphone);
    }
    crate::phrases::CONFIGURE
        .matches(&normalized)
        .then(|| SettingsRoute::CurrentContext {
            app_id: app_id.map(str::to_owned),
        })
}

#[must_use]
pub fn reserved_word(phrase: &str) -> Option<&'static str> {
    crate::phrases::reserved_word(phrase)
}

/// The reserved phrase that undoes the last dictated phrase.
#[must_use]
pub fn is_scratch_that(phrase: &str) -> bool {
    crate::phrases::SCRATCH.matches(&tehuti_protocol::normalize_phrase(phrase))
}

/// "new" followed by query words: a creation request that any focused context's own phrase outranks.
#[must_use]
pub fn new_request(phrase: &str) -> Option<LauncherRequest> {
    let normalized = tehuti_protocol::normalize_phrase(phrase);
    let query = crate::phrases::NEW_QUERY.argument(&normalized)?;
    Some(LauncherRequest {
        kind: DestinationKind::Creation,
        query: query.into(),
    })
}

/// Recognizes a whole verb followed by one or more query words.
#[must_use]
pub fn launcher_request(phrase: &str) -> Option<LauncherRequest> {
    crate::phrases::launcher(phrase)
}
