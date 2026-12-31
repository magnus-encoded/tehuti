//! Native-resolution coverage rasterisation for settings artwork.

use core::time::Duration;

use crate::{
    screen_buffer::Sheet,
    text_faults::{INK_MIN, INK_SOLID, Kind, Surface, note, on_edge},
};
use fontdue::{
    Font, FontSettings,
    layout::{CoordinateSystem, GlyphPosition, Layout, LayoutSettings, TextStyle},
};

type Glyph = (i32, i32, usize, usize, Vec<u8>, f32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Arrow {
    Upward,
    Downward,
    Leftward,
    Rightward,
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "the canvas is shared by desktop shell artwork"
)]
pub(crate) struct Canvas {
    pixels: Sheet,
    pub(crate) trace: bool,
    pub(crate) glyphs: Vec<serde_json::Value>,
    width: usize,
    height: usize,
    scale: (f32, f32),
    font: &'static Font,
    surface: Surface,
    tile_face: Option<TileFace>,
}

struct TileFace {
    bounds: Bounds,
    radius: usize,
    area: Bounds,
    solid: Vec<bool>,
}

impl TileFace {
    fn position(&self, column: usize, row: usize) -> Option<usize> {
        let (left, top, right, _) = self.area;
        let across = column.checked_sub(left).filter(|_| column < right)?;
        let down = row.checked_sub(top)?;
        down.checked_mul(right.saturating_sub(left))?.checked_add(across)
    }

    fn crowds(&self, (column, row): (usize, usize)) -> bool {
        (row.saturating_sub(1)..=row.saturating_add(1)).any(|down| {
            (column.saturating_sub(1)..=column.saturating_add(1)).any(|across| {
                self.position(across, down)
                    .and_then(|position| self.solid.get(position))
                    .is_some_and(|solid| *solid)
            })
        })
    }

    fn keep(&mut self, caption: &[(usize, usize)]) {
        for (column, row) in caption {
            if let Some(solid) = self
                .position(*column, *row)
                .and_then(|position| self.solid.get_mut(position))
            {
                *solid = true;
            }
        }
    }
}

pub(super) static FONT: std::sync::LazyLock<Option<Font>> = std::sync::LazyLock::new(|| {
    const BYTES: &[u8] = include_bytes!("../../assets/LiberationSans-Regular.ttf");
    Font::from_bytes(BYTES, FontSettings::default()).ok()
});

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "raster coordinates are bounded by the validated output dimensions"
)]
#[expect(
    clippy::float_arithmetic,
    reason = "coverage rasterisation uses fractional physical pixels"
)]
impl Canvas {
    pub(crate) fn named(size: (i32, i32), surface: Surface) -> Option<Self> {
        Self::on_sheet(size, surface, Sheet::begin)
    }

    pub(crate) fn continuing(size: (i32, i32), surface: Surface) -> Option<Self> {
        Self::on_sheet(size, surface, Sheet::resume)
    }

    pub(crate) fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub(crate) fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    pub(crate) fn picture(&mut self, bytes: impl Iterator<Item = u8>) {
        for (pixel, byte) in self.pixels.iter_mut().zip(bytes) {
            *pixel = byte;
        }
    }

    pub(crate) fn finish(self) -> crate::screen_buffer::Judged {
        self.pixels.finish()
    }

    fn on_sheet(
        size: (i32, i32),
        surface: Surface,
        sheet: fn(Surface, (usize, usize)) -> Option<Sheet>,
    ) -> Option<Self> {
        let width = usize::try_from(size.0).ok().filter(|value| *value > 0)?;
        let height = usize::try_from(size.1).ok().filter(|value| *value > 0)?;
        let font = FONT.as_ref()?;
        Some(Self {
            pixels: sheet(surface, (width, height))?,
            glyphs: Vec::new(),
            trace: false,
            width,
            height,
            scale: (width as f32 / 1280.0, height as f32 / 720.0),
            font,
            surface,
            tile_face: None,
        })
    }

    pub(super) fn svg_icon(
        &mut self,
        corner: (usize, usize),
        side: usize,
        icon: &'static str,
        colour: [u8; 4],
    ) {
        let left = (corner.0 as f32 * self.scale.0).round() as usize;
        let top = (corner.1 as f32 * self.scale.1).round() as usize;
        let width = (side as f32 * self.scale.0).round() as u32;
        let height = (side as f32 * self.scale.1).round() as u32;
        if let Some(image) = super::input_icons::raster(icon, width, height, colour) {
            self.image(left, top, &image);
        }
    }

    pub(crate) fn reference(&mut self, width: usize, height: usize) {
        self.scale = (
            self.width as f32 / width as f32,
            self.height as f32 / height as f32,
        );
    }

    pub(super) fn text_width(&self, text: &str, size: usize) -> usize {
        let pixels = size as f32 * self.scale.1;
        let width: f32 = text
            .chars()
            .map(|character| advance(self.font, character, pixels))
            .sum();
        (width / self.scale.0).round() as usize
    }

    pub(super) fn measured_width(&self, text: &str, points: usize) -> usize {
        if self.scale.0 <= 0.0 {
            return 0;
        }
        let pixels = points as f32 * self.scale.1;
        (layout_width(self.font, text, pixels) / self.scale.0).ceil() as usize
    }

    pub(crate) fn line(
        &mut self,
        bounds: (usize, usize, usize, usize),
        runs: &[(&str, [u8; 4])],
        size: usize,
    ) {
        let pixels = size as f32 * self.scale.1;
        let mut pen = (bounds.0 as f32).mul_add(self.scale.0, self.lead(runs, pixels));
        let mut judge = Judge::new(runs);
        let mut text_runs: Vec<(&str, [u8; 4])> = Vec::new();
        for (text, colour) in runs {
            let mut rest: &str = text;
            while let Some((index, symbol)) = rest
                .char_indices()
                .find(|(_, character)| Self::symbol(self.font, *character).is_some())
            {
                let (before, after) = rest.split_at(index);
                if !before.is_empty() {
                    text_runs.push((before, *colour));
                }
                pen = self.font_runs(bounds, (text_runs.as_slice(), pixels, pen), &mut judge);
                text_runs.clear();
                if let Some(glyph) = Self::symbol(self.font, symbol) {
                    pen = self.key_symbol(bounds, (glyph, *colour, pixels, pen), &mut judge);
                }
                rest = after.get(symbol.len_utf8()..).unwrap_or_default();
            }
            if !rest.is_empty() {
                text_runs.push((rest, *colour));
            }
        }
        let _end = self.font_runs(bounds, (text_runs.as_slice(), pixels, pen), &mut judge);
        judge.report(self.surface);
    }

    fn bare(&self, (column, row): (usize, usize), strength: u8) -> bool {
        let opacity = row
            .saturating_mul(self.width)
            .saturating_add(column)
            .saturating_mul(4)
            .saturating_add(3);
        self.surface == Surface::Choice
            && strength >= INK_SOLID
            && self
                .pixels
                .get(opacity)
                .is_some_and(|painted| *painted < INK_SOLID)
    }

