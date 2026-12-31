use crate::menu::Command;
use crate::unit_verbs::DestinationKind::{self, Application, Creation, Project};
use tehuti_protocol::normalize_phrase;

#[derive(Clone, Copy)]
enum Kind {
    Whole,
    Tail,
    Named,
}

#[derive(Clone, Copy)]
enum Surface {
    Menu,
    Settings,
    CommandOverlay,
    Nowhere,
}

#[derive(Clone, Copy)]
enum Reservation {
    Launcher(DestinationKind),
    Configure,
    Undo,
    Invoke,
    Sound,
    Brightness,
    Zoom,
    Clipboard,
    Rollback,
    Recording,
    Screenshot,
    Overlay,
    SettingsPanel,
    Desktop,
}

type Patterns = std::sync::OnceLock<Vec<(&'static str, String)>>;

pub(super) struct Entry {
    normalized: &'static Patterns,
    name: &'static str,
    pub(super) primary: &'static str,
    aliases: &'static [&'static str],
    norwegian: &'static [&'static str],
    kind: Kind,
    reserved: Option<Reservation>,
    surface: Surface,
}

use Kind::{Named, Tail, Whole};
use Reservation::{
    Brightness, Clipboard, Configure, Desktop, Invoke, Launcher, Overlay, Recording, Rollback, Screenshot,
    SettingsPanel, Sound, Undo, Zoom,
};
use Surface::{CommandOverlay, Menu, Nowhere, Settings};

