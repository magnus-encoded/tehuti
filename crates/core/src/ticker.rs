//! The mapping ticker: what the focused context maps, as entries for a scrolling line on the bar.

use core::time::Duration;
use tehuti_protocol::{
    Action, ButtonName, Context, KeyName, LayoutAction, Modifier, SequenceStep, Stick, StickDirection,
    TickerSpeech, normalize_phrase,
};

/// How long the ticker holds one scroll position. A few steps a second keep redraws rare.
pub const STEP: Duration = Duration::from_millis(250);

/// How far the ticker moves per step, in logical pixels.
pub const STEP_PIXELS: usize = 6;

/// Holds each scroll period for this many steps: <https://github.com/magnus-encoded/tehuti/issues/1125>.
pub const DWELL_STEPS: u64 = 8;

/// The blank logical pixels between the end of the ticker text and its next repeat.
pub const REPEAT_GAP: usize = 48;

/// Most phrases a group of synonyms shows before it is cut short.
const PHRASES_SHOWN: usize = 3;

pub use crate::pad::PadFamily;

/// A colour as red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const WHITE: Self = Self(239, 235, 229);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Upward,
    Down,
    Left,
    Right,
}

/// A small symbol the renderer draws in one colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// A letter cut out of a filled disc, as on lettered face buttons.
    Disc(char),
    /// The geometric face symbols, on a dark disc.
    Cross,
    Ring,
    Square,
    Triangle,
    /// A D-pad with one arm lit.
    Dpad(Direction),
    NeutralDpad,
    /// View: two overlapping windows.
    View,
    /// Menu: three lines.
    Menu,
}

impl Shape {
    /// The word for the symbol, for logs and tests.
    #[must_use]
    pub fn word(self) -> String {
        match self {
            Self::Disc(letter) => letter.into(),
            Self::Cross => "Cross".into(),
            Self::Ring => "Circle".into(),
            Self::Square => "Square".into(),
            Self::Triangle => "Triangle".into(),
            Self::NeutralDpad => "D-pad".into(),
            Self::Dpad(Direction::Upward) => "Up".into(),
            Self::Dpad(direction) => format!("{direction:?}"),
            Self::View => "View".into(),
            Self::Menu => "Menu".into(),
        }
    }
}

/// One drawn part of a ticker entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Piece {
    Text(String),
    /// Quieter text, such as `hold`.
    Dim(String),
    Glyph {
        shape: Shape,
        colour: Rgb,
    },
    /// A rounded label, such as a bumper's `LB` or `L1`.
    Chip(String),
    /// A keycap: a boxed key label, which may be a symbol such as ⏎ or ←.
    Key(String),
    /// A pictogram, with what to draw instead for renderers that cannot draw it.
    Icon {
        icon: String,
        fallback: Vec<Self>,
    },
}

impl Piece {
    /// Plain text for the piece: `[Z]` for a keycap, the icon when `drawable` accepts it.
    #[must_use]
    pub fn text(&self, drawable: &impl Fn(&str) -> bool) -> String {
        match self {
            Self::Text(text) | Self::Dim(text) | Self::Chip(text) => text.clone(),
            Self::Glyph { shape, .. } => shape.word(),
            Self::Key(key) => format!("[{key}]"),
            Self::Icon { icon, fallback } => {
                if drawable(icon) {
                    icon.clone()
                } else {
                    fallback
                        .iter()
                        .map(|piece| piece.text(drawable))
                        .collect::<Vec<_>>()
                        .join(" ")
                }
            }
        }
    }
}

/// The order buttons appear in; Guide is reserved for Tehuti and never listed.
const BUTTONS: [ButtonName; 21] = [
    ButtonName::South,
    ButtonName::East,
    ButtonName::West,
    ButtonName::North,
    ButtonName::DpadUp,
    ButtonName::DpadDown,
    ButtonName::DpadLeft,
    ButtonName::DpadRight,
    ButtonName::LeftBumper,
    ButtonName::RightBumper,
    ButtonName::LeftTrigger,
    ButtonName::RightTrigger,
    ButtonName::LeftStick,
    ButtonName::RightStick,
    ButtonName::Select,
    ButtonName::Start,
    ButtonName::Record,
    ButtonName::Paddle1,
    ButtonName::Paddle2,
    ButtonName::Paddle3,
    ButtonName::Paddle4,
];

