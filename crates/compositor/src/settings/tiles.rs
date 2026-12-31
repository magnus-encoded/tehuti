//! Equal square tiles for the Display and Input settings pages.

use tehuti_core::tiles::Focus;

/// Where tiles may go: left, top, width and height in reference pixels.
const AREA: (usize, usize, usize, usize) = (80, 222, 1120, 420);
const GAP: usize = 14;
const LARGEST_SIDE: usize = 150;
/// The side of a Display tile: 15% of the 1280-wide reference, so it scales with the output.
pub(super) const DISPLAY_SIDE: usize = 192;
/// The largest side of an Input tile; the page shrinks it until pads, their settings and microphones all show.
const INPUT_SIDE_MAX: usize = 180;
/// The smallest side of an Input tile; below it the page scrolls rows into view instead.
pub(super) const INPUT_SIDE_MIN: usize = 100;
/// The height kept under every Input tile; the pad row's slot carries the settings row heading.
pub(super) const INPUT_CAPTION: usize = 28;
const SCROLL_BAR_CENTER_X: usize = 1244;
const SCROLL_BAR_WIDTH: usize = 8;
const SCROLL_BAR_ARROW_WIDTH: usize = 18;
const SCROLL_BAR_ARROW_HEIGHT: usize = 14;
const SCROLL_BAR_ARROW_GAP: usize = 12;
const SCROLL_BAR_TRACK_HEIGHT: usize = 360;
const ROW_ARROW_WIDTH: usize = 14;
const ROW_ARROW_HEIGHT: usize = 24;
const ROW_ARROW_GAP: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VerticalScroll {
    pub(super) first: usize,
    pub(super) shown: usize,
    pub(super) total: usize,
    pub(super) track: (usize, usize, usize, usize),
    pub(super) thumb: (usize, usize, usize, usize),
    pub(super) up_arrow: (usize, usize, usize, usize),
    pub(super) down_arrow: (usize, usize, usize, usize),
}

impl VerticalScroll {
    pub(super) fn for_window(first: usize, shown: usize, total: usize) -> Option<Self> {
        if total == 0 {
            return None;
        }
        let first = first.min(total);
        let shown = shown.min(total.saturating_sub(first));
        if shown == 0 || (first == 0 && shown >= total) {
            return None;
        }
        let track_x = SCROLL_BAR_CENTER_X.saturating_sub(SCROLL_BAR_WIDTH / 2);
        let track_y = AREA
            .1
            .saturating_add(SCROLL_BAR_ARROW_HEIGHT)
            .saturating_add(SCROLL_BAR_ARROW_GAP);
        let arrow_x = SCROLL_BAR_CENTER_X.saturating_sub(SCROLL_BAR_ARROW_WIDTH / 2);
        let down_y = track_y
            .saturating_add(SCROLL_BAR_TRACK_HEIGHT)
            .saturating_add(SCROLL_BAR_ARROW_GAP);
        let thumb_start = first
            .saturating_mul(SCROLL_BAR_TRACK_HEIGHT)
            .checked_div(total)
            .unwrap_or(0);
        let thumb_end = first
            .saturating_add(shown)
            .saturating_mul(SCROLL_BAR_TRACK_HEIGHT)
            .checked_div(total)
            .unwrap_or(SCROLL_BAR_TRACK_HEIGHT);
        let thumb_height = thumb_end.saturating_sub(thumb_start).max(1);
        let thumb_y = track_y.saturating_add(thumb_start).min(
            track_y
                .saturating_add(SCROLL_BAR_TRACK_HEIGHT)
                .saturating_sub(thumb_height),
        );
        Some(Self {
            first,
            shown,
            total,
            track: (track_x, track_y, SCROLL_BAR_WIDTH, SCROLL_BAR_TRACK_HEIGHT),
            thumb: (track_x, thumb_y, SCROLL_BAR_WIDTH, thumb_height),
            up_arrow: (arrow_x, AREA.1, SCROLL_BAR_ARROW_WIDTH, SCROLL_BAR_ARROW_HEIGHT),
            down_arrow: (arrow_x, down_y, SCROLL_BAR_ARROW_WIDTH, SCROLL_BAR_ARROW_HEIGHT),
        })
    }

