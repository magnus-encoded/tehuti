//! Artwork for the shared choice overlay: diamond, double diamond and list.

use crate::settings::canvas::Canvas;
use crate::text_faults::Surface;
use core::fmt::Write;
use smithay::{
    backend::renderer::{
        ImportMem, Renderer,
        element::{
            Kind,
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
        },
    },
    output::Output,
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
const GLYPH_SIZE: (usize, usize) = (GLYPH, 20);
const QUESTION_SIZE: usize = 30;
const PLATE_HEIGHT: usize = 62;
const PLATE_PADDING: usize = 32;
const PLATE_SLACK: usize = 4;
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
    chords: Option<tehuti_core::guide_preview::ChordSet>,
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
        let chords = compositor.guide_preview();
        let preview = chords.map(|_| Open::new(tehuti_core::choice::Choice::placed("", Vec::new())));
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
            previous.open != *open
                || previous.chords != chords
                || previous.family != family
                || previous.size != size
        }) {
            self.cached = chords
                .map_or_else(
                    || judged_raster(open, family, size),
                    |set| judged_guide_raster(set, family, size),
                )
                .map(|drawing| Artwork {
                    chords,
                    open: open.clone(),
                    family,
                    size,
                    buffer: crate::screen_buffer::text(&drawing, size, 1),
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

const GUIDE_CENTRES: [(usize, usize); 4] = [(960, 610), (1090, 740), (960, 870), (830, 740)];

fn guide_svg(chords: tehuti_core::guide_preview::ChordSet) -> Option<String> {
    use tehuti_core::guide_preview::ChordSymbol;
    let mut source = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1920" height="1080" viewBox="0 0 1920 1080">"#,
    );
    let segments = [
        "960,740 865,645 960,520 1055,645",
        "960,740 1055,645 1180,740 1055,835",
        "960,740 1055,835 960,960 865,835",
        "960,740 865,835 740,740 865,645",
    ];
    for ((slot, (x, y)), points) in chords.slots.iter().zip(GUIDE_CENTRES).zip(segments) {
        let fill = if slot.is_some() { "#253438" } else { "#16181c" };
        write!(
            source,
            r##"<polygon points="{points}" fill="{fill}" stroke="#506369" stroke-width="2"/>"##,
        )
        .ok()?;
        let Some(slot) = slot else { continue };
        let muted = matches!(
            slot.symbol,
            ChordSymbol::SpeakerMuted | ChordSymbol::MicrophoneMuted
        );
        let mic = matches!(
            slot.symbol,
            ChordSymbol::Microphone | ChordSymbol::MicrophoneMuted
        );
        let colour = if muted {
            "#667477"
        } else if mic {
            "#50c8dc"
        } else {
            "#f5be6e"
        };
        write!(source,
            r##"<g transform="translate({x} {y})"><circle r="61" fill="#182326" stroke="{colour}" stroke-width="3"/><g fill="none" stroke="{colour}" stroke-width="6" stroke-linecap="round" stroke-linejoin="round">"##,
        ).ok()?;
        if slot.symbol == ChordSymbol::Camera {
            source.push_str(r#"<path d="M-34 -18h17l7 -11h20l7 11h17v44h-68z"/><circle cy="4" r="14"/>"#);
            source.push_str("</g></g>");
            continue;
        }
        if mic {
            source.push_str(r#"<rect x="-11" y="-30" width="22" height="40" rx="11"/><path d="M-22 -5v5a22 22 0 0 0 44 0v-5M0 22v14m-14 0h28"/>"#);
        } else {
            source.push_str(r#"<path d="M-29 -11h13L3 -27v54l-19 -16h-13z"/>"#);
            if slot.symbol == ChordSymbol::NextSpeaker {
                source.push_str(r#"<path d="M14 0h27m-10 -11 11 11-11 11"/>"#);
            }
        }
        if slot.symbol != ChordSymbol::NextSpeaker {
            source.push_str(r##"<path d="M-33 33 33 -33" stroke="#f09c91" stroke-width="7"/>"##);
        }
        source.push_str("</g></g>");
    }
    source.push_str("</svg>");
    Some(source)
}

/// Guide action icons on four segments, with controller glyphs on their rims.
#[must_use]
pub fn guide_raster(
    chords: tehuti_core::guide_preview::ChordSet,
    family: PadFamily,
    size: (i32, i32),
) -> Option<Vec<u8>> {
    judged_guide_raster(chords, family, size).map(crate::screen_buffer::Judged::into_bytes)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    clippy::float_arithmetic,
    reason = "SVG reference coordinates scale to validated output dimensions"
)]
fn judged_guide_raster(
    chords: tehuti_core::guide_preview::ChordSet,
    family: PadFamily,
    size: (i32, i32),
) -> Option<crate::screen_buffer::Judged> {
    let mut canvas = Canvas::named(size, Surface::Choice)?;
    canvas.reference(REFERENCE.0, REFERENCE.1);
    let source = guide_svg(chords)?;
    let tree = resvg::usvg::Tree::from_str(&source, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(u32::try_from(size.0).ok()?, u32::try_from(size.1).ok()?)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(size.0 as f32 / 1920.0, size.1 as f32 / 1080.0),
        &mut pixmap.as_mut(),
    );
    canvas.replace_pixels(
        pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| [pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()])
            .collect(),
    );
    for ((x, y), button) in GUIDE_CENTRES
        .into_iter()
        .zip(tehuti_core::guide_preview::FACE_BUTTONS)
    {
        paint_glyph(
            &mut canvas,
            (x.saturating_add(28), y.saturating_add(28)),
            &family.piece(button),
            GLYPH_SIZE,
            false,
        );
    }
    Some(canvas.finish())
}

/// Premultiplied BGRA artwork covering an output of `size`, transparent around the choice.
#[must_use]
pub fn raster(open: &Open, family: PadFamily, size: (i32, i32)) -> Option<Vec<u8>> {
    judged_raster(open, family, size).map(crate::screen_buffer::Judged::into_bytes)
}

fn judged_raster(open: &Open, family: PadFamily, size: (i32, i32)) -> Option<crate::screen_buffer::Judged> {
    if !open.is_open() {
        return None;
    }
    let mut canvas = Canvas::named(size, Surface::Choice)?;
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
    Some(canvas.finish())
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
    let panel_top = REFERENCE
        .1
        .saturating_sub(BAR_CLEARANCE)
        .saturating_sub(panel_height)
        .saturating_sub(40);
    paint_question(canvas, open.choice().question(), panel_top.saturating_sub(16));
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

fn paint_question(canvas: &mut Canvas, question: &str, top: usize) {
    let widest = REFERENCE.0.saturating_sub(PLATE_PADDING.saturating_mul(4));
    let width = Canvas::line_width(question, QUESTION_SIZE)
        .saturating_add(PLATE_SLACK)
        .min(widest);
    let plate = width.saturating_add(PLATE_PADDING.saturating_mul(2));
    let left = REFERENCE.0.saturating_sub(plate) / 2;
    canvas.rounded_rectangle((left, top, plate, PLATE_HEIGHT), 18, EDGE);
    canvas.rounded_rectangle(
        (
            left.saturating_add(1),
            top.saturating_add(1),
            plate.saturating_sub(2),
            PLATE_HEIGHT.saturating_sub(2),
        ),
        17,
        PANEL,
    );
    canvas.ellipsized_line(
        (
            left.saturating_add(PLATE_PADDING),
            top.saturating_add(12),
            width,
            QUESTION_SIZE.saturating_add(8),
        ),
        &[(question, WHITE)],
        QUESTION_SIZE,
    );
}

fn paint_card(canvas: &mut Canvas, corner: (usize, usize), glyph: &Piece, entry: Option<&Entry>) {
    let centre = (
        corner.0.saturating_add(CARD_WIDTH / 2),
        corner.1.saturating_add(CARD_HEIGHT / 2),
    );
    canvas.circle(centre, 75, if entry.is_some() { EDGE } else { FAINT });
    canvas.circle(centre, 74, if entry.is_some() { CARD } else { EMPTY_CARD });
    paint_glyph(
        canvas,
        (centre.0.saturating_sub(GLYPH / 2), centre.1.saturating_sub(46)),
        glyph,
        GLYPH_SIZE,
        entry.is_none(),
    );
    let Some(entry) = entry else {
        return;
    };
    canvas.centred(
        (
            centre.0.saturating_mul(2),
            centre.1.saturating_add(10).saturating_mul(2),
        ),
        &entry.label,
        20,
        WHITE,
    );
    if let Some(state) = &entry.state {
        canvas.centred(
            (
                centre.0.saturating_mul(2),
                centre.1.saturating_add(38).saturating_mul(2),
            ),
            state,
            STATE_SIZE,
            DIM,
        );
    }
}

/// Converts a glyph cell to half pixels from its centre, with the rim at 12.
fn half_pixels(cell: usize, side: usize) -> i32 {
    let doubled = i32::try_from(cell.saturating_mul(2)).unwrap_or_default();
    let span = i32::try_from(side).unwrap_or(1);
    doubled
        .saturating_sub(span.saturating_sub(1))
        .saturating_mul(12)
        .checked_div(span)
        .unwrap_or_default()
}

fn plot(
    canvas: &mut Canvas,
    corner: (usize, usize),
    side: usize,
    colour: [u8; 4],
    lit: impl Fn(i32, i32) -> bool,
) {
    for row in 0..side {
        for column in 0..side {
            if lit(half_pixels(column, side), half_pixels(row, side)) {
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

pub(crate) fn paint_glyph(
    canvas: &mut Canvas,
    corner: (usize, usize),
    piece: &Piece,
    (side, letter_size): (usize, usize),
    dim: bool,
) {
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
            canvas.circle(
                (
                    corner.0.saturating_add(side / 2),
                    corner.1.saturating_add(side / 2),
                ),
                side / 2,
                colour,
            );
            let ink = if dim { DIM } else { BUTTON };
            let doubled = (
                corner.0.saturating_mul(2).saturating_add(side),
                corner.1.saturating_mul(2).saturating_add(side),
            );
            canvas.centred(doubled, &letter.to_string(), letter_size, ink);
        }
        Shape::NeutralDpad => plot(canvas, corner, side, colour, crate::ticker_strip::on_dpad),
        Shape::Dpad(direction) => {
            let arm = if dim { FAINT } else { EDGE };
            plot(canvas, corner, side, arm, crate::ticker_strip::on_dpad);
            let lit = if dim { DIM } else { WHITE };
            plot(
                canvas,
                corner,
                side,
                lit,
                |horizontal, vertical| match direction {
                    Direction::Upward => horizontal.abs() <= 3 && vertical <= -5,
                    Direction::Down => horizontal.abs() <= 3 && vertical >= 5,
                    Direction::Left => vertical.abs() <= 3 && horizontal <= -5,
                    Direction::Right => vertical.abs() <= 3 && horizontal >= 5,
                },
            );
        }
        Shape::Cross | Shape::Ring | Shape::Square | Shape::Triangle | Shape::View | Shape::Menu => {
            plot(canvas, corner, side, BUTTON, |horizontal, vertical| {
                within(horizontal, vertical, 12)
            });
            plot(canvas, corner, side, colour, |horizontal, vertical| {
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
        paint_glyph(canvas, (x, footer_top), &family.glyph(role), GLYPH_SIZE, false);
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
    let symbol_width = paint_symbol(canvas, (left.saturating_add(20), top.saturating_add(16)), entry);
    let state_width = if entry.state.is_some() { 160 } else { 0 };
    canvas.ellipsized_line(
        (
            left.saturating_add(20).saturating_add(symbol_width),
            top.saturating_add(16),
            width
                .saturating_sub(40)
                .saturating_sub(state_width)
                .saturating_sub(symbol_width),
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

fn paint_symbol(canvas: &mut Canvas, corner: (usize, usize), entry: &Entry) -> usize {
    let Some(symbol) = entry.symbol.as_deref().and_then(|symbol| symbol.chars().next()) else {
        return 0;
    };
    canvas.bitmap_glyph(corner, (symbol, 4), [110, 198, 244, 255]);
    GLYPH.saturating_add(14)
}