/// Recognisable actions and the icon each gets when its mapping names none.
enum Recognised {
    Close,
    Layout(LayoutAction),
    LaunchContaining(&'static str),
    Chord(KeyName, Modifier),
    ToggleTicker,
}

const BUILT_IN_ICONS: [(Recognised, &str); 9] = [
    (Recognised::Close, "\u{274c}"),
    (Recognised::Layout(LayoutAction::ToggleFullscreen), "\u{26f6}"),
    (Recognised::LaunchContaining("volume-up"), "\u{1f50a}"),
    (Recognised::LaunchContaining("volume-down"), "\u{1f509}"),
    (Recognised::LaunchContaining("mute"), "\u{1f507}"),
    (Recognised::Chord(KeyName::S, Modifier::Ctrl), "\u{1f4be}"),
    (Recognised::Chord(KeyName::O, Modifier::Ctrl), "\u{1f4c2}"),
    (Recognised::Chord(KeyName::P, Modifier::Ctrl), "\u{23ef}"),
    (Recognised::ToggleTicker, "\u{1f4dc}"),
];

/// Short words for icons, shown when the renderer cannot draw the icon.
const ICON_LABELS: [(&str, &str); 13] = [
    ("\u{1f4be}", "Save"),
    ("\u{1f4c2}", "Open"),
    ("\u{1f509}", "Vol-"),
    ("\u{1f50a}", "Vol+"),
    ("\u{1f507}", "Mute"),
    ("\u{274c}", "Close"),
    ("\u{26f6}", "Full screen"),
    ("\u{23ef}", "Pause"),
    ("\u{23f8}", "Pause"),
    ("\u{1f504}", "Restart"),
    ("\u{1f3a4}", "Talk"),
    ("\u{1f4dc}", "Ticker"),
    ("\u{1f4e5}", "Load"),
];

/// The built-in icon for an action, if it is a recognisable one.
#[must_use]
pub fn built_in_icon(action: &Action) -> Option<&'static str> {
    BUILT_IN_ICONS
        .iter()
        .find(|(recognised, _)| match (recognised, action) {
            (Recognised::Close, Action::Close) | (Recognised::ToggleTicker, Action::ToggleTicker) => true,
            (Recognised::Layout(wanted), Action::Layout { action }) => wanted == action,
            (Recognised::LaunchContaining(part), Action::Launch { desktop_entry }) => {
                desktop_entry.as_str().contains(part)
            }
            (Recognised::Chord(key, modifier), Action::Key { key: pressed, mods }) => {
                pressed == key && mods.as_slice() == [*modifier]
            }
            _ => false,
        })
        .map(|(_, icon)| *icon)
}

/// The word for an icon, if the ticker knows it.
#[must_use]
pub fn icon_label(icon: &str) -> Option<&'static str> {
    ICON_LABELS
        .iter()
        .find(|(known, _)| *known == icon)
        .map(|(_, label)| *label)
}

/// Short text for what an action does, such as `Ctrl+O` or `editor`.
#[must_use]
pub fn action_text(action: &Action) -> String {
    match action {
        Action::Key { key, mods } => key_chord_text(*key, mods),
        Action::KeyDown { key } | Action::KeyUp { key } => key_text(*key),
        Action::Text { text } => format!("\"{}\"", text.as_str().trim()),
        Action::Launch { desktop_entry } => {
            let entry = desktop_entry.as_str();
            let entry = entry.strip_suffix(".desktop").unwrap_or(entry);
            entry.rsplit('.').next().unwrap_or(entry).into()
        }
        Action::Close => "Close".into(),
        Action::Notice { text } => text.as_str().into(),
        Action::SecretRequest { .. } => "Secret".into(),
        Action::Quit => "Quit".into(),
        Action::Restart => "Restart".into(),
        Action::Layout { action } => layout_text(*action),
        Action::ToggleTicker => "Ticker".into(),
        Action::UndoDictation => "Undo".into(),
        Action::CycleInfo => "Info".into(),
        Action::Sequence { steps } => steps.iter().map(sequence_step_text).collect::<Vec<_>>().join(" "),
    }
}

fn key_chord_text(key: KeyName, mods: &[Modifier]) -> String {
    let mut text = String::new();
    for modifier in mods {
        text.push_str(match modifier {
            Modifier::Ctrl => "Ctrl+",
            Modifier::Alt => "Alt+",
            Modifier::Shift => "Shift+",
            Modifier::Super => "Super+",
        });
    }
    text.push_str(&key_text(key));
    text
}

fn sequence_step_text(step: &SequenceStep) -> String {
    match step {
        SequenceStep::Key { key, mods } => key_chord_text(*key, mods),
        SequenceStep::Text { text } => {
            let trimmed = text.as_str().trim();
            if trimmed.chars().count() == 1 {
                trimmed.into()
            } else {
                format!("\"{trimmed}\"")
            }
        }
    }
}

