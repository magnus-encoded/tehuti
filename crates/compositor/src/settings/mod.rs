//! Couch-readable settings artwork.

use core::time::Duration;
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::Transform,
};
use tehuti_core::{
    dispatch::{Category, Page, Settings, UpdatesPage, UpdatesRow},
    ticker::Piece,
};

#[derive(Debug, Default)]
pub(crate) struct Display {
    pub requests: std::collections::VecDeque<(usize, bool)>,
    pub artwork: core::cell::RefCell<Artwork>,
}

#[derive(Debug, Default)]
pub struct Artwork {
    cached: Option<(View, (i32, i32), MemoryRenderBuffer)>,
}

/// What the artwork draws. Rasterising a frame takes about 100 ms on a slow CPU,
/// so input bookkeeping such as held buttons never forces a redraw.
#[derive(Debug, Clone, PartialEq)]
struct View {
    test: Option<crate::speech::SpeechScreen>,
    page: Page,
    category: Category,
    input: tehuti_core::dispatch::InputSettings,
    speech: String,
    cpu_forced: bool,
    hint: Vec<Piece>,
    display_focus: tehuti_core::tiles::Focus,
    display_resolution: usize,
    current: usize,
    modes: Vec<String>,
    wallpapers: Vec<String>,
    wallpaper_locked: Vec<bool>,
    wallpaper_selected: usize,
    wallpaper_current: usize,
    bar_font: tehuti_core::bar::Font,
    bar_corner: tehuti_core::bar_corner::Corner,
    scale: core::num::NonZeroU32,
    updates: tehuti_core::dispatch::UpdatesPage,
    remaining: Option<Duration>,
    failed: bool,
}

impl View {
    fn from_settings(settings: &Settings, speech: &str, cpu_forced: bool) -> Self {
        Self {
            test: None,
            page: settings.page,
            category: settings.category,
            input: settings.input.clone(),
            speech: speech.to_owned(),
            cpu_forced,
            hint: settings.button_hint(),
            display_focus: settings.display_focus,
            display_resolution: settings.display_resolution,
            current: settings.current,
            modes: settings.modes.clone(),
            wallpapers: settings.wallpapers.clone(),
            wallpaper_locked: settings.wallpaper_locked.clone(),
            wallpaper_selected: settings.wallpaper_selected,
            wallpaper_current: settings.wallpaper_current,
            bar_font: settings.bar_font,
            bar_corner: settings.bar_corner.clone(),
            scale: settings.scale,
            updates: settings.updates.clone(),
            remaining: settings.remaining.map(|remaining| {
                Duration::from_millis(
                    u64::try_from(remaining.as_millis() / 100)
                        .unwrap_or_default()
                        .saturating_mul(100),
                )
            }),
            failed: settings.failed(),
        }
    }
}

impl Artwork {
    pub fn buffer(
        &mut self,
        settings: &Settings,
        speech: &str,
        cpu_forced: bool,
        size: (i32, i32),
    ) -> Option<MemoryRenderBuffer> {
        self.with_test(settings, speech, cpu_forced, size, None)
    }

    pub(crate) fn with_test(
        &mut self,
        settings: &Settings,
        speech: &str,
        cpu_forced: bool,
        size: (i32, i32),
        test: Option<crate::speech::SpeechScreen>,
    ) -> Option<MemoryRenderBuffer> {
        if !settings.open {
            self.cached = None;
            return None;
        }
        let mut view = View::from_settings(settings, speech, cpu_forced);
        view.test = test;
        if self
            .cached
            .as_ref()
            .is_none_or(|(previous, previous_size, _)| *previous != view || *previous_size != size)
        {
            let mut drawn = settings.clone();
            drawn.remaining = view.remaining;
            self.cached = draw(&drawn, speech, cpu_forced, size, &view.hint, view.test.as_ref())
                .map(|buffer| (view, size, buffer));
        }
        self.cached.as_ref().map(|(_, _, buffer)| buffer.clone())
    }
}

