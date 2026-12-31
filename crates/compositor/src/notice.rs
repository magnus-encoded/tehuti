//! A fixed speech notice drawn above client surfaces without taking focus.

use smithay::backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer};

use crate::settings::canvas::Canvas;
use crate::text_faults::Surface;

const FONT_SIZE: usize = 20;
const PADDING: usize = 8;
const ROW_HEIGHT: usize = 32;

#[must_use]
pub fn speech_notice_buffer() -> MemoryRenderBuffer {
    notice_buffer("NO SPEECH MAPPING")
}

#[must_use]
pub fn notice_buffer(text: &str) -> MemoryRenderBuffer {
    marked_notice_buffer(text, None)
}

#[must_use]
pub fn marked_notice_buffer(text: &str, marked_line: Option<usize>) -> MemoryRenderBuffer {
    if text == "🖱" {
        return mouse_notice_buffer();
    }
    let visible_lines = wrapped_notice_lines(text);
    let widths: Vec<_> = visible_lines
        .iter()
        .map(|(_, line)| {
            let (indent, label) = indented(line);
            indent.saturating_add(Canvas::line_width(label, FONT_SIZE))
        })
        .collect();
    let marker =
        marked_line.and_then(|marked| visible_lines.iter().rposition(|(source, _)| *source == marked));
    let width = widths
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(2 * PADDING)
        .max(64)
        .saturating_add(if marker.is_some() { 16 } else { 0 });
    let height = visible_lines.len().max(1).saturating_mul(ROW_HEIGHT);
    let size = (
        i32::try_from(width).unwrap_or(64),
        i32::try_from(height).unwrap_or(32),
    );
    let Some(mut canvas) = Canvas::named(size, Surface::Notice) else {
        return crate::screen_buffer::blank(size);
    };
    canvas.reference(width, height);
    canvas.rectangle(0, 0, width, height, [32, 32, 32, 255]);
    for (row, ((_, line), line_width)) in visible_lines.iter().zip(widths).enumerate() {
        let top = row.saturating_mul(30);
        let (indent, label) = indented(line);
        canvas.line(
            (
                PADDING.saturating_add(indent),
                top.saturating_add(2),
                width.saturating_sub(PADDING),
                30,
            ),
            &[(label, [255; 4])],
            FONT_SIZE,
        );
        if marker == Some(row) {
            let centre = (line_width.saturating_add(2 * PADDING), top.saturating_add(14));
            draw_dot(canvas.pixels_mut(), width, centre);
        }
    }
    crate::screen_buffer::text(&canvas.finish(), size, 1)
}

fn indented(line: &str) -> (usize, &str) {
    line.strip_prefix("  ")
        .map_or((0, line), |label| (Canvas::line_width("> ", FONT_SIZE), label))
}

fn draw_dot(pixels: &mut [u8], width: usize, centre: (usize, usize)) {
    for ypos in centre.1.saturating_sub(5)..=centre.1.saturating_add(5) {
        for xpos in centre.0.saturating_sub(5)..=centre.0.saturating_add(5) {
            let across = xpos.abs_diff(centre.0);
            let down = ypos.abs_diff(centre.1);
            if xpos >= width
                || across
                    .saturating_mul(across)
                    .saturating_add(down.saturating_mul(down))
                    > 25
            {
                continue;
            }
            let offset = ypos.saturating_mul(width).saturating_add(xpos).saturating_mul(4);
            if let Some(pixel) = pixels.get_mut(offset..offset.saturating_add(4)) {
                pixel.copy_from_slice(&[56, 184, 255, 255]);
            }
        }
    }
}

fn image_of(pixels: Vec<u8>, side: u32) -> image::RgbaImage {
    image::RgbaImage::from_raw(side, side, pixels).unwrap_or_else(|| image::RgbaImage::new(side, side))
}

fn mouse_notice_buffer() -> MemoryRenderBuffer {
    let pixels = mouse_notice_pixels().unwrap_or_else(|| vec![0; 48 * 48 * 4]);
    crate::screen_buffer::picture(&image_of(pixels, 48), Fourcc::Argb8888, None)
}

fn mouse_notice_pixels() -> Option<Vec<u8>> {
    // Twemoji graphics: CC-BY 4.0, attribution in assets/mouse-LICENSE.
    let tree = resvg::usvg::Tree::from_str(
        include_str!("../assets/mouse.svg"),
        &resvg::usvg::Options::default(),
    )
    .ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(48, 48)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(1.25, 1.25).post_translate(1.5, 1.5),
        &mut pixmap.as_mut(),
    );
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| [pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()])
            .collect(),
    )
}

fn wrapped_notice_lines(text: &str) -> Vec<(usize, &str)> {
    let mut visible_lines = Vec::new();
    for (source, line) in text.lines().enumerate() {
        let mut remaining = line;
        loop {
            let Some((limit, _)) = remaining.char_indices().nth(40) else {
                visible_lines.push((source, remaining));
                break;
            };
            let Some((prefix, suffix)) = remaining.split_at_checked(limit) else {
                break;
            };
            let split = if suffix.starts_with(' ') {
                limit
            } else {
                prefix.rfind(' ').filter(|&space| space > 0).unwrap_or(limit)
            };
            let Some((visible, rest)) = remaining.split_at_checked(split) else {
                break;
            };
            visible_lines.push((source, visible));
            remaining = rest.trim_start_matches(' ');
            if visible_lines.len() == 10 || remaining.is_empty() {
                break;
            }
        }
        if visible_lines.len() == 10 {
            break;
        }
    }
    visible_lines
}

#[must_use]
pub fn cursor_buffer() -> MemoryRenderBuffer {
    let mut pixels = vec![0_u8; 24 * 24 * 4];
    for y in 0_usize..24 {
        for x in 0_usize..24 {
            if x <= y / 2 && y < 20 {
                let color = if x == 0 || x == y / 2 || y == 19 { 0 } else { 255 };
                let offset = y.saturating_mul(24).saturating_add(x).saturating_mul(4);
                if let Some(pixel) = pixels.get_mut(offset..offset.saturating_add(4)) {
                    pixel.copy_from_slice(&[color, color, color, 255]);
                }
            }
        }
    }
    crate::screen_buffer::picture(&image_of(pixels, 24), Fourcc::Argb8888, None)
}
