//! Shared raster bar for GLES and pixman output rendering.

#[path = "corner_symbols.rs"]
mod corner_symbols;

use crate::text_faults::Surface;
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
    bar::{Bar, Segment, Tone},
    bar_corner::Reading,
    ticker,
};

/// What the bar shows; the buffer is redrawn only when this changes.
#[derive(Debug, PartialEq, Eq)]
struct Key {
    segments: Vec<Segment>,
    level: tehuti_core::Level,
    corner: Vec<Reading>,
    width: i32,
    scale: i32,
    height: i32,
    ticker: Option<(std::sync::Arc<[ticker::Entry]>, usize)>,
    font: tehuti_core::bar::Font,
    update_marker: bool,
    chips: Vec<Chip>,
    corner_start: usize,
    status_from: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Chip {
    index: usize,
    start: usize,
    end: usize,
    scroll: usize,
    clip: usize,
}

#[derive(Debug, Default)]
pub struct Buffer {
    key: Option<Key>,
    font: tehuti_core::bar::Font,
    image: Option<MemoryRenderBuffer>,
    ticker_strip: Option<(
        std::sync::Arc<[ticker::Entry]>,
        std::sync::Arc<crate::ticker_strip::Strip>,
    )>,
}

impl Buffer {
    /// Imports the cached bar for either output renderer.
    ///
    /// # Errors
    /// The renderer could not import the raster buffer.
    pub fn element<R>(
        &mut self,
        renderer: &mut R,
        output: &Output,
        bar: &Bar,
        corner: &str,
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let readings = text_corner(corner);
        self.element_corner(renderer, output, bar, &readings)
    }

    /// # Errors
    /// The renderer could not import the raster buffer.
    pub fn element_corner<R>(
        &mut self,
        renderer: &mut R,
        output: &Output,
        bar: &Bar,
        corner: &[Reading],
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let Some((buffer, position)) = self.update_corner(output, bar, corner) else {
            return Ok(None);
        };
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            position,
            buffer,
            None,
            None,
            None,
            Kind::Unspecified,
        )
        .map(Some)
    }

    pub fn update(
        &mut self,
        output: &Output,
        bar: &Bar,
        corner: &str,
    ) -> Option<(&MemoryRenderBuffer, (f64, f64))> {
        let readings = text_corner(corner);
        self.update_corner(output, bar, &readings)
    }

    pub fn update_corner(
        &mut self,
        output: &Output,
        bar: &Bar,
        corner: &[Reading],
    ) -> Option<(&MemoryRenderBuffer, (f64, f64))> {
        if self.font != bar.font {
            self.font = bar.font;
            self.ticker_strip = None;
        }
        let mode = output.current_mode()?;
        let scale = output.current_scale().integer_scale().max(1);
        let height = tehuti_core::bar::HEIGHT.saturating_mul(scale).min(mode.size.h);
        let segments = bar.segments();
        let unit = usize::try_from(scale).ok()?;
        let width = usize::try_from(mode.size.w).ok()?;
        let layout = Layout::new(
            bar,
            &segments,
            width,
            unit,
            corner_width(corner, bar.update_marker()),
        );
        let ticker = self.ticker_key(bar, &layout, unit);
        let key = Key {
            segments,
            level: bar.level(),
            corner: corner.to_vec(),
            width: mode.size.w,
            scale,
            height,
            ticker,
            font: self.font,
            update_marker: bar.update_marker(),
            chips: layout.chips.clone(),
            corner_start: layout.corner_start,
            status_from: bar.indicator_segments().start,
        };
        if self.key.as_ref() != Some(&key) {
            self.image = raster(
                &key,
                &layout,
                height,
                self.ticker_strip.as_ref().map(|(_, strip)| &**strip),
            );
            self.key = Some(key);
        }
        self.image
            .as_ref()
            .map(|buffer| (buffer, (0.0, f64::from(mode.size.h.saturating_sub(height)))))
    }

    fn ticker_key(
        &mut self,
        bar: &Bar,
        layout: &Layout,
        unit: usize,
    ) -> Option<(std::sync::Arc<[ticker::Entry]>, usize)> {
        let viewport = layout.ticker.1.saturating_sub(layout.ticker.0);
        bar.ticker()
            .filter(|_| viewport >= TICKER_MIN_WIDTH.saturating_mul(unit))
            .map(|view| {
                let zoom = unit.saturating_mul(TICKER_ZOOM);
                let content = self.ticker_strip(&view.entries).width().saturating_mul(zoom);
                let offset = ticker::scroll_offset(
                    view.step,
                    content,
                    viewport,
                    ticker::STEP_PIXELS.saturating_mul(zoom),
                    ticker::REPEAT_GAP.saturating_mul(zoom),
                );
                (view.entries, offset)
            })
    }

    /// The ticker drawn for `entries`, painted once per entry list.
    fn ticker_strip(
        &mut self,
        entries: &std::sync::Arc<[ticker::Entry]>,
    ) -> std::sync::Arc<crate::ticker_strip::Strip> {
        match &self.ticker_strip {
            Some((built, strip)) if built == entries => strip.clone(),
            _ => {
                let strip =
                    std::sync::Arc::new(crate::ticker_strip::Strip::paint_with_font(entries, self.font));
                self.ticker_strip = Some((entries.clone(), strip.clone()));
                strip
            }
        }
    }
}