/// # Errors
/// Returns the renderer's memory import error.
pub fn element<R>(
    renderer: &mut R,
    compositor: &crate::state::Compositor,
    output: &smithay::output::Output,
) -> Result<Option<smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement<R>>, R::Error>
where
    R: smithay::backend::renderer::Renderer + smithay::backend::renderer::ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let Some(mode) = output.current_mode() else {
        return Ok(None);
    };
    let Some(buffer) = compositor.settings_buffer((mode.size.w, mode.size.h)) else {
        return Ok(None);
    };
    smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        (0.0, 0.0),
        &buffer,
        None,
        Some(smithay::utils::Rectangle::from_size(
            (f64::from(mode.size.w), f64::from(mode.size.h)).into(),
        )),
        Some(crate::scale::logical_size(
            mode.size,
            output.current_scale().integer_scale(),
        )),
        smithay::backend::renderer::element::Kind::Unspecified,
    )
    .map(Some)
}

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const CYAN: [u8; 4] = [240, 218, 64, 255];
const AMBER: [u8; 4] = [56, 184, 255, 255];
const WHITE: [u8; 4] = [244, 240, 225, 255];
const DIM: [u8; 4] = [120, 116, 108, 255];

pub(crate) mod canvas;
mod input_icons;
mod pages;
mod speech;
mod tiles;
use canvas::Canvas;

impl Canvas {
    fn contents(&mut self, settings: &Settings, speech: &str, cpu_forced: bool) {
        match settings.page {
            Page::Categories => self.categories(settings),
            Page::Display => self.display(settings),
            Page::Input => self.input(settings, speech, cpu_forced),
            Page::Wallpaper => self.wallpaper(settings),
            Page::Updates => self.updates(&settings.updates),
        }
    }

    fn highlight(&mut self, y: usize, height: usize) {
        self.rectangle(72, y, 1128, height, [65, 43, 12, 255]);
        self.rectangle(72, y, 4, height, CYAN);
    }

    fn categories(&mut self, settings: &Settings) {
        let selected = settings.category;
        for (row, category) in Category::ALL.iter().copied().enumerate() {
            let y = 236usize.saturating_add(row.saturating_mul(96));
            if category == selected {
                self.highlight(y, 76);
            }
            let (name, detail) = match category {
                Category::Display => ("DISPLAY", "MODES / SCALE / BAR FONT / CORNER"),
                Category::Input => ("INPUT", "CONTROLLER / MICROPHONE"),
                Category::Wallpaper => ("WALLPAPER", "RELEASE COLLECTION"),
                Category::Updates => ("UPDATES", "CHANNEL / INSTALL / RESTART / ROLL BACK"),
            };
            self.text(96, y.saturating_add(20), name, 5, WHITE);
            if category == Category::Updates && settings.updates.marked() {
                self.circle((96 + 7 * 5 * 8 + 24, y.saturating_add(38)), 10, AMBER);
            }
            self.text(600, y.saturating_add(32), detail, 3, CYAN);
        }
    }

    fn updates(&mut self, updates: &UpdatesPage) {
        for (row, kind) in UpdatesRow::ALL.iter().copied().enumerate() {
            let y = 220usize.saturating_add(row.saturating_mul(90));
            let pending = updates.pending == Some(kind);
            if kind == updates.row {
                self.highlight(y, 72);
                if pending {
                    self.rectangle(72, y, 4, 72, AMBER);
                }
            }
            let (name, detail, enabled) = updates_row(updates, kind);
            self.text(
                96,
                y.saturating_add(18),
                name,
                4,
                if enabled { WHITE } else { DIM },
            );
            self.text(
                600,
                y.saturating_add(26),
                &detail,
                3,
                if pending { AMBER } else { CYAN },
            );
        }
    }