    fn is_mark(&self, character: char, pixels: f32) -> bool {
        self.font.metrics(character, pixels).advance_width < 0.5
    }

    fn lead(&self, runs: &[(&str, [u8; 4])], pixels: f32) -> f32 {
        runs.iter()
            .flat_map(|(text, _)| text.chars())
            .next()
            .filter(|character| Self::symbol(self.font, *character).is_none())
            .map_or(0.0, |character| {
                (-(self.font.metrics(character, pixels).xmin as f32)).max(0.0)
            })
    }

    fn symbol(font: &Font, character: char) -> Option<[u8; 8]> {
        (font.lookup_glyph_index(character) == 0)
            .then(|| crate::glyph_ink::key_symbol(character))
            .flatten()
    }

    fn clip(&self, (left, top, width, height): (usize, usize, usize, usize)) -> (usize, usize, usize, usize) {
        (
            (left as f32 * self.scale.0).floor() as usize,
            (top as f32 * self.scale.1).floor() as usize,
            ((left.saturating_add(width)) as f32 * self.scale.0).ceil() as usize,
            ((top.saturating_add(height)) as f32 * self.scale.1).ceil() as usize,
        )
    }

    fn font_runs(
        &mut self,
        bounds: (usize, usize, usize, usize),
        (runs, pixels, pen): (&[(&str, [u8; 4])], f32, f32),
        judge: &mut Judge,
    ) -> f32 {
        if runs.is_empty() {
            return pen;
        }
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            x: pen,
            y: bounds.1 as f32 * self.scale.1,
            ..LayoutSettings::default()
        });
        for (text, colour) in runs {
            layout.append(&[self.font], &TextStyle::with_user_data(text, pixels, 0, *colour));
        }
        let clip = self.clip(bounds);
        let whole = judge.whole;
        for glyph in layout.glyphs() {
            let coverage = crate::glyph_ink::outline(self.surface, self.font, glyph, || join(whole));
            for (index, alpha) in coverage.into_iter().enumerate() {
                let column =
                    (glyph.x as usize).saturating_add(index.checked_rem(glyph.width).unwrap_or_default());
                let row =
                    (glyph.y as usize).saturating_add(index.checked_div(glyph.width).unwrap_or_default());
                let inside = column >= clip.0
                    && column < clip.2
                    && row >= clip.1
                    && row < clip.3
                    && column < self.width
                    && row < self.height;
                judge.ink((column, row), alpha, inside, (self.width, self.height));
                judge.find(Kind::Bare, inside && self.bare((column, row), alpha));
                if inside {
                    self.blend(column, row, glyph.user_data, f32::from(alpha) / 255.0);
                }
            }
            if self.is_mark(glyph.parent, pixels) {
                judge.mark_done();
            } else {
                judge.glyph_done();
            }
        }
        pen + runs
            .iter()
            .flat_map(|(text, _)| text.chars())
            .map(|character| advance(self.font, character, pixels))
            .sum::<f32>()
    }

    fn key_symbol(
        &mut self,
        bounds: (usize, usize, usize, usize),
        (glyph, colour, pixels, pen): ([u8; 8], [u8; 4], f32, f32),
        judge: &mut Judge,
    ) -> f32 {
        let block = symbol_block(pixels);
        let ascent = self
            .font
            .horizontal_line_metrics(pixels)
            .map_or(pixels * 0.9, |metrics| metrics.ascent);
        let cell_top = block.mul_add(-7.0, (bounds.1 as f32).mul_add(self.scale.1, ascent));
        let clip = self.clip(bounds);
        let edge = |origin: f32, cell: usize| block.mul_add(cell as f32, origin).round().max(0.0) as usize;
        let size = (self.width, self.height);
        if let Some((first, _)) = crate::glyph_ink::ink_columns(glyph) {
            judge.begins_at(edge(pen, first.saturating_add(1)));
        }
        for (column, row) in crate::pictograms::lit(glyph) {
            let column = column.saturating_add(1);
            let (left_edge, right_edge) = (edge(pen, column), edge(pen, column.saturating_add(1)));
            let (top_edge, bottom_edge) = (edge(cell_top, row), edge(cell_top, row.saturating_add(1)));
            let inside = left_edge >= clip.0
                && right_edge <= clip.2
                && top_edge >= clip.1
                && bottom_edge <= clip.3
                && right_edge <= self.width
                && bottom_edge <= self.height;
            judge.ink((left_edge, top_edge), u8::MAX, inside, size);
            judge.ink(
                (right_edge.saturating_sub(1), bottom_edge.saturating_sub(1)),
                u8::MAX,
                inside,
                size,
            );
            for y in top_edge.max(clip.1)..bottom_edge.min(clip.3) {
                for x in left_edge.max(clip.0)..right_edge.min(clip.2) {
                    judge.solid((x, y));
                    judge.find(Kind::Bare, self.bare((x, y), u8::MAX));
                    self.blend(x, y, colour, 1.0);
                }
            }
        }
        judge.glyph_done();
        pen + symbol_advance(pixels)
    }

    pub(crate) fn covers(character: char) -> bool {
        FONT.as_ref()
            .is_some_and(|font| font.lookup_glyph_index(character) != 0)
            || crate::glyph_ink::key_symbol(character).is_some()
    }

    fn character_width(font: &Font, character: char, pixels: f32) -> (f32, f32) {
        if Self::symbol(font, character).is_some() {
            return (symbol_advance(pixels), symbol_advance(pixels).ceil());
        }
        let metrics = font.metrics(character, pixels);
        (
            metrics.xmin as f32 + metrics.width as f32,
            advance(font, character, pixels),
        )
    }

    pub(crate) fn line_width(text: &str, size: usize) -> usize {
        FONT.as_ref()
            .map_or(0, |font| Self::reach(font, text, size as f32).ceil() as usize)
    }

    fn reach(font: &Font, text: &str, pixels: f32) -> f32 {
        let mut advance = 0.0;
        let mut right = 0.0_f32;
        for character in text.chars() {
            let (extent, step) = Self::character_width(font, character, pixels);
            right = right.max(advance + extent.max(step));
            advance += step;
        }
        right
    }

    pub(crate) fn unshortened_width(&self, text: &str, size: usize) -> usize {
        if self.scale.0 <= 0.0 {
            return 0;
        }
        let pixels = size as f32 * self.scale.1;
        let reach = Self::reach(self.font, text, pixels) + self.lead(&[(text, [0; 4])], pixels);
        (reach / self.scale.0).ceil() as usize
    }

    pub(crate) fn ellipsized_line(
        &mut self,
        bounds: (usize, usize, usize, usize),
        runs: &[(&str, [u8; 4])],
        size: usize,
    ) {
        let pixels = size as f32 * self.scale.1;
        let width = (bounds.2 as f32).mul_add(self.scale.0, -self.lead(runs, pixels));
        let ellipsis = advance(self.font, '…', pixels);
        let mut characters = Vec::new();
        let mut advance = 0.0;
        let mut prefix = 0;
        let mut overflow = false;
        'runs: for (text, colour) in runs {
            for character in text.chars() {
                let character = if character.is_control() { ' ' } else { character };
                let (extent, step) = Self::character_width(self.font, character, pixels);
                let right = advance + extent.max(step);
                if right > width {
                    overflow = true;
                    break 'runs;
                }
                advance += step;
                characters.push((character.to_string(), *colour));
                if right.max(advance) + ellipsis <= width {
                    prefix = characters.len();
                }
            }
        }
        if overflow {
            characters.truncate(prefix);
            let colour = characters
                .last()
                .map_or_else(|| runs.first().map_or([0; 4], |run| run.1), |run| run.1);
            characters.push(("…".into(), colour));
        }
        let fitted: Vec<_> = characters
            .iter()
            .map(|(text, colour)| (text.as_str(), *colour))
            .collect();
        self.line(bounds, &fitted, size);
    }

    pub(crate) fn record_glyph(&mut self, before: &[u8], circle: (usize, usize, usize)) {
        let mut left = self.width;
        let mut top = self.height;
        let mut right = 0;
        let mut bottom = 0;
        for (index, (old, new)) in before
            .as_chunks::<4>()
            .0
            .iter()
            .zip(self.pixels.as_chunks::<4>().0.iter())
            .enumerate()
        {
            if old != new {
                let x = index.checked_rem(self.width).unwrap_or_default();
                let y = index.checked_div(self.width).unwrap_or_default();
                left = left.min(x);
                top = top.min(y);
                right = right.max(x.saturating_add(1));
                bottom = bottom.max(y.saturating_add(1));
            }
        }
        let (x, y, diameter) = circle;
        self.glyphs.push(serde_json::json!({
            "ink": [left, top, right, bottom],
            "circle": [x as f32 * self.scale.0, y as f32 * self.scale.1,
                x.saturating_add(diameter) as f32 * self.scale.0,
                y.saturating_add(diameter) as f32 * self.scale.1]
        }));
    }

    /// Draws `text` with its inked bounds centred on `doubled`, in half reference units.
    pub(crate) fn centred(&mut self, doubled: (usize, usize), text: &str, size: usize, colour: [u8; 4]) {
        self.draw_centred(None, doubled, text, size, colour);
    }

    pub(crate) fn centred_within(
        &mut self,
        bounds: (usize, usize, usize, usize),
        doubled: (usize, usize),
        text: &str,
        size: usize,
        colour: [u8; 4],
    ) {
        self.draw_centred(Some(bounds), doubled, text, size, colour);
    }

    fn judge_caption(&self, judge: &mut Judge<'_>, tile: &TileFace, pixel: (usize, usize), alpha: u8) {
        if alpha >= INK_MIN {
            let covered = self.rounded_coverage(tile.bounds, tile.radius, pixel.0, pixel.1, 1.0);
            judge.find(Kind::Edge, covered < 1.0);
        }
        judge.find(Kind::Overlap, alpha >= INK_SOLID && tile.crowds(pixel));
    }

    fn draw_centred(
        &mut self,
        bounds: Option<Bounds>,
        doubled: (usize, usize),
        text: &str,
        size: usize,
        colour: [u8; 4],
    ) {
        let face = bounds.and_then(|_| self.tile_face.take());
        let mut caption = Vec::new();
        let clip = bounds.map_or((0, 0, self.width, self.height), |area| self.clip(area));
        let whole = [(text, colour)];
        let mut judge = Judge::new(&whole);
        let centre = (doubled.0 as f32 / 2.0, doubled.1 as f32 / 2.0);
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.append(
            &[self.font],
            &TextStyle::with_user_data(text, size as f32 * self.scale.1, 0, colour),
        );
        let glyphs = layout.glyphs();
        let (left, top, right, bottom) = extent(glyphs);
        let offset_x = centre
            .0
            .mul_add(self.scale.0, -f32::midpoint(left, right))
            .round();
        let offset_y = centre
            .1
            .mul_add(self.scale.1, -f32::midpoint(top, bottom))
            .round();
        for glyph in glyphs {
            let coverage = crate::glyph_ink::outline(self.surface, self.font, glyph, || text.to_owned());
            let origin_x = (glyph.x + offset_x).max(0.0) as usize;
            let origin_y = (glyph.y + offset_y).max(0.0) as usize;
            for (index, alpha) in coverage.into_iter().enumerate() {
                let column = origin_x.saturating_add(index.checked_rem(glyph.width).unwrap_or_default());
                let row = origin_y.saturating_add(index.checked_div(glyph.width).unwrap_or_default());
                let inside = column >= clip.0
                    && column < clip.2
                    && row >= clip.1
                    && row < clip.3
                    && column < self.width
                    && row < self.height;
                judge.ink((column, row), alpha, inside, (self.width, self.height));
                judge.find(Kind::Bare, inside && self.bare((column, row), alpha));
                if let Some(tile) = &face {
                    self.judge_caption(&mut judge, tile, (column, row), alpha);
                    if alpha >= INK_SOLID {
                        caption.push((column, row));
                    }
                }
                if inside {
                    self.blend(column, row, glyph.user_data, f32::from(alpha) / 255.0);
                }
            }
            if self.is_mark(glyph.parent, size as f32 * self.scale.1) {
                judge.mark_done();
            } else {
                judge.glyph_done();
            }
        }
        if let Some(mut tile) = face {
            tile.keep(&caption);
            self.tile_face = Some(tile);
        }
        judge.report(self.surface);
    }

    pub(crate) fn bgra_image_box(&mut self, x: usize, y: usize, side: usize, image: &image::DynamicImage) {
        let width = (side as f32 * self.scale.0).round() as u32;
        let height = (side as f32 * self.scale.1).round() as u32;
        let mut image = image.thumbnail(width.max(1), height.max(1)).to_rgba8();
        for pixel in image.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        let left = (x as f32 * self.scale.0).round() as usize;
        let top = (y as f32 * self.scale.1).round() as usize;
        self.image(
            left.saturating_add(width.saturating_sub(image.width()) as usize / 2),
            top.saturating_add(height.saturating_sub(image.height()) as usize / 2),
            &image,
        );
    }

    pub(crate) fn image(&mut self, x: usize, y: usize, image: &image::RgbaImage) {
        for (column, row, pixel) in image.enumerate_pixels() {
            self.blend(
                x.saturating_add(column as usize),
                y.saturating_add(row as usize),
                pixel.0,
                1.0,
            );
        }
    }

    fn blend(&mut self, x: usize, y: usize, color: [u8; 4], coverage: f32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let offset = y.saturating_mul(self.width).saturating_add(x).saturating_mul(4);
        if let Some(pixel) = self.pixels.get_mut(offset..offset.saturating_add(4)) {
            blend_pixel(pixel, color, alpha(color, coverage));
        }
    }

    /// The glyphs of `text` in the bar font `choice` at `pixels` physical pixels: left bearing, bottom bearing,
    /// width, height, coverage and advance. The bitmap font grows in whole-pixel blocks.
    fn sample_glyphs(&self, text: &str, choice: tehuti_core::bar::Font, pixels: f32) -> Vec<Glyph> {
        let block = (pixels / 12.0).floor().max(1.0) as usize;
        let cell = (block.saturating_mul(8), block.saturating_mul(12));
        text.chars()
            .map(|character| {
                let mono = (choice == tehuti_core::bar::Font::LiberationMono)
                    .then(|| crate::bar_font::mono_raster(character, pixels))
                    .flatten();
                mono.map_or_else(
                    || {
                        let mut buffer = [0; 4];
                        let samples = crate::bar_font::drawn(
                            self.surface,
                            character,
                            tehuti_core::bar::Font::Bitmap,
                            false,
                            character.encode_utf8(&mut buffer),
                        );
                        let mut scaled = vec![0_u8; cell.0.saturating_mul(cell.1)];
                        for (slot, coverage) in scaled.iter_mut().enumerate() {
                            let column = slot
                                .checked_rem(cell.0)
                                .unwrap_or(0)
                                .checked_div(block)
                                .unwrap_or(0);
                            let row = slot
                                .checked_div(cell.0)
                                .unwrap_or(0)
                                .checked_div(block)
                                .unwrap_or(0);
                            *coverage = samples
                                .get(row.saturating_mul(8).saturating_add(column))
                                .copied()
                                .unwrap_or(0);
                        }
                        (0_i32, 0_i32, cell.0, cell.1, scaled, cell.0 as f32)
                    },
                    |(metrics, bitmap)| {
                        (
                            metrics.xmin,
                            metrics.ymin,
                            metrics.width,
                            metrics.height,
                            bitmap,
                            metrics.advance_width,
                        )
                    },
                )
            })
            .collect()
    }

    /// Draws `text` centred on `centre` in the bar font `choice`, `size` reference pixels tall,
    /// rasterised at the physical size: outlines for the mono font, whole-pixel blocks for the bitmap font.
    pub(crate) fn sample_text(
        &mut self,
        centre: (usize, usize),
        text: &str,
        choice: tehuti_core::bar::Font,
        size: usize,
        colour: [u8; 4],
    ) {
        let pixels = size as f32 * self.scale.1;
        let glyphs = self.sample_glyphs(text, choice, pixels);
        let total: f32 = glyphs.iter().map(|glyph| glyph.5).sum();
        let mut pen = (centre.0 as f32).mul_add(self.scale.0, -(total / 2.0));
        let top = (centre.1 as f32).mul_add(self.scale.1, -(pixels / 2.0));
        let bitmapped = choice != tehuti_core::bar::Font::LiberationMono;
        let whole = [(text, colour)];
        let mut judge = Judge::new(&whole);
        for (xmin, ymin, width, height, bitmap, advance) in glyphs {
            let glyph_top = if bitmapped {
                top + (pixels - height as f32) / 2.0
            } else {
                pixels.mul_add(0.8, top) - (ymin as f32 + height as f32)
            };
            for (index, coverage) in bitmap.iter().enumerate() {
                if *coverage == 0 || width == 0 {
                    continue;
                }
                let column = index.checked_rem(width).unwrap_or(0);
                let row = index.checked_div(width).unwrap_or(0);
                let left = (pen + xmin as f32 + column as f32).round();
                let line = (glyph_top + row as f32).round();
                let inside = left >= 0.0 && line >= 0.0;
                judge.ink(
                    (left.max(0.0) as usize, line.max(0.0) as usize),
                    *coverage,
                    inside && (left as usize) < self.width && (line as usize) < self.height,
                    (self.width, self.height),
                );
                if inside {
                    self.blend(left as usize, line as usize, colour, f32::from(*coverage) / 255.0);
                }
            }
            judge.glyph_done();
            pen += advance;
        }
        judge.report(self.surface);
    }

    /// A sine wave `width` wide from `start` (left, middle), with a cycle for about every 15 Hz.
    pub(crate) fn wave_across(&mut self, start: (usize, usize), width: usize, hertz: f32) {
        let cycles = (hertz / 30.0).clamp(1.0, 8.0);
        let left = start.0 as f32 * self.scale.0;
        let span = (width as f32 * self.scale.0).max(1.0);
        let amplitude = width as f32 / 6.0 * self.scale.1;
        let middle = start.1 as f32 * self.scale.1;
        let half = (1.0 * self.scale.1).max(1.0);
        let height = |column: f32| {
            let phase = (column - left) / span * cycles * core::f32::consts::TAU;
            (-phase.sin()).mul_add(amplitude, middle)
        };
        let first = left.floor() as usize;
        let last = (left + span).ceil() as usize;
        for column in first..last {
            let (here, next) = (height(column as f32), height(column as f32 + 1.0));
            let low = here.min(next) - half;
            let high = here.max(next) + half;
            for row in (low.floor().max(0.0) as usize)..(high.ceil().max(0.0) as usize) {
                let covered = (high.min(row as f32 + 1.0) - low.max(row as f32)).clamp(0.0, 1.0);
                self.blend(column, row, super::CYAN, covered);
            }
        }
    }

    pub(crate) fn rectangle(&mut self, x: usize, y: usize, width: usize, height: usize, color: [u8; 4]) {
        let left = x as f32 * self.scale.0;
        let top = y as f32 * self.scale.1;
        let right = x.saturating_add(width) as f32 * self.scale.0;
        let bottom = y.saturating_add(height) as f32 * self.scale.1;
        let first_column = (left.floor() as usize).min(self.width);
        let end_column = (right.ceil() as usize).min(self.width);
        let column_coverage: Vec<f32> = (first_column..end_column)
            .map(|column| (right.min(column as f32 + 1.0) - left.max(column as f32)).clamp(0.0, 1.0))
            .collect();
        let full = Lookup::new(color, alpha(color, 1.0));
        let full_row_alphas: Vec<u8> = column_coverage
            .iter()
            .map(|coverage| alpha(color, *coverage))
            .collect();
        for row in (top.floor() as usize)..(bottom.ceil() as usize).min(self.height) {
            let row_coverage = (bottom.min(row as f32 + 1.0) - top.max(row as f32)).clamp(0.0, 1.0);
            let start = row
                .saturating_mul(self.width)
                .saturating_add(first_column)
                .saturating_mul(4);
            let end = row
                .saturating_mul(self.width)
                .saturating_add(end_column)
                .saturating_mul(4);
            let Some(pixels) = self.pixels.get_mut(start..end) else {
                continue;
            };
            let partial_row_alphas: Vec<u8>;
            let row_alphas: &[u8] = if row_coverage >= 1.0 {
                &full_row_alphas
            } else {
                partial_row_alphas = column_coverage
                    .iter()
                    .map(|coverage| alpha(color, row_coverage * coverage))
                    .collect();
                &partial_row_alphas
            };
            for (pixel, &pixel_alpha) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(row_alphas) {
                if pixel_alpha == full.alpha {
                    full.apply(pixel);
                } else {
                    blend_pixel(pixel, color, pixel_alpha);
                }
            }
        }
    }

    pub(crate) fn circle(&mut self, centre: (usize, usize), radius: usize, colour: [u8; 4]) {
        let x = centre.0 as f32 * self.scale.0;
        let y = centre.1 as f32 * self.scale.1;
        let radius = radius as f32 * self.scale.0.min(self.scale.1);
        for row in ((y - radius).floor().max(0.0) as usize)..((y + radius).ceil() as usize).min(self.height) {
            for column in
                ((x - radius).floor().max(0.0) as usize)..((x + radius).ceil() as usize).min(self.width)
            {
                let distance = (column as f32 + 0.5 - x).hypot(row as f32 + 0.5 - y);
                self.blend(column, row, colour, (radius + 0.5 - distance).clamp(0.0, 1.0));
            }
        }
    }

    pub(super) fn arrow(&mut self, bounds: (usize, usize, usize, usize), direction: Arrow, colour: [u8; 4]) {
        let (x, y, width, height) = bounds;
        if width == 0 || height == 0 {
            return;
        }
        let left = x as f32 * self.scale.0;
        let top = y as f32 * self.scale.1;
        let right = x.saturating_add(width) as f32 * self.scale.0;
        let bottom = y.saturating_add(height) as f32 * self.scale.1;
        let mid_x = f32::midpoint(left, right);
        let mid_y = f32::midpoint(top, bottom);
        let (first, second, third) = match direction {
            Arrow::Upward => ((mid_x, top), (right, bottom), (left, bottom)),
            Arrow::Downward => ((left, top), (right, top), (mid_x, bottom)),
            Arrow::Leftward => ((left, mid_y), (right, top), (right, bottom)),
            Arrow::Rightward => ((left, top), (right, mid_y), (left, bottom)),
        };
        let edges = [(first, second), (second, third), (third, first)];
        for row in (top.floor() as usize)..(bottom.ceil() as usize).min(self.height) {
            for column in (left.floor() as usize)..(right.ceil() as usize).min(self.width) {
                let sample_x = column as f32 + 0.5;
                let sample_y = row as f32 + 0.5;
                let distance = edges
                    .iter()
                    .map(|&(start, end)| {
                        let edge_x = end.0 - start.0;
                        let edge_y = end.1 - start.1;
                        let length = edge_x.hypot(edge_y);
                        if length == 0.0 {
                            return -1.0;
                        }
                        (sample_x - start.0).mul_add(-edge_y, (sample_y - start.1) * edge_x) / length
                    })
                    .fold(f32::MAX, f32::min);
                let coverage = (distance + 0.5).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(column, row, colour, coverage);
                }
            }
        }
    }

    pub(super) fn tile_face(&mut self, bounds: Bounds, radius: usize, colour: [u8; 4]) {
        let area = self.clip(bounds);
        let pixels = area
            .2
            .saturating_sub(area.0)
            .saturating_mul(area.3.saturating_sub(area.1));
        self.tile_face = Some(TileFace {
            bounds,
            radius,
            area,
            solid: vec![false; pixels],
        });
        self.rounded_rectangle(bounds, radius, colour);
    }

    fn rounded_coverage(&self, bounds: Bounds, radius: usize, column: usize, row: usize, gap: f32) -> f32 {
        let (x, y, width, height) = bounds;
        let left = x as f32 * self.scale.0;
        let top = y as f32 * self.scale.1;
        let right = x.saturating_add(width) as f32 * self.scale.0;
        let bottom = y.saturating_add(height) as f32 * self.scale.1;
        let radius = radius.min(width / 2).min(height / 2) as f32 * self.scale.0.min(self.scale.1);
        let sample_x = column as f32 + 0.5;
        let sample_y = row as f32 + 0.5;
        let horizontal = ((left + radius - sample_x).max(sample_x - (right - radius)) + gap).max(0.0);
        let vertical = ((top + radius - sample_y).max(sample_y - (bottom - radius)) + gap).max(0.0);
        let distance = if horizontal > 0.0 && vertical > 0.0 {
            horizontal.hypot(vertical)
        } else {
            horizontal.max(vertical)
        };
        (radius + 0.5 - distance).clamp(0.0, 1.0)
    }

    pub(crate) fn rounded_rectangle(
        &mut self,
        bounds: (usize, usize, usize, usize),
        radius: usize,
        colour: [u8; 4],
    ) {
        let (x, y, width, height) = bounds;
        if radius == 0 {
            self.rectangle(x, y, width, height, colour);
            return;
        }
        let (left, top, right, bottom) = self.clip(bounds);
        for row in top..bottom.min(self.height) {
            for column in left..right.min(self.width) {
                let coverage = self.rounded_coverage(bounds, radius, column, row, 0.0);
                self.blend(column, row, colour, coverage);
            }
        }
    }

    pub(crate) fn text(&mut self, x: usize, y: usize, text: &str, scale: usize, color: [u8; 4]) {
        self.text_box((x, y, usize::MAX, usize::MAX), text, scale, color);
    }

    pub(crate) fn text_box(
        &mut self,
        bounds: (usize, usize, usize, usize),
        text: &str,
        scale: usize,
        color: [u8; 4],
    ) {
        let (x, y, width, height) = bounds;
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            x: x as f32 * self.scale.0,
            y: y as f32 * self.scale.1,
            max_width: (width != usize::MAX).then_some(width as f32 * self.scale.0),
            ..LayoutSettings::default()
        });
        layout.append(
            &[self.font],
            &TextStyle::new(text, scale as f32 * 8.0 * self.scale.1, 0),
        );
        let whole = [(text, color)];
        let mut judge = Judge::new(&whole);
        let right = (x.saturating_add(width) as f32 * self.scale.0) as usize;
        let bottom = (y.saturating_add(height) as f32 * self.scale.1) as usize;
        for glyph in layout.glyphs() {
            let coverage = crate::glyph_ink::outline(self.surface, self.font, glyph, || text.to_owned());
            for (index, alpha) in coverage.into_iter().enumerate() {
                let column = (glyph.x as usize).saturating_add(index.checked_rem(glyph.width).unwrap_or(0));
                let row = (glyph.y as usize).saturating_add(index.checked_div(glyph.width).unwrap_or(0));
                let inside = column < right && row < bottom && column < self.width && row < self.height;
                judge.ink((column, row), alpha, inside, (self.width, self.height));
                if inside {
                    self.blend(column, row, color, f32::from(alpha) / 255.0);
                }
            }
            judge.glyph_done();
        }
        judge.report(self.surface);
    }

    pub(crate) fn bitmap_glyph(
        &mut self,
        corner: (usize, usize),
        (character, cell): (char, usize),
        colour: [u8; 4],
    ) {
        let mut buffer = [0; 4];
        let context: &str = character.encode_utf8(&mut buffer);
        let glyph = crate::glyph_ink::bitmap(self.surface, character, context);
        let whole = [(context, colour)];
        let mut judge = Judge::new(&whole);
        let size = (self.width, self.height);
        for (column, row) in crate::pictograms::lit(glyph) {
            let left = (corner.0.saturating_add(column.saturating_mul(cell)) as f32 * self.scale.0) as usize;
            let top = (corner.1.saturating_add(row.saturating_mul(cell)) as f32 * self.scale.1) as usize;
            let right = (corner
                .0
                .saturating_add(column.saturating_add(1).saturating_mul(cell))
                as f32
                * self.scale.0)
                .ceil() as usize;
            let bottom = (corner
                .1
                .saturating_add(row.saturating_add(1).saturating_mul(cell)) as f32
                * self.scale.1)
                .ceil() as usize;
            let inside = right <= self.width && bottom <= self.height;
            judge.ink((left, top), u8::MAX, inside, size);
            judge.ink(
                (right.saturating_sub(1), bottom.saturating_sub(1)),
                u8::MAX,
                inside,
                size,
            );
            self.rectangle(
                corner.0.saturating_add(column.saturating_mul(cell)),
                corner.1.saturating_add(row.saturating_mul(cell)),
                cell,
                cell,
                colour,
            );
        }
        judge.report(self.surface);
    }

    pub(crate) fn thumbnail(&mut self, x: usize, y: usize, image: &image::RgbaImage, locked: bool) {
        for row in
            (y as f32 * self.scale.1) as usize..((y.saturating_add(135)) as f32 * self.scale.1) as usize
        {
            for column in
                (x as f32 * self.scale.0) as usize..((x.saturating_add(240)) as f32 * self.scale.0) as usize
            {
                let source_x = ((column as f32 / self.scale.0 - x as f32) as u32).min(239);
                let source_y = ((row as f32 / self.scale.1 - y as f32) as u32).min(134);
                let pixel = image.get_pixel(source_x, source_y).0;
                let [red, green, blue, alpha] = pixel;
                let dim = if locked { 3 } else { 1 };
                self.blend(
                    column,
                    row,
                    [
                        blue.checked_div(dim).unwrap_or_default(),
                        green.checked_div(dim).unwrap_or_default(),
                        red.checked_div(dim).unwrap_or_default(),
                        alpha,
                    ],
                    1.0,
                );
            }
        }
    }

    pub(crate) fn countdown(&mut self, remaining: Duration) {
        let fraction = remaining.as_secs_f32() / 15.0;
        let pixel_width = 1.0 / self.scale.0.min(self.scale.1);
        for row in (460.0 * self.scale.1) as usize..(640.0 * self.scale.1) as usize {
            for column in (1000.0 * self.scale.0) as usize..(1180.0 * self.scale.0) as usize {
                let delta_x = (column as f32 + 0.5) / self.scale.0 - 1090.0;
                let delta_y = (row as f32 + 0.5) / self.scale.1 - 550.0;
                let distance = (delta_x.hypot(delta_y) - 78.0).abs();
                let coverage = ((4.0 - distance) / pixel_width + 0.5).clamp(0.0, 1.0);
                let angle = delta_x.atan2(-delta_y).rem_euclid(core::f32::consts::TAU);
                let color = if angle / core::f32::consts::TAU <= fraction {
                    super::AMBER
                } else {
                    [42, 51, 54, 255]
                };
                self.blend(column, row, color, coverage);
            }
        }
    }
}

