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
    command_overlay::{CommandOverlay, Group, Item},
    pad::Role,
};

const WHITE: [u8; 4] = [240, 236, 229, 255];
const GOLD: [u8; 4] = [245, 190, 110, 255];
const DIM: [u8; 4] = [151, 143, 132, 255];
const EDGE: [u8; 4] = [98, 86, 72, 255];
const PANEL: [u8; 4] = [30, 24, 20, 242];
const COLUMN_BG: [u8; 4] = [40, 33, 28, 248];
const LIVE: [u8; 4] = [119, 88, 36, 255];

const REFERENCE: (usize, usize) = (1920, 1080);
const PANEL_LEFT: usize = 160;
const PANEL_TOP: usize = 90;
const PANEL_WIDTH: usize = 1600;
const PANEL_HEIGHT: usize = 860;
const PANEL_RADIUS: usize = 16;
const HEADER_HEIGHT: usize = 72;
const FOOTER_HEIGHT: usize = 56;
const PADDING: usize = 28;
const COLUMN_GAP: usize = 24;
const GROUP_TITLE_HEIGHT: usize = 44;
const ROW_HEIGHT: usize = 46;
const ROW_RADIUS: usize = 8;
const TITLE: &str = "WHAT CAN I SAY";
const EMPTY_GROUP: &str = "No context mappings";

#[derive(Debug, Default)]
pub struct Buffer {
    cached: Option<Artwork>,
}