macro_rules! commands {
    ($($(#[$attr:meta])* $id:ident: $name:expr, $kind:ident, $reserved:expr, $surface:ident,
        [$primary:literal $(, $alias:literal)*] $(nb [$($nb:literal),*])?; )*) => {
        $(
            $(#[$attr])*
            pub(super) const $id: Entry = Entry {
                normalized: {
                    static PATTERNS: Patterns = Patterns::new();
                    &PATTERNS
                },
                name: $name,
                primary: $primary,
                aliases: &[$($alias),*],
                norwegian: &[$($($nb),*)?],
                kind: $kind,
                reserved: $reserved,
                surface: $surface,
            };
        )*
        const TABLE: &[&Entry] = &[$($(#[$attr])* &$id),*];
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Playback {
    Pause,
    Play,
}

impl Playback {
    pub(super) const fn entry(self) -> &'static Entry {
        match self {
            Self::Pause => &PAUSE,
            Self::Play => &PLAY,
        }
    }

    pub(super) fn parse(phrase: &str) -> Option<Self> {
        [Self::Pause, Self::Play].into_iter().find(|goal| {
            goal.entry()
                .matches_sentence(phrase, crate::dictation::FINAL_PUNCTUATION)
        })
    }
}

commands! {
    CLOSE: "close_window", Whole, None, CommandOverlay, ["close"];
    TAB_LEFT: "tab_left", Whole, None, Nowhere, ["tab left"];
    TAB_RIGHT: "tab_right", Whole, None, Nowhere, ["tab right"];
    SCRATCH: "scratch_that", Whole, Some(Undo), CommandOverlay, ["scratch that"];
    SETTINGS: "pop_the_hood", Whole, Some(SettingsPanel), CommandOverlay,
        ["pop the hood", "up the hood", "open settings", "settings"];
    OPEN: "open", Tail, Some(Launcher(Application)), Nowhere, ["open"] nb ["åpne"];
    WORK_ON: "work_on", Tail, Some(Launcher(Project)), Nowhere, ["work on"];
    WORK: "work", Tail, Some(Launcher(Project)), Nowhere, ["work"];
    NEW: "new", Whole, Some(Launcher(Creation)), Nowhere, ["new"];
    NEW_QUERY: "new_query", Tail, None, Nowhere, ["new"];
    CONFIGURE: "configure", Whole, Some(Configure), CommandOverlay,
        ["configure", "configure this app", "configure context"]
        nb ["konfigurer", "konfigurer denne appen", "konfigurer kontekst"];
    TEST_SPEECH: "test_speech", Whole, Some(Configure), Settings,
        ["test speech"] nb ["test tale"];
    CONFIGURE_MIC: "configure_microphone", Whole, Some(Configure), Settings,
        ["configure microphone"] nb ["konfigurer mikrofon"];
    SCREENSHOT: Command::Screenshot.key(), Whole, Some(Screenshot), Menu, ["screenshot"];
    SCREENSHOT_WINDOW: Command::ScreenshotWindow.key(), Whole, Some(Screenshot), Menu, ["screenshot window"];
    START: Command::StartRecording.key(), Whole, Some(Recording), Menu, ["start recording"];
    STOP: Command::StopRecording.key(), Whole, Some(Recording), Menu, ["stop recording"];
    COMMANDS: Command::WhatCanISay.key(), Whole, Some(Overlay), Menu, ["what can i say"];
    KEYBOARD: "keyboard", Whole, None, CommandOverlay, ["keyboard"];
    MOUSE: "mouse_mode", Whole, None, CommandOverlay, ["mouse mode"];
    STACK: "stack", Whole, None, Nowhere, ["stack"];
    WIDTH: "width", Whole, None, Nowhere, ["width"];
    HEIGHT: "height", Whole, None, Nowhere, ["height"];
    VOLUME: "volume", Whole, None, Nowhere, ["volume"];
    BRIGHTNESS: "brightness", Whole, Some(Brightness), Nowhere, ["brightness"];
    SET_BRIGHTNESS: "set_brightness", Tail, Some(Brightness), Nowhere, ["brightness"];
    ZOOM: "zoom", Whole, Some(Zoom), Nowhere, ["zoom"];
    COPY: "copy", Whole, Some(Clipboard), CommandOverlay, ["copy"];
    CUT: "cut", Whole, Some(Clipboard), CommandOverlay, ["cut"];
    PASTE: "paste", Whole, Some(Clipboard), CommandOverlay, ["paste"];
    SELECT_ALL: "select_all", Whole, Some(Clipboard), CommandOverlay, ["select all"];
    WALLPAPERS: "birds_of_a_feather", Whole, None, Nowhere, ["birds of a feather"];
    INPUT_ON: "input_on", Named, None, Settings, ["on"];
    INPUT_OFF: "input_off", Named, None, Settings, ["off"];
    ENABLE: "enable_input", Tail, None, Settings, ["enable"];
    DISABLE: "disable_input", Tail, None, Settings, ["disable"];
    INVOKE: "invoke", Tail, Some(Invoke), Nowhere, ["invoke"];
    TYPE: "type", Tail, None, Nowhere, ["type"];
    SAVE: "save_this_as", Tail, None, Nowhere, ["save this as"];
    PAUSE: "pause", Whole, None, CommandOverlay, ["pause", "pause the music"];
    PLAY: "play", Whole, None, CommandOverlay, ["play", "play the music"];
    MUTE: "mute", Whole, Some(Sound), CommandOverlay, ["mute"];
    UNMUTE: "unmute", Whole, Some(Sound), CommandOverlay, ["unmute"];
    MIC_MUTE: "microphone_mute", Whole, Some(Sound), CommandOverlay, ["microphone mute"];
    MIC_ON: "microphone_on", Whole, Some(Sound), CommandOverlay, ["microphone on"];
    SPEAKER: "speaker", Whole, Some(Sound), Nowhere, ["speaker"];
    SELECT_OUTPUT: "select_speaker", Tail, Some(Sound), Nowhere, ["speaker"];
    UPDATE: "update", Whole, None, Settings, ["update"];
    PREVIOUS: "previous_version", Whole, Some(Rollback), Settings, ["previous version"];
    TIME: "what_time_is_it", Whole, None, CommandOverlay, ["what time is it"];
    DATE: "date", Whole, None, CommandOverlay, ["date"];
    BATTERY: "battery", Whole, None, CommandOverlay, ["battery"];
    FULLSCREEN: "full_screen", Whole, None, CommandOverlay, ["full screen", "fullscreen"];
    FULL_WIDTH: "full_width", Whole, None, CommandOverlay, ["full width"];
    SHOW_DESKTOP: "show_desktop", Whole, Some(Desktop), CommandOverlay,
        ["show desktop", "minimise everything", "minimize everything"];
    HIDE_DESKTOP: "hide_desktop", Whole, Some(Desktop), CommandOverlay, ["hide desktop"];
    TOGGLE_DESKTOP: "toggle_desktop", Whole, Some(Desktop), CommandOverlay, ["toggle desktop"];
    MOVE_LEFT: "move_left", Whole, None, CommandOverlay, ["move left"];
    MOVE_RIGHT: "move_right", Whole, None, CommandOverlay, ["move right"];
    WORKSPACE: "workspace", Tail, None, CommandOverlay, ["workspace"];
    SEND: "send_to_workspace", Tail, None, CommandOverlay, ["send to workspace"];
    SEND_STAY: "send_and_stay", Tail, None, Nowhere,
        ["send and stay to workspace", "send and stay workspace", "send and stay to", "send and stay"];
    #[cfg(test)]
    TEST_OPEN: "test_open", Tail, Some(Launcher(Application)), Nowhere, ["Öffne"];
}

impl Entry {
    pub(super) fn words(&self) -> impl Iterator<Item = &'static str> {
        core::iter::once(self.primary)
            .chain(self.aliases.iter().copied())
            .chain(self.norwegian.iter().copied())
    }

    fn capture<'a>(&self, normalized: &'a str) -> Option<(&'static str, &'a str)> {
        let patterns = self.normalized.get_or_init(|| {
            self.words()
                .map(|words| (words, normalize_phrase(words)))
                .collect()
        });
        patterns.iter().find_map(|(words, fixed)| {
            let argument = match self.kind {
                Whole => (normalized == fixed).then_some("")?,
                Tail => normalized.strip_prefix(fixed)?.strip_prefix(' ')?,
                Named => normalized.strip_suffix(fixed)?.strip_suffix(' ')?,
            };
            Some((*words, argument))
        })
    }

    pub(super) fn matches(&self, normalized: &str) -> bool {
        self.capture(normalized).is_some()
    }

    pub(super) fn argument<'a>(&self, normalized: &'a str) -> Option<&'a str> {
        self.capture(normalized).map(|(_, value)| value)
    }

    pub(super) fn matches_sentence(&self, heard: &str, punctuation: &[char]) -> bool {
        let sentence = heard.trim().trim_end_matches(punctuation);
        self.words()
            .any(|words| tehuti_protocol::phrase_tail(sentence, words).is_some_and(str::is_empty))
    }

    pub(super) fn literal_remainder<'a>(&self, heard: &'a str) -> Option<&'a str> {
        self.words()
            .find_map(|words| tehuti_protocol::phrase_tail(heard, words))
    }
}

