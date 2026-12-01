//! Artwork for the shared choice overlay: diamond, double diamond and list.

use crate::settings::canvas::Canvas;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ImportMem, Renderer,
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            },
        },
    },
    output::Output,
    utils::Transform,
};
use tehuti_core::{
    choice::{Entry, Layout, Open, Slot},
    pad::{PadFamily, Role},
    ticker::{Direction, Piece, Rgb, Shape},
};

const WHITE: [u8; 4] = [240, 236, 229, 255];
const DIM: [u8; 4] = [151, 143, 132, 255];
const FAINT: [u8; 4] = [70, 64, 58, 255];
const EDGE: [u8; 4] = [98, 86, 72, 255];
const PANEL: [u8; 4] = [30, 24, 20, 240];
const CARD: [u8; 4] = [46, 38, 32, 250];
const EMPTY_CARD: [u8; 4] = [26, 22, 18, 160];
const LIVE: [u8; 4] = [119, 88, 36, 255];
const BUTTON: [u8; 4] = [34, 30, 28, 255];

const REFERENCE: (usize, usize) = (1920, 1080);
const CARD_WIDTH: usize = 270;
const CARD_HEIGHT: usize = 92;
/// Horizontal distance from a diamond's centre to the inner edge of its West and East cards.
const ARM: usize = 30;
const GLYPH: usize = 32;
const QUESTION_SIZE: usize = 30;
const LABEL_SIZE: usize = 26;
const STATE_SIZE: usize = 18;
const LIST_LEFT: usize = 640;
const LIST_WIDTH: usize = 640;
const LIST_ROW: usize = 64;
const LIST_HEADER: usize = 84;
const LIST_FOOTER: usize = 60;
/// Space kept clear for the powerline under the overlay.
const BAR_CLEARANCE: usize = 72;

#[derive(Debug, Default)]
pub struct Buffer {
    cached: Option<Artwork>,
}

#[derive(Debug)]
struct Artwork {
    open: Open,
    family: PadFamily,
    size: (i32, i32),
    buffer: MemoryRenderBuffer,
}

impl Buffer {
    /// # Errors
    /// Returns the renderer's memory import error.
    pub fn element<R>(
        &mut self,
        renderer: &mut R,
        compositor: &crate::state::Compositor,
        output: &Output,
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let Some(mode) = output.current_mode() else {
            return Ok(None);
        };
        let preview = compositor.guide_preview().map(guide_choice);
        let Some(open) = compositor
            .choice()
            .filter(|open| open.is_open())
            .or(preview.as_ref())
        else {
            self.cached = None;
            return Ok(None);
        };
        let size = (mode.size.w, mode.size.h);
        let family = compositor.pad_family();
        if self.cached.as_ref().is_none_or(|previous| {
            previous.open != *open || previous.family != family || previous.size != size
        }) {
            self.cached = raster(open, family, size).map(|pixels| Artwork {
                open: open.clone(),
                family,
                size,
                buffer: MemoryRenderBuffer::from_slice(
                    &pixels,
                    Fourcc::Argb8888,
                    size,
                    1,
                    Transform::Normal,
                    None,
                ),
            });
        }
        let Some(Artwork { buffer, .. }) = &self.cached else {
            return Ok(None);
        };
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (0.0, 0.0),
            buffer,
            None,
            Some(smithay::utils::Rectangle::from_size(
                (f64::from(size.0), f64::from(size.1)).into(),
            )),
            Some(crate::scale::logical_size(
                mode.size,
                output.current_scale().integer_scale(),
            )),
            Kind::Unspecified,
        )
        .map(Some)
    }
}

fn guide_choice(chords: tehuti_core::guide_preview::ChordSet) -> Open {
    use tehuti_core::guide_preview::{ChordSymbol, FACE_BUTTONS};
    let slots = [Slot::North, Slot::East, Slot::South, Slot::West];
    let entries = FACE_BUTTONS
        .into_iter()
        .zip(slots)
        .filter_map(|(button, slot)| {
            chords.slot(button).map(|chord| {
                let state = match chord.symbol {
                    ChordSymbol::Speaker | ChordSymbol::Microphone => "live",
                    ChordSymbol::SpeakerMuted | ChordSymbol::MicrophoneMuted => "muted",
                    ChordSymbol::NextSpeaker => "",
                };
                let entry = Entry::new(chord.label);
                (
                    slot,
                    if state.is_empty() {
                        entry
                    } else {
                        entry.with_state(state)
                    },
                )
            })
        })
        .collect();
    Open::new(tehuti_core::choice::Choice::placed("Guide", entries))
}

