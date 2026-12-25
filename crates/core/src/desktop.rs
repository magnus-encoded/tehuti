#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopAction {
    Show,
    Hide,
    Toggle,
}

impl DesktopAction {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        use crate::phrases::{HIDE_DESKTOP, SHOW_DESKTOP, TOGGLE_DESKTOP};
        let normalized = tehuti_protocol::normalize_phrase(text);
        [
            (&SHOW_DESKTOP, Self::Show),
            (&HIDE_DESKTOP, Self::Hide),
            (&TOGGLE_DESKTOP, Self::Toggle),
        ]
        .into_iter()
        .find_map(|(entry, action)| entry.matches(&normalized).then_some(action))
    }

    #[must_use]
    pub const fn apply(self, shown: bool) -> bool {
        match self {
            Self::Show => true,
            Self::Hide => false,
            Self::Toggle => !shown,
        }
    }
}
