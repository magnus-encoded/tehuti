use tehuti_protocol::ButtonName;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    Speaker { muted: bool },
    Mic { muted: bool },
    Battery,
    Sun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    Clock(String),
    Date(String),
    Battery(u8),
    Brightness(u8),
    Sound { muted: bool },
    Mic { muted: bool },
}

impl Reading {
    #[must_use]
    pub const fn symbol(&self) -> Option<Symbol> {
        match self {
            Self::Clock(_) | Self::Date(_) => None,
            Self::Battery(_) => Some(Symbol::Battery),
            Self::Brightness(_) => Some(Symbol::Sun),
            Self::Sound { muted } => Some(Symbol::Speaker { muted: *muted }),
            Self::Mic { muted } => Some(Symbol::Mic { muted: *muted }),
        }
    }

    #[must_use]
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Clock(value) | Self::Date(value) => Some(value.clone()),
            Self::Battery(percent) | Self::Brightness(percent) => Some(format!("{percent}%")),
            Self::Sound { .. } | Self::Mic { .. } => None,
        }
    }
}

#[must_use]
pub fn short_date(date: &str) -> String {
    let mut parts = date.split_ascii_whitespace();
    let (Some(weekday), Some(iso), None) = (parts.next(), parts.next(), parts.next()) else {
        return date.to_owned();
    };
    let mut fields = iso.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return date.to_owned();
    };
    if year.len() != 4 || !year.bytes().all(|byte| byte.is_ascii_digit()) {
        return date.to_owned();
    }
    let Ok(month_index) = month.parse::<usize>() else {
        return date.to_owned();
    };
    let Some(month_name) = month_index.checked_sub(1).and_then(|index| MONTHS.get(index)) else {
        return date.to_owned();
    };
    let Ok(day_number) = day.parse::<u8>() else {
        return date.to_owned();
    };
    if !(1..=31).contains(&day_number) {
        return date.to_owned();
    }
    format!("{weekday} {day_number} {month_name}")
}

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