type Bounds = (usize, usize, usize, usize);

#[expect(
    clippy::float_arithmetic,
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "glyph sizes are bounded by the output"
)]
fn extent(glyphs: &[GlyphPosition<[u8; 4]>]) -> (f32, f32, f32, f32) {
    let left = glyphs.iter().map(|glyph| glyph.x).fold(f32::MAX, f32::min);
    let top = glyphs.iter().map(|glyph| glyph.y).fold(f32::MAX, f32::min);
    let right = glyphs
        .iter()
        .map(|glyph| glyph.x + glyph.width as f32)
        .fold(f32::MIN, f32::max);
    let bottom = glyphs
        .iter()
        .map(|glyph| glyph.y + glyph.height as f32)
        .fold(f32::MIN, f32::max);
    (left, top, right, bottom)
}

/// Judges the ink of one text as it is drawn; the rules are in docs/text-faults.md.
struct Judge<'text> {
    whole: &'text [(&'text str, [u8; 4])],
    found: Vec<Kind>,
    previous: Vec<(usize, usize)>,
    previous_box: Option<Bounds>,
    current: Vec<(usize, usize)>,
    current_box: Option<Bounds>,
    begins: Option<usize>,
}

impl<'text> Judge<'text> {
    const fn new(whole: &'text [(&'text str, [u8; 4])]) -> Self {
        Self {
            whole,
            found: Vec::new(),
            previous: Vec::new(),
            previous_box: None,
            current: Vec::new(),
            current_box: None,
            begins: None,
        }
    }

    fn has(&self, kind: Kind) -> bool {
        self.found.contains(&kind)
    }

    fn find(&mut self, kind: Kind, found: bool) {
        if found && !self.has(kind) {
            self.found.push(kind);
        }
    }

    fn ink(&mut self, pixel: (usize, usize), strength: u8, drawn: bool, (width, height): (usize, usize)) {
        if strength >= INK_MIN {
            self.find(Kind::Cut, !drawn);
            self.find(Kind::Edge, on_edge(pixel.0, pixel.1, width, height));
        }
        if strength >= INK_SOLID && drawn {
            self.solid(pixel);
        }
    }

    fn solid(&mut self, pixel: (usize, usize)) {
        let (x, y) = pixel;
        self.current_box = Some(
            self.current_box
                .map_or((x, y, x, y), |(left, top, right, bottom)| {
                    (left.min(x), top.min(y), right.max(x), bottom.max(y))
                }),
        );
        self.current.push(pixel);
    }

    const fn begins_at(&mut self, left: usize) {
        self.begins = Some(left);
    }

    fn mark_done(&mut self) {
        self.current.clear();
        self.current_box = None;
        self.begins = None;
    }

    fn glyph_done(&mut self) {
        let Some(now) = self.current_box.take() else {
            self.begins = None;
            return;
        };
        let under_symbol = self
            .begins
            .take()
            .is_some_and(|left| self.previous_box.is_some_and(|before| left <= before.2));
        self.find(Kind::Overlap, under_symbol || self.crosses(now));
        core::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
        self.previous_box = Some(now);
    }

    fn crosses(&self, now: Bounds) -> bool {
        let Some(before) = self.previous_box else {
            return false;
        };
        let (left, top) = (now.0.max(before.0), now.1.max(before.1));
        let (right, bottom) = (now.2.min(before.2), now.3.min(before.3));
        if left > right || top > bottom {
            return false;
        }
        let width = right.saturating_sub(left).saturating_add(1);
        let height = bottom.saturating_sub(top).saturating_add(1);
        let inside = |(x, y): (usize, usize)| x >= left && x <= right && y >= top && y <= bottom;
        let slot = |(x, y): (usize, usize)| {
            y.saturating_sub(top)
                .saturating_mul(width)
                .saturating_add(x.saturating_sub(left))
        };
        let mut mask = vec![false; width.saturating_mul(height)];
        for pixel in self.previous.iter().copied().filter(|pixel| inside(*pixel)) {
            if let Some(cell) = mask.get_mut(slot(pixel)) {
                *cell = true;
            }
        }
        self.current
            .iter()
            .copied()
            .any(|pixel| inside(pixel) && mask.get(slot(pixel)).copied().unwrap_or(false))
    }

    fn report(&self, surface: Surface) {
        if self.found.is_empty() {
            return;
        }
        let text = join(self.whole);
        for kind in [Kind::Cut, Kind::Edge, Kind::Overlap, Kind::Bare] {
            if self.has(kind) {
                note(surface, kind, &text);
            }
        }
    }
}

