use tehuti_protocol::ButtonName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Clock,
    Date,
    Battery,
    Sound,
    Mic,
    Brightness,
}

impl Item {
    pub const ALL: [Self; 6] = [
        Self::Clock,
        Self::Date,
        Self::Battery,
        Self::Sound,
        Self::Mic,
        Self::Brightness,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Clock => "clock",
            Self::Date => "date",
            Self::Battery => "battery",
            Self::Sound => "sound",
            Self::Mic => "mic",
            Self::Brightness => "brightness",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corner(Vec<Item>);

impl Default for Corner {
    fn default() -> Self {
        Self(vec![Item::Clock])
    }
}

impl FromIterator<Item> for Corner {
    fn from_iter<T: IntoIterator<Item = Item>>(items: T) -> Self {
        let mut unique = Vec::new();
        for item in items {
            if !unique.contains(&item) {
                unique.push(item);
            }
        }
        Self(unique)
    }
}

impl Corner {
    #[must_use]
    pub fn items(&self) -> &[Item] {
        &self.0
    }

    #[must_use]
    pub fn position(&self, item: Item) -> Option<usize> {
        self.0.iter().position(|selected| *selected == item)
    }

    pub(crate) fn edit(&self, col: usize, button: ButtonName, confirm: ButtonName) -> Option<Self> {
        let item = *Item::ALL.get(col)?;
        let mut next = self.clone();
        let position = self.position(item);
        if button == confirm {
            if let Some(index) = position {
                let _removed = next.0.remove(index);
            } else {
                next.0.push(item);
            }
        } else {
            let index = position?;
            let other = if button == ButtonName::LeftBumper {
                index.checked_sub(1)?
            } else if button == ButtonName::RightBumper {
                index.checked_add(1).filter(|other| *other < self.0.len())?
            } else {
                return None;
            };
            next.0.swap(index, other);
        }
        Some(next)
    }
}