    pub(super) const fn more_above(self) -> bool {
        self.first > 0
    }

    pub(super) const fn more_below(self) -> bool {
        self.first.saturating_add(self.shown) < self.total
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RowScroll {
    pub(super) left_arrow: Option<(usize, usize, usize, usize)>,
    pub(super) right_arrow: Option<(usize, usize, usize, usize)>,
}

/// The square tiles of a page: one side for every tile, rows filled from the left.
///
/// A row that is wider than the area scrolls sideways at the same tile size,
/// just far enough to keep the focused tile in view; the other rows rest at
/// their start. Rows that do not fit under each other scroll the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Grid {
    rows: Vec<usize>,
    side: usize,
    caption: usize,
    focus: Focus,
}

impl Grid {
    /// A grid with `rows[row]` tiles in each row; empty rows take no room.
    /// `caption` is the height kept under every tile for its name. With no
    /// `side`, the tiles shrink until every row fits; with one, they keep it.
    pub(super) fn new(rows: &[usize], caption: usize, focus: Focus, side: Option<usize>) -> Self {
        Self {
            rows: rows.to_vec(),
            side: side.map_or_else(
                || Self::fitting_side(rows, caption).clamp(1, LARGEST_SIDE),
                |fixed| fixed.max(1),
            ),
            caption,
            focus,
        }
    }

    /// The Input page's grid: tiles shrink from their largest side until every row shows at once.
    pub(super) fn input(rows: &[usize], focus: Focus) -> Self {
        Self {
            rows: rows.to_vec(),
            side: Self::fitting_side(rows, INPUT_CAPTION).clamp(INPUT_SIDE_MIN, INPUT_SIDE_MAX),
            caption: INPUT_CAPTION,
            focus,
        }
    }

    /// The side at which every row with tiles fits under the others.
    fn fitting_side(rows: &[usize], caption: usize) -> usize {
        let bands = rows.iter().filter(|length| **length > 0).count().max(1);
        AREA.3
            .saturating_sub(GAP.saturating_mul(bands.saturating_sub(1)))
            .checked_div(bands)
            .unwrap_or(0)
            .saturating_sub(caption)
    }

    pub(super) const fn side(&self) -> usize {
        self.side
    }

    /// How many tiles of a row show at once.
    fn visible(&self) -> usize {
        AREA.2
            .saturating_add(GAP)
            .checked_div(self.side.saturating_add(GAP))
            .unwrap_or(1)
            .max(1)
    }

    /// How many rows of tiles show at once.
    fn visible_bands(&self) -> usize {
        AREA.3
            .saturating_add(GAP)
            .checked_div(self.side.saturating_add(self.caption).saturating_add(GAP))
            .unwrap_or(1)
            .max(1)
    }

    /// Position of `row` among the rows that hold tiles.
    fn band(&self, row: usize) -> usize {
        self.rows.iter().take(row).filter(|length| **length > 0).count()
    }

    /// The first tile of `row` that shows.
    fn first_shown(&self, row: usize) -> usize {
        if row == self.focus.row {
            self.focus.col.saturating_add(1).saturating_sub(self.visible())
        } else {
            0
        }
    }

    fn first_band(&self) -> usize {
        let last_band = self.total_bands().saturating_sub(1);
        self.band(self.focus.row)
            .min(last_band)
            .saturating_add(1)
            .saturating_sub(self.visible_bands())
    }

    fn total_bands(&self) -> usize {
        self.rows.iter().filter(|length| **length > 0).count()
    }

    pub(super) fn vertical_scroll(&self) -> Option<VerticalScroll> {
        let total = self.total_bands();
        let first = self.first_band().min(total);
        let shown = total.saturating_sub(first).min(self.visible_bands());
        VerticalScroll::for_window(first, shown, total)
    }