pub(super) fn is_settings_phrase(heard: &str) -> bool {
    SETTINGS.matches_sentence(heard, crate::dictation::FINAL_PUNCTUATION)
}

#[must_use]
pub fn saved_destination_name(heard: &str) -> Option<&str> {
    let name = SAVE.literal_remainder(heard)?.strip_prefix(' ')?;
    Some(name.trim().trim_end_matches(['.', '!', '?']))
}

struct Claim {
    owner: Reservation,
    words: &'static str,
    argument: String,
}

fn reservation(phrase: &str, include: impl Fn(Reservation) -> bool) -> Option<Claim> {
    let normalized = normalize_phrase(phrase);
    let (owner, words, argument) = TABLE.iter().find_map(|entry| {
        let owner = entry.reserved.filter(|owner| include(*owner))?;
        if matches!(owner, Invoke) {
            return crate::invoke::slash_command(phrase, []).map(|_| (owner, entry.primary, ""));
        }
        let (words, argument) = entry.capture(&normalized)?;
        if matches!(owner, SettingsPanel) && !is_settings_phrase(phrase) {
            return None;
        }
        Some((owner, words, argument))
    })?;
    let words = match owner {
        Launcher(Application) if !short_take(&normalized) => return None,
        Launcher(Project) if WORK.argument(WORK_ON.primary) == Some(argument) => return None,
        Brightness if !argument.is_empty() && crate::adjuster::brightness_target(argument).is_none() => {
            return None;
        }
        Configure => words.split_whitespace().next()?,
        Launcher(_) | Undo | Invoke | Sound | Brightness | Zoom | Clipboard | Rollback | Recording
        | Screenshot | Overlay | SettingsPanel | Desktop => words,
    };
    Some(Claim {
        owner,
        words,
        argument: argument.into(),
    })
}

