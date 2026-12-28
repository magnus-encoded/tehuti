use crate::pad::{PadFamily, Role};
use crate::phrases::Playback;
use crate::quick_info::InfoItem;
use crate::ticker::{CommandEntry, Piece, command_entries_for};
use tehuti_protocol::{Action, ButtonName, ButtonState, Context, LayoutAction, normalize_phrase};

pub const VOICE_PHRASE: &str = crate::phrases::COMMANDS.primary;

#[must_use]
pub fn is_open_phrase(phrase: &str) -> bool {
    crate::phrases::COMMANDS.matches(&normalize_phrase(phrase))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    Context,
    Global,
}

impl GroupKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Global => "global",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryAction {
    Protocol(Action),
    Confirm { action: Action, label: String },
    OpenKeyboard,
    ToggleMouseMode,
    ShowInfo(InfoItem),
    Playback(Playback),
    SetMute(bool),
    SetMicrophoneMute(bool),
    ToggleMute,
    ToggleMicrophoneMute,
    ConfigureCurrentContext,
    OpenSettings,
    Desktop(crate::desktop::DesktopAction),
    Clipboard(crate::clipboard::ClipboardVerb),
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub pad: Vec<Piece>,
    pub voice: Option<String>,
    pub result: Vec<Piece>,
    pub action: EntryAction,
}

impl Item {
    #[must_use]
    pub fn pad_text(&self) -> Option<String> {
        if self.pad.is_empty() {
            return None;
        }
        Some(join_pieces(&self.pad))
    }

    #[must_use]
    pub fn result_text(&self) -> String {
        join_pieces(&self.result)
    }

    #[must_use]
    pub fn display_text(&self) -> String {
        let trigger = match (self.pad_text(), self.voice.as_deref()) {
            (Some(pad), Some(voice)) => format!("{pad} / \"{voice}\""),
            (Some(pad), None) => pad,
            (None, Some(voice)) => format!("\"{voice}\""),
            (None, None) => String::new(),
        };
        let result = self.result_text();
        if trigger.is_empty() {
            result
        } else {
            format!("{trigger} -> {result}")
        }
    }
}

fn join_pieces(pieces: &[Piece]) -> String {
    pieces
        .iter()
        .map(|piece| piece.text(&|_| false))
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub kind: GroupKind,
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Ignored,
    Moved,
    Run(EntryAction),
    Closed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) group: usize,
    pub(crate) entry: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOverlay {
    groups: Vec<Group>,
    selected_group: usize,
    selected_entry: usize,
    pad_family: PadFamily,
}

impl CommandOverlay {
    #[must_use]
    pub fn open(groups: Vec<Group>, pad_family: PadFamily) -> Self {
        Self::from_selection(groups, pad_family, Selection::default())
    }

    #[must_use]
    pub(crate) fn from_selection(groups: Vec<Group>, pad_family: PadFamily, selection: Selection) -> Self {
        let (selected_group, selected_entry) = match groups.get(selection.group) {
            Some(group) if !group.items.is_empty() => (
                selection.group,
                selection.entry.min(group.items.len().saturating_sub(1)),
            ),
            _ => (
                groups
                    .iter()
                    .position(|group| !group.items.is_empty())
                    .unwrap_or_default(),
                0,
            ),
        };
        Self {
            groups,
            selected_group,
            selected_entry,
            pad_family,
        }
    }

    #[must_use]
    pub(crate) const fn selection(&self) -> Selection {
        Selection {
            group: self.selected_group,
            entry: self.selected_entry,
        }
    }

    #[must_use]
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    #[must_use]
    pub fn selected(&self) -> Option<(usize, usize)> {
        self.selected_item()
            .map(|_| (self.selected_group, self.selected_entry))
    }

    #[must_use]
    pub fn selected_item(&self) -> Option<&Item> {
        self.groups
            .get(self.selected_group)
            .and_then(|group| group.items.get(self.selected_entry))
    }

    #[must_use]
    pub const fn pad_family(&self) -> PadFamily {
        self.pad_family
    }

    fn positions(&self) -> Vec<(usize, usize)> {
        self.groups
            .iter()
            .enumerate()
            .flat_map(|(group_index, group)| {
                (0..group.items.len()).map(move |entry_index| (group_index, entry_index))
            })
            .collect()
    }

    fn move_entry(&mut self, forward: bool) {
        let positions = self.positions();
        let Some(total) = core::num::NonZeroUsize::new(positions.len()) else {
            return;
        };
        let current = positions
            .iter()
            .position(|position| *position == (self.selected_group, self.selected_entry))
            .unwrap_or_default();
        let next = if forward {
            current
                .saturating_add(1)
                .checked_rem(total.get())
                .unwrap_or_default()
        } else {
            current
                .checked_sub(1)
                .unwrap_or_else(|| total.get().saturating_sub(1))
        };
        if let Some((group, entry)) = positions.get(next).copied() {
            self.selected_group = group;
            self.selected_entry = entry;
        }
    }