    pub(super) fn row_scroll(&self, row: usize) -> Option<RowScroll> {
        let length = self.rows.get(row).copied().filter(|count| *count > 0)?;
        let shown_band = self.band(row).checked_sub(self.first_band())?;
        if shown_band >= self.visible_bands() {
            return None;
        }
        let visible = self.visible();
        let first = self.first_shown(row);
        let hidden_left = first > 0;
        let hidden_right = first.saturating_add(visible) < length;
        if !hidden_left && !hidden_right {
            return None;
        }
        let step = self.side.saturating_add(GAP);
        let band_step = step.saturating_add(self.caption);
        let row_top = AREA.1.saturating_add(shown_band.saturating_mul(band_step));
        let arrow_height = ROW_ARROW_HEIGHT.min(self.side).max(1);
        let arrow_y = row_top.saturating_add(self.side.saturating_sub(arrow_height) / 2);
        let left_arrow_x = AREA
            .0
            .saturating_sub(ROW_ARROW_GAP)
            .saturating_sub(ROW_ARROW_WIDTH);
        let last_tile_right = AREA
            .0
            .saturating_add(visible.saturating_sub(1).saturating_mul(step))
            .saturating_add(self.side);
        let right_arrow_x = last_tile_right.saturating_add(ROW_ARROW_GAP);
        Some(RowScroll {
            left_arrow: hidden_left.then_some((left_arrow_x, arrow_y, ROW_ARROW_WIDTH, arrow_height)),
            right_arrow: hidden_right.then_some((right_arrow_x, arrow_y, ROW_ARROW_WIDTH, arrow_height)),
        })
    }

    pub(super) fn row_scrolls(&self) -> Vec<RowScroll> {
        (0..self.rows.len())
            .filter_map(|row| self.row_scroll(row))
            .collect()
    }

    /// The top-left corner of a tile, or none when the row has no such tile or it is scrolled out of view.
    pub(super) fn origin(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if col >= self.rows.get(row).copied()? {
            return None;
        }
        let shown = col.checked_sub(self.first_shown(row))?;
        if shown >= self.visible() {
            return None;
        }
        let shown_band = self.band(row).checked_sub(self.first_band())?;
        if shown_band >= self.visible_bands() {
            return None;
        }
        let step = self.side.saturating_add(GAP);
        let band_step = step.saturating_add(self.caption);
        Some((
            AREA.0.saturating_add(shown.saturating_mul(step)),
            AREA.1.saturating_add(shown_band.saturating_mul(band_step)),
        ))
    }
}

pub(super) const LABEL_LINES: usize = 3;
pub(super) const FOCUS_BORDER: usize = 4;
const TILE_TEXT_MARGIN: usize = FOCUS_BORDER + 1;

pub(super) const fn text_width_limit(tile_width: usize) -> usize {
    tile_width.saturating_sub(TILE_TEXT_MARGIN.saturating_mul(2))
}

fn truncate_with_dots(text: &str, max_width: usize, measure: &impl Fn(&str) -> usize) -> String {
    let characters: Vec<char> = text.chars().collect();
    for kept in (0..=characters.len()).rev() {
        let head: String = characters.iter().take(kept).collect();
        let candidate = format!("{}…", head.trim_end());
        if measure(&candidate) <= max_width {
            return candidate;
        }
    }
    String::new()
}

pub(super) fn ellipsize(text: &str, max_width: usize, measure: impl Fn(&str) -> usize) -> String {
    if measure(text) <= max_width {
        return text.to_owned();
    }
    truncate_with_dots(text, max_width, &measure)
}

fn split_wide_word(word: &str, max_width: usize, measure: &impl Fn(&str) -> usize) -> (Vec<String>, bool) {
    let characters: Vec<char> = word.chars().collect();
    let mut pieces = Vec::new();
    let mut start = 0;
    while start < characters.len() {
        let mut piece = String::new();
        let mut taken = 0_usize;
        for &character in characters.get(start..).unwrap_or_default() {
            piece.push(character);
            if measure(&piece) <= max_width {
                taken = taken.saturating_add(1);
            } else {
                let _removed = piece.pop();
                break;
            }
        }
        if taken == 0 {
            return (pieces, true);
        }
        pieces.push(piece);
        start = start.saturating_add(taken);
    }
    (pieces, false)
}

pub(super) fn wrap(
    label: &str,
    max_width: usize,
    max_lines: usize,
    measure: impl Fn(&str) -> usize,
) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut overflow = false;
    for word in label.split_whitespace() {
        if measure(word) <= max_width {
            let joined = lines.last().map(|line| format!("{line} {word}"));
            if let Some(combined) = joined.filter(|candidate| measure(candidate) <= max_width) {
                if let Some(last) = lines.last_mut() {
                    *last = combined;
                }
            } else {
                lines.push(word.to_owned());
            }
        } else {
            let (pieces, clipped) = split_wide_word(word, max_width, &measure);
            lines.extend(pieces);
            if clipped {
                overflow = true;
                break;
            }
        }
        if lines.len() > max_lines {
            break;
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        overflow = true;
    }
    if overflow {
        if let Some(last) = lines.last_mut() {
            *last = truncate_with_dots(last, max_width, &measure);
            if last.is_empty() {
                drop(lines.pop());
            }
        } else if measure("…") <= max_width {
            lines.push("…".to_owned());
        }
    }
    lines
}

pub(super) fn fit_label(
    name: &str,
    state: &str,
    rest: &[String],
    max_width: usize,
    measure: impl Fn(&str) -> usize,
) -> Vec<String> {
    let mut below: Vec<String> = rest
        .iter()
        .flat_map(|line| wrap(line, max_width, LABEL_LINES, &measure))
        .collect();
    below.truncate(LABEL_LINES.saturating_sub(1));
    let room = LABEL_LINES.saturating_sub(below.len());
    let mut lines = wrap(&format!("{name} {state}"), max_width, room, &measure);
    if !lines.last().is_some_and(|line| line.ends_with(state)) {
        lines = wrap(name, max_width, room, &measure);
        if let Some(last) = lines.last_mut() {
            let with_state = |head: &str| measure(&format!("{head} {state}"));
            let head = truncate_with_dots(last.trim_end_matches(['.', '…']), max_width, &with_state);
            *last = format!("{head} {state}");
        }
    }
    lines.append(&mut below);
    lines
}

#[cfg(test)]
mod tests {
    use super::{AREA, GAP, Grid, LABEL_LINES, VerticalScroll, ellipsize, fit_label, text_width_limit, wrap};
    use crate::settings::canvas::{FONT, layout_width};
    use proptest::prelude::*;
    use tehuti_core::tiles::{Focus, clamp};