fn key_text(key: KeyName) -> String {
    let keysym = key.keysym_name();
    if keysym.chars().count() == 1 {
        keysym.to_uppercase()
    } else if key == KeyName::PageUp {
        "PgUp".into()
    } else if key == KeyName::PageDown {
        "PgDn".into()
    } else {
        format!("{key:?}")
    }
}

/// Keycaps that show a symbol or a short name instead of the key's own name.
const KEY_CAPS: [(KeyName, &str); 11] = [
    (KeyName::Enter, "\u{23ce}"),
    (KeyName::Backspace, "\u{232b}"),
    (KeyName::Up, "\u{2191}"),
    (KeyName::Down, "\u{2193}"),
    (KeyName::Left, "\u{2190}"),
    (KeyName::Right, "\u{2192}"),
    (KeyName::Escape, "Esc"),
    (KeyName::Delete, "Del"),
    (KeyName::Insert, "Ins"),
    (KeyName::KeypadAdd, "Num+"),
    (KeyName::KeypadSubtract, "Num-"),
];

/// The label on a keycap: a symbol for Enter, Backspace and the arrows, else a short name.
#[must_use]
pub fn key_cap(key: KeyName) -> String {
    KEY_CAPS
        .iter()
        .find(|(known, _)| *known == key)
        .map_or_else(|| key_text(key), |(_, cap)| (*cap).into())
}

const fn modifier_cap(modifier: Modifier) -> &'static str {
    match modifier {
        Modifier::Ctrl => "Ctrl",
        Modifier::Alt => "Alt",
        Modifier::Shift => "Shift",
        Modifier::Super => "Super",
    }
}

/// What an action does as pieces: keycaps joined by `+` for keys, words for the rest.
#[must_use]
pub fn action_pieces(action: &Action) -> Vec<Piece> {
    match action {
        Action::Key { key, mods } => key_chord_pieces(*key, mods),
        Action::KeyDown { key } | Action::KeyUp { key } => vec![Piece::Key(key_cap(*key))],
        Action::Sequence { steps } => steps.iter().flat_map(sequence_step_pieces).collect(),
        Action::Launch { .. }
        | Action::Close
        | Action::Text { .. }
        | Action::Notice { .. }
        | Action::SecretRequest { .. }
        | Action::Quit
        | Action::Restart
        | Action::Layout { .. }
        | Action::ToggleTicker
        | Action::UndoDictation
        | Action::CycleInfo => vec![Piece::Text(action_text(action))],
    }
}

fn key_chord_pieces(key: KeyName, mods: &[Modifier]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for modifier in mods {
        pieces.push(Piece::Key(modifier_cap(*modifier).into()));
        pieces.push(Piece::Text("+".into()));
    }
    pieces.push(Piece::Key(key_cap(key)));
    pieces
}

fn sequence_step_pieces(step: &SequenceStep) -> Vec<Piece> {
    match step {
        SequenceStep::Key { key, mods } => key_chord_pieces(*key, mods),
        SequenceStep::Text { text } => {
            let trimmed = text.as_str().trim();
            if trimmed.chars().count() == 1 {
                vec![Piece::Key(trimmed.into())]
            } else {
                vec![Piece::Text(format!("\"{trimmed}\""))]
            }
        }
    }
}

/// The short name of a layout action; for voice units it matches the phrase voice accepts.
#[must_use]
pub(crate) fn layout_text(action: LayoutAction) -> String {
    match action {
        LayoutAction::FocusColumnLeft => "Column left".into(),
        LayoutAction::FocusColumnRight => "Column right".into(),
        LayoutAction::FocusWindowUp => "Window up".into(),
        LayoutAction::FocusWindowDown => "Window down".into(),
        LayoutAction::MoveColumnLeft => "Move left".into(),
        LayoutAction::MoveColumnRight => "Move right".into(),
        LayoutAction::SwitchPresetColumnWidth => "Wider".into(),
        LayoutAction::SwitchPresetColumnWidthBack => "Narrower".into(),
        LayoutAction::FocusWorkspaceDown => "Workspace down".into(),
        LayoutAction::FocusWorkspaceUp => "Workspace up".into(),
        LayoutAction::FocusWorkspace(workspace) => format!("Workspace {workspace}"),
        LayoutAction::MoveColumnToWorkspaceDown => "Move down".into(),
        LayoutAction::MoveColumnToWorkspaceUp => "Move up".into(),
        LayoutAction::MoveColumnToWorkspace(workspace) => format!("Send to workspace {workspace}"),
        LayoutAction::MoveColumnToWorkspaceStay(workspace) => {
            format!("Send to workspace {workspace} and stay")
        }
        LayoutAction::ToggleFullscreen => "Full screen".into(),
        LayoutAction::MaximizeColumn => "Full width".into(),
    }
}