/// Premultiplied BGRA artwork covering an output of `size`, transparent around the choice.
#[must_use]
pub fn raster(open: &Open, family: PadFamily, size: (i32, i32)) -> Option<Vec<u8>> {
    if !open.is_open() {
        return None;
    }
    let mut canvas = Canvas::new(size)?;
    canvas.reference(REFERENCE.0, REFERENCE.1);
    match open.layout() {
        Layout::Diamond => paint_diamonds(&mut canvas, open, family, &[open.slots(family)]),
        Layout::DoubleDiamond => {
            let (face, dpad): (Vec<_>, Vec<_>) = open
                .slots(family)
                .into_iter()
                .partition(|(slot, _)| tehuti_core::choice::DIAMOND_ORDER.contains(slot));
            paint_diamonds(&mut canvas, open, family, &[dpad, face]);
        }
        Layout::List => paint_list(&mut canvas, open, family),
    }
    Some(canvas.pixels)
}

/// The rectangle a diamond slot's card fills, around a diamond centred at `centre`.
const fn card_at(slot: Slot, centre: (usize, usize)) -> (usize, usize) {
    let (x, y) = centre;
    let half_width = CARD_WIDTH / 2;
    let half_height = CARD_HEIGHT / 2;
    match slot {
        Slot::North | Slot::DpadUp => (
            x.saturating_sub(half_width),
            y.saturating_sub(half_height)
                .saturating_sub(CARD_HEIGHT)
                .saturating_sub(12),
        ),
        Slot::South | Slot::DpadDown => (
            x.saturating_sub(half_width),
            y.saturating_add(half_height).saturating_add(12),
        ),
        Slot::West | Slot::DpadLeft => (
            x.saturating_sub(ARM).saturating_sub(CARD_WIDTH),
            y.saturating_sub(half_height),
        ),
        Slot::East | Slot::DpadRight => (x.saturating_add(ARM), y.saturating_sub(half_height)),
    }
}

fn paint_diamonds(
    canvas: &mut Canvas,
    open: &Open,
    family: PadFamily,
    diamonds: &[Vec<(Slot, Option<usize>)>],
) {
    let diamond_width = CARD_WIDTH.saturating_add(ARM).saturating_mul(2);
    let gap: usize = 80;
    let count = diamonds.len().max(1);
    let total = diamond_width
        .saturating_mul(count)
        .saturating_add(gap.saturating_mul(count.saturating_sub(1)));
    let diamond_height = CARD_HEIGHT.saturating_mul(3).saturating_add(24);
    let panel_height = diamond_height.saturating_add(120);
    let panel_width = total.saturating_add(80);
    let panel_left = REFERENCE.0.saturating_sub(panel_width) / 2;
    let panel_top = REFERENCE
        .1
        .saturating_sub(BAR_CLEARANCE)
        .saturating_sub(panel_height)
        .saturating_sub(40);
    canvas.rounded_rectangle((panel_left, panel_top, panel_width, panel_height), 18, EDGE);
    canvas.rounded_rectangle(
        (
            panel_left.saturating_add(1),
            panel_top.saturating_add(1),
            panel_width.saturating_sub(2),
            panel_height.saturating_sub(2),
        ),
        17,
        PANEL,
    );
    canvas.ellipsized_line(
        (
            panel_left.saturating_add(40),
            panel_top.saturating_add(24),
            panel_width.saturating_sub(80),
            QUESTION_SIZE.saturating_add(8),
        ),
        &[(open.choice().question(), WHITE)],
        QUESTION_SIZE,
    );
    let first_centre = REFERENCE.0.saturating_sub(total) / 2;
    let centre_y = panel_top.saturating_add(84).saturating_add(diamond_height / 2);
    for (index, slots) in diamonds.iter().enumerate() {
        let centre_x = first_centre
            .saturating_add(diamond_width / 2)
            .saturating_add(index.saturating_mul(diamond_width.saturating_add(gap)));
        for (slot, entry) in slots {
            let corner = card_at(*slot, (centre_x, centre_y));
            let entry = entry.and_then(|position| open.choice().entries().get(position));
            paint_card(canvas, corner, &family.piece(slot.button()), entry);
        }
    }
}