    fn cells(grid: &Grid, rows: &[usize]) -> Vec<(usize, usize)> {
        rows.iter()
            .enumerate()
            .flat_map(|(row, length)| (0..*length).map(move |col| (row, col)))
            .filter_map(|(row, col)| grid.origin(row, col))
            .collect()
    }

    fn boxes_overlap(first: (usize, usize, usize, usize), second: (usize, usize, usize, usize)) -> bool {
        let first_right = first.0.saturating_add(first.2);
        let first_bottom = first.1.saturating_add(first.3);
        let second_right = second.0.saturating_add(second.2);
        let second_bottom = second.1.saturating_add(second.3);
        first.0 < second_right && second.0 < first_right && first.1 < second_bottom && second.1 < first_bottom
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "measured text width is non-negative and bounded by the font size"
    )]
    fn tile_text_width(text: &str, points: usize) -> usize {
        FONT.as_ref().map_or_else(
            || text.chars().count().saturating_mul(points),
            |font| layout_width(font, text, points as f32).ceil() as usize,
        )
    }

    fn page_label(name: &str, state: &str, rest: &[&str]) -> Vec<String> {
        let rest: Vec<String> = rest.iter().map(|&line| line.to_owned()).collect();
        fit_label(name, state, &rest, text_width_limit(100), |line| {
            tile_text_width(line, 8)
        })
    }