/// One ticker item: a trigger, and what it does, each as pieces to draw in a row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    pub trigger: Vec<Piece>,
    pub result: Vec<Piece>,
}

impl Entry {
    /// `trigger -> result` as plain text, with icons when `drawable` accepts them and words otherwise.
    #[must_use]
    pub fn text(&self, drawable: impl Fn(&str) -> bool) -> String {
        let join = |pieces: &[Piece]| {
            pieces
                .iter()
                .map(|piece| piece.text(&drawable))
                .collect::<Vec<_>>()
                .join(" ")
        };
        format!("{} -> {}", join(&self.trigger), join(&self.result))
    }

    fn new(trigger: Vec<Piece>, action: &Action, icon: Option<&str>) -> Self {
        let result = icon.or_else(|| built_in_icon(action)).map_or_else(
            || action_pieces(action),
            |icon| {
                vec![Piece::Icon {
                    icon: icon.into(),
                    fallback: icon_label(icon)
                        .map_or_else(|| action_pieces(action), |label| vec![Piece::Text(label.into())]),
                }]
            },
        );
        Self { trigger, result }
    }
}

/// Whether the ticker shows for `focused`: its context's choice, else the global one; off by default.
#[must_use]
pub fn enabled(contexts: &[Context], focused: Option<&str>) -> bool {
    let (active, global) = active_and_global(contexts, focused);
    enabled_for(active, global)
}

pub(crate) fn enabled_for(active: Option<&Context>, global: Option<&Context>) -> bool {
    active
        .and_then(|context| context.ticker().enabled)
        .or_else(|| global.and_then(|context| context.ticker().enabled))
        .unwrap_or(false)
}

/// What the ticker lists while `focused` has focus: buttons in a fixed order, then phrases.
///
/// Buttons resolve like routing: the active context, then the global context, then
/// Enter on Confirm. Push-to-talk buttons show as talk. In passthrough at the app level the
/// pad belongs to the application, so one entry says so. Phrases with the same action and icon
/// form one entry; phrases with an icon come first.
#[must_use]
pub fn entries(
    contexts: &[Context],
    focused: Option<&str>,
    pad: PadFamily,
    level: crate::Level,
) -> Vec<Entry> {
    entries_with_modifier(contexts, focused, pad, level, None)
}

/// [`entries`] while `modifier` is held: the stick entries are that modifier's layer.
#[must_use]
pub fn entries_with_modifier(
    contexts: &[Context],
    focused: Option<&str>,
    pad: PadFamily,
    level: crate::Level,
    modifier: Option<ButtonName>,
) -> Vec<Entry> {
    let (active, global) = active_and_global(contexts, focused);
    let passthrough_app = level == crate::Level::App && active.is_some_and(Context::passthrough);
    entries_for(active, global, pad, level, modifier, passthrough_app)
}

pub(crate) fn entries_for(
    active: Option<&Context>,
    global: Option<&Context>,
    pad: PadFamily,
    level: crate::Level,
    modifier: Option<ButtonName>,
    passthrough_app: bool,
) -> Vec<Entry> {
    let mut entries = button_entries(active, global, pad, level, passthrough_app);
    if level == crate::Level::Columns {
        entries.extend(guide_chord_entries(pad, level));
    }
    if !passthrough_app {
        entries.extend(stick_entries(active, pad, modifier));
    }
    let speech = active
        .and_then(|context| context.ticker().speech)
        .or_else(|| global.and_then(|context| context.ticker().speech))
        .unwrap_or(TickerSpeech::All);
    entries.extend(speech_entries(active, global, speech));
    entries
}

