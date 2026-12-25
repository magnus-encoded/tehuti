use tehuti_core::bar_corner::Reading;

pub(super) const SIZE: usize = 20;
const NORMAL_COLOUR: [u8; 4] = [239, 235, 229, 255];
const MUTED_COLOUR: [u8; 4] = [72, 84, 240, 255];
pub(super) const DIVIDER_COLOUR: [u8; 4] = [160, 142, 128, 255];

pub(super) fn pixel(reading: &Reading, column: usize, row: usize) -> Option<[u8; 4]> {
    if column >= SIZE || row >= SIZE {
        return None;
    }
    match reading {
        Reading::Sound { muted } => {
            speaker(*muted, column, row).then_some(if *muted { MUTED_COLOUR } else { NORMAL_COLOUR })
        }
        Reading::Mic { muted } => {
            microphone(*muted, column, row).then_some(if *muted { MUTED_COLOUR } else { NORMAL_COLOUR })
        }
        Reading::Battery(percent) => battery(*percent, column, row).then_some(NORMAL_COLOUR),
        Reading::Brightness(_) => sun(column, row).then_some(NORMAL_COLOUR),
        Reading::Clock(_) | Reading::Date(_) => None,
    }
}

fn on_slash(column: usize, row: usize) -> bool {
    (2..=17).contains(&column)
        && (2..=17).contains(&row)
        && (column == row || column == row.saturating_add(1))
}

fn slash_gap(column: usize, row: usize) -> bool {
    (1..=18).contains(&column)
        && (1..=18).contains(&row)
        && (row == column.saturating_add(1) || column == row.saturating_add(2))
}

fn half_from_centre(index: usize) -> i32 {
    i32::try_from(index)
        .unwrap_or_default()
        .saturating_mul(2)
        .saturating_sub(19)
}

fn speaker(muted: bool, column: usize, row: usize) -> bool {
    let body = speaker_cone(column, row);
    if muted {
        on_slash(column, row) || (body && !slash_gap(column, row))
    } else {
        body || speaker_waves(column, row)
    }
}

fn speaker_cone(column: usize, row: usize) -> bool {
    if (2..=5).contains(&column) && (7..=12).contains(&row) {
        return true;
    }
    if (6..=10).contains(&column) {
        let spread = column.saturating_sub(5);
        let top = 7usize.saturating_sub(spread);
        let bottom = 12usize.saturating_add(spread);
        return (top..=bottom).contains(&row);
    }
    false
}

fn speaker_waves(column: usize, row: usize) -> bool {
    let Some(offset) = column.checked_sub(10) else {
        return false;
    };
    let horizontal = i32::try_from(offset).unwrap_or_default().saturating_mul(2);
    let vertical = half_from_centre(row);
    let dist_sq = horizontal
        .saturating_mul(horizontal)
        .saturating_add(vertical.saturating_mul(vertical));
    let inner = column >= 13 && (6..=13).contains(&row) && (58..=88).contains(&dist_sq);
    let outer = column >= 15 && (3..=16).contains(&row) && (204..=270).contains(&dist_sq);
    inner || outer
}

fn microphone(muted: bool, column: usize, row: usize) -> bool {
    let body = microphone_body(column, row);
    if muted {
        on_slash(column, row) || (body && !slash_gap(column, row))
    } else {
        body
    }
}

fn microphone_body(column: usize, row: usize) -> bool {
    let capsule = ((row == 2 || row == 11) && (8..=11).contains(&column))
        || ((3..=10).contains(&row) && (7..=12).contains(&column));
    let arms = (column == 4 || column == 5 || column == 14 || column == 15) && (8..=10).contains(&row);
    let cradle_arc = (10..=14).contains(&row) && {
        let horizontal = half_from_centre(column);
        let vertical = half_from_centre(row);
        let dist_sq = horizontal
            .saturating_mul(horizontal)
            .saturating_add(vertical.saturating_mul(vertical));
        (68..=130).contains(&dist_sq)
    };
    let stem = (9..=10).contains(&column) && (15..=16).contains(&row);
    let base = (6..=13).contains(&column) && (17..=18).contains(&row);
    capsule || arms || cradle_arc || stem || base
}

fn battery(percent: u8, column: usize, row: usize) -> bool {
    let in_body = (1..=16).contains(&column) && (5..=14).contains(&row);
    let in_cavity = (3..=14).contains(&column) && (7..=12).contains(&row);
    let border = in_body && !in_cavity;
    let terminal = (17..=18).contains(&column) && (8..=11).contains(&row);
    let filled = usize::from(percent.min(100))
        .saturating_mul(10)
        .saturating_add(50)
        / 100;
    let charge = (8..=11).contains(&row) && column >= 4 && column < 4usize.saturating_add(filled);
    border || terminal || charge
}

fn sun(column: usize, row: usize) -> bool {
    let horizontal = half_from_centre(column).unsigned_abs();
    let vertical = half_from_centre(row).unsigned_abs();
    let dist_sq = horizontal
        .saturating_mul(horizontal)
        .saturating_add(vertical.saturating_mul(vertical));
    let disc = dist_sq <= 64;
    let cardinal = (horizontal == 1 && (13..=17).contains(&vertical))
        || (vertical == 1 && (13..=17).contains(&horizontal));
    let diagonal = horizontal.abs_diff(vertical) <= 2
        && (9..=13).contains(&horizontal)
        && (9..=13).contains(&vertical)
        && (130..=340).contains(&dist_sq);
    disc || cardinal || diagonal
}