    fn wallpaper(&mut self, settings: &Settings) {
        const WALLPAPER_ROWS: usize = 5;
        if settings.wallpapers.is_empty() {
            self.text(96, 300, "NO WALLPAPERS AVAILABLE", 4, AMBER);
            return;
        }
        let total = settings.wallpapers.len();
        let first = settings.wallpaper_selected.saturating_sub(2).min(total);
        let shown = total.saturating_sub(first).min(WALLPAPER_ROWS);
        for (row, (index, name)) in settings
            .wallpapers
            .iter()
            .enumerate()
            .skip(first)
            .take(shown)
            .enumerate()
        {
            let y = 220usize.saturating_add(row.saturating_mul(72));
            if index == settings.wallpaper_selected {
                self.highlight(y, 64);
            }
            let locked = settings.wallpaper_locked.get(index).copied().unwrap_or(true);
            self.text(
                96,
                y.saturating_add(12),
                &name.to_uppercase(),
                4,
                if locked { AMBER } else { WHITE },
            );
            if locked {
                self.text(560, y.saturating_add(18), "LOCKED", 2, AMBER);
            }
            if index == settings.wallpaper_current {
                self.text(560, y.saturating_add(18), "SAVED", 2, CYAN);
            }
        }
        if let Some(vertical) = tiles::VerticalScroll::for_window(first, shown, total) {
            self.vertical_scroll_indicator(vertical);
        }
        if let Some(image) = crate::wallpaper::thumbnail(settings.wallpaper_selected) {
            self.thumbnail(
                760,
                230,
                &image,
                settings
                    .wallpaper_locked
                    .get(settings.wallpaper_selected)
                    .copied()
                    .unwrap_or(true),
            );
        }
    }

    fn footer(&mut self, pieces: &[Piece], top: usize, colour: [u8; 4]) {
        const SIDE: usize = 30;
        const WORD: usize = 24;
        let mut x = 80usize;
        for piece in pieces {
            match piece {
                Piece::Glyph { .. } => {
                    crate::choice::paint_glyph(self, (x, top), piece, (SIDE, 21), false);
                    x = x.saturating_add(SIDE + 10);
                }
                Piece::Chip(label) => {
                    let width = self.text_width(label, 18).saturating_add(16);
                    self.rounded_rectangle((x, top, width, SIDE), 7, WHITE);
                    self.centred(
                        (
                            x.saturating_mul(2).saturating_add(width),
                            top.saturating_mul(2).saturating_add(SIDE),
                        ),
                        label,
                        18,
                        [20, 14, 8, 255],
                    );
                    x = x.saturating_add(width).saturating_add(10);
                }
                Piece::Text(word) => {
                    let width = self.text_width(word, WORD);
                    self.line(
                        (x, top.saturating_add(2), WIDTH.saturating_sub(x), SIDE),
                        &[(word, colour)],
                        WORD,
                    );
                    x = x.saturating_add(width).saturating_add(36);
                }
                Piece::Key(_) | Piece::Dim(_) | Piece::Icon { .. } => {}
            }
        }
    }

    fn ring(&mut self, remaining: Duration) {
        self.countdown(remaining);
        self.text(
            1060,
            535,
            &remaining
                .as_secs()
                .saturating_add(u64::from(remaining.subsec_nanos() > 0))
                .to_string(),
            5,
            AMBER,
        );
    }
}