fn active_and_global<'contexts>(
    contexts: &'contexts [Context],
    focused: Option<&str>,
) -> (Option<&'contexts Context>, Option<&'contexts Context>) {
    let global = contexts
        .iter()
        .find(|context| context.app_id() == crate::GLOBAL_APP_ID);
    let active = focused.and_then(|app_id| crate::untitled_context(contexts, app_id));
    (active, global)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryScope {
    Context,
    Global,
}

enum ResolvedButton {
    TickerOnly(Entry),
    Command { scope: EntryScope, entry: CommandEntry },
}

fn passthrough_button_entries(
    active: Option<&Context>,
    talk: &[ButtonName],
    pad: PadFamily,
) -> Vec<ResolvedButton> {
    let mut entries = vec![
        ResolvedButton::TickerOnly(Entry {
            trigger: vec![Piece::Text("Pad".into())],
            result: vec![Piece::Text("app".into())],
        }),
        ResolvedButton::TickerOnly(talk_entry(chord_pieces(talk, pad))),
    ];
    entries.extend(BUTTONS.iter().filter_map(|button| {
        let entry = label_entry(active, *button, pad)?;
        Some(ResolvedButton::Command {
            scope: EntryScope::Context,
            entry: CommandEntry {
                confirmation: None,
                pad: entry.trigger.clone(),
                entry,
                voice: None,
                action: None,
            },
        })
    }));
    entries
}

fn resolve_button_action<'context>(
    active: Option<&'context Context>,
    global: Option<&'context Context>,
    pad: PadFamily,
    button: ButtonName,
    hide_global: bool,
) -> (EntryScope, Option<&'context Context>, Option<Action>) {
    if let Some(action) = active.and_then(|ctx| ctx.action_for(button)) {
        return (EntryScope::Context, active, Some(action));
    }
    if !hide_global {
        if let Some(action) = global.and_then(|ctx| ctx.action_for(button)) {
            return (EntryScope::Global, global, Some(action));
        }
        if button == pad.button(crate::pad::Role::Confirm) {
            return (
                EntryScope::Global,
                None,
                Some(Action::Key {
                    key: KeyName::Enter,
                    mods: Vec::new(),
                }),
            );
        }
    }
    (EntryScope::Context, None, None)
}

fn resolve_mapped_button(
    active: Option<&Context>,
    global: Option<&Context>,
    talk: &[ButtonName],
    pad: PadFamily,
    level: crate::Level,
    button: ButtonName,
) -> Option<ResolvedButton> {
    let passthrough = active.is_some_and(Context::passthrough);
    let trigger = vec![pad.piece(button)];
    if button == ButtonName::Record
        && level == crate::Level::App
        && !passthrough
        && let Some(action) = active.and_then(Context::record_action)
    {
        return Some(ResolvedButton::Command {
            scope: EntryScope::Context,
            entry: CommandEntry {
                confirmation: None,
                entry: Entry::new(trigger.clone(), &action, None),
                pad: trigger,
                voice: None,
                action: Some(action),
            },
        });
    }
    if talk.contains(&button) {
        return Some(ResolvedButton::TickerOnly(talk_entry(trigger)));
    }
    if level == crate::Level::Columns
        && let Some(layout) = crate::columns_level_action(button)
    {
        let action = Action::Layout { action: layout };
        return Some(ResolvedButton::Command {
            scope: EntryScope::Global,
            entry: CommandEntry {
                confirmation: None,
                entry: Entry::new(trigger.clone(), &action, None),
                pad: trigger,
                voice: crate::layout_phrases::voice_name(layout).map(str::to_owned),
                action: Some(action),
            },
        });
    }
    let hide_global = level == crate::Level::Columns && passthrough;
    context_button(active, global, pad, button, hide_global, trigger)
}

fn context_button(
    active: Option<&Context>,
    global: Option<&Context>,
    pad: PadFamily,
    button: ButtonName,
    hide_global: bool,
    trigger: Vec<Piece>,
) -> Option<ResolvedButton> {
    let (scope, context, action) = resolve_button_action(active, global, pad, button, hide_global);
    let confirmation = context
        .zip(action.as_ref())
        .and_then(|(ctx, action)| crate::button_confirmation(active, ctx, button, action));
    if let Some(entry) = label_entry(active, button, pad) {
        return Some(ResolvedButton::Command {
            scope: EntryScope::Context,
            entry: CommandEntry {
                confirmation,
                pad: entry.trigger.clone(),
                entry,
                voice: None,
                action,
            },
        });
    }
    let action = action?;
    Some(ResolvedButton::Command {
        scope,
        entry: CommandEntry {
            confirmation,
            entry: mapped_entry(trigger.clone(), context, button, &action),
            pad: trigger,
            voice: None,
            action: Some(action),
        },
    })
}

fn resolve_button_entries(
    active: Option<&Context>,
    global: Option<&Context>,
    pad: PadFamily,
    level: crate::Level,
    passthrough_app: bool,
) -> Vec<ResolvedButton> {
    let talk = active
        .and_then(Context::own_push_to_talk)
        .unwrap_or_else(|| global.map_or(&[ButtonName::Record][..], Context::push_to_talk_buttons));
    if passthrough_app {
        return passthrough_button_entries(active, talk, pad);
    }
    BUTTONS
        .iter()
        .filter_map(|button| resolve_mapped_button(active, global, talk, pad, level, *button))
        .collect()
}