fn paint_card(canvas: &mut Canvas, corner: (usize, usize), glyph: &Piece, entry: Option<&Entry>) {
    let (x, y) = corner;
    let fill = if entry.is_some() { CARD } else { EMPTY_CARD };
    canvas.rounded_rectangle(
        (x, y, CARD_WIDTH, CARD_HEIGHT),
        12,
        if entry.is_some() { EDGE } else { FAINT },
    );
    canvas.rounded_rectangle(
        (
            x.saturating_add(1),
            y.saturating_add(1),
            CARD_WIDTH.saturating_sub(2),
            CARD_HEIGHT.saturating_sub(2),
        ),
        11,
        fill,
    );
    let glyph_top = y.saturating_add(CARD_HEIGHT.saturating_sub(GLYPH) / 2);
    paint_glyph(canvas, (x.saturating_add(16), glyph_top), glyph, entry.is_none());
    let Some(entry) = entry else {
        return;
    };
    let text_left = x.saturating_add(16).saturating_add(GLYPH).saturating_add(14);
    let text_width = CARD_WIDTH
        .saturating_sub(text_left.saturating_sub(x))
        .saturating_sub(12);
    let label_top = if entry.state.is_some() {
        y.saturating_add(14)
    } else {
        y.saturating_add(CARD_HEIGHT.saturating_sub(LABEL_SIZE.saturating_add(6)) / 2)
    };
    canvas.ellipsized_line(
        (text_left, label_top, text_width, LABEL_SIZE.saturating_add(8)),
        &[(entry.label.as_str(), WHITE)],
        LABEL_SIZE,
    );
    if let Some(state) = &entry.state {
        canvas.ellipsized_line(
            (
                text_left,
                y.saturating_add(54),
                text_width,
                STATE_SIZE.saturating_add(6),
            ),
            &[(state.as_str(), DIM)],
            STATE_SIZE,
        );
    }
}

/// Converts a glyph cell to half pixels from its centre, with the rim at 12.
fn half_pixels(cell: usize) -> i32 {
    let doubled = i32::try_from(cell.saturating_mul(2)).unwrap_or_default();
    let span = i32::try_from(GLYPH).unwrap_or(1);
    doubled
        .saturating_sub(span.saturating_sub(1))
        .saturating_mul(12)
        .checked_div(span)
        .unwrap_or_default()
}

fn plot(canvas: &mut Canvas, corner: (usize, usize), colour: [u8; 4], lit: impl Fn(i32, i32) -> bool) {
    for row in 0..GLYPH {
        for column in 0..GLYPH {
            if lit(half_pixels(column), half_pixels(row)) {
                canvas.rectangle(
                    corner.0.saturating_add(column),
                    corner.1.saturating_add(row),
                    1,
                    1,
                    colour,
                );
            }
        }
    }
}

const fn within(horizontal: i32, vertical: i32, radius: i32) -> bool {
    horizontal
        .saturating_mul(horizontal)
        .saturating_add(vertical.saturating_mul(vertical))
        <= radius.saturating_mul(radius)
}

fn paint_glyph(canvas: &mut Canvas, corner: (usize, usize), piece: &Piece, dim: bool) {
    let Piece::Glyph {
        shape,
        colour: Rgb(red, green, blue),
    } = *piece
    else {
        return;
    };
    let colour = if dim { FAINT } else { [blue, green, red, 255] };
    match shape {
        Shape::Disc(letter) => {
            plot(canvas, corner, colour, |horizontal, vertical| {
                within(horizontal, vertical, 12)
            });
            let ink = if dim { DIM } else { BUTTON };
            let doubled = (
                corner.0.saturating_mul(2).saturating_add(GLYPH),
                corner.1.saturating_mul(2).saturating_add(GLYPH),
            );
            canvas.centred(doubled, &letter.to_string(), 20, ink);
        }
        Shape::Dpad(direction) => {
            let arm = if dim { FAINT } else { EDGE };
            plot(canvas, corner, arm, |horizontal, vertical| {
                horizontal.abs() <= 3 || vertical.abs() <= 3
            });
            let lit = if dim { DIM } else { WHITE };
            plot(canvas, corner, lit, |horizontal, vertical| match direction {
                Direction::Upward => horizontal.abs() <= 3 && vertical <= -5,
                Direction::Down => horizontal.abs() <= 3 && vertical >= 5,
                Direction::Left => vertical.abs() <= 3 && horizontal <= -5,
                Direction::Right => vertical.abs() <= 3 && horizontal >= 5,
            });
        }
        Shape::Cross | Shape::Ring | Shape::Square | Shape::Triangle | Shape::View | Shape::Menu => {
            plot(canvas, corner, BUTTON, |horizontal, vertical| {
                within(horizontal, vertical, 12)
            });
            plot(canvas, corner, colour, |horizontal, vertical| {
                crate::ticker_strip::on_button(shape, horizontal, vertical)
            });
        }
    }
}

