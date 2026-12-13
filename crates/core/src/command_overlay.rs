use crate::pad::{PadFamily, Role};
use crate::quick_info::InfoItem;
use crate::ticker::{CommandEntry, Piece, columns_command_entries, context_command_entries};
use tehuti_protocol::{Action, ButtonName, ButtonState, Context, KeyName, LayoutAction, normalize_phrase};

pub const VOICE_PHRASE: &str = "what can i say";

#[must_use]
pub fn is_open_phrase(phrase: &str) -> bool {
    normalize_phrase(phrase) == VOICE_PHRASE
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
    OpenKeyboard,
    ToggleMouseMode,
    ShowInfo(InfoItem),
    ToggleMute,
    ToggleMicrophoneMute,
    OpenSettings,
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
        let selected_group = groups
            .iter()
            .position(|group| !group.items.is_empty())
            .unwrap_or_default();
        Self {
            groups,
            selected_group,
            selected_entry: 0,
            pad_family,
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

    pub const fn set_pad_family(&mut self, family: PadFamily) {
        self.pad_family = family;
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
        action: command.action.map_or(EntryAction::None, EntryAction::Protocol),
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
    let context_items = active.map_or_else(Vec::new, |context| {
        context_command_entries(context, pad, level, modifier)
            .into_iter()
            .map(from_ticker)
            .collect()
    });

    let mut global_items: Vec<Item> = global.map_or_else(Vec::new, |context| {
        context_command_entries(context, pad, level, modifier)
            .into_iter()
            .map(from_ticker)
            .collect()
    });

    let confirm_button = pad.button(Role::Confirm);
    if global
        .and_then(|context| context.action_for(confirm_button))
        .is_none()
    {
        let enter = Action::Key {
            key: KeyName::Enter,
            mods: Vec::new(),
        };
        global_items.insert(
            0,
            Item {
                pad: vec![pad.piece(confirm_button)],
                voice: None,
                result: crate::ticker::action_pieces(&enter),
                action: EntryAction::Protocol(enter),
            },
        );
    }

    if level == crate::Level::Columns {
        global_items.extend(columns_command_entries(pad).into_iter().map(from_ticker));
    }

    append_builtin_global(&mut global_items, pad);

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

fn builtin_item(pad: Vec<Piece>, voice: &str, label: &str, action: EntryAction) -> Item {
    Item {
        pad,
        voice: Some(voice.into()),
        result: vec![Piece::Text(label.into())],
        action,
    }
}

fn builtin_global_items(pad: PadFamily) -> [Item; 11] {
    let guide = pad.piece(ButtonName::Guide);
    let chord = |button| vec![guide.clone(), Piece::Text("+".into()), pad.piece(button)];
    [
        builtin_item(
            vec![pad.piece(pad.button(Role::Keyboard))],
            "keyboard",
            "Keyboard",
            EntryAction::OpenKeyboard,
        ),
        builtin_item(
            Vec::new(),
            "mouse mode",
            "Mouse mode",
            EntryAction::ToggleMouseMode,
        ),
        builtin_item(Vec::new(), "close", "Close", EntryAction::Protocol(Action::Close)),
        builtin_item(
            Vec::new(),
            "full screen",
            "Full screen",
            EntryAction::Protocol(Action::Layout {
                action: LayoutAction::ToggleFullscreen,
            }),
        ),
        builtin_item(
            Vec::new(),
            "full width",
            "Full width",
            EntryAction::Protocol(Action::Layout {
                action: LayoutAction::MaximizeColumn,
            }),
        ),
        builtin_item(chord(ButtonName::West), "mute", "Mute", EntryAction::ToggleMute),
        builtin_item(
            chord(ButtonName::North),
            "microphone mute",
            "Microphone mute",
            EntryAction::ToggleMicrophoneMute,
        ),
        builtin_item(
            Vec::new(),
            InfoItem::Time.voice_name(),
            "Time",
            EntryAction::ShowInfo(InfoItem::Time),
        ),
        builtin_item(
            Vec::new(),
            InfoItem::Date.voice_name(),
            "Date",
            EntryAction::ShowInfo(InfoItem::Date),
        ),
        builtin_item(
            Vec::new(),
            InfoItem::Battery.voice_name(),
            "Battery",
            EntryAction::ShowInfo(InfoItem::Battery),
        ),
        builtin_item(Vec::new(), "configure", "Settings", EntryAction::OpenSettings),
    ]
}

fn append_builtin_global(items: &mut Vec<Item>, pad: PadFamily) {
    for item in builtin_global_items(pad) {
        let already_present = items.iter().any(|existing| {
            existing.voice.as_deref().is_some_and(|phrase| {
                item.voice
                    .as_deref()
                    .is_some_and(|voice| normalize_phrase(phrase) == voice)
            })
        });
        if !already_present {
            items.push(item);
        }
    }
}