fn button_entries(
    active: Option<&Context>,
    global: Option<&Context>,
    pad: PadFamily,
    level: crate::Level,
    passthrough_app: bool,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    if !passthrough_app && level == crate::Level::App && active.is_some_and(Context::passthrough) {
        entries.push(Entry {
            trigger: chord_pieces(&[ButtonName::Select], pad),
            result: vec![Piece::Text("app".into())],
        });
    }
    entries.extend(
        resolve_button_entries(active, global, pad, level, passthrough_app)
            .into_iter()
            .map(|resolved| match resolved {
                ResolvedButton::TickerOnly(entry) => entry,
                ResolvedButton::Command { entry, .. } => entry.entry,
            }),
    );
    entries
}

/// The focused context's stick mappings for the held modifier, or the unmodified ones.
fn stick_entries(active: Option<&Context>, pad: PadFamily, modifier: Option<ButtonName>) -> Vec<Entry> {
    let Some(context) = active else {
        return Vec::new();
    };
    context_stick_command_entries(context, pad, modifier)
        .into_iter()
        .map(|command| command.entry)
        .collect()
}

const GUIDE_DPAD: [ButtonName; 4] = [
    ButtonName::DpadUp,
    ButtonName::DpadDown,
    ButtonName::DpadLeft,
    ButtonName::DpadRight,
];

/// The built-in Guide + D-pad layout chords for `level`.
fn guide_chord_entries(pad: PadFamily, level: crate::Level) -> Vec<Entry> {
    guide_chord_command_entries(pad, level)
        .into_iter()
        .map(|command| command.entry)
        .collect()
}

fn guide_chord_command_entries(pad: PadFamily, level: crate::Level) -> Vec<CommandEntry> {
    GUIDE_DPAD
        .into_iter()
        .filter_map(|direction| {
            let layout = crate::guide_dpad_action(level, direction)?;
            let action = Action::Layout { action: layout };
            let trigger = vec![
                pad.piece(ButtonName::Guide),
                Piece::Text("+".into()),
                pad.piece(direction),
            ];
            Some(CommandEntry {
                confirmation: None,
                entry: Entry::new(trigger.clone(), &action, None),
                pad: trigger,
                voice: crate::layout_phrases::voice_name(layout).map(str::to_owned),
                action: Some(action),
            })
        })
        .collect()
}

/// The entry for a button the context labels: display only, it sends nothing.
fn label_entry(active: Option<&Context>, button: ButtonName, pad: PadFamily) -> Option<Entry> {
    let label = active?.ticker_button(button)?;
    Some(Entry {
        trigger: vec![pad.piece(button)],
        result: vec![Piece::Text(label.into())],
    })
}

/// The entry for a mapped button: the key's `[ticker.names]` name or its keycap, then `hold`.
fn mapped_entry(
    trigger: Vec<Piece>,
    context: Option<&Context>,
    button: ButtonName,
    action: &Action,
) -> Entry {
    let mut entry = Entry::new(trigger, action, None);
    if let Some(name) = context.and_then(|context| key_name(context, action)) {
        entry.result = vec![Piece::Text(name.into())];
    }
    if context.and_then(|context| context.held_key_for(button)).is_some() {
        entry.result.push(Piece::Dim("hold".into()));
    }
    entry
}

/// What the context's `[ticker.names]` calls the key or chord an action sends.
pub(crate) fn key_name<'context>(context: &'context Context, action: &Action) -> Option<&'context str> {
    match action {
        Action::Key { key, mods } => context.ticker_name(*key, mods),
        Action::KeyDown { key } | Action::KeyUp { key } => context.ticker_name(*key, &[]),
        Action::Launch { .. }
        | Action::Close
        | Action::Text { .. }
        | Action::Notice { .. }
        | Action::SecretRequest { .. }
        | Action::Quit
        | Action::Restart
        | Action::Layout { .. }
        | Action::ToggleTicker
        | Action::UndoDictation
        | Action::CycleInfo
        | Action::Sequence { .. } => None,
    }
}

fn talk_entry(trigger: Vec<Piece>) -> Entry {
    Entry {
        trigger,
        result: vec![Piece::Icon {
            icon: "\u{1f3a4}".into(),
            fallback: vec![Piece::Text("Talk".into())],
        }],
    }
}

fn chord_pieces(chord: &[ButtonName], pad: PadFamily) -> Vec<Piece> {
    let mut pieces = vec![Piece::Dim("Hold".into())];
    for (index, button) in chord.iter().enumerate() {
        if index > 0 {
            pieces.push(Piece::Text("+".into()));
        }
        pieces.push(pad.piece(*button));
    }
    pieces
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    pub(crate) confirmation: Option<String>,
    pub entry: Entry,
    pub pad: Vec<Piece>,
    pub voice: Option<String>,
    pub action: Option<Action>,
}