fn paint_list(canvas: &mut Canvas, open: &Open, family: PadFamily) {
    let entries = open.choice().entries();
    let rows = tehuti_core::choice::LIST_ROWS;
    let height = LIST_HEADER
        .saturating_add(LIST_ROW.saturating_mul(rows))
        .saturating_add(LIST_FOOTER);
    let top = REFERENCE
        .1
        .saturating_sub(BAR_CLEARANCE)
        .saturating_sub(height)
        .saturating_sub(24);
    canvas.rounded_rectangle((LIST_LEFT, top, LIST_WIDTH, height), 18, EDGE);
    canvas.rounded_rectangle(
        (
            LIST_LEFT.saturating_add(1),
            top.saturating_add(1),
            LIST_WIDTH.saturating_sub(2),
            height.saturating_sub(2),
        ),
        17,
        PANEL,
    );
    canvas.ellipsized_line(
        (
            LIST_LEFT.saturating_add(32),
            top.saturating_add(26),
            LIST_WIDTH.saturating_sub(64),
            QUESTION_SIZE.saturating_add(8),
        ),
        &[(open.choice().question(), WHITE)],
        QUESTION_SIZE,
    );
    let visible = open.visible();
    for (offset, index) in visible.clone().enumerate() {
        let Some(entry) = entries.get(index) else {
            continue;
        };
        let row_top = top
            .saturating_add(LIST_HEADER)
            .saturating_add(offset.saturating_mul(LIST_ROW));
        paint_row(canvas, row_top, entry, open.selected() == Some(index));
    }
    paint_scrollbar(canvas, top, entries.len(), &visible);
    let footer_top = top
        .saturating_add(height)
        .saturating_sub(LIST_FOOTER)
        .saturating_add(14);
    paint_list_footer(canvas, open, family, footer_top);
}

fn paint_list_footer(canvas: &mut Canvas, open: &Open, family: PadFamily, footer_top: usize) {
    let entries = open.choice().entries();
    let mut x = LIST_LEFT.saturating_add(32);
    for (role, word) in [(Role::Confirm, "Choose"), (Role::Back, "Close")] {
        paint_glyph(canvas, (x, footer_top), &family.glyph(role), false);
        canvas.line(
            (
                x.saturating_add(GLYPH).saturating_add(10),
                footer_top.saturating_add(4),
                120,
                28,
            ),
            &[(word, WHITE)],
            20,
        );
        x = x.saturating_add(170);
    }
    if let Some(selected) = open.selected() {
        let position = format!("{} / {}", selected.saturating_add(1), entries.len());
        canvas.line(
            (
                LIST_LEFT.saturating_add(LIST_WIDTH).saturating_sub(150),
                footer_top.saturating_add(4),
                120,
                28,
            ),
            &[(position.as_str(), DIM)],
            20,
        );
    }
}

fn paint_row(canvas: &mut Canvas, top: usize, entry: &Entry, selected: bool) {
    let left = LIST_LEFT.saturating_add(16);
    let width = LIST_WIDTH.saturating_sub(40);
    if selected {
        canvas.rounded_rectangle(
            (left, top.saturating_add(4), width, LIST_ROW.saturating_sub(8)),
            10,
            LIVE,
        );
    }
    let state_width = if entry.state.is_some() { 160 } else { 0 };
    canvas.ellipsized_line(
        (
            left.saturating_add(20),
            top.saturating_add(16),
            width.saturating_sub(40).saturating_sub(state_width),
            LABEL_SIZE.saturating_add(8),
        ),
        &[(entry.label.as_str(), WHITE)],
        LABEL_SIZE,
    );
    if let Some(state) = &entry.state {
        canvas.ellipsized_line(
            (
                left.saturating_add(width)
                    .saturating_sub(state_width)
                    .saturating_sub(12),
                top.saturating_add(22),
                state_width,
                STATE_SIZE.saturating_add(6),
            ),
            &[(state.as_str(), if selected { WHITE } else { DIM })],
            STATE_SIZE,
        );
    }
}

fn paint_scrollbar(canvas: &mut Canvas, top: usize, count: usize, visible: &core::ops::Range<usize>) {
    let rows = tehuti_core::choice::LIST_ROWS;
    if count <= rows {
        return;
    }
    let track_top = top.saturating_add(LIST_HEADER);
    let track = LIST_ROW.saturating_mul(rows);
    let x = LIST_LEFT.saturating_add(LIST_WIDTH).saturating_sub(14);
    canvas.rectangle(x, track_top, 4, track, FAINT);
    let thumb_top = track
        .saturating_mul(visible.start)
        .checked_div(count)
        .unwrap_or_default();
    let thumb = track
        .saturating_mul(visible.len())
        .checked_div(count)
        .unwrap_or(track)
        .max(16);
    canvas.rectangle(x, track_top.saturating_add(thumb_top), 4, thumb, DIM);
}