fn advance(font: &Font, character: char, pixels: f32) -> f32 {
    font.metrics(character, pixels).advance_width.ceil()
}

fn join(runs: &[(&str, [u8; 4])]) -> String {
    runs.iter().map(|(part, _)| *part).collect()
}

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "glyph widths are bounded by the rasterised font size"
)]
#[expect(
    clippy::float_arithmetic,
    reason = "font layout measures fractional physical pixels"
)]
pub(super) fn layout_width(font: &Font, text: &str, pixels: f32) -> f32 {
    if text.is_empty() || pixels <= 0.0 {
        return 0.0;
    }
    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.append(&[font], &TextStyle::new(text, pixels, 0));
    let glyphs = layout.glyphs();
    if glyphs.is_empty() {
        return 0.0;
    }
    let left = glyphs.iter().map(|glyph| glyph.x).fold(f32::MAX, f32::min);
    let right = glyphs
        .iter()
        .map(|glyph| glyph.x + glyph.width as f32)
        .fold(f32::MIN, f32::max);
    (right - left).max(0.0)
}

#[expect(
    clippy::float_arithmetic,
    reason = "glyph cells are fractional physical pixels"
)]
fn symbol_block(pixels: f32) -> f32 {
    pixels / 10.0
}

#[expect(
    clippy::float_arithmetic,
    reason = "glyph cells are fractional physical pixels"
)]
fn symbol_advance(pixels: f32) -> f32 {
    symbol_block(pixels) * 10.0
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the product of an opacity and a clamped coverage lies within 0..=255"
)]
#[expect(
    clippy::float_arithmetic,
    reason = "coverage is a fraction of a physical pixel"
)]
fn alpha(color: [u8; 4], coverage: f32) -> u8 {
    let [_, _, _, opacity] = color;
    (f32::from(opacity) * coverage.clamp(0.0, 1.0)).round() as u8
}