pub(crate) fn command_entries_for(
    active: Option<&Context>,
    global: Option<&Context>,
    pad: PadFamily,
    level: crate::Level,
    modifier: Option<ButtonName>,
    passthrough_app: bool,
) -> (Vec<CommandEntry>, Vec<CommandEntry>) {
    let mut context_items = Vec::new();
    let mut global_items = Vec::new();
    for resolved in resolve_button_entries(active, global, pad, level, passthrough_app) {
        if let ResolvedButton::Command { scope, entry } = resolved {
            match scope {
                EntryScope::Context => context_items.push(entry),
                EntryScope::Global => global_items.push(entry),
            }
        }
    }
    if level == crate::Level::Columns {
        global_items.extend(guide_chord_command_entries(pad, level));
    }
    if !passthrough_app && let Some(context) = active {
        context_items.extend(context_stick_command_entries(context, pad, modifier));
    }
    let mut seen_phrases = std::collections::HashSet::new();
    if let Some(context) = active {
        merge_context_speech_entries(&mut context_items, context, &mut seen_phrases);
    }
    if let Some(context) = global {
        merge_context_speech_entries(&mut global_items, context, &mut seen_phrases);
    }
    (context_items, global_items)
}

fn context_stick_command_entries(
    context: &Context,
    pad: PadFamily,
    modifier: Option<ButtonName>,
) -> Vec<CommandEntry> {
    let mut items = Vec::new();
    for (stick, side) in [(Stick::Left, "L"), (Stick::Right, "R")] {
        for direction in StickDirection::ALL {
            let Some(mapping) = context.stick_mapping(stick, direction, modifier) else {
                continue;
            };
            let mut trigger =
                modifier.map_or_else(Vec::new, |held| vec![pad.piece(held), Piece::Text("+".into())]);
            trigger.push(Piece::Chip(format!("{side}{}", direction.arrow())));
            let mut entry = Entry::new(trigger.clone(), &mapping.action, None);
            if let Some(name) = key_name(context, &mapping.action) {
                entry.result = vec![Piece::Text(name.into())];
            }
            items.push(CommandEntry {
                confirmation: mapping.confirm.then(|| action_text(&mapping.action)),
                entry,
                pad: trigger,
                voice: None,
                action: Some(mapping.action.clone()),
            });
        }
    }
    items
}

fn merge_context_speech_entries(
    items: &mut Vec<CommandEntry>,
    context: &Context,
    seen: &mut std::collections::HashSet<String>,
) {
    for (action, icon, phrases) in collect_speech_groups_with_seen([Some(context)], TickerSpeech::All, seen) {
        let voice = speech_voice_label(&phrases);
        let confirmation = phrases
            .iter()
            .find_map(|phrase| context.phrase_confirmation(phrase).flatten())
            .map(str::to_owned);
        let mut attached = false;
        for item in items.iter_mut() {
            if item.action.as_ref() == Some(&action) && item.voice.is_none() {
                item.voice = Some(voice.clone());
                if item.confirmation.is_none() {
                    item.confirmation.clone_from(&confirmation);
                }
                attached = true;
            }
        }
        if !attached {
            let trigger = speech_trigger_text(&phrases);
            items.push(CommandEntry {
                confirmation,
                entry: Entry::new(vec![Piece::Text(trigger)], &action, icon.as_deref()),
                pad: Vec::new(),
                voice: Some(voice),
                action: Some(action),
            });
        }
    }
}

fn speech_voice_label(phrases: &[String]) -> String {
    let mut label = phrases
        .iter()
        .take(PHRASES_SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(" / ");
    if phrases.len() > PHRASES_SHOWN {
        label.push_str(" /\u{2026}");
    }
    label
}

fn speech_trigger_text(phrases: &[String]) -> String {
    let mut trigger = phrases
        .iter()
        .take(PHRASES_SHOWN)
        .map(|phrase| format!("\"{phrase}\""))
        .collect::<Vec<_>>()
        .join(" / ");
    if phrases.len() > PHRASES_SHOWN {
        trigger.push_str(" /\u{2026}");
    }
    trigger
}

fn collect_speech_groups<'context>(
    contexts: impl IntoIterator<Item = Option<&'context Context>>,
    shown: TickerSpeech,
) -> Vec<(Action, Option<String>, Vec<String>)> {
    let mut seen = std::collections::HashSet::new();
    collect_speech_groups_with_seen(contexts, shown, &mut seen)
}