pub(crate) fn updates_row(updates: &UpdatesPage, kind: UpdatesRow) -> (&'static str, String, bool) {
    let upper = |tag: Option<&String>| tag.map_or_else(|| "UNKNOWN".to_owned(), |tag| tag.to_uppercase());
    let installed = upper(updates.installed.as_ref());
    let pending = updates.pending == Some(kind);
    match kind {
        UpdatesRow::Channel => (
            "CHANNEL",
            format!("< {} >", updates.channel.name().to_uppercase()),
            true,
        ),
        UpdatesRow::Install => (
            "INSTALL",
            updates.available.as_ref().map_or_else(
                || format!("UP TO DATE / INSTALLED {installed}"),
                |available| format!("{} / INSTALLED {installed}", available.to_uppercase()),
            ),
            updates.available.is_some(),
        ),
        UpdatesRow::Restart => (
            "RESTART",
            if pending {
                format!("CONFIRM RESTART INTO {installed}?")
            } else if updates.restart_ready {
                format!("RUNNING {} / START {installed}", upper(updates.running.as_ref()))
            } else {
                format!("RUNNING {}", upper(updates.running.as_ref()))
            },
            updates.restart_ready,
        ),
        UpdatesRow::PreviousVersion => (
            "PREVIOUS VERSION",
            if pending {
                format!("CONFIRM ROLL BACK TO {}?", upper(updates.previous.as_ref()))
            } else {
                upper(updates.previous.as_ref())
            },
            updates.previous.is_some(),
        ),
    }
}

/// The running version and short commit SHA, as `v0.134.1 · 1a2b3c4`.
#[must_use]
fn version_line(version: &str, commit: &str) -> String {
    format!("v{version} \u{b7} {commit}")
}

#[must_use]
fn build_line() -> String {
    version_line(
        option_env!("TEHUTI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
        env!("TEHUTI_GIT_HASH"),
    )
}

#[must_use]
pub fn buffer(settings: &Settings, speech: &str, size: (i32, i32)) -> Option<MemoryRenderBuffer> {
    if !settings.open {
        return None;
    }
    draw(settings, speech, false, size, &settings.button_hint(), None)
}

const fn page_title(settings: &Settings) -> &'static str {
    match settings.page {
        Page::Categories => "SETTINGS",
        Page::Display if settings.display_focus.row == Settings::CORNER_ROW => "DISPLAY / BAR CORNER",
        Page::Display => "DISPLAY",
        Page::Input => "INPUT",
        Page::Wallpaper => "WALLPAPER",
        Page::Updates => "UPDATES",
    }
}

fn draw(
    settings: &Settings,
    speech: &str,
    cpu_forced: bool,
    size: (i32, i32),
    hint: &[Piece],
    test: Option<&crate::speech::SpeechScreen>,
) -> Option<MemoryRenderBuffer> {
    let mut canvas = Canvas::new(size)?;
    canvas.rectangle(0, 0, WIDTH, HEIGHT, [20, 14, 8, 255]);
    canvas.rectangle(48, 52, 6, 80, CYAN);
    canvas.text(80, 54, "TEHUTI / SYSTEM", 3, CYAN);
    if let Some(screen) = test {
        canvas.test_speech(screen);
        canvas.footer(hint, 654, CYAN);
        return Some(finish(&canvas, size));
    }
    canvas.text(80, 92, page_title(settings), 6, WHITE);
    canvas.rectangle(80, 166, 1120, 2, CYAN);
    // The Input page names its first row at the left, so the hood label moves right, clear of any row heading.
    let hood_left = if settings.page == Page::Input {
        1200 - 12 * 12
    } else {
        80
    };
    canvas.text(hood_left, 190, "POP THE HOOD", 2, AMBER);
    if settings.page == Page::Categories {
        canvas.text(1200 - 24 * 15, 186, &build_line(), 3, WHITE);
    }
    canvas.contents(settings, speech, cpu_forced);
    if let Some(remaining) = settings.remaining {
        canvas.ring(remaining);
        canvas.footer(hint, 604, AMBER);
        canvas.text(80, 642, "AUTO REVERT IN 15 SECONDS", 2, WHITE);
    } else {
        if settings.failed() && settings.page == Page::Display {
            canvas.text(80, 606, "MODE REJECTED / PREVIOUS MODE RESTORED", 2, AMBER);
        }
        if settings.page == Page::Input && !settings.input.talk_message.is_empty() {
            for (line, words) in settings.input.talk_message.lines().enumerate() {
                canvas.text(
                    80,
                    650_usize.saturating_add(line.saturating_mul(26)),
                    words,
                    2,
                    AMBER,
                );
            }
        } else {
            canvas.footer(hint, 654, CYAN);
        }
    }
    Some(finish(&canvas, size))
}