#[derive(Debug)]
struct Artwork {
    overlay: CommandOverlay,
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
        let Some(overlay) = compositor.command_overlay() else {
            self.cached = None;
            return Ok(None);
        };
        let size = (mode.size.w, mode.size.h);
        if self
            .cached
            .as_ref()
            .is_none_or(|previous| previous.overlay != overlay || previous.size != size)
        {
            self.cached = raster(&overlay, size).map(|pixels| Artwork {
                overlay,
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

#[must_use]
pub fn raster(overlay: impl core::borrow::Borrow<CommandOverlay>, size: (i32, i32)) -> Option<Vec<u8>> {
    let overlay = overlay.borrow();
    let mut canvas = Canvas::named(size, "command_overlay")?;
    canvas.reference(REFERENCE.0, REFERENCE.1);
    draw_panel(&mut canvas);

    let groups = overlay.groups();
    let count = groups.len().max(1);
    let inner_width = PANEL_WIDTH
        .saturating_sub(PADDING.saturating_mul(2))
        .saturating_sub(COLUMN_GAP.saturating_mul(count.saturating_sub(1)));
    let column_width = inner_width.checked_div(count).unwrap_or(inner_width);
    let column_top = PANEL_TOP.saturating_add(HEADER_HEIGHT);
    let column_height = PANEL_HEIGHT
        .saturating_sub(HEADER_HEIGHT)
        .saturating_sub(FOOTER_HEIGHT);
    let selected = overlay.selected();

    for (group_index, group) in groups.iter().enumerate() {
        let column_left = PANEL_LEFT
            .saturating_add(PADDING)
            .saturating_add(group_index.saturating_mul(column_width.saturating_add(COLUMN_GAP)));
        let selected_entry =
            selected.and_then(|(active_group, entry)| (active_group == group_index).then_some(entry));
        draw_group(
            &mut canvas,
            group,
            (column_left, column_top, column_width, column_height),
            selected_entry,
        );
    }

    draw_footer(&mut canvas, overlay.pad_family());
    Some(canvas.pixels)
}

fn draw_panel(canvas: &mut Canvas) {
    canvas.rounded_rectangle(
        (PANEL_LEFT, PANEL_TOP, PANEL_WIDTH, PANEL_HEIGHT),
        PANEL_RADIUS,
        EDGE,
    );
    canvas.rounded_rectangle(
        (
            PANEL_LEFT.saturating_add(2),
            PANEL_TOP.saturating_add(2),
            PANEL_WIDTH.saturating_sub(4),
            PANEL_HEIGHT.saturating_sub(4),
        ),
        PANEL_RADIUS.saturating_sub(2),
        PANEL,
    );
    canvas.ellipsized_line(
        (
            PANEL_LEFT.saturating_add(PADDING),
            PANEL_TOP.saturating_add(22),
            PANEL_WIDTH.saturating_sub(PADDING.saturating_mul(2)),
            40,
        ),
        &[(TITLE, WHITE)],
        30,
    );
}

fn draw_footer(canvas: &mut Canvas, family: tehuti_core::pad::PadFamily) {
    let footer = footer(family);
    canvas.ellipsized_line(
        (
            PANEL_LEFT.saturating_add(PADDING),
            PANEL_TOP
                .saturating_add(PANEL_HEIGHT)
                .saturating_sub(FOOTER_HEIGHT)
                .saturating_add(16),
            PANEL_WIDTH.saturating_sub(PADDING.saturating_mul(2)),
            32,
        ),
        &[(&footer, DIM)],
        20,
    );
}

fn draw_group(
    canvas: &mut Canvas,
    group: &Group,
    bounds: (usize, usize, usize, usize),
    selected_entry: Option<usize>,
) {
    let (left, top, width, height) = bounds;
    canvas.rounded_rectangle((left, top, width, height), 12, COLUMN_BG);
    let inset = 18usize;
    canvas.ellipsized_line(
        (
            left.saturating_add(inset),
            top.saturating_add(12),
            width.saturating_sub(inset.saturating_mul(2)),
            32,
        ),
        &[(&group.title, GOLD)],
        24,
    );

    let list_top = top.saturating_add(GROUP_TITLE_HEIGHT).saturating_add(6);
    let list_height = height.saturating_sub(GROUP_TITLE_HEIGHT).saturating_sub(14);
    if group.items.is_empty() {
        canvas.ellipsized_line(
            (
                left.saturating_add(inset),
                list_top.saturating_add(10),
                width.saturating_sub(inset.saturating_mul(2)),
                32,
            ),
            &[(EMPTY_GROUP, DIM)],
            20,
        );
        return;
    }
    draw_rows(
        canvas,
        &group.items,
        (left, list_top, width, list_height),
        selected_entry,
    );
}

fn draw_rows(
    canvas: &mut Canvas,
    items: &[Item],
    bounds: (usize, usize, usize, usize),
    selected_entry: Option<usize>,
) {
    let (left, list_top, width, list_height) = bounds;
    let inset = 18usize;
    let visible_rows = list_height.checked_div(ROW_HEIGHT).unwrap_or_default().max(1);
    let start = selected_entry.map_or(0, |selected| {
        if selected >= visible_rows {
            selected.saturating_add(1).saturating_sub(visible_rows)
        } else {
            0
        }
    });
    for (offset, item) in items.iter().enumerate().skip(start).take(visible_rows) {
        let row_index = offset.saturating_sub(start);
        let row_top = list_top.saturating_add(row_index.saturating_mul(ROW_HEIGHT));
        if selected_entry == Some(offset) {
            canvas.rounded_rectangle(
                (
                    left.saturating_add(10),
                    row_top,
                    width.saturating_sub(20),
                    ROW_HEIGHT.saturating_sub(4),
                ),
                ROW_RADIUS,
                LIVE,
            );
        }
        draw_item(
            canvas,
            item,
            (
                left.saturating_add(inset),
                row_top.saturating_add(10),
                width.saturating_sub(inset.saturating_mul(2)),
                ROW_HEIGHT.saturating_sub(14),
            ),
        );
    }
}

fn draw_item(canvas: &mut Canvas, item: &Item, bounds: (usize, usize, usize, usize)) {
    let runs = item_runs(item);
    let borrowed: Vec<(&str, [u8; 4])> = runs
        .iter()
        .map(|(text, colour)| (text.as_str(), *colour))
        .collect();
    canvas.ellipsized_line(bounds, &borrowed, 21);
}

fn item_runs(item: &Item) -> Vec<(String, [u8; 4])> {
    let voice = item.voice.as_deref().map(|phrase| format!("\"{phrase}\""));
    let result = item.result_text();
    let mut runs: Vec<(String, [u8; 4])> = Vec::new();
    if let Some(pad) = item.pad_text() {
        runs.push((pad, GOLD));
        if voice.is_some() {
            runs.push(("  ".into(), DIM));
        }
    }
    if let Some(voice) = voice {
        runs.push((voice, WHITE));
    }
    if !result.is_empty() {
        if !runs.is_empty() {
            runs.push(("   ".into(), DIM));
        }
        runs.push((result, DIM));
    }
    runs
}

fn footer(family: tehuti_core::pad::PadFamily) -> String {
    let confirm = family.label(family.button(Role::Confirm));
    let back = family.label(family.button(Role::Back));
    format!("D-PAD MOVE   {confirm} RUN   {back} CLOSE")
}

#[must_use]
pub fn labels(overlay: &CommandOverlay) -> Vec<String> {
    let mut labels = vec![TITLE.to_owned()];
    for group in overlay.groups() {
        labels.push(group.title.clone());
        if group.items.is_empty() {
            labels.push(EMPTY_GROUP.to_owned());
        }
        labels.extend(group.items.iter().map(|item| {
            item_runs(item)
                .into_iter()
                .map(|(text, _)| text)
                .collect::<String>()
        }));
    }
    labels.push(footer(overlay.pad_family()));
    labels
}

#[must_use]
pub fn missing_glyphs(label: &str) -> Vec<char> {
    label
        .chars()
        .filter(|character| !Canvas::covers(*character))
        .collect()
}
