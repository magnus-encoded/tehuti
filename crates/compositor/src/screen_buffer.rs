//! The only place that turns pixels into a screen buffer, so a text cannot reach a screen unjudged;
//! see docs/text-faults.md.
#![expect(
    clippy::disallowed_methods,
    reason = "this module is the only place that may build a buffer from pixels; docs/text-faults.md"
)]

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Buffer, Rectangle, Transform},
};

use crate::text_faults::Surface;

/// A buffer holding text drawn for `surface`, which must have begun a judged drawing.
#[must_use]
pub fn text(surface: Surface, pixels: &[u8], size: (i32, i32), scale: i32) -> MemoryRenderBuffer {
    crate::text_faults::sealed(surface);
    MemoryRenderBuffer::from_slice(pixels, Fourcc::Argb8888, size, scale, Transform::Normal, None)
}

/// A buffer of a picture that carries no text: wallpapers, icons, a dot.
#[must_use]
pub fn picture(
    pixels: &[u8],
    format: Fourcc,
    size: (i32, i32),
    damage: Option<Vec<Rectangle<i32, Buffer>>>,
) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(pixels, format, size, 1, Transform::Normal, damage)
}

/// An empty buffer of `size`.
#[must_use]
pub fn blank(size: (i32, i32)) -> MemoryRenderBuffer {
    MemoryRenderBuffer::new(Fourcc::Argb8888, size, 1, Transform::Normal, None)
}
