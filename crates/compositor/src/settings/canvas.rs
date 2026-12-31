//! Native-resolution coverage rasterisation for settings artwork.

use core::time::Duration;
use fontdue::{
    Font, FontSettings,
    layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle},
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
    pub(crate) pixels: Vec<u8>,
    pub(crate) trace: bool,
    pub(crate) glyphs: Vec<serde_json::Value>,
    width: usize,
    height: usize,
    scale: (f32, f32),
    font: &'static Font,
    surface: &'static str,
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
    pub(crate) fn new(size: (i32, i32)) -> Option<Self> {
        Self::named(size, "canvas")
    }

    pub(crate) fn named(size: (i32, i32), surface: &'static str) -> Option<Self> {
        let width = usize::try_from(size.0).ok().filter(|value| *value > 0)?;
        let height = usize::try_from(size.1).ok().filter(|value| *value > 0)?;
        let length = width.checked_mul(height)?.checked_mul(4)?;
        let font = FONT.as_ref()?;
        crate::text_faults::begin(surface);
        Some(Self {
            pixels: vec![0; length],
            glyphs: Vec::new(),
            trace: false,
            width,
            height,
            scale: (width as f32 / 1280.0, height as f32 / 720.0),
            font,
            surface,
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
            .map(|character| self.font.metrics(character, pixels).advance_width.ceil())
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
        let mut pen = bounds.0 as f32 * self.scale.0;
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
                pen = self.font_runs(bounds, &text_runs, pixels, pen);
                text_runs.clear();
                if let Some(glyph) = Self::symbol(self.font, symbol) {
                    pen = self.key_symbol(bounds, (symbol, glyph), *colour, pixels, pen);
                }
                rest = after.get(symbol.len_utf8()..).unwrap_or_default();
            }
            if !rest.is_empty() {
                text_runs.push((rest, *colour));
            }
        }
        let _end = self.font_runs(bounds, &text_runs, pixels, pen);
    }

    fn symbol(font: &Font, character: char) -> Option<[u8; 8]> {
        (font.lookup_glyph_index(character) == 0)
            .then(|| crate::key_symbols::glyph(character))
            .flatten()
    }

    fn font_runs(
        &mut self,
        bounds: (usize, usize, usize, usize),
        runs: &[(&str, [u8; 4])],
        pixels: f32,
        pen: f32,
    ) -> f32 {
        if runs.is_empty() {
            return pen;
        }
        let (left, top, width, height) = bounds;
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            x: pen,
            y: top as f32 * self.scale.1,
            ..LayoutSettings::default()
        });
        for (text, colour) in runs {
            layout.append(&[self.font], &TextStyle::with_user_data(text, pixels, 0, *colour));
        }
        let whole: String = runs.iter().map(|(part, _)| *part).collect();
        let (mut outside, mut touching) = (false, false);
        for glyph in layout.glyphs() {
            self.note_missing(glyph.parent, &whole);
            let (_, coverage) = self.font.rasterize_config(glyph.key);
            for (index, alpha) in coverage.into_iter().enumerate() {
                let column =
                    (glyph.x as usize).saturating_add(index.checked_rem(glyph.width).unwrap_or_default());
                let row =
                    (glyph.y as usize).saturating_add(index.checked_div(glyph.width).unwrap_or_default());
                let inside = column >= (left as f32 * self.scale.0) as usize
                    && column < (left.saturating_add(width) as f32 * self.scale.0) as usize
                    && row >= (top as f32 * self.scale.1) as usize
                    && row < (top.saturating_add(height) as f32 * self.scale.1) as usize;
                if alpha >= crate::text_faults::INK_MIN {
                    let reach = crate::text_faults::OVERHANG;
                    outside |= !(column.saturating_add(reach) >= (left as f32 * self.scale.0) as usize
                        && column
                            < ((left.saturating_add(width) as f32 * self.scale.0) as usize)
                                .saturating_add(reach)
                        && row.saturating_add(reach) >= (top as f32 * self.scale.1) as usize
                        && row
                            < ((top.saturating_add(height) as f32 * self.scale.1) as usize)
                                .saturating_add(reach))
                        || column >= self.width
                        || row >= self.height;
                    touching |= crate::text_faults::on_edge(column, row, self.width, self.height);
                }
                if inside {
                    self.blend(column, row, glyph.user_data, f32::from(alpha) / 255.0);
                }
            }
        }
        self.note_ink(&whole, outside, touching);
        pen + runs
            .iter()
            .flat_map(|(text, _)| text.chars())
            .map(|character| self.font.metrics(character, pixels).advance_width)
            .sum::<f32>()
    }

    fn key_symbol(
        &mut self,
        bounds: (usize, usize, usize, usize),
        (shown, glyph): (char, [u8; 8]),
        colour: [u8; 4],
        pixels: f32,
        pen: f32,
    ) -> f32 {
        let (left, top, width, height) = bounds;
        let block = symbol_block(pixels);
        let ascent = self
            .font
            .horizontal_line_metrics(pixels)
            .map_or(pixels * 0.9, |metrics| metrics.ascent);
        let cell_top = block.mul_add(-7.0, (top as f32).mul_add(self.scale.1, ascent));
        let clip = (
            (left as f32 * self.scale.0) as usize,
            (left.saturating_add(width) as f32 * self.scale.0) as usize,
            (top as f32 * self.scale.1) as usize,
            (top.saturating_add(height) as f32 * self.scale.1) as usize,
        );
        let edge = |origin: f32, cell: usize| block.mul_add(cell as f32, origin).round().max(0.0) as usize;
        let (mut outside, mut touching) = (false, false);
        for (column, row) in crate::pictograms::lit(glyph) {
            let column = column.saturating_add(1);
            let (left_edge, right_edge) = (edge(pen, column), edge(pen, column.saturating_add(1)));
            let (top_edge, bottom_edge) = (edge(cell_top, row), edge(cell_top, row.saturating_add(1)));
            outside |= left_edge < clip.0
                || right_edge > clip.1
                || top_edge < clip.2
                || bottom_edge > clip.3
                || right_edge > self.width
                || bottom_edge > self.height;
            touching |= crate::text_faults::on_edge(left_edge, top_edge, self.width, self.height)
                || crate::text_faults::on_edge(
                    right_edge.saturating_sub(1),
                    bottom_edge.saturating_sub(1),
                    self.width,
                    self.height,
                );
            for y in top_edge.max(clip.2)..bottom_edge.min(clip.3) {
                for x in left_edge.max(clip.0)..right_edge.min(clip.1) {
                    self.blend(x, y, colour, 1.0);
                }
            }
        }
        let text = shown.to_string();
        if outside {
            crate::text_faults::note(self.surface, crate::text_faults::Kind::Cut, &text);
        }
        if touching {
            crate::text_faults::note(self.surface, crate::text_faults::Kind::Edge, &text);
        }
        pen + symbol_advance(pixels)
    }

    fn note_missing(&self, character: char, text: &str) {
        if !character.is_control() && self.font.lookup_glyph_index(character) == 0 {
            crate::text_faults::note(self.surface, crate::text_faults::Kind::Missing, text);
        }
    }

    fn note_ink(&self, text: &str, outside: bool, touching: bool) {
        if outside {
            crate::text_faults::note(self.surface, crate::text_faults::Kind::Cut, text);
        }
        if touching {
            crate::text_faults::note(self.surface, crate::text_faults::Kind::Edge, text);
        }
    }

    pub(crate) fn covers(character: char) -> bool {
        FONT.as_ref()
            .is_some_and(|font| font.lookup_glyph_index(character) != 0)
            || crate::key_symbols::glyph(character).is_some()
    }

    fn character_width(font: &Font, character: char, pixels: f32) -> (f32, f32) {
        if Self::symbol(font, character).is_some() {
            return (symbol_advance(pixels), symbol_advance(pixels).ceil());
        }
        let metrics = font.metrics(character, pixels);
        (
            metrics.xmin as f32 + metrics.width as f32,
            metrics.advance_width.ceil(),
        )
    }

    pub(crate) fn line_width(text: &str, size: usize) -> usize {
        let Some(font) = FONT.as_ref() else {
            return 0;
        };
        let mut advance = 0.0;
        let mut right = 0.0_f32;
        for character in text.chars() {
            let (extent, step) = Self::character_width(font, character, size as f32);
            right = right.max(advance + extent.max(step));
            advance += step;
        }
        right.ceil() as usize
    }

    pub(crate) fn ellipsized_line(
        &mut self,
        bounds: (usize, usize, usize, usize),
        runs: &[(&str, [u8; 4])],
        size: usize,
    ) {
        let pixels = size as f32 * self.scale.1;
        let width = bounds.2 as f32 * self.scale.0;
        let ellipsis = self.font.metrics('…', pixels).advance_width.ceil();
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
        self.centred_within((0, 0, usize::MAX, usize::MAX), doubled, text, size, colour);
    }

    pub(crate) fn centred_within(
        &mut self,
        bounds: (usize, usize, usize, usize),
        doubled: (usize, usize),
        text: &str,
        size: usize,
        colour: [u8; 4],
    ) {
        let box_pixels = (
            (bounds.0 as f32 * self.scale.0) as usize,
            (bounds.1 as f32 * self.scale.1) as usize,
            (bounds.0.saturating_add(bounds.2) as f32 * self.scale.0) as usize,
            (bounds.1.saturating_add(bounds.3) as f32 * self.scale.1) as usize,
        );
        let (mut outside, mut touching) = (false, false);
        let centre = (doubled.0 as f32 / 2.0, doubled.1 as f32 / 2.0);
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.append(
            &[self.font],
            &TextStyle::with_user_data(text, size as f32 * self.scale.1, 0, colour),
        );
        let glyphs = layout.glyphs();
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
        let offset_x = centre
            .0
            .mul_add(self.scale.0, -f32::midpoint(left, right))
            .round();
        let offset_y = centre
            .1
            .mul_add(self.scale.1, -f32::midpoint(top, bottom))
            .round();
        for glyph in glyphs {
            let (_, coverage) = self.font.rasterize_config(glyph.key);
            let origin_x = (glyph.x + offset_x).max(0.0) as usize;
            let origin_y = (glyph.y + offset_y).max(0.0) as usize;
            self.note_missing(glyph.parent, text);
            for (index, alpha) in coverage.into_iter().enumerate() {
                let column = origin_x.saturating_add(index.checked_rem(glyph.width).unwrap_or_default());
                let row = origin_y.saturating_add(index.checked_div(glyph.width).unwrap_or_default());
                if alpha >= crate::text_faults::INK_MIN {
                    let reach = crate::text_faults::OVERHANG;
                    outside |= column.saturating_add(reach) < box_pixels.0
                        || column >= box_pixels.2.saturating_add(reach)
                        || row.saturating_add(reach) < box_pixels.1
                        || row >= box_pixels.3.saturating_add(reach)
                        || column >= self.width
                        || row >= self.height;
                    touching |= crate::text_faults::on_edge(column, row, self.width, self.height);
                }
                self.blend(column, row, glyph.user_data, f32::from(alpha) / 255.0);
            }
        }
        self.note_ink(text, outside, touching);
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
    fn sample_glyphs(text: &str, choice: tehuti_core::bar::Font, pixels: f32) -> Vec<Glyph> {
        let block = (pixels / 12.0).floor().max(1.0) as usize;
        let cell = (block.saturating_mul(8), block.saturating_mul(12));
        text.chars()
            .map(|character| {
                let mono = (choice == tehuti_core::bar::Font::LiberationMono)
                    .then(|| crate::bar_font::mono_raster(character, pixels))
                    .flatten();
                mono.map_or_else(
                    || {
                        let samples =
                            crate::bar_font::coverage(character, tehuti_core::bar::Font::Bitmap, false);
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
        let glyphs = Self::sample_glyphs(text, choice, pixels);
        let total: f32 = glyphs.iter().map(|glyph| glyph.5).sum();
        let mut pen = (centre.0 as f32).mul_add(self.scale.0, -(total / 2.0));
        let top = (centre.1 as f32).mul_add(self.scale.1, -(pixels / 2.0));
        let bitmapped = choice != tehuti_core::bar::Font::LiberationMono;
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
                if left >= 0.0 && line >= 0.0 {
                    self.blend(left as usize, line as usize, colour, f32::from(*coverage) / 255.0);
                }
            }
            pen += advance;
        }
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
        let left = x as f32 * self.scale.0;
        let top = y as f32 * self.scale.1;
        let right = x.saturating_add(width) as f32 * self.scale.0;
        let bottom = y.saturating_add(height) as f32 * self.scale.1;
        let radius = radius.min(width / 2).min(height / 2) as f32 * self.scale.0.min(self.scale.1);
        for row in (top.floor() as usize)..(bottom.ceil() as usize).min(self.height) {
            for column in (left.floor() as usize)..(right.ceil() as usize).min(self.width) {
                let sample_x = column as f32 + 0.5;
                let sample_y = row as f32 + 0.5;
                let horizontal = (left + radius - sample_x)
                    .max(sample_x - (right - radius))
                    .max(0.0);
                let vertical = (top + radius - sample_y)
                    .max(sample_y - (bottom - radius))
                    .max(0.0);
                let distance = if horizontal > 0.0 && vertical > 0.0 {
                    horizontal.hypot(vertical)
                } else {
                    horizontal.max(vertical)
                };
                let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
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
        let (mut outside, mut touching) = (false, false);
        for glyph in layout.glyphs() {
            self.note_missing(glyph.parent, text);
            let (_, coverage) = self.font.rasterize_config(glyph.key);
            for (index, alpha) in coverage.into_iter().enumerate() {
                let column = (glyph.x as usize).saturating_add(index.checked_rem(glyph.width).unwrap_or(0));
                let row = (glyph.y as usize).saturating_add(index.checked_div(glyph.width).unwrap_or(0));
                let inside = column < (x.saturating_add(width) as f32 * self.scale.0) as usize
                    && row < (y.saturating_add(height) as f32 * self.scale.1) as usize;
                if alpha >= crate::text_faults::INK_MIN {
                    let reach = crate::text_faults::OVERHANG;
                    outside |= column
                        >= ((x.saturating_add(width) as f32 * self.scale.0) as usize).saturating_add(reach)
                        || row
                            >= ((y.saturating_add(height) as f32 * self.scale.1) as usize)
                                .saturating_add(reach)
                        || column >= self.width
                        || row >= self.height;
                    touching |= crate::text_faults::on_edge(column, row, self.width, self.height);
                }
                if inside {
                    self.blend(column, row, color, f32::from(alpha) / 255.0);
                }
            }
        }
        self.note_ink(text, outside, touching);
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
    use super::Canvas;
    use crate::text_faults::{Kind, faults_of};
    use proptest::prelude::*;

    const WHITE: [u8; 4] = [255; 4];

    fn kinds(surface: &str) -> Vec<Kind> {
        faults_of(surface).iter().map(|fault| fault.kind).collect()
    }

    #[test]
    fn every_canvas_text_call_reports_a_character_without_a_glyph() {
        let absent = "a\u{e000}b";
        for call in 0..4_usize {
            let mut canvas = Canvas::named((1280, 720), "unit-missing").expect("canvas");
            match call {
                0 => canvas.line((100, 100, 400, 40), &[(absent, WHITE)], 20),
                1 => canvas.text(100, 100, absent, 2, WHITE),
                2 => canvas.text_box((100, 100, 400, 40), absent, 2, WHITE),
                _ => canvas.centred((400, 200), absent, 20, WHITE),
            }
            assert!(kinds("unit-missing").contains(&Kind::Missing), "call {call}");
        }
        let mut canvas = Canvas::named((1280, 720), "unit-missing").expect("canvas");
        canvas.line((100, 100, 400, 40), &[("Åå Øø Ææ ⏎ ← +", WHITE)], 20);
        assert!(
            faults_of("unit-missing").is_empty(),
            "{:?}",
            faults_of("unit-missing")
        );
    }

    #[test]
    fn text_outside_its_box_is_reported_and_shortened_text_is_not() {
        let long = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
        let mut canvas = Canvas::named((1280, 720), "unit-cut").expect("canvas");
        canvas.line((100, 100, 200, 40), &[(long, WHITE)], 20);
        assert!(
            kinds("unit-cut").contains(&Kind::Cut),
            "{:?}",
            faults_of("unit-cut")
        );
        let mut canvas = Canvas::named((1280, 720), "unit-cut").expect("canvas");
        canvas.ellipsized_line((100, 100, 200, 40), &[(long, WHITE)], 20);
        assert!(
            !kinds("unit-cut").contains(&Kind::Cut),
            "{:?}",
            faults_of("unit-cut")
        );
        let mut canvas = Canvas::named((1280, 720), "unit-cut").expect("canvas");
        canvas.centred_within((100, 100, 40, 40), (240, 240), long, 20, WHITE);
        assert!(
            kinds("unit-cut").contains(&Kind::Cut),
            "tile: {:?}",
            faults_of("unit-cut")
        );
        let mut canvas = Canvas::named((1280, 720), "unit-edge").expect("canvas");
        canvas.text(0, 100, "W", 2, WHITE);
        assert!(
            kinds("unit-edge").contains(&Kind::Edge),
            "{:?}",
            faults_of("unit-edge")
        );
    }

    proptest! {
        #[test]
        fn text_shortened_by_an_ellipsis_is_never_cut(text in "[A-Za-z0-9 ]{0,60}", width in 40_usize..600) {
            let mut canvas = Canvas::named((1280, 720), "unit-prop").expect("canvas");
            canvas.ellipsized_line((100, 100, width, 40), &[(text.as_str(), WHITE)], 20);
            prop_assert!(!kinds("unit-prop").contains(&Kind::Cut), "{:?}", faults_of("unit-prop"));
        }
    }
}