fn short_take(normalized: &str) -> bool {
    normalized.split_whitespace().nth(5).is_none()
}

pub(super) fn installed_app_query(
    phrase: &str,
    names: &std::collections::BTreeSet<String>,
) -> Option<String> {
    let normalized = normalize_phrase(phrase);
    if !short_take(&normalized) {
        return None;
    }
    if names.contains(&normalized) {
        return Some(normalized);
    }
    if let Some(joined) = normalized.strip_prefix(OPEN.primary)
        && names.contains(joined)
    {
        return Some(joined.to_owned());
    }
    let (verb, query) = normalized.split_once(' ')?;
    let _matched = crate::invoke::snap(verb, [OPEN.primary, "upon"])?;
    names.get(query).cloned()
}

pub(super) fn launcher(phrase: &str) -> Option<crate::unit_verbs::LauncherRequest> {
    let claim = reservation(phrase, |owner| matches!(owner, Launcher(_)))?;
    let Launcher(kind) = claim.owner else {
        return None;
    };
    Some(crate::unit_verbs::LauncherRequest {
        kind,
        query: claim.argument,
    })
}

pub(super) fn reserved_word(phrase: &str) -> Option<&'static str> {
    reservation(phrase, |owner| matches!(owner, Launcher(_) | Configure)).map(|claim| claim.words)
}

pub(super) fn taken_before_contexts(phrase: &str) -> bool {
    reservation(phrase, |owner| !matches!(owner, Undo | Invoke)).is_some()
}

#[must_use]
pub fn phrase_reaches_contexts(phrase: &str) -> bool {
    reservation(phrase, |_| true).is_none()
}

#[must_use]
pub fn reserved_reason(phrase: &str) -> Option<String> {
    let Claim { owner, words, .. } = reservation(phrase, |_| true)?;
    let kind = match owner {
        Launcher(_) | Configure | Undo => {
            return Some(format!("core owns this reserved unit verb {words:?}"));
        }
        Invoke => return Some("the built-in invoke verb types it as a slash command".into()),
        Sound => "sound ",
        Brightness => "brightness ",
        Zoom => "zoom ",
        Clipboard => "clipboard ",
        Rollback => "rollback ",
        Recording => "recording ",
        Screenshot => "screenshot ",
        SettingsPanel => "settings ",
        Desktop => "desktop ",
        Overlay => "",
    };
    Some(format!("core takes this {kind}phrase before any context"))
}

#[must_use]
pub fn command_listing() -> String {
    let mut listing = String::from("name\tphrases\tmatch\treserved\tsurface\n");
    for entry in TABLE {
        let phrases = entry
            .words()
            .map(|words| {
                if entry.norwegian.contains(&words) {
                    format!("{words} (Norwegian)")
                } else if matches!(entry.kind, Named) {
                    format!("<name> {words}")
                } else {
                    words.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let kind = match entry.kind {
            Whole => "whole phrase",
            Tail => "fixed words then tail",
            Named => "name then fixed words",
        };
        let reserved = if entry.reserved.is_some() { "yes" } else { "no" };
        let surface = match entry.surface {
            Menu => "system menu entry",
            Settings => "settings title",
            CommandOverlay => "command overlay",
            Nowhere => "nowhere",
        };
        listing.push_str(&[entry.name, &phrases, kind, reserved, surface].join("\t"));
        listing.push('\n');
    }
    listing
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_builtin_overlay_phrase_has_an_overlay_surface() {
        use tehuti_protocol::{ButtonName, ButtonState, Event};

        let app = crate::State::new();
        let mut columns = app.clone();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            let guide = Event::Button {
                name: ButtonName::Guide,
                state,
            };
            columns = crate::step(columns, &guide).0;
        }
        assert_eq!(columns.level(), crate::Level::Columns);
        for state in [app, columns] {
            let groups = state.command_overlay_groups();
            for voice in groups
                .iter()
                .flat_map(|group| &group.items)
                .filter_map(|item| item.voice.as_deref())
            {
                let normalized = tehuti_protocol::normalize_phrase(voice);
                assert!(
                    super::TABLE.iter().any(|entry| {
                        entry.matches(&normalized) && matches!(entry.surface, super::Surface::CommandOverlay)
                    }),
                    "{voice}"
                );
            }
        }
    }
}