fn finish(canvas: &Canvas, size: (i32, i32)) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(&canvas.pixels, Fourcc::Argb8888, size, 1, Transform::Normal, None)
}

#[cfg(test)]
mod tests {
    use crate::state::Compositor;
    use smithay::{
        backend::renderer::{element::Element, pixman::PixmanRenderer},
        output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
        reexports::wayland_server::Display,
        utils::{Rectangle, Transform},
    };
    use tehuti_protocol::{Event, Text};

    /// Writes the Input page to `$SHOT_DIR/input-page.png` when that is set; the PR screenshots come from here.
    #[test]
    fn the_input_page_can_be_written_as_a_screenshot() -> Result<(), Box<dyn core::error::Error>> {
        use tehuti_protocol::{ButtonName, ButtonState};
        let Some(directory) = std::env::var_os("SHOT_DIR") else {
            return Ok(());
        };
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
        compositor.show_fixture("input")?;
        compositor.handle(&Event::Speech {
            text: Text::new("configure microphone".into())?,
        });
        let press = |target: &mut Compositor, name| {
            for state in [ButtonState::Released, ButtonState::Pressed] {
                target.handle(&Event::Button { name, state });
            }
        };
        press(&mut compositor, ButtonName::DpadDown);
        let output = std::path::Path::new(&directory);
        save_input_page(&compositor, &output.join("input-page.png"))?;
        press(&mut compositor, ButtonName::DpadRight);
        press(&mut compositor, ButtonName::South);
        save_input_page(&compositor, &output.join("input-tinyasr.png"))?;
        let _rejection = compositor.dispatch(tehuti_core::dispatch::Input::SpeechRouting {
            location: tehuti_core::dispatch::SpeechLocation::Remote,
            remote_languages: Vec::new(),
        });
        save_input_page(&compositor, &output.join("input-no-remote-language.png"))
    }