/// Precomputed blends of one colour at one alpha, for the many fully covered pixels of a rectangle.
struct Lookup {
    alpha: u8,
    channels: [[u8; 256]; 4],
}

impl Lookup {
    fn new(color: [u8; 4], alpha: u8) -> Self {
        let mut channels = [[0; 256]; 4];
        for (destination, value) in (0..=u8::MAX).enumerate() {
            let mut pixel = [value; 4];
            blend_pixel(&mut pixel, color, alpha);
            for (channel, blended) in channels.iter_mut().zip(pixel) {
                if let Some(entry) = channel.get_mut(destination) {
                    *entry = blended;
                }
            }
        }
        Self { alpha, channels }
    }

    fn apply(&self, pixel: &mut [u8]) {
        for (channel, table) in pixel.iter_mut().zip(&self.channels) {
            *channel = table.get(usize::from(*channel)).copied().unwrap_or(*channel);
        }
    }
}

/// Integer source-over blending; `f32::mul_add` is a slow software call on CPUs without FMA.
fn blend_pixel(pixel: &mut [u8], color: [u8; 4], alpha: u8) {
    let alpha = u16::from(alpha);
    let mix = |destination: u8, source: u8| {
        let mixed = u16::from(destination)
            .saturating_mul(255_u16.saturating_sub(alpha))
            .saturating_add(u16::from(source).saturating_mul(alpha))
            .saturating_add(127)
            / 255;
        u8::try_from(mixed).unwrap_or(u8::MAX)
    };
    let [red, green, blue, _] = color;
    for (channel, source) in pixel.iter_mut().zip([red, green, blue, u8::MAX]) {
        *channel = mix(*channel, source);
    }
}