const CORNER_LEFT_PADDING: usize = 16;
const CORNER_RIGHT_PADDING: usize = 8;
const SYMBOL_TEXT_GAP: usize = 6;
const DIVIDER_MARGIN: usize = 8;
const DIVIDER_WIDTH: usize = 1;
const DIVIDER_HEIGHT: usize = 16;
const DIVIDER_SLOT: usize = DIVIDER_MARGIN * 2 + DIVIDER_WIDTH;
const GLYPH_WIDTH: usize = 16;

fn text_corner(text: &str) -> Vec<Reading> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![Reading::Clock(text.to_owned())]
    }
}

const fn percent_chars(percent: u8) -> usize {
    if percent >= 100 {
        4
    } else if percent >= 10 {
        3
    } else {
        2
    }
}

fn reading_width(reading: &Reading) -> usize {
    match reading {
        Reading::Clock(text) | Reading::Date(text) => text.chars().count().saturating_mul(16),
        Reading::Battery(percent) | Reading::Brightness(percent) => corner_symbols::SIZE
            .saturating_add(SYMBOL_TEXT_GAP)
            .saturating_add(percent_chars(*percent).saturating_mul(16)),
        Reading::Sound { .. } | Reading::Mic { .. } => corner_symbols::SIZE,
    }
}

fn readings_width(readings: &[Reading]) -> usize {
    let content = readings
        .iter()
        .map(reading_width)
        .fold(0usize, usize::saturating_add);
    let dividers = DIVIDER_SLOT.saturating_mul(readings.len().saturating_sub(1));
    content.saturating_add(dividers)
}

fn corner_width(readings: &[Reading], marker: bool) -> usize {
    if readings.is_empty() {
        return if marker { CORNER_LEFT_PADDING } else { 0 };
    }
    CORNER_LEFT_PADDING
        .saturating_add(readings_width(readings))
        .saturating_add(CORNER_RIGHT_PADDING)
}

const CLOCK_WIDTH: usize = 104;

fn chip_wanted(segment: &Segment, unit: usize) -> usize {
    segment
        .text
        .chars()
        .count()
        .saturating_mul(16)
        .saturating_add(36)
        .saturating_mul(unit)
}

struct Layout {
    unit: usize,
    width: usize,
    corner_start: usize,
    arrow: usize,
    chips: Vec<Chip>,
    ticker: (usize, usize),
}

impl Layout {
    fn new(bar: &Bar, segments: &[Segment], width: usize, unit: usize, corner_width: usize) -> Self {
        let chip_limit = width.saturating_sub(corner_width.min(CLOCK_WIDTH).saturating_mul(unit));
        let margin = 8usize.saturating_mul(unit);
        let ticker_space = TICKER_MIN_WIDTH
            .saturating_mul(unit)
            .saturating_add(margin.saturating_mul(2));
        let columns = bar.level() == tehuti_core::Level::Columns;
        let ticker_visible = bar.ticker().is_some();
        let arrow = if columns { 0 } else { 12usize.saturating_mul(unit) };
        let (chips, chips_end) = if columns {
            Self::columns(
                bar,
                segments,
                unit,
                chip_limit,
                ticker_visible.then_some(ticker_space),
            )
        } else {
            let chips = Self::app(segments, unit, chip_limit.saturating_sub(arrow));
            let chips_end = chips
                .last()
                .map_or(0, |chip| chip.end.saturating_add(arrow))
                .min(chip_limit);
            (chips, chips_end)
        };
        let with_ticker = chips_end.saturating_add(ticker_space);
        let occupied = if ticker_visible && with_ticker <= chip_limit {
            with_ticker
        } else {
            chips_end
        };
        let corner_start = width
            .saturating_sub(corner_width.saturating_mul(unit))
            .max(occupied);
        Self {
            unit,
            width,
            corner_start,
            arrow,
            chips,
            ticker: (
                chips_end.saturating_add(margin),
                corner_start.saturating_sub(margin),
            ),
        }
    }