    fn move_group(&mut self, forward: bool) {
        let non_empty: Vec<usize> = self
            .groups
            .iter()
            .enumerate()
            .filter_map(|(index, group)| (!group.items.is_empty()).then_some(index))
            .collect();
        let Some(total) = core::num::NonZeroUsize::new(non_empty.len()) else {
            return;
        };
        let current = non_empty
            .iter()
            .position(|index| *index == self.selected_group)
            .unwrap_or_default();
        let next = if forward {
            current
                .saturating_add(1)
                .checked_rem(total.get())
                .unwrap_or_default()
        } else {
            current
                .checked_sub(1)
                .unwrap_or_else(|| total.get().saturating_sub(1))
        };
        if let Some(group) = non_empty.get(next).copied() {
            self.selected_group = group;
            self.selected_entry = 0;
        }
    }

    pub fn button(&mut self, name: ButtonName, state: ButtonState) -> Response {
        if state != ButtonState::Pressed {
            return Response::Ignored;
        }
        if name == self.pad_family.button(Role::Back) {
            return Response::Closed;
        }
        if name == self.pad_family.button(Role::Confirm) {
            return Response::Run(
                self.selected_item()
                    .map_or(EntryAction::None, |item| item.action.clone()),
            );
        }
        match name {
            ButtonName::DpadDown => self.move_entry(true),
            ButtonName::DpadUp => self.move_entry(false),
            ButtonName::DpadRight => self.move_group(true),
            ButtonName::DpadLeft => self.move_group(false),
            ButtonName::South
            | ButtonName::East
            | ButtonName::North
            | ButtonName::West
            | ButtonName::LeftBumper
            | ButtonName::RightBumper
            | ButtonName::LeftTrigger
            | ButtonName::RightTrigger
            | ButtonName::Select
            | ButtonName::Start
            | ButtonName::Guide
            | ButtonName::Record
            | ButtonName::LeftStick
            | ButtonName::RightStick
            | ButtonName::Paddle1
            | ButtonName::Paddle2
            | ButtonName::Paddle3
            | ButtonName::PadCode(_)
            | ButtonName::Paddle4 => {}
        }
        Response::Moved
    }
}

fn from_ticker(command: CommandEntry) -> Item {
    Item {
        pad: command.pad,
        voice: command.voice,
        result: command.entry.result,
        action: match (command.action, command.confirmation) {
            (Some(action), Some(label)) => EntryAction::Confirm { action, label },
            (Some(action), None) => EntryAction::Protocol(action),
            (None, _) => EntryAction::None,
        },
    }
}

#[must_use]
pub(crate) fn build_groups(
    active: Option<&Context>,
    global: Option<&Context>,
    focused_app_id: Option<&str>,
    pad: PadFamily,
    level: crate::Level,
    modifier: Option<ButtonName>,
) -> Vec<Group> {
    let context_title = active
        .map(|context| context.label().unwrap_or_else(|| context.app_id()).to_owned())
        .or_else(|| focused_app_id.map(str::to_owned))
        .unwrap_or_else(|| "Focused context".into());
    let (context_entries, global_entries) = command_entries_for(active, global, pad, level, modifier);
    let context_items: Vec<Item> = context_entries.into_iter().map(from_ticker).collect();
    let mut global_items: Vec<Item> = global_entries.into_iter().map(from_ticker).collect();

    let passthrough_app = level == crate::Level::App && active.is_some_and(Context::passthrough);
    append_builtin_global(&mut global_items, &context_items, pad, level, passthrough_app);

    vec![
        Group {
            kind: GroupKind::Context,
            title: context_title,
            items: context_items,
        },
        Group {
            kind: GroupKind::Global,
            title: "Global".into(),
            items: global_items,
        },
    ]
}

fn builtin_item(pad: Vec<Piece>, voice: Option<&str>, label: &str, action: EntryAction) -> Item {
    Item {
        pad,
        voice: voice.map(str::to_owned),
        result: vec![Piece::Text(label.into())],
        action,
    }
}

fn builtin_sound_items(pad: PadFamily) -> [Item; 6] {
    let guide = pad.piece(ButtonName::Guide);
    let chord = |button| vec![guide.clone(), Piece::Text("+".into()), pad.piece(button)];
    [
        builtin_item(
            Vec::new(),
            Some(crate::phrases::MUTE.primary),
            "Mute",
            EntryAction::SetMute(true),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::UNMUTE.primary),
            "Unmute",
            EntryAction::SetMute(false),
        ),
        builtin_item(
            chord(ButtonName::West),
            None,
            "Toggle mute",
            EntryAction::ToggleMute,
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::MIC_MUTE.primary),
            "Microphone mute",
            EntryAction::SetMicrophoneMute(true),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::MIC_ON.primary),
            "Microphone on",
            EntryAction::SetMicrophoneMute(false),
        ),
        builtin_item(
            chord(ButtonName::North),
            None,
            "Toggle microphone mute",
            EntryAction::ToggleMicrophoneMute,
        ),
    ]
}

