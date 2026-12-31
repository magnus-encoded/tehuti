//! The one module that looks a glyph up or rasterises it, so every glyph on screen is judged; see docs/text-faults.md.
#![expect(
    clippy::disallowed_methods,
    reason = "this module is the only place that may rasterise or look a glyph up; docs/text-faults.md"
)]

use font8x8::UnicodeFonts;
use fontdue::{Font, Metrics, layout::GlyphPosition};

use crate::text_faults::{Kind, Surface, note};

/// The box drawn for a character nothing can draw.
const ABSENT: [u8; 8] = [255, 129, 129, 129, 129, 129, 129, 255];

/// Characters that have no ink of their own, so a font without them lacks nothing.
#[must_use]
pub const fn invisible(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        )
}

/// Whether some table holds an 8x8 bitmap for `character`; draws nothing.
#[must_use]
pub fn has_bitmap(character: char) -> bool {
    table(character).is_some()
}

fn table(character: char) -> Option<[u8; 8]> {
    crate::pictograms::pictogram(character)
        .or_else(|| font8x8::BASIC_FONTS.get(character))
        .or_else(|| font8x8::LATIN_FONTS.get(character))
        .or_else(|| crate::key_symbols::glyph(character))
}

/// The 8x8 ink of `character`; a box, and a `missing` fault for `context`, when no table has it.
pub fn bitmap(surface: Surface, character: char, context: &str) -> [u8; 8] {
    table(character).unwrap_or_else(|| {
        if invisible(character) {
            return [0; 8];
        }
        note(surface, Kind::Missing, context);
        ABSENT
    })
}

/// The coverage of a laid out glyph of `font`; a character the font lacks is a `missing` fault for `context`.
pub fn outline<User: Copy>(
    surface: Surface,
    font: &Font,
    glyph: &GlyphPosition<User>,
    context: impl FnOnce() -> String,
) -> Vec<u8> {
    if !invisible(glyph.parent) && font.lookup_glyph_index(glyph.parent) == 0 {
        note(surface, Kind::Missing, &context());
    }
    font.rasterize_config(glyph.key).1
}

/// One glyph of `font` at `pixels`, or `None` when the font has none; the caller then asks for a `bitmap`.
#[must_use]
pub fn raster(font: &Font, character: char, pixels: f32) -> Option<(Metrics, Vec<u8>)> {
    (font.lookup_glyph_index(character) != 0).then(|| font.rasterize(character, pixels))
}

/// The first and last lit column of a bitmap.
#[must_use]
pub fn ink_columns(glyph: [u8; 8]) -> Option<(usize, usize)> {
    let all = glyph.into_iter().fold(0u8, |sum, row| sum | row);
    (all != 0).then(|| {
        (
            usize::try_from(all.trailing_zeros()).unwrap_or_default(),
            usize::try_from(7u32.saturating_sub(all.leading_zeros())).unwrap_or_default(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_nothing_draws_is_noted_and_a_variation_selector_is_not() {
        let absent = bitmap(Surface::Keyboard, '\u{e000}', "label");
        assert_eq!(absent, ABSENT, "a box stands in");
        assert!(
            !crate::text_faults::faults_of(Surface::Keyboard).is_empty(),
            "noted"
        );
        crate::text_faults::begin(Surface::Keyboard);
        let selector = bitmap(Surface::Keyboard, '\u{fe0f}', "label");
        assert_eq!(selector, [0; 8], "blank");
        assert!(
            crate::text_faults::faults_of(Surface::Keyboard).is_empty(),
            "nothing to draw"
        );
    }

    #[test]
    fn ink_columns_span_the_lit_cells() {
        assert_eq!(ink_columns([0; 8]), None);
        assert_eq!(
            ink_columns([0b0000_0110, 0b0010_0000, 0, 0, 0, 0, 0, 0]),
            Some((1, 5))
        );
    }
}