    fn app(segments: &[Segment], unit: usize, limit: usize) -> Vec<Chip> {
        let mut next_start = 0usize;
        let mut chips = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            let available = limit.saturating_sub(next_start);
            let wanted = chip_wanted(segment, unit).min(
                available
                    .checked_div(segments.len().saturating_sub(index))
                    .unwrap_or_default(),
            );
            let end = next_start.saturating_add(wanted).min(limit);
            if end <= next_start {
                break;
            }
            chips.push(Chip {
                index,
                start: next_start,
                end,
                scroll: 0,
                clip: limit,
            });
            next_start = end;
        }
        chips
    }

    fn columns(
        bar: &Bar,
        segments: &[Segment],
        unit: usize,
        chip_limit: usize,
        ticker_space: Option<usize>,
    ) -> (Vec<Chip>, usize) {
        let room = chip_limit.saturating_sub(ticker_space.unwrap_or_default());
        let chip_width = if ticker_space.is_some() {
            room.checked_div(segments.len()).unwrap_or_default()
        } else {
            room
        };
        let (windows, trailing) = segments.split_at(bar.indicator_segments().start.min(segments.len()));
        let row = Self::columns_in_a_row(bar, segments, unit, chip_width, chip_limit);
        let trailing_uncut = trailing
            .iter()
            .all(|segment| chip_wanted(segment, unit) <= chip_width);
        let row_fits = row.last().is_none_or(|chip| chip.end <= room);
        if bar.feedback_segment().is_some() || (trailing_uncut && row_fits) || trailing.is_empty() {
            let target = bar.feedback_segment().or_else(|| bar.focused_window_segment());
            return Self::scrolled_to(row, target, chip_limit);
        }
        Self::windows_beside_trailing(bar, (windows, trailing), unit, room, ticker_space.is_some())
    }

    fn columns_in_a_row(
        bar: &Bar,
        segments: &[Segment],
        unit: usize,
        chip_width: usize,
        chip_limit: usize,
    ) -> Vec<Chip> {
        let feedback = bar.feedback_segment();
        let indicators_start = bar.indicator_segments().start;
        let mut indicators_edge = 0usize;
        Self::row(segments, 0, 0, |index, start, segment| {
            if index == indicators_start {
                indicators_edge = start;
            }
            let max_width = if Some(index) == feedback {
                let preserved = start.saturating_sub(indicators_edge);
                chip_limit.saturating_sub(preserved).max(chip_limit.div_ceil(2))
            } else {
                chip_width
            };
            chip_wanted(segment, unit).min(max_width)
        })
    }

    fn windows_beside_trailing(
        bar: &Bar,
        (windows, trailing): (&[Segment], &[Segment]),
        unit: usize,
        room: usize,
        share_width: bool,
    ) -> (Vec<Chip>, usize) {
        let readable = READABLE_CHIP.saturating_mul(unit).min(room / 4);
        let trailing_wanted = trailing
            .iter()
            .map(|segment| chip_wanted(segment, unit))
            .fold(0usize, usize::saturating_add);
        let reserved = if windows.is_empty() { 0 } else { readable };
        let window_room = room.saturating_sub(trailing_wanted).max(reserved);
        let window_width = if share_width {
            window_room
                .checked_div(windows.len())
                .unwrap_or_default()
                .max(readable)
        } else {
            window_room
        };
        let row = Self::row(windows, 0, 0, |_, _, segment| {
            chip_wanted(segment, unit).min(window_width)
        });
        let (mut chips, windows_end) = Self::scrolled_to(row, bar.focused_window_segment(), window_room);
        let mut trailing_chips = Self::row(trailing, windows.len(), windows_end, |_, start, segment| {
            chip_wanted(segment, unit).min(room.saturating_sub(start))
        });
        let end = trailing_chips.last().map_or(windows_end, |chip| chip.end);
        for chip in &mut trailing_chips {
            chip.clip = end;
        }
        chips.append(&mut trailing_chips);
        (chips, end)
    }

    fn row(
        segments: &[Segment],
        first_index: usize,
        first_start: usize,
        mut width: impl FnMut(usize, usize, &Segment) -> usize,
    ) -> Vec<Chip> {
        let mut start = first_start;
        segments
            .iter()
            .zip(first_index..)
            .map(|(segment, index)| {
                let end = start.saturating_add(width(index, start, segment));
                let chip = Chip {
                    index,
                    start,
                    end,
                    scroll: 0,
                    clip: end,
                };
                start = end;
                chip
            })
            .collect()
    }

    fn scrolled_to(mut chips: Vec<Chip>, target: Option<usize>, room: usize) -> (Vec<Chip>, usize) {
        let scroll = chips
            .iter()
            .find(|chip| Some(chip.index) == target)
            .map_or(0, |chip| chip.end.saturating_sub(room));
        let end = chips
            .last()
            .map_or(0, |chip| chip.end.saturating_sub(scroll))
            .min(room);
        for chip in &mut chips {
            chip.scroll = scroll;
            chip.clip = end;
        }
        (chips, end)
    }
}

const READABLE_CHIP: usize = 100;

const TICKER_MIN_WIDTH: usize = 32;

/// How many bar units each ticker pixel covers, so the phrases stay readable in a 1080p recording.
const TICKER_ZOOM: usize = 2;

fn hidden_reading(reading: &Reading) {
    crate::text_faults::note(
        Surface::Bar,
        crate::text_faults::Kind::Hidden,
        &format!("{reading:?}"),
    );
}

const fn colour(tone: Tone) -> [u8; 4] {
    match tone {
        Tone::Unfocused => [55, 43, 34, 255],
        Tone::Context => [88, 65, 47, 255],
        Tone::Live => [119, 88, 36, 255],
        Tone::Result => [77, 96, 42, 255],
        Tone::Error => [65, 53, 138, 255],
    }
}