fn builtin_info_and_settings_items() -> [Item; 5] {
    [
        builtin_item(
            Vec::new(),
            Some(InfoItem::Time.voice_name()),
            "Time",
            EntryAction::ShowInfo(InfoItem::Time),
        ),
        builtin_item(
            Vec::new(),
            Some(InfoItem::Date.voice_name()),
            "Date",
            EntryAction::ShowInfo(InfoItem::Date),
        ),
        builtin_item(
            Vec::new(),
            Some(InfoItem::Battery.voice_name()),
            "Battery",
            EntryAction::ShowInfo(InfoItem::Battery),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::CONFIGURE.primary),
            "Configure context",
            EntryAction::ConfigureCurrentContext,
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::SETTINGS.primary),
            "Settings",
            EntryAction::OpenSettings,
        ),
    ]
}

fn builtin_layout_items() -> [Item; 7] {
    [
        builtin_item(
            Vec::new(),
            Some(crate::phrases::FULLSCREEN.primary),
            "Full screen",
            EntryAction::Protocol(Action::Layout {
                action: LayoutAction::ToggleFullscreen,
            }),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::FULL_WIDTH.primary),
            "Full width",
            EntryAction::Protocol(Action::Layout {
                action: LayoutAction::MaximizeColumn,
            }),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::MOVE_LEFT.primary),
            "Move left",
            EntryAction::Protocol(Action::Layout {
                action: LayoutAction::MoveColumnLeft,
            }),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::MOVE_RIGHT.primary),
            "Move right",
            EntryAction::Protocol(Action::Layout {
                action: LayoutAction::MoveColumnRight,
            }),
        ),
        builtin_item(Vec::new(), Some("workspace <n>"), "Workspace", EntryAction::None),
        builtin_item(
            Vec::new(),
            Some("send to workspace <n>"),
            "Send to workspace",
            EntryAction::None,
        ),
        builtin_item(
            Vec::new(),
            Some("send to workspace <n> and stay"),
            "Send to workspace and stay",
            EntryAction::None,
        ),
    ]
}

fn builtin_desktop_items() -> [Item; 3] {
    use crate::desktop::DesktopAction;
    [
        builtin_item(
            Vec::new(),
            Some(crate::phrases::SHOW_DESKTOP.primary),
            "Show desktop",
            EntryAction::Desktop(DesktopAction::Show),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::HIDE_DESKTOP.primary),
            "Hide desktop",
            EntryAction::Desktop(DesktopAction::Hide),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::TOGGLE_DESKTOP.primary),
            "Toggle desktop",
            EntryAction::Desktop(DesktopAction::Toggle),
        ),
    ]
}

fn builtin_clipboard_items() -> [Item; 4] {
    use crate::clipboard::ClipboardVerb;
    [
        builtin_item(
            Vec::new(),
            Some(crate::phrases::COPY.primary),
            "Copy",
            EntryAction::Clipboard(ClipboardVerb::Copy),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::CUT.primary),
            "Cut",
            EntryAction::Clipboard(ClipboardVerb::Cut),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::PASTE.primary),
            "Paste",
            EntryAction::Clipboard(ClipboardVerb::Paste),
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::SELECT_ALL.primary),
            "Select all",
            EntryAction::Clipboard(ClipboardVerb::SelectAll),
        ),
    ]
}

fn builtin_global_items(pad: PadFamily, level: crate::Level, passthrough_app: bool) -> Vec<Item> {
    let keyboard_pad = if passthrough_app {
        Vec::new()
    } else {
        vec![pad.piece(pad.button(Role::Keyboard))]
    };
    let mut items = vec![
        builtin_item(
            keyboard_pad,
            Some(crate::phrases::KEYBOARD.primary),
            "Keyboard",
            EntryAction::OpenKeyboard,
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::MOUSE.primary),
            "Mouse mode",
            EntryAction::ToggleMouseMode,
        ),
        builtin_item(
            Vec::new(),
            Some(crate::phrases::CLOSE.primary),
            "Close",
            EntryAction::Protocol(Action::Close),
        ),
    ];
    if level == crate::Level::App {
        items.push(builtin_item(
            Vec::new(),
            Some(crate::phrases::SCRATCH.primary),
            "Undo",
            EntryAction::Protocol(Action::UndoDictation),
        ));
    }
    items.extend(builtin_clipboard_items());
    items.extend(builtin_layout_items());
    items.extend(builtin_desktop_items());
    items.extend(builtin_sound_items(pad));
    items.extend(builtin_info_and_settings_items());
    for (goal, label) in [(Playback::Pause, "Pause media"), (Playback::Play, "Play media")] {
        items.push(builtin_item(
            Vec::new(),
            Some(goal.entry().primary),
            label,
            EntryAction::Playback(goal),
        ));
    }
    items
}

fn append_builtin_global(
    items: &mut Vec<Item>,
    context_items: &[Item],
    pad: PadFamily,
    level: crate::Level,
    passthrough_app: bool,
) {
    for item in builtin_global_items(pad, level, passthrough_app) {
        let already_present = context_items.iter().chain(items.iter()).any(|existing| {
            existing.voice.as_deref().is_some_and(|phrase| {
                item.voice
                    .as_deref()
                    .is_some_and(|voice| normalize_phrase(phrase) == normalize_phrase(voice))
            })
        });
        if !already_present {
            items.push(item);
        }
    }
}