#[cfg(test)]
mod tests {
    use super::{Canvas, Judge, advance};
    use crate::text_faults::{Kind, Surface, faults_of};
    use fontdue::layout::{CoordinateSystem, Layout, TextStyle};
    use proptest::prelude::*;

    const WHITE: [u8; 4] = [255; 4];
    const SURFACE: Surface = Surface::Settings;

    fn kinds() -> Vec<Kind> {
        faults_of(SURFACE).iter().map(|fault| fault.kind).collect()
    }

    fn canvas() -> Canvas {
        Canvas::named((1280, 720), SURFACE).expect("canvas")
    }

    #[test]
    fn a_choice_text_without_a_plate_is_reported() {
        for plate in [false, true] {
            let mut canvas = Canvas::named((1280, 720), Surface::Choice).expect("canvas");
            if plate {
                canvas.rectangle(100, 100, 400, 60, [0, 0, 0, 255]);
            }
            canvas.line((120, 110, 360, 40), &[("Force quit", WHITE)], 20);
            canvas.centred((600, 260), "Wait", 20, WHITE);
            let bare: Vec<_> = faults_of(Surface::Choice)
                .into_iter()
                .map(|fault| (fault.kind, fault.text))
                .collect();
            let expected = [(Kind::Bare, "Force quit".into()), (Kind::Bare, "Wait".into())];
            assert_eq!(bare, if plate { &[][..] } else { &expected }, "plate {plate}");
        }
    }