fn collect_speech_groups_with_seen<'context>(
    contexts: impl IntoIterator<Item = Option<&'context Context>>,
    shown: TickerSpeech,
    seen: &mut std::collections::HashSet<String>,
) -> Vec<(Action, Option<String>, Vec<String>)> {
    if shown == TickerSpeech::None {
        return Vec::new();
    }
    let mut groups: Vec<(Action, Option<String>, Vec<String>)> = Vec::new();
    for context in contexts.into_iter().flatten() {
        for mapping in context.speech_mappings() {
            if !crate::phrases::phrase_reaches_contexts(mapping.phrase) {
                continue;
            }
            if !seen.insert(normalize_phrase(mapping.phrase)) {
                continue;
            }
            let icon = mapping.icon.or_else(|| built_in_icon(&mapping.action));
            if shown == TickerSpeech::Icons && icon.is_none() {
                continue;
            }
            let phrase = display_phrase(mapping.phrase);
            let icon = icon.map(str::to_owned);
            match groups
                .iter_mut()
                .find(|(action, group_icon, _)| *action == mapping.action && *group_icon == icon)
            {
                Some((_, _, phrases)) => phrases.push(phrase),
                None => groups.push((mapping.action, icon, vec![phrase])),
            }
        }
    }
    for (_, _, phrases) in &mut groups {
        phrases.sort_by(|left, right| {
            left.chars()
                .count()
                .cmp(&right.chars().count())
                .then_with(|| left.cmp(right))
        });
    }
    groups.sort_by(|(_, left_icon, left), (_, right_icon, right)| {
        right_icon
            .is_some()
            .cmp(&left_icon.is_some())
            .then_with(|| left.cmp(right))
    });
    groups
}

fn speech_entries(active: Option<&Context>, global: Option<&Context>, shown: TickerSpeech) -> Vec<Entry> {
    let contexts = if shown == TickerSpeech::Own {
        vec![active.or(global)]
    } else {
        vec![active, global]
    };
    collect_speech_groups(contexts, shown)
        .into_iter()
        .map(|(action, icon, phrases)| {
            let trigger = speech_trigger_text(&phrases);
            Entry::new(vec![Piece::Text(trigger)], &action, icon.as_deref())
        })
        .collect()
}

/// The phrase without the punctuation the speech engine ends a sentence with.
fn display_phrase(phrase: &str) -> String {
    if phrase.trim().ends_with("<number>") {
        return phrase.trim().into();
    }
    phrase
        .trim()
        .trim_end_matches(|character: char| !character.is_alphanumeric())
        .into()
}

/// Keeps fitting text still; wide text dwells for `DWELL_STEPS`, advances by `step_pixels`, and wraps after the text and `gap`: <https://github.com/magnus-encoded/tehuti/issues/1125>.
#[must_use]
pub fn scroll_offset(step: u64, content: usize, viewport: usize, step_pixels: usize, gap: usize) -> usize {
    if content <= viewport || step_pixels == 0 {
        return 0;
    }
    let scroll_steps = content.saturating_add(gap).div_ceil(step_pixels).max(2);
    let period = u64::try_from(scroll_steps)
        .unwrap_or(u64::MAX)
        .saturating_add(DWELL_STEPS.saturating_sub(1));
    let moving_step = step
        .checked_rem(period)
        .unwrap_or_default()
        .saturating_sub(DWELL_STEPS.saturating_sub(1));
    usize::try_from(moving_step)
        .unwrap_or(usize::MAX)
        .saturating_mul(step_pixels)
}

pub(crate) fn adjuster_entries(
    gauge: &crate::adjuster::Gauge,
    pad: PadFamily,
    zoom: Option<&tehuti_protocol::ZoomConfig>,
) -> Vec<Entry> {
    use crate::adjuster::{ControlAction, ControlInput};
    let mut controls: Vec<_> = gauge.controls(zoom).collect();
    controls.sort_by_key(|(_, action)| match action {
        ControlAction::Leave => 0,
        ControlAction::Accept => 1,
        ControlAction::Stack(_) | ControlAction::Value(_) => 2,
    });
    let mut entries: Vec<(ControlAction, Entry)> = Vec::new();
    for (input, action) in controls {
        let piece = match input {
            ControlInput::Button(button) => pad.piece(*button),
            ControlInput::Role(role) => pad.piece(pad.button(*role)),
            ControlInput::Stick(stick, direction) => {
                let side = match stick {
                    Stick::Left => "L",
                    Stick::Right => "R",
                };
                Piece::Chip(format!("{side}{}", direction.arrow()))
            }
        };
        if let Some((_, entry)) = entries.iter_mut().find(|(known, _)| known == action) {
            entry.trigger.push(piece);
        } else {
            let label = if matches!(action, ControlAction::Leave) && gauge.can_revert() {
                "Revert and leave"
            } else {
                action.label()
            };
            entries.push((
                *action,
                Entry {
                    trigger: vec![piece],
                    result: vec![Piece::Text(label.into())],
                },
            ));
        }
    }
    entries.into_iter().map(|(_, entry)| entry).collect()
}