    fn save_input_page(
        compositor: &Compositor,
        path: &std::path::Path,
    ) -> Result<(), Box<dyn core::error::Error>> {
        let mut buffer = compositor
            .settings_buffer((1280, 720))
            .ok_or("missing Input artwork")?;
        let mut rgba = Vec::new();
        buffer.render().draw(|pixels| {
            for &[blue, green, red, alpha] in pixels.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[red, green, blue, alpha]);
            }
            Ok::<_, Box<dyn core::error::Error>>(Vec::new())
        })?;
        image::save_buffer(path, &rgba, 1280, 720, image::ColorType::Rgba8)?;
        Ok(())
    }

    #[test]
    fn input_silhouettes_have_smooth_edges_at_each_output_size() -> Result<(), Box<dyn core::error::Error>> {
        use tehuti_protocol::{ButtonName, ButtonState};
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.show_fixture("input")?;
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        for name in [ButtonName::DpadDown, ButtonName::South] {
            for state in [ButtonState::Released, ButtonState::Pressed] {
                compositor.handle(&Event::Button { name, state });
            }
        }
        let input = &compositor.settings().input;
        let grid = super::tiles::Grid::input(&input.rows(), input.focus);
        let (left, top) = grid.origin(0, 0).ok_or("missing controller tile")?;
        let side = grid.side();
        for (width, height) in [(1280, 720), (1920, 1080), (3840, 2160)] {
            let mut buffer = compositor
                .settings_buffer((width, height))
                .ok_or("missing Input artwork")?;
            let width = usize::try_from(width)?;
            let height = usize::try_from(height)?;
            buffer.render().draw(|pixels| {
                let colours: std::collections::HashSet<_> = pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| {
                        let x = index.checked_rem(width).unwrap_or_default().saturating_mul(1280) / width;
                        let y = index.saturating_div(width).saturating_mul(720) / height;
                        (left.saturating_add(side / 4)..left.saturating_add(side.saturating_mul(3) / 4))
                            .contains(&x)
                            && (top.saturating_add(side / 10)..top.saturating_add(side.saturating_mul(3) / 5))
                                .contains(&y)
                    })
                    .map(|(_, pixel)| pixel.to_vec())
                    .collect();
                assert!(
                    colours.len() > 30,
                    "Input outlines have fractional coverage at {width}x{height}"
                );
                Ok::<_, Box<dyn core::error::Error>>(Vec::new())
            })?;
        }
        Ok(())
    }

    #[test]
    fn the_top_page_shows_the_compiled_in_version_and_commit() {
        assert_eq!(
            super::version_line("0.134.1", "1a2b3c4"),
            "v0.134.1 \u{b7} 1a2b3c4"
        );
        let line = super::build_line();
        let version = option_env!("TEHUTI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
        assert_eq!(line, format!("v{version} \u{b7} {}", env!("TEHUTI_GIT_HASH")));
        assert_ne!(env!("TEHUTI_GIT_HASH"), "");
    }

    #[test]
    fn native_artwork_has_smooth_text_and_countdown_edges() -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.configure_display_modes(vec!["1920x1080@60".into(), "3840x2160@60".into()], 0);
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        for name in [
            tehuti_protocol::ButtonName::South,
            tehuti_protocol::ButtonName::DpadRight,
            tehuti_protocol::ButtonName::South,
        ] {
            compositor.handle(&Event::Button {
                name,
                state: tehuti_protocol::ButtonState::Released,
            });
            compositor.handle(&Event::Button {
                name,
                state: tehuti_protocol::ButtonState::Pressed,
            });
        }
        compositor.display_mode_applied(Some(1));
        let mut artwork = compositor
            .settings_buffer((1920, 1080))
            .ok_or("artwork unavailable")?;
        artwork.render().draw(|pixels| {
            let text_colors: std::collections::HashSet<_> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    (138..210).contains(&index.saturating_div(1920))
                        && (120..650).contains(&index.checked_rem(1920).unwrap_or_default())
                })
                .map(|(_, pixel)| pixel.to_vec())
                .collect();
            assert!(text_colors.len() > 30, "font edges have fractional coverage");
            let ring_colors: std::collections::HashSet<_> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    (690..960).contains(&index.saturating_div(1920))
                        && (1500..1770).contains(&index.checked_rem(1920).unwrap_or_default())
                })
                .map(|(_, pixel)| pixel.to_vec())
                .collect();
            assert!(ring_colors.len() > 30, "countdown edges have fractional coverage");
            Ok::<_, Box<dyn core::error::Error>>(Vec::new())
        })?;
        Ok(())
    }

    #[test]
    fn settings_fill_the_output_at_each_integer_scale() -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        let output = Output::new(
            "settings-test".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Tehuti".into(),
                model: "Test".into(),
            },
        );
        let mut renderer = PixmanRenderer::new()?;
        for (size, scale) in [((1280, 720), 1), ((1920, 1080), 1), ((3840, 2160), 2)] {
            output.change_current_state(
                Some(Mode {
                    size: size.into(),
                    refresh: 60_000,
                }),
                Some(Transform::Normal),
                Some(Scale::Integer(scale)),
                Some((0, 0).into()),
            );
            let element =
                super::element(&mut renderer, &compositor, &output)?.ok_or("settings element unavailable")?;
            assert_eq!(
                element.geometry(f64::from(scale).into()),
                Rectangle::from_size(size.into())
            );
            assert_eq!(element.src().size, (f64::from(size.0), f64::from(size.1)).into());
        }
        Ok(())
    }

    #[test]
    fn artwork_is_rasterised_again_only_when_what_it_shows_changes() -> Result<(), Box<dyn core::error::Error>>
    {
        use tehuti_protocol::{ButtonName, ButtonState};
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        let output = Output::new(
            "settings-test".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Tehuti".into(),
                model: "Test".into(),
            },
        );
        output.change_current_state(
            Some(Mode {
                size: (1024, 600).into(),
                refresh: 60_000,
            }),
            Some(Transform::Normal),
            Some(Scale::Integer(1)),
            Some((0, 0).into()),
        );
        let mut renderer = PixmanRenderer::new()?;
        let drawn = |target: &mut PixmanRenderer,
                     state: &Compositor|
         -> Result<smithay::backend::renderer::element::Id, Box<dyn core::error::Error>> {
            Ok(super::element(target, state, &output)?
                .ok_or("settings element unavailable")?
                .id()
                .clone())
        };
        let opened = drawn(&mut renderer, &compositor)?;
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button {
                name: ButtonName::North,
                state,
            });
        }
        assert_eq!(
            drawn(&mut renderer, &compositor)?,
            opened,
            "an ignored button leaves the artwork alone"
        );
        compositor.handle(&Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        });
        assert_eq!(compositor.settings().page, tehuti_core::dispatch::Page::Display);
        assert_ne!(
            drawn(&mut renderer, &compositor)?,
            opened,
            "entering the display page redraws"
        );
        Ok(())
    }

    fn input_test_controllers() -> Vec<tehuti_core::dispatch::ControllerInfo> {
        let sighting = |path: &str, name: &str, product| tehuti_core::pad::PadSighting {
            path: path.into(),
            name: name.into(),
            vendor: if product == 0x09cc { 0x054c } else { 0x045e },
            product,
            uniq: String::new(),
            origin: tehuti_core::dispatch::Origin::Usb,
        };
        crate::controller::numbered_controllers([
            sighting("/dev/input/event2", "Wireless Controller", 0x09cc),
            sighting("/dev/input/event9", "Xbox Controller", 0x0b13),
        ])
    }

    #[test]
    fn the_input_page_disables_a_pad_and_saves_it_with_its_binding_and_microphone()
    -> Result<(), Box<dyn core::error::Error>> {
        use tehuti_core::dispatch::MicrophoneChoice;
        use tehuti_protocol::{ButtonName, ButtonState};
        let directory = tempfile::tempdir()?;
        let store = crate::input_choice_store::Store::new(directory.path().join("tehuti"));
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.load_input_choices(store.clone());
        compositor.configure_controllers(input_test_controllers());
        compositor.activate_controller("Wireless Controller#1".into());
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        let press = |target: &mut Compositor, name| {
            for state in [ButtonState::Released, ButtonState::Pressed] {
                target.handle(&Event::Button { name, state });
            }
        };
        press(&mut compositor, ButtonName::DpadDown);
        press(&mut compositor, ButtonName::South);
        assert_eq!(compositor.settings().page, tehuti_core::dispatch::Page::Input);
        assert!(compositor.settings_buffer((1024, 600)).is_some());
        press(&mut compositor, ButtonName::DpadRight);
        assert!(
            compositor.controller_chosen("Xbox Controller#1"),
            "moving disables nothing"
        );
        press(&mut compositor, ButtonName::South);
        assert!(!compositor.controller_chosen("Xbox Controller#1"));
        assert!(compositor.controller_chosen("Wireless Controller#1"));
        assert_eq!(
            store.disabled_controllers()?,
            vec!["Xbox Controller#1".to_owned()]
        );
        press(&mut compositor, ButtonName::South);
        assert!(compositor.controller_chosen("Xbox Controller#1"));
        assert_eq!(store.disabled_controllers()?, Vec::<String>::new());
        press(&mut compositor, ButtonName::DpadDown);
        for _ in 0..3 {
            press(&mut compositor, ButtonName::DpadRight);
        }
        press(&mut compositor, ButtonName::South);
        assert_eq!(
            store.controller_bindings()?.get("Xbox Controller#1"),
            Some(&ButtonName::Start)
        );
        press(&mut compositor, ButtonName::DpadLeft);
        press(&mut compositor, ButtonName::DpadLeft);
        press(&mut compositor, ButtonName::DpadDown);
        press(&mut compositor, ButtonName::South);
        assert_eq!(store.microphone()?, MicrophoneChoice::Auto);
        Ok(())
    }

    #[test]
    fn the_recentre_tile_queues_a_measurement_that_is_saved_and_handed_back()
    -> Result<(), Box<dyn core::error::Error>> {
        use tehuti_protocol::{ButtonName, ButtonState};
        let directory = tempfile::tempdir()?;
        let store = crate::input_choice_store::Store::new(directory.path().join("tehuti"));
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.load_input_choices(store.clone());
        compositor.configure_controllers(input_test_controllers());
        compositor.activate_controller("Wireless Controller#1".into());
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        let press = |target: &mut Compositor, name| {
            for state in [ButtonState::Released, ButtonState::Pressed] {
                target.handle(&Event::Button { name, state });
            }
        };
        press(&mut compositor, ButtonName::DpadDown);
        press(&mut compositor, ButtonName::South);
        assert_eq!(compositor.settings().page, tehuti_core::dispatch::Page::Input);
        assert!(compositor.settings_buffer((1024, 600)).is_some());
        press(&mut compositor, ButtonName::DpadDown);
        for _ in 0..6 {
            press(&mut compositor, ButtonName::DpadRight);
        }
        assert_eq!(
            compositor.settings().input.focus,
            tehuti_core::tiles::Focus { row: 1, col: 6 }
        );
        assert!(
            compositor.take_recentre_requests().is_empty(),
            "moving asks for nothing"
        );
        press(&mut compositor, ButtonName::South);
        assert_eq!(
            compositor.take_recentre_requests(),
            vec!["Wireless Controller#1".to_owned()]
        );
        assert!(
            compositor.take_recentre_requests().is_empty(),
            "a request is answered once"
        );
        compositor.store_recentre("Wireless Controller#1".into(), [200, 0, 0, 0]);
        assert_eq!(
            compositor.controller_recentre("Wireless Controller#1"),
            [200, 0, 0, 0]
        );
        assert_eq!(compositor.controller_recentre("Xbox Controller#1"), [0; 4]);
        assert_eq!(
            store.controller_recentres()?.get("Wireless Controller#1"),
            Some(&[200, 0, 0, 0])
        );
        Ok(())
    }

    #[test]
    fn a_saved_single_pad_choice_never_rejects_other_enabled_pads() -> Result<(), Box<dyn core::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let store = crate::input_choice_store::Store::new(directory.path().join("tehuti"));
        store.set_controller(&tehuti_core::dispatch::ControllerChoice::Named(
            "Wireless Controller".into(),
        ))?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.load_input_choices(store);
        compositor.configure_controllers(input_test_controllers());
        assert!(compositor.controller_chosen("Wireless Controller#1"));
        assert!(compositor.controller_chosen("Xbox Controller#1"));
        Ok(())
    }

    #[test]
    fn a_saved_disabled_pad_stays_disabled_after_a_restart() -> Result<(), Box<dyn core::error::Error>> {
        let directory = tempfile::tempdir()?;
        let store = crate::input_choice_store::Store::new(directory.path().join("tehuti"));
        store.set_disabled_controllers(&["Xbox Controller".to_owned()])?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.load_input_choices(store);
        assert!(!compositor.controller_chosen("Xbox Controller"));
        assert!(compositor.controller_chosen("Wireless Controller"));
        assert!(!compositor.settings().input.controller_enabled("Xbox Controller"));
        Ok(())
    }
}