    #[test]
    fn every_canvas_text_call_reports_a_character_without_a_glyph() {
        let absent = "a\u{e000}b";
        for call in 0..5_usize {
            let mut canvas = canvas();
            match call {
                0 => canvas.line((100, 100, 400, 40), &[(absent, WHITE)], 20),
                1 => canvas.text(100, 100, absent, 2, WHITE),
                2 => canvas.text_box((100, 100, 400, 40), absent, 2, WHITE),
                3 => canvas.centred((400, 200), absent, 20, WHITE),
                _ => canvas.sample_text(
                    (400, 200),
                    absent,
                    tehuti_core::bar::Font::LiberationMono,
                    20,
                    WHITE,
                ),
            }
            assert!(kinds().contains(&Kind::Missing), "call {call}");
        }
        let mut whole = canvas();
        whole.line(
            (100, 100, 400, 40),
            &[(
                "\u{c5}\u{e5} \u{d8}\u{f8} \u{c6}\u{e6} \u{23ce} \u{2190} +",
                WHITE,
            )],
            20,
        );
        assert!(faults_of(SURFACE).is_empty(), "{:?}", faults_of(SURFACE));
    }

    #[test]
    fn a_variation_selector_is_not_a_missing_character() {
        let mut canvas = canvas();
        canvas.line((100, 100, 400, 40), &[("A\u{fe0f}B", WHITE)], 20);
        canvas.centred((400, 200), "A\u{fe0f}B", 20, WHITE);
        assert!(faults_of(SURFACE).is_empty(), "{:?}", faults_of(SURFACE));
    }

