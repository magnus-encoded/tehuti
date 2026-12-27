use tehuti_protocol::{Action, ClipboardConfig, KeyName, Modifier, Text, normalize_phrase};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardVerb {
    Copy,
    Cut,
    Paste,
    SelectAll,
}

impl ClipboardVerb {
    #[must_use]
    pub fn parse(phrase: &str) -> Option<Self> {
        let normalized = normalize_phrase(phrase);
        if crate::phrases::COPY.matches(&normalized) {
            Some(Self::Copy)
        } else if crate::phrases::CUT.matches(&normalized) {
            Some(Self::Cut)
        } else if crate::phrases::PASTE.matches(&normalized) {
            Some(Self::Paste)
        } else if crate::phrases::SELECT_ALL.matches(&normalized) {
            Some(Self::SelectAll)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn unsupported_notice(self) -> &'static str {
        match self {
            Self::Copy => "COPY NOT SUPPORTED",
            Self::Cut => "CUT NOT SUPPORTED",
            Self::Paste => "PASTE NOT SUPPORTED",
            Self::SelectAll => "SELECT ALL NOT SUPPORTED",
        }
    }

    #[must_use]
    pub fn resolve(self, config: Option<&ClipboardConfig>, terminal: bool) -> Option<Action> {
        let configured = config.and_then(|table| match self {
            Self::Copy => table.copy.as_ref(),
            Self::Cut => table.cut.as_ref(),
            Self::Paste => table.paste.as_ref(),
            Self::SelectAll => table.select_all.as_ref(),
        });
        if let Some(action) = configured {
            return Some(action.action());
        }
        if terminal {
            match self {
                Self::Copy => Some(Action::Key {
                    key: KeyName::C,
                    mods: vec![Modifier::Ctrl, Modifier::Shift],
                }),
                Self::Paste => Some(Action::Key {
                    key: KeyName::V,
                    mods: vec![Modifier::Ctrl, Modifier::Shift],
                }),
                Self::Cut | Self::SelectAll => None,
            }
        } else {
            let key = match self {
                Self::Copy => KeyName::C,
                Self::Cut => KeyName::X,
                Self::Paste => KeyName::V,
                Self::SelectAll => KeyName::A,
            };
            Some(Action::Key {
                key,
                mods: vec![Modifier::Ctrl],
            })
        }
    }

    #[must_use]
    pub fn actions(self, config: Option<&ClipboardConfig>, focused: bool, terminal: bool) -> Vec<Action> {
        if !focused {
            return Vec::new();
        }
        if let Some(action) = self.resolve(config, terminal) {
            return vec![action];
        }
        Text::new(self.unsupported_notice().into())
            .ok()
            .map(|text| Action::Notice { text })
            .into_iter()
            .collect()
    }
}
