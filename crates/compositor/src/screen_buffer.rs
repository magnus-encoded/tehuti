//! The only place that makes a screen buffer from pixels; see docs/text-faults.md.
#![expect(
    clippy::disallowed_methods,
    reason = "this module is the only place that may build a buffer from pixels; docs/text-faults.md"
)]

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Buffer, Rectangle, Transform},
};

use crate::text_faults::Pass;

#[derive(Debug)]
pub struct Judged {
    pixels: Vec<u8>,
    pass: Pass,
}

impl Judged {
    #[must_use]
    pub const fn new(pass: Pass, pixels: Vec<u8>) -> Self {
        Self { pixels, pass }
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.pixels
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.pixels
    }

    #[must_use]
    pub const fn surface(&self) -> crate::text_faults::Surface {
        self.pass.surface()
    }
}

#[must_use]
pub fn text(drawing: &Judged, size: (i32, i32), scale: i32) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        &drawing.pixels,
        Fourcc::Argb8888,
        size,
        scale,
        Transform::Normal,
        None,
    )
}

#[must_use]
pub fn picture(
    image: &image::RgbaImage,
    format: Fourcc,
    damage: Option<Vec<Rectangle<i32, Buffer>>>,
) -> MemoryRenderBuffer {
    let size = (
        i32::try_from(image.width()).unwrap_or_default(),
        i32::try_from(image.height()).unwrap_or_default(),
    );
    MemoryRenderBuffer::from_slice(image.as_raw(), format, size, 1, Transform::Normal, damage)
}

#[must_use]
pub fn blank(size: (i32, i32)) -> MemoryRenderBuffer {
    MemoryRenderBuffer::new(Fourcc::Argb8888, size, 1, Transform::Normal, None)
}