    #[test]
    fn a_combining_mark_over_its_base_is_not_an_overlap() {
        let mut canvas = canvas();
        canvas.line((100, 100, 400, 40), &[("E\u{301}", WHITE)], 40);
        canvas.centred((400, 200), "E\u{301}", 40, WHITE);
        assert!(!kinds().contains(&Kind::Overlap), "{:?}", faults_of(SURFACE));
        assert!(!kinds().contains(&Kind::Missing), "{:?}", faults_of(SURFACE));
    }

    #[test]
    fn measuring_and_drawing_advance_alike() {
        let canvas = canvas();
        let text = "Hello, World 0123 (a+b) jj";
        let pixels = 20.0;
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.append(&[canvas.font], &TextStyle::new(text, pixels, 0));
        let last = layout.glyphs().last().expect("glyphs");
        let before: f32 = text
            .chars()
            .rev()
            .skip(1)
            .map(|character| advance(canvas.font, character, pixels))
            .sum();
        let origin = last.x
            - f32::from(i16::try_from(canvas.font.metrics(last.parent, pixels).xmin).unwrap_or_default());
        assert!((origin - before).abs() < 1.0, "drawn {origin}, measured {before}");
        let measured = f32::from(u16::try_from(canvas.text_width(text, 20)).unwrap_or_default());
        assert!(
            (measured - (before + advance(canvas.font, 'j', pixels))).abs() < 1.0,
            "text_width {measured}"
        );
    }

    #[test]
    fn boxes_that_meet_without_shared_pixels_are_not_an_overlap() {
        let size = (100, 100);
        let mut judge = Judge::new(&[("ab", WHITE)]);
        for pixel in [(10, 10), (14, 14)] {
            judge.ink(pixel, 255, true, size);
        }
        judge.glyph_done();
        for pixel in [(12, 12), (14, 10)] {
            judge.ink(pixel, 255, true, size);
        }
        judge.glyph_done();
        assert!(!judge.has(Kind::Overlap), "boxes cross, pixels do not");
        judge.ink((14, 10), 255, true, size);
        judge.glyph_done();
        assert!(judge.has(Kind::Overlap), "the same pixel");
    }

    #[test]
    fn text_outside_its_box_is_reported_and_shortened_text_is_not() {
        let long = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
        let mut first = canvas();
        first.line((100, 100, 200, 40), &[(long, WHITE)], 20);
        assert!(kinds().contains(&Kind::Cut), "{:?}", faults_of(SURFACE));
        let mut second = canvas();
        second.ellipsized_line((100, 100, 200, 40), &[(long, WHITE)], 20);
        assert!(!kinds().contains(&Kind::Cut), "{:?}", faults_of(SURFACE));
        let mut third = canvas();
        third.centred_within((100, 100, 40, 40), (240, 240), long, 20, WHITE);
        assert!(kinds().contains(&Kind::Cut), "tile: {:?}", faults_of(SURFACE));
        let mut fourth = canvas();
        fourth.text(0, 100, "W", 2, WHITE);
        assert!(kinds().contains(&Kind::Edge), "{:?}", faults_of(SURFACE));
    }

    #[test]
    fn ink_beside_the_box_edge_is_not_cut_and_ink_past_it_is() {
        let mut fits = canvas();
        fits.line((100, 100, 40, 40), &[("W", WHITE)], 20);
        assert!(!kinds().contains(&Kind::Cut), "fits: {:?}", faults_of(SURFACE));
        let mut narrow = canvas();
        narrow.line((100, 100, 10, 40), &[("W", WHITE)], 20);
        assert!(kinds().contains(&Kind::Cut), "narrow: {:?}", faults_of(SURFACE));
    }

    #[test]
    fn a_key_symbol_after_text_is_apart_from_it() {
        let mut apart = canvas();
        let hard = "\u{c5}\u{e5} \u{d8}\u{f8} \u{c6}\u{e6} (a+b), 100% it's: \u{21e7} \u{232b} \u{21e5} \u{23ce} \u{2190} \u{2192}";
        apart.line((24, 8, 760, 24), &[(hard, WHITE)], 20);
        assert!(
            !kinds().contains(&Kind::Overlap),
            "apart: {:?}",
            faults_of(SURFACE)
        );
    }

    #[test]
    fn the_judge_separates_fringe_from_lost_ink_and_overlap_from_neighbours() {
        let size = (100, 100);
        let mut fringe = Judge::new(&[("a", WHITE)]);
        fringe.ink((10, 10), 15, false, size);
        assert!(!fringe.has(Kind::Cut), "ink under 16 is fringe");
        fringe.ink((10, 10), 16, false, size);
        assert!(fringe.has(Kind::Cut), "ink from 16 that was not drawn is lost");
        let mut seen = Judge::new(&[("a", WHITE)]);
        seen.ink((10, 10), 255, true, size);
        assert!(!seen.has(Kind::Cut) && !seen.has(Kind::Edge), "drawn inside");
        seen.ink((0, 10), 255, true, size);
        assert!(seen.has(Kind::Edge), "column zero touches the edge");
        let mut near = Judge::new(&[("ab", WHITE)]);
        near.ink((10, 10), 127, true, size);
        near.glyph_done();
        near.ink((10, 10), 255, true, size);
        near.glyph_done();
        assert!(!near.has(Kind::Overlap), "faint ink is not covering anything");
        let mut over = Judge::new(&[("ab", WHITE)]);
        over.ink((10, 10), 128, true, size);
        over.glyph_done();
        over.ink((10, 10), 128, true, size);
        over.glyph_done();
        assert!(over.has(Kind::Overlap), "solid ink on solid ink");
        let mut beside = Judge::new(&[("ab", WHITE)]);
        beside.ink((10, 10), 255, true, size);
        beside.glyph_done();
        beside.ink((11, 10), 255, true, size);
        beside.glyph_done();
        assert!(!beside.has(Kind::Overlap), "neighbouring columns are apart");
        let mut symbol = Judge::new(&[("a", WHITE)]);
        symbol.ink((10, 10), 255, true, size);
        symbol.glyph_done();
        symbol.begins_at(10);
        symbol.ink((12, 20), 255, true, size);
        symbol.glyph_done();
        assert!(
            symbol.has(Kind::Overlap),
            "a symbol that starts under the last ink"
        );
    }

    proptest! {
        #[test]
        fn text_shortened_by_an_ellipsis_is_never_cut(text in "[A-Za-z0-9 ]{0,60}", width in 40_usize..600) {
            let mut canvas = canvas();
            canvas.ellipsized_line((100, 100, width, 40), &[(text.as_str(), WHITE)], 20);
            prop_assert!(!kinds().contains(&Kind::Cut), "{:?}", faults_of(SURFACE));
        }

        #[test]
        fn ordinary_text_never_overlaps_itself(text in "[A-Za-z0-9.,:;'() %+-]{0,50}") {
            let mut canvas = canvas();
            canvas.line((100, 100, 1000, 40), &[(text.as_str(), WHITE)], 20);
            prop_assert!(!kinds().contains(&Kind::Overlap), "{:?}", faults_of(SURFACE));
        }
    }
}
