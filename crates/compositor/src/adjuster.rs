//! A continuous value gauge above the bar.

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
use tehuti_core::adjuster::Gauge;

const WIDTH: i32 = 280;
const HEIGHT: i32 = 224;
const TRACK_X: usize = 16;
const TRACK_Y: usize = 40;
const TRACK_W: usize = 28;
const TRACK_H: usize = 130;

#[derive(Debug)]
struct CachedGauge {
    gauge: Gauge,
    zoom_directions: Option<(bool, bool)>,
    buffer: MemoryRenderBuffer,
}

#[derive(Debug, Default)]
pub struct Buffer {
    cached: Option<CachedGauge>,
}

impl Buffer {
    /// # Errors
    /// The renderer could not import the gauge buffer.
    pub fn element<R>(
        &mut self,
        renderer: &mut R,
        output: &Output,
        gauge: Option<&Gauge>,
        zoom_directions: Option<(bool, bool)>,
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let Some(gauge) = gauge else {
            self.cached = None;
            return Ok(None);
        };
        let Some(mode) = output.current_mode() else {
            return Ok(None);
        };
        let directions = gauge.is_zoom().then(|| zoom_directions.unwrap_or((false, false)));
        if self
            .cached
            .as_ref()
            .is_none_or(|shown| &shown.gauge != gauge || shown.zoom_directions != directions)
        {
            self.cached = raster_for(gauge, directions).map(|pixels| CachedGauge {
                gauge: gauge.clone(),
                zoom_directions: directions,
                buffer: MemoryRenderBuffer::from_slice(
                    &pixels,
                    Fourcc::Argb8888,
                    (WIDTH, HEIGHT),
                    1,
                    Transform::Normal,
                    None,
                ),
            });
        }
        let Some(CachedGauge { buffer, .. }) = &self.cached else {
            return Ok(None);
        };
        let size = crate::scale::logical_size(mode.size, output.current_scale().integer_scale());
        let top = size
            .h
            .saturating_sub(tehuti_core::bar::HEIGHT)
            .saturating_sub(HEIGHT)
            .saturating_sub(12);
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (16.0, f64::from(top)),
            buffer,
            None,
            None,
            None,
            Kind::Unspecified,
        )
        .map(Some)
    }
}

#[must_use]
pub fn raster(gauge: &Gauge) -> Option<Vec<u8>> {
    raster_for(gauge, gauge.is_zoom().then_some((true, true)))
}

fn raster_for(gauge: &Gauge, zoom_directions: Option<(bool, bool)>) -> Option<Vec<u8>> {
    let mut canvas = crate::settings::canvas::Canvas::named((WIDTH, HEIGHT), "adjuster")?;
    canvas.reference(280, 224);
    canvas.rectangle(0, 0, 280, 224, [32, 32, 32, 255]);
    let foreground = [240, 236, 229, 255];
    canvas.text(16, 10, &gauge.unit_label(), 2, foreground);
    if let Some((has_in, has_out)) = zoom_directions {
        let dim = [110, 110, 110, 255];
        canvas.text(16, 56, "+  ZOOM IN", 2, if has_in { foreground } else { dim });
        canvas.text(16, 108, "-  ZOOM OUT", 2, if has_out { foreground } else { dim });
        canvas.text(16, 184, "DPAD: ZOOM", 1, foreground);
        canvas.text(16, 198, "SOUTH / EAST: CLOSE", 1, foreground);
        return Some(canvas.pixels);
    }
    canvas.rectangle(TRACK_X, TRACK_Y, TRACK_W, TRACK_H, [80, 80, 80, 255]);
    let range = i64::from(gauge.maximum()).saturating_sub(i64::from(gauge.minimum()));
    let fill = i64::from(gauge.value())
        .saturating_sub(i64::from(gauge.minimum()))
        .saturating_mul(i64::try_from(TRACK_H).unwrap_or_default())
        .checked_div(range)
        .unwrap_or_default();
    let fill = usize::try_from(fill).unwrap_or_default().min(TRACK_H);
    // The fill rises from the bottom of the track, matching the vertical stick.
    canvas.rectangle(
        TRACK_X,
        TRACK_Y.saturating_add(TRACK_H).saturating_sub(fill),
        TRACK_W,
        fill,
        [119, 167, 88, 255],
    );
    let adjust_hint = if gauge.supports_steps() {
        "DPAD / STICK: ADJUST"
    } else {
        "STICK: ADJUST"
    };
    canvas.text(16, 184, adjust_hint, 1, foreground);
    canvas.text(16, 198, "SOUTH: KEEP  EAST: REVERT", 1, foreground);
    Some(canvas.pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(pixels: &[u8], column: usize, row: usize) -> Vec<u8> {
        let offset = row
            .saturating_mul(usize::try_from(WIDTH).unwrap_or_default())
            .saturating_add(column)
            .saturating_mul(4);
        pixels.iter().skip(offset).take(4).copied().collect()
    }

    #[test]
    fn the_fill_rises_from_the_bottom_of_a_vertical_track() {
        let column = TRACK_X.saturating_add(TRACK_W.saturating_div(2));
        let low = raster(&Gauge::standalone("volume".into(), 0, 100, 25)).unwrap_or_default();
        let maxed = raster(&Gauge::standalone("volume".into(), 0, 100, 100)).unwrap_or_default();
        let track = pixel(&low, column, TRACK_Y.saturating_add(2));
        let fill = pixel(&maxed, column, TRACK_Y.saturating_add(2));
        assert_ne!(track, fill, "a full gauge fills the top of the track");
        assert_eq!(
            pixel(&low, column, TRACK_Y.saturating_add(TRACK_H).saturating_sub(2)),
            fill
        );
        assert_eq!(pixel(&low, column, TRACK_Y.saturating_add(2)), track);
        assert_eq!(
            pixel(
                &low,
                column.saturating_add(TRACK_W),
                TRACK_Y.saturating_add(TRACK_H).saturating_sub(2)
            ),
            pixel(&low, 1, 1)
        );
    }

    #[test]
    fn zoom_adjuster_draws_no_value_track() {
        let rendered = raster(&Gauge::zoom_preview()).unwrap_or_default();
        assert_eq!(rendered.len(), 280 * 224 * 4);
        assert_eq!(
            pixel(&rendered, TRACK_X, TRACK_Y),
            pixel(&rendered, 1, 1),
            "zoom adjuster leaves the value track area unpainted"
        );
    }
}