fn raster(
    key: &Key,
    layout: &Layout,
    height: i32,
    strip: Option<&crate::ticker_strip::Strip>,
) -> Option<MemoryRenderBuffer> {
    let height_usize = usize::try_from(height).ok()?;
    crate::text_faults::begin(Surface::Bar);
    let mut canvas = Canvas {
        font: key.font,
        width: layout.width,
        height: height_usize,
        pixels: vec![0; layout.width.checked_mul(height_usize)?.checked_mul(4)?],
    };
    for pixel in canvas.pixels.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&[30, 24, 20, 255]);
    }
    let unit = layout.unit;
    canvas.rectangle(layout.corner_start, layout.width, colour(Tone::Context));
    canvas.corner(
        &key.corner,
        layout
            .corner_start
            .saturating_add(CORNER_LEFT_PADDING.saturating_mul(unit)),
        layout.width,
        unit,
    );
    if key.update_marker {
        canvas.dot(
            layout.corner_start.saturating_add(8usize.saturating_mul(unit)),
            3usize.saturating_mul(unit),
        );
    }
    if let (Some((_, offset)), Some(strip)) = (&key.ticker, strip) {
        canvas.ticker(strip, *offset, layout.ticker, unit);
    }
    let mut shown = vec![false; key.segments.len()];
    for chip in layout.chips.iter().rev() {
        if let Some(segment) = key.segments.get(chip.index) {
            let drawn = canvas.segment_chip(key.level, layout, chip, segment);
            if let Some(slot) = shown.get_mut(chip.index) {
                *slot = drawn;
            }
        }
    }
    for (index, segment) in key.segments.iter().enumerate().skip(key.status_from) {
        if !shown.get(index).copied().unwrap_or(false) {
            crate::text_faults::note(Surface::Bar, crate::text_faults::Kind::Hidden, &segment.text);
        }
    }
    Some(crate::screen_buffer::text(
        Surface::Bar,
        &canvas.pixels,
        (key.width, height),
        key.scale,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextEdge {
    Start,
    End,
}

const fn text_edge(tone: Tone) -> TextEdge {
    match tone {
        Tone::Live => TextEdge::End,
        Tone::Context | Tone::Unfocused | Tone::Result | Tone::Error => TextEdge::Start,
    }
}

#[derive(Default)]
struct Tally {
    inked: bool,
    lost: bool,
    touching: bool,
}

struct Canvas {
    font: tehuti_core::bar::Font,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Canvas {
    fn segment_chip(
        &mut self,
        level: tehuti_core::Level,
        layout: &Layout,
        chip: &Chip,
        segment: &Segment,
    ) -> bool {
        let unit = layout.unit;
        if level == tehuti_core::Level::Columns {
            let limit = chip.scroll.saturating_add(chip.clip);
            let clipped_end = chip.end.min(limit);
            let draw_start = chip.start.saturating_sub(chip.scroll).min(chip.clip);
            let draw_end = clipped_end.saturating_sub(chip.scroll);
            if draw_start < draw_end {
                self.rectangle(draw_start, draw_end, colour(segment.tone));
                self.scrolled_text(
                    &segment.text,
                    (
                        chip.start.saturating_add(18usize.saturating_mul(unit)),
                        clipped_end.saturating_sub(4usize.saturating_mul(unit)),
                    ),
                    unit,
                    chip.scroll,
                    text_edge(segment.tone),
                )
            } else {
                false
            }
        } else {
            self.chip(
                chip.start,
                chip.end,
                segment,
                layout.arrow,
                layout.corner_start,
                unit,
            )
        }
    }
    fn chip(
        &mut self,
        start: usize,
        end: usize,
        segment: &Segment,
        arrow: usize,
        limit: usize,
        unit: usize,
    ) -> bool {
        let background = colour(segment.tone);
        self.rectangle(start, end, background);
        let half = self.height.div_ceil(2).max(1);
        for row in 0..self.height {
            let reach = arrow
                .saturating_mul(half.saturating_sub(row.abs_diff(self.height / 2)))
                .checked_div(half)
                .unwrap_or_default();
            for column in end..end.saturating_add(reach).min(limit) {
                self.pixel(column, row, background);
            }
        }
        self.scrolled_text(
            &segment.text,
            (
                start.saturating_add(18usize.saturating_mul(unit)),
                end.saturating_sub(4usize.saturating_mul(unit)),
            ),
            unit,
            0,
            text_edge(segment.tone),
        )
    }

    fn pixel(&mut self, column: usize, row: usize, colour: [u8; 4]) {
        if column >= self.width || row >= self.height {
            return;
        }
        let offset = row
            .saturating_mul(self.width)
            .saturating_add(column)
            .saturating_mul(4);
        if let Some(pixel) = self.pixels.get_mut(offset..offset.saturating_add(4)) {
            pixel.copy_from_slice(&colour);
        }
    }

    fn dot(&mut self, centre_x: usize, radius: usize) {
        let centre_y = self.height / 2;
        let reach = radius.saturating_mul(radius);
        for row in centre_y.saturating_sub(radius)..=centre_y.saturating_add(radius) {
            for column in centre_x.saturating_sub(radius)..=centre_x.saturating_add(radius) {
                let across = column.abs_diff(centre_x);
                let down = row.abs_diff(centre_y);
                if across
                    .saturating_mul(across)
                    .saturating_add(down.saturating_mul(down))
                    <= reach
                {
                    self.pixel(column, row, [56, 184, 255, 255]);
                }
            }
        }
    }

    fn rectangle(&mut self, start: usize, end: usize, colour: [u8; 4]) {
        for row in 0..self.height {
            for column in start..end {
                self.pixel(column, row, colour);
            }
        }
    }

    fn text(&mut self, text: &str, start: usize, end: usize, unit: usize) {
        let _drawn = self.scrolled_text(text, (start, end), unit, 0, TextEdge::Start);
    }

    fn corner(&mut self, readings: &[Reading], start: usize, end: usize, unit: usize) {
        if readings.is_empty() {
            return;
        }
        let limit = end.saturating_sub(CORNER_RIGHT_PADDING.saturating_mul(unit));
        let available = limit.saturating_sub(start);
        if readings_width(readings).saturating_mul(unit) <= available {
            self.corner_full(readings, start, unit);
        } else if let [single] = readings {
            self.corner_single_squeezed(single, start, limit, unit);
        } else {
            self.corner_squeezed(readings, start, limit, unit);
        }
    }

    fn corner_full(&mut self, readings: &[Reading], start: usize, unit: usize) {
        let mut cursor = start;
        let divider_span = DIVIDER_SLOT.saturating_mul(unit);
        for (index, reading) in readings.iter().enumerate() {
            if index > 0 {
                self.divider(cursor.saturating_add(DIVIDER_MARGIN.saturating_mul(unit)), unit);
                cursor = cursor.saturating_add(divider_span);
            }
            self.corner_reading(reading, cursor, unit);
            cursor = cursor.saturating_add(reading_width(reading).saturating_mul(unit));
        }
    }

    fn corner_single_squeezed(&mut self, reading: &Reading, start: usize, limit: usize, unit: usize) {
        let available = limit.saturating_sub(start);
        let symbol_span = corner_symbols::SIZE.saturating_mul(unit);
        let ellipsis_span = GLYPH_WIDTH.saturating_mul(unit);
        match reading {
            Reading::Clock(text) | Reading::Date(text) => {
                self.text(text, start, limit, unit);
            }
            Reading::Battery(_) | Reading::Brightness(_) => {
                if symbol_span <= available {
                    self.corner_symbol(reading, start, unit);
                } else {
                    hidden_reading(reading);
                    if ellipsis_span <= available {
                        self.glyph('…', start, unit);
                    }
                }
            }
            Reading::Sound { .. } | Reading::Mic { .. } => {
                hidden_reading(reading);
                if ellipsis_span <= available {
                    self.glyph('…', start, unit);
                }
            }
        }
    }

    fn corner_squeezed(&mut self, readings: &[Reading], start: usize, limit: usize, unit: usize) {
        let ellipsis_span = GLYPH_WIDTH.saturating_mul(unit);
        if limit.saturating_sub(start) < ellipsis_span {
            readings.iter().for_each(hidden_reading);
            return;
        }
        let divider_span = DIVIDER_SLOT.saturating_mul(unit);
        let mut cursor = start;
        let mut drawn = 0usize;
        let mut last_symbol_only = false;
        for (index, reading) in readings.iter().enumerate() {
            let leading_gap = if index > 0 { divider_span } else { 0 };
            let width = reading_width(reading).saturating_mul(unit);
            let symbol_only = matches!(reading, Reading::Sound { .. } | Reading::Mic { .. });
            let trailing_gap = if symbol_only {
                SYMBOL_TEXT_GAP.saturating_mul(unit)
            } else {
                0
            };
            let next_cursor = cursor.saturating_add(leading_gap).saturating_add(width);
            if next_cursor
                .saturating_add(trailing_gap)
                .saturating_add(ellipsis_span)
                > limit
            {
                break;
            }
            if index > 0 {
                self.divider(cursor.saturating_add(DIVIDER_MARGIN.saturating_mul(unit)), unit);
                cursor = cursor.saturating_add(divider_span);
            }
            self.corner_reading(reading, cursor, unit);
            cursor = cursor.saturating_add(width);
            drawn = drawn.saturating_add(1);
            last_symbol_only = symbol_only;
        }
        readings.iter().skip(drawn.max(1)).for_each(hidden_reading);
        if drawn > 0 {
            self.corner_ellipsis(cursor, limit, last_symbol_only, unit);
        } else if let Some(first) = readings.first() {
            self.corner_first_squeezed(first, start, limit, unit);
        }
    }

    fn corner_ellipsis(&mut self, cursor: usize, limit: usize, after_symbol: bool, unit: usize) {
        let divider_span = DIVIDER_SLOT.saturating_mul(unit);
        let ellipsis_span = GLYPH_WIDTH.saturating_mul(unit);
        if cursor.saturating_add(divider_span).saturating_add(ellipsis_span) <= limit {
            self.divider(cursor.saturating_add(DIVIDER_MARGIN.saturating_mul(unit)), unit);
            self.glyph('…', cursor.saturating_add(divider_span), unit);
        } else {
            let gap = if after_symbol {
                SYMBOL_TEXT_GAP.saturating_mul(unit)
            } else {
                0
            };
            self.glyph('…', cursor.saturating_add(gap), unit);
        }
    }

    fn corner_first_squeezed(&mut self, reading: &Reading, start: usize, limit: usize, unit: usize) {
        let symbol_span = corner_symbols::SIZE.saturating_mul(unit);
        let ellipsis_span = GLYPH_WIDTH.saturating_mul(unit);
        match reading {
            Reading::Clock(text) | Reading::Date(text) => {
                self.text_truncated(text, start, limit, unit);
            }
            Reading::Battery(_) | Reading::Brightness(_) => {
                if start
                    .saturating_add(symbol_span)
                    .saturating_add(SYMBOL_TEXT_GAP.saturating_mul(unit))
                    .saturating_add(ellipsis_span)
                    <= limit
                {
                    self.corner_symbol(reading, start, unit);
                    self.corner_ellipsis(start.saturating_add(symbol_span), limit, true, unit);
                } else {
                    hidden_reading(reading);
                    self.glyph('…', start, unit);
                }
            }
            Reading::Sound { .. } | Reading::Mic { .. } => {
                hidden_reading(reading);
                self.glyph('…', start, unit);
            }
        }
    }

    fn corner_reading(&mut self, reading: &Reading, left: usize, unit: usize) {
        match reading {
            Reading::Clock(text) | Reading::Date(text) => {
                let end = left.saturating_add(reading_width(reading).saturating_mul(unit));
                self.text(text, left, end, unit);
            }
            Reading::Battery(percent) | Reading::Brightness(percent) => {
                self.corner_symbol(reading, left, unit);
                let label = format!("{percent}%");
                let text_start = left
                    .saturating_add(corner_symbols::SIZE.saturating_mul(unit))
                    .saturating_add(SYMBOL_TEXT_GAP.saturating_mul(unit));
                let text_end = left.saturating_add(reading_width(reading).saturating_mul(unit));
                self.text(&label, text_start, text_end, unit);
            }
            Reading::Sound { .. } | Reading::Mic { .. } => {
                self.corner_symbol(reading, left, unit);
            }
        }
    }

    fn divider(&mut self, left: usize, unit: usize) {
        let height = DIVIDER_HEIGHT.saturating_mul(unit);
        let top = self.height.saturating_sub(height) / 2;
        let width = DIVIDER_WIDTH.saturating_mul(unit);
        for row in top..top.saturating_add(height) {
            for column in left..left.saturating_add(width) {
                self.pixel(column, row, corner_symbols::DIVIDER_COLOUR);
            }
        }
    }

    fn corner_symbol(&mut self, reading: &Reading, left: usize, unit: usize) {
        let size = corner_symbols::SIZE;
        let top = self.height.saturating_sub(size.saturating_mul(unit)) / 2;
        for row in 0..size {
            for column in 0..size {
                let Some(colour) = corner_symbols::pixel(reading, column, row) else {
                    continue;
                };
                let base_x = left.saturating_add(column.saturating_mul(unit));
                let base_y = top.saturating_add(row.saturating_mul(unit));
                for vertical in 0..unit {
                    for horizontal in 0..unit {
                        self.pixel(
                            base_x.saturating_add(horizontal),
                            base_y.saturating_add(vertical),
                            colour,
                        );
                    }
                }
            }
        }
    }

    fn text_truncated(&mut self, text: &str, start: usize, end: usize, unit: usize) {
        let advance = GLYPH_WIDTH.saturating_mul(unit);
        let capacity = end.saturating_sub(start).checked_div(advance).unwrap_or_default();
        if capacity == 0 {
            return;
        }
        let prefix = capacity.saturating_sub(1);
        let mut drawn = 0usize;
        for (index, character) in text.chars().take(prefix).enumerate() {
            self.glyph(
                character,
                start.saturating_add(index.saturating_mul(advance)),
                unit,
            );
            drawn = index.saturating_add(1);
        }
        self.glyph('…', start.saturating_add(drawn.saturating_mul(advance)), unit);
    }

    fn glyph(&mut self, character: char, left: usize, unit: usize) {
        let top = self.height.saturating_sub(24usize.saturating_mul(unit)) / 2;
        let _visible = self.draw_glyph(character, left, top, unit, 0);
    }

    fn draw_glyph(&mut self, character: char, left: usize, top: usize, unit: usize, offset: usize) -> bool {
        let mut buffer = [0; 4];
        let context: &str = character.encode_utf8(&mut buffer);
        let coverage = crate::bar_font::drawn(Surface::Bar, character, self.font, true, context);
        let mut tally = Tally::default();
        for (sample, alpha) in coverage.into_iter().enumerate() {
            if alpha != 0 {
                let cell = (
                    left.saturating_add((sample % 16).saturating_mul(unit)),
                    top.saturating_add((sample / 16).saturating_mul(unit)),
                );
                self.blit(cell, (alpha, unit, offset), &mut tally);
            }
        }
        if tally.lost {
            crate::text_faults::note(Surface::Bar, crate::text_faults::Kind::Cut, context);
        }
        if tally.touching {
            crate::text_faults::note(Surface::Bar, crate::text_faults::Kind::Edge, context);
        }
        tally.inked || character.is_whitespace()
    }

    fn blit(
        &mut self,
        (left, top): (usize, usize),
        (alpha, unit, offset): (u8, usize, usize),
        tally: &mut Tally,
    ) {
        for vertical in 0..unit {
            for horizontal in 0..unit {
                let shifted = left.saturating_add(horizontal).checked_sub(offset);
                let row = top.saturating_add(vertical);
                let drawn = shifted.is_some_and(|column| column < self.width) && row < self.height;
                if alpha >= crate::text_faults::INK_MIN {
                    tally.inked |= drawn;
                    if offset == 0 {
                        tally.lost |= !drawn;
                        tally.touching |= shifted
                            .is_some_and(|column| column == 0 || column.saturating_add(1) >= self.width);
                    }
                }
                if let Some(column) = shifted {
                    self.blend(column, row, alpha);
                }
            }
        }
    }

    fn draw_chars<I>(&mut self, chars: I, start: usize, unit: usize, offset: usize) -> usize
    where
        I: IntoIterator<Item = char>,
    {
        let advance = GLYPH_WIDTH.saturating_mul(unit);
        let top = self.height.saturating_sub(24usize.saturating_mul(unit)) / 2;
        let mut shown = 0usize;
        for (index, character) in chars.into_iter().enumerate() {
            let visible = self.draw_glyph(
                character,
                start.saturating_add(index.saturating_mul(advance)),
                top,
                unit,
                offset,
            );
            if visible && character != '…' {
                shown = shown.saturating_add(1);
            }
        }
        shown
    }

    fn scrolled_text(
        &mut self,
        text: &str,
        clip: (usize, usize),
        unit: usize,
        offset: usize,
        edge: TextEdge,
    ) -> bool {
        let (start, end) = clip;
        let advance = GLYPH_WIDTH.saturating_mul(unit);
        let capacity = end.saturating_sub(start).checked_div(advance).unwrap_or_default();
        if capacity == 0 {
            return text.is_empty();
        }
        let count = text.chars().count();
        if count <= capacity {
            return self.draw_chars(text.chars(), start, unit, offset) == count;
        }
        let kept = capacity.saturating_sub(1);
        let shown = match edge {
            TextEdge::Start => self.draw_chars(
                text.chars().take(kept).chain(core::iter::once('…')),
                start,
                unit,
                offset,
            ),
            TextEdge::End => {
                let skip = count.saturating_sub(kept);
                self.draw_chars(
                    core::iter::once('…').chain(text.chars().skip(skip)),
                    start,
                    unit,
                    offset,
                )
            }
        };
        kept > 0 && shown == kept
    }

    fn blend(&mut self, column: usize, row: usize, alpha: u8) {
        if column >= self.width || row >= self.height {
            return;
        }
        let offset = row
            .saturating_mul(self.width)
            .saturating_add(column)
            .saturating_mul(4);
        if let Some(pixel) = self.pixels.get_mut(offset..offset.saturating_add(4)) {
            for (channel, foreground) in pixel.iter_mut().take(3).zip([239u16, 235, 229]) {
                *channel = u8::try_from(
                    u16::from(*channel)
                        .saturating_mul(255u16.saturating_sub(u16::from(alpha)))
                        .saturating_add(foreground.saturating_mul(u16::from(alpha)))
                        / 255,
                )
                .unwrap_or_default();
            }
        }
    }

    /// Copies the ticker strip into `clip`, scaled by `unit` and shifted left by
    /// `offset`, with a repeat one strip width plus the repeat gap later so the line loops.
    fn ticker(
        &mut self,
        strip: &crate::ticker_strip::Strip,
        offset: usize,
        clip: (usize, usize),
        unit: usize,
    ) {
        let (start, end) = clip;
        if end.saturating_sub(start) < TICKER_MIN_WIDTH.saturating_mul(unit) || unit == 0 {
            return;
        }
        let zoom = unit.saturating_mul(TICKER_ZOOM);
        let height = crate::ticker_strip::HEIGHT.saturating_mul(zoom);
        let top = self.height.saturating_sub(height) / 2;
        let period = strip
            .width()
            .saturating_add(ticker::REPEAT_GAP)
            .saturating_mul(zoom);
        for row in 0..height {
            let strip_row = row.checked_div(zoom).unwrap_or_default();
            for column in start..end {
                let along = column
                    .saturating_sub(start)
                    .saturating_add(offset)
                    .checked_rem(period)
                    .unwrap_or_default();
                if let Some(colour) = strip.pixel(along.checked_div(zoom).unwrap_or_default(), strip_row) {
                    self.pixel(column, top.saturating_add(row), bgra(colour));
                }
            }
        }
    }
}

/// A colour in the bar's byte order, Argb8888 stored little-endian.
const fn bgra(colour: ticker::Rgb) -> [u8; 4] {
    let ticker::Rgb(red, green, blue) = colour;
    [blue, green, red, 255]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tehuti_core::ticker::{Entry, Piece};

    #[test]
    fn the_ticker_is_drawn_twice_as_tall_as_its_strip() {
        let entries = [Entry {
            trigger: vec![Piece::Key("A".into())],
            result: vec![Piece::Text("queue".into())],
        }];
        let strip = crate::ticker_strip::Strip::paint(&entries);
        let height = 32;
        let mut canvas = Canvas {
            font: tehuti_core::bar::Font::Bitmap,
            width: 400,
            height,
            pixels: vec![0; 400 * height * 4],
        };
        canvas.ticker(&strip, 0, (0, 400), 1);
        let rows = canvas
            .pixels
            .as_chunks::<{ 400 * 4 }>()
            .0
            .iter()
            .filter(|row| row.iter().any(|byte| *byte != 0))
            .count();
        assert_eq!(rows, crate::ticker_strip::HEIGHT * 2);
    }

    fn bare(width: usize) -> Canvas {
        crate::text_faults::begin(Surface::Bar);
        Canvas {
            font: tehuti_core::bar::Font::Bitmap,
            width,
            height: 48,
            pixels: vec![0; width * 48 * 4],
        }
    }

    fn kinds() -> Vec<crate::text_faults::Kind> {
        crate::text_faults::faults_of(Surface::Bar)
            .iter()
            .map(|fault| fault.kind)
            .collect()
    }

    #[test]
    fn a_glyph_inked_on_the_edge_or_past_it_is_reported_and_one_inside_is_not() {
        use crate::text_faults::Kind as Fault;
        let mut inside = bare(400);
        let _shown = inside.draw_glyph('-', 100, 12, 1, 0);
        assert!(kinds().is_empty(), "inside: {:?}", kinds());
        let mut left = bare(400);
        let _shown = left.draw_glyph('-', 0, 12, 1, 0);
        assert!(kinds().contains(&Fault::Edge), "left: {:?}", kinds());
        let mut right = bare(400);
        let _shown = right.draw_glyph('-', 388, 12, 1, 0);
        assert!(kinds().contains(&Fault::Edge), "right: {:?}", kinds());
        assert!(!kinds().contains(&Fault::Cut), "right is drawn: {:?}", kinds());
        let mut past = bare(400);
        let _shown = past.draw_glyph('-', 395, 12, 1, 0);
        assert!(kinds().contains(&Fault::Cut), "past: {:?}", kinds());
        let mut flush = bare(400);
        let _shown = flush.draw_glyph(' ', 399, 12, 1, 0);
        assert!(kinds().is_empty(), "a space has no ink: {:?}", kinds());
    }

    #[test]
    fn a_scrolled_glyph_is_judged_unscrolled() {
        let mut scrolled = bare(400);
        let _shown = scrolled.draw_glyph('-', 50, 12, 1, 100);
        assert!(kinds().is_empty(), "scrolled out: {:?}", kinds());
    }

    #[test]
    fn a_blank_glyph_that_is_not_a_space_does_not_show() {
        let mut canvas = bare(400);
        assert!(canvas.draw_glyph('-', 100, 12, 1, 0), "ink shows");
        assert!(canvas.draw_glyph(' ', 100, 12, 1, 0), "a space shows");
        assert!(
            !canvas.draw_glyph('\u{fe0f}', 100, 12, 1, 0),
            "a selector is blank"
        );
        assert!(
            kinds().is_empty(),
            "blank is not a fault by itself: {:?}",
            kinds()
        );
    }

    #[test]
    fn a_status_squeezed_to_an_ellipsis_alone_is_not_shown() {
        let mut canvas = bare(400);
        assert!(
            !canvas.scrolled_text("RECORDING", (0, 16), 1, 0, TextEdge::Start),
            "room for the ellipsis only"
        );
        assert!(
            canvas.scrolled_text("RECORDING", (0, 48), 1, 0, TextEdge::Start),
            "two letters and the ellipsis"
        );
        assert!(
            canvas.scrolled_text("RECORDING", (0, 300), 1, 0, TextEdge::End),
            "whole"
        );
    }

    #[test]
    fn every_squeeze_of_the_corner_notes_the_readings_it_hides() {
        use crate::text_faults::Kind as Fault;
        let hidden = || kinds().iter().filter(|kind| **kind == Fault::Hidden).count();
        let mut single = bare(400);
        single.corner(&[Reading::Sound { muted: false }], 0, 20, 1);
        assert_eq!(hidden(), 1, "single symbol: {:?}", kinds());
        let mut battery = bare(400);
        battery.corner(&[Reading::Battery(50)], 0, 20, 1);
        assert_eq!(hidden(), 1, "single battery: {:?}", kinds());
        let mut fits = bare(400);
        fits.corner(&[Reading::Battery(50)], 0, 120, 1);
        assert_eq!(hidden(), 0, "room: {:?}", kinds());
        let mut several = bare(400);
        several.corner(
            &[
                Reading::Mic { muted: false },
                Reading::Sound { muted: false },
                Reading::Battery(50),
            ],
            0,
            68,
            1,
        );
        assert_eq!(hidden(), 2, "the readings after the first: {:?}", kinds());
        let mut none = bare(400);
        none.corner(
            &[Reading::Mic { muted: false }, Reading::Sound { muted: false }],
            0,
            18,
            1,
        );
        assert_eq!(hidden(), 2, "no room for an ellipsis: {:?}", kinds());
        let mut first = bare(400);
        first.corner(&[Reading::Battery(50), Reading::Mic { muted: false }], 0, 38, 1);
        assert!(hidden() >= 1, "the first reading squeezed: {:?}", kinds());
    }
}