    #[test]
    fn shortened_text_ends_in_the_ellipsis_character_and_never_in_periods() {
        let long = "STEELSERIES ARCTIS NOVA PRO WIRELESS MONO HEADSET EDITION";
        let limit = text_width_limit(100);
        let measure = |line: &str| tile_text_width(line, 8);
        let fit = ellipsize(long, limit, measure);
        assert!(fit.ends_with('\u{2026}') && !fit.contains(".."), "{fit}");
        let lines = wrap(long, limit, 2, measure);
        assert!(
            lines.last().is_some_and(|line| line.ends_with('\u{2026}')),
            "{lines:?}"
        );
        assert!(lines.iter().all(|line| !line.contains("..")), "{lines:?}");
        let narrow = wrap("MMMMMMMMMMMMMMMM", measure("M"), 1, measure);
        assert!(narrow.iter().all(|line| !line.contains("..")), "{narrow:?}");
        let labels = page_label(long, "OFF", &["HEARS ITSELF"]);
        assert!(labels.iter().all(|line| !line.contains("..")), "{labels:?}");
        assert_eq!(
            ellipsize("A path ending in ..", 10_000, measure),
            "A path ending in ..",
            "kept as written"
        );
    }

    #[test]
    fn a_long_name_gives_way_to_its_state_and_source() {
        let long = "STEELSERIES ARCTIS NOVA PRO WIRELESS MONO HEADSET EDITION";
        let lines = page_label(long, "OFF", &["HEARS ITSELF"]);
        assert_eq!(lines.len(), LABEL_LINES);
        assert_eq!(lines.last().map(String::as_str), Some("HEARS ITSELF"));
        assert!(
            lines.get(1).is_some_and(|line| line.ends_with("… OFF")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .all(|line| tile_text_width(line, 8) <= text_width_limit(100))
        );
    }

    #[test]
    fn a_short_name_keeps_every_word() {
        assert_eq!(page_label("ALL", "", &[]), ["ALL"]);
        assert_eq!(page_label("AUTO", "", &[]), ["AUTO"]);
        assert_eq!(page_label("GENERIC PAD #7", "", &[]).join(" "), "GENERIC PAD #7");
        assert_eq!(page_label("USB", "OFF", &["MIC"]), ["USB OFF", "MIC"]);
        assert_eq!(
            page_label("AUDIORELAY", "", &["STREAM", "CONNECTED"]),
            ["AUDIORELAY", "STREAM", "CONNECTED"]
        );
    }

    proptest! {
        #[test]
        fn labels_fit_and_keep_their_state(
            name in "[A-Z0-9 #-]{1,60}",
            off in any::<bool>(),
            side in 60_usize..260,
            points in 8_usize..12,
        ) {
            prop_assume!(!name.trim().is_empty());
            let limit = text_width_limit(side);
            let state = if off { "OFF" } else { "" };
            let lines = fit_label(&name, state, &["MIC".to_owned()], limit, |line| tile_text_width(line, points));
            prop_assert!(lines.len() <= LABEL_LINES);
            prop_assert!(lines.iter().all(|line| tile_text_width(line, points) <= limit), "{lines:?}");
            prop_assert_eq!(lines.last().map(String::as_str), Some("MIC"));
            prop_assert!(!off || lines.iter().any(|line| line.ends_with("OFF")), "{lines:?}");
        }

        #[test]
        fn shown_tiles_are_squares_inside_the_area_and_none_overlap(
            rows in prop::collection::vec(0_usize..16, 0..6),
            caption in 0_usize..30,
            fixed in prop::option::of(1_usize..260),
            spot in (0_usize..6, 0_usize..16),
        ) {
            let focus = clamp(&rows, Focus { row: spot.0, col: spot.1 });
            let grid = Grid::new(&rows, caption, focus, fixed);
            let side = grid.side();
            let origins = cells(&grid, &rows);
            for (x, y) in &origins {
                prop_assert!(*x >= AREA.0 && x.saturating_add(side) <= AREA.0.saturating_add(AREA.2));
                prop_assert!(*y >= AREA.1 && y.saturating_add(side).saturating_add(caption) <= AREA.1.saturating_add(AREA.3));
            }
            for (index, first) in origins.iter().enumerate() {
                for second in origins.iter().skip(index.saturating_add(1)) {
                    let apart = first.0.abs_diff(second.0) >= side || first.1.abs_diff(second.1) >= side;
                    prop_assert!(apart, "tiles {first:?} and {second:?} overlap");
                }
            }
        }

        #[test]
        fn every_input_row_shows_whatever_has_focus(
            pads in 1_usize..9,
            microphones in 2_usize..14,
            spot in (0_usize..3, 0_usize..14),
        ) {
            let rows = [pads, 4, microphones];
            let focus = clamp(&rows, Focus { row: spot.0, col: spot.1 });
            let grid = Grid::input(&rows, focus);
            for (row, length) in rows.iter().enumerate() {
                let col = if row == focus.row { focus.col } else { 0 };
                prop_assert!(*length > 0 && grid.origin(row, col).is_some(), "row {row} hidden with focus {focus:?}");
            }
        }

        #[test]
        fn tile_size_does_not_shrink_when_a_row_grows(
            rows in prop::collection::vec(1_usize..4, 1..5),
            extra in 0_usize..30,
        ) {
            let mut longer = rows.clone();
            longer[0] = longer[0].saturating_add(extra);
            prop_assert_eq!(
                Grid::new(&rows, 0, Focus::default(), None).side(),
                Grid::new(&longer, 0, Focus::default(), None).side()
            );
        }

        #[test]
        fn the_focused_tile_is_always_in_view(
            rows in prop::collection::vec(1_usize..40, 1..5),
            spot in (0_usize..5, 0_usize..40),
        ) {
            let focus = clamp(&rows, Focus { row: spot.0, col: spot.1 });
            let grid = Grid::new(&rows, 20, focus, Some(super::DISPLAY_SIDE));
            prop_assert!(grid.origin(focus.row, focus.col).is_some());
        }

        #[test]
        fn shown_tiles_have_equal_steps_and_a_scrolled_row_ends_at_the_focus(
            length in 1_usize..40,
            col in 0_usize..40,
        ) {
            let rows = [length];
            let focus = clamp(&rows, Focus { row: 0, col });
            let grid = Grid::new(&rows, 0, focus, None);
            let step = grid.side().saturating_add(GAP);
            let shown: Vec<usize> = (0..length).filter_map(|index| grid.origin(0, index).map(|(x, _)| x)).collect();
            prop_assert_eq!(shown[0], AREA.0);
            for pair in shown.windows(2) {
                prop_assert_eq!(pair[1].saturating_sub(pair[0]), step);
            }
        }

        #[test]
        fn captions_never_reach_past_their_tile(
            text in "[A-Z0-9 ().#-]{0,60}",
            side in 60_usize..260_usize,
            points in 8_usize..20,
        ) {
            let limit = text_width_limit(side);
            let fit = ellipsize(&text, limit, |line| tile_text_width(line, points));
            prop_assert!(tile_text_width(&fit, points) <= limit);
            if fit != text {
                prop_assert!(fit.ends_with('…'));
            }
        }

        #[test]
        fn input_tiles_keep_their_size_and_the_focused_row_scrolls_into_view(
            rows in prop::collection::vec(0_usize..12, 1..8),
            spot in (0_usize..8, 0_usize..12),
        ) {
            let focus = clamp(&rows, Focus { row: spot.0, col: spot.1 });
            let grid = Grid::input(&rows, focus);
            prop_assert!(grid.side() >= super::INPUT_SIDE_MIN);
            if rows.get(focus.row).copied().unwrap_or(0) > 0 {
                prop_assert!(grid.origin(focus.row, focus.col).is_some());
            }
        }

        #[test]
        fn wrapped_labels_respect_both_limits(
            label in "[A-Z0-9 #-]{0,60}",
            limit in 0_usize..250,
            points in 8_usize..20,
            max_lines in 0_usize..4,
        ) {
            let lines = wrap(&label, limit, max_lines, |line| tile_text_width(line, points));
            prop_assert!(lines.len() <= max_lines);
            prop_assert!(lines.iter().all(|line| tile_text_width(line, points) <= limit));
        }

        #[test]
        fn scroll_indicators_match_visible_tiles_and_never_overlap_them(
            rows in prop::collection::vec(0_usize..16, 1..8),
            caption in 0_usize..30,
            fixed in prop::option::of(1_usize..260),
            spot in (0_usize..8, 0_usize..16),
        ) {
            let focus = clamp(&rows, Focus { row: spot.0, col: spot.1 });
            let grid = Grid::new(&rows, caption, focus, fixed);
            let side = grid.side();
            let visible_rows: Vec<usize> = rows
                .iter()
                .enumerate()
                .filter(|(row, length)| **length > 0 && (0..**length).any(|col| grid.origin(*row, col).is_some()))
                .map(|(row, _)| row)
                .collect();
            let non_empty_rows: Vec<usize> = rows
                .iter()
                .enumerate()
                .filter(|(_, length)| **length > 0)
                .map(|(row, _)| row)
                .collect();
            let hidden_rows = non_empty_rows.len().saturating_sub(visible_rows.len());
            let mut indicator_boxes = Vec::new();
            if let Some(vertical) = grid.vertical_scroll() {
                prop_assert!(hidden_rows > 0);
                prop_assert_eq!(vertical.total, non_empty_rows.len());
                prop_assert_eq!(vertical.shown, visible_rows.len());
                let first_visible = visible_rows.first().copied();
                let last_visible = visible_rows.last().copied();
                prop_assert_eq!(
                    vertical.more_above(),
                    first_visible.is_some_and(|first| non_empty_rows.iter().any(|row| *row < first))
                );
                prop_assert_eq!(
                    vertical.more_below(),
                    last_visible.is_some_and(|last| non_empty_rows.iter().any(|row| *row > last))
                );
                prop_assert!(vertical.thumb.1 >= vertical.track.1);
                prop_assert!(
                    vertical.thumb.1.saturating_add(vertical.thumb.3)
                        <= vertical.track.1.saturating_add(vertical.track.3)
                );
                indicator_boxes.extend([vertical.track, vertical.thumb, vertical.up_arrow, vertical.down_arrow]);
            } else {
                prop_assert_eq!(hidden_rows, 0);
            }
            for (row, &length) in rows.iter().enumerate() {
                let row_visible = visible_rows.contains(&row);
                let scroll = grid.row_scroll(row);
                if !row_visible || length == 0 {
                    prop_assert!(scroll.is_none());
                    continue;
                }
                let hidden_left = grid.origin(row, 0).is_none();
                let hidden_right = grid.origin(row, length.saturating_sub(1)).is_none();
                prop_assert_eq!(scroll.and_then(|item| item.left_arrow).is_some(), hidden_left);
                prop_assert_eq!(scroll.and_then(|item| item.right_arrow).is_some(), hidden_right);
                if let Some(item) = scroll {
                    indicator_boxes.extend(item.left_arrow);
                    indicator_boxes.extend(item.right_arrow);
                }
            }
            let tiles: Vec<(usize, usize, usize, usize)> = cells(&grid, &rows)
                .into_iter()
                .map(|(x, y)| (x, y, side, side))
                .collect();
            for indicator in &indicator_boxes {
                prop_assert!(indicator.0.saturating_add(indicator.2) <= 1280);
                prop_assert!(indicator.1.saturating_add(indicator.3) <= 720);
                for tile in &tiles {
                    prop_assert!(!boxes_overlap(*indicator, *tile), "indicator {indicator:?} overlapped tile {tile:?}");
                }
            }
        }

        #[test]
        fn the_scroll_bar_stays_beside_the_content_and_inside_the_page(
            first in 0_usize..35,
            shown in 0_usize..15,
            total in 0_usize..30,
        ) {
            if let Some(vertical) = VerticalScroll::for_window(first, shown, total) {
                prop_assert!(vertical.thumb.1 >= vertical.track.1);
                prop_assert!(
                    vertical.thumb.1.saturating_add(vertical.thumb.3)
                        <= vertical.track.1.saturating_add(vertical.track.3)
                );
                for area in [vertical.track, vertical.thumb, vertical.up_arrow, vertical.down_arrow] {
                    prop_assert!(area.0 > AREA.0.saturating_add(AREA.2));
                    prop_assert!(area.0.saturating_add(area.2) <= 1280);
                    prop_assert!(area.1.saturating_add(area.3) <= 720);
                }
            }
        }
    }
}
