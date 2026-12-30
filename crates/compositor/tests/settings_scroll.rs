use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen, damage::OutputDamageTracker, element::Element, pixman::PixmanRenderer,
        },
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::Display,
    utils::{Rectangle, Transform},
};
use tehuti::state::Compositor;
use tehuti_core::{
    dispatch::{
        ControllerInfo, Effect, Input as DispatchInput, Origin, Page, Settings, State as DispatchState, step,
    },
    pad::PadSighting,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const SCREEN: [u8; 4] = [20, 14, 8, 255];

struct Frame {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

impl Frame {
    fn from_compositor(
        compositor: &Compositor,
        size: (i32, i32),
    ) -> Result<Self, Box<dyn core::error::Error>> {
        let mut buffer = compositor
            .settings_buffer(size)
            .ok_or("missing settings artwork")?;
        let mut pixels = Vec::new();
        buffer.render().draw(|bytes| {
            pixels = bytes.as_chunks::<4>().0.to_vec();
            Ok::<_, core::convert::Infallible>(Vec::new())
        })?;
        Ok(Self {
            width: usize::try_from(size.0)?,
            height: usize::try_from(size.1)?,
            pixels,
        })
    }

    fn from_settings(settings: &Settings, size: (i32, i32)) -> Result<Self, Box<dyn core::error::Error>> {
        let mut buffer = tehuti::settings::buffer(settings, "", size).ok_or("missing settings artwork")?;
        let mut pixels = Vec::new();
        buffer.render().draw(|bytes| {
            pixels = bytes.as_chunks::<4>().0.to_vec();
            Ok::<_, core::convert::Infallible>(Vec::new())
        })?;
        Ok(Self {
            width: usize::try_from(size.0)?,
            height: usize::try_from(size.1)?,
            pixels,
        })
    }

    fn rendered_at(
        compositor: &Compositor,
        size: (i32, i32),
        scale: i32,
    ) -> Result<Self, Box<dyn core::error::Error>> {
        let output = Output::new(
            "scroll-test".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Tehuti".into(),
                model: "Test".into(),
            },
        );
        output.change_current_state(
            Some(Mode {
                size: size.into(),
                refresh: 60_000,
            }),
            Some(Transform::Normal),
            Some(Scale::Integer(scale)),
            Some((0, 0).into()),
        );
        let mut renderer = PixmanRenderer::new()?;
        let element = tehuti::settings::element(&mut renderer, compositor, &output)?
            .ok_or("settings element unavailable")?;
        assert_eq!(
            element.geometry(f64::from(scale).into()),
            Rectangle::from_size(size.into()),
            "settings element must fill the output at {size:?} scale {scale}"
        );
        let mut target_buffer: smithay::reexports::pixman::Image<'static, 'static> =
            renderer.create_buffer(Fourcc::Argb8888, size.into())?;
        let mut target = renderer.bind(&mut target_buffer)?;
        let mut damage = OutputDamageTracker::from_output(&output);
        let _rendered = damage.render_output(&mut renderer, &mut target, 0, &[element], [0.0; 4])?;
        let mapping =
            renderer.copy_framebuffer(&target, Rectangle::from_size(size.into()), Fourcc::Argb8888)?;
        let bytes = renderer.map_texture(&mapping)?;
        Ok(Self {
            width: usize::try_from(size.0)?,
            height: usize::try_from(size.1)?,
            pixels: bytes.as_chunks::<4>().0.to_vec(),
        })
    }

    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels
            .get(y.saturating_mul(self.width).saturating_add(x))
            .copied()
            .unwrap_or(SCREEN)
    }

    const fn scale_x(&self, ref_x: usize) -> usize {
        ref_x.saturating_mul(self.width) / 1280
    }

    const fn scale_y(&self, ref_y: usize) -> usize {
        ref_y.saturating_mul(self.height) / 720
    }

    fn has_lit_in(&self, x_start: usize, x_end: usize, y_start: usize, y_end: usize) -> bool {
        (y_start..y_end.min(self.height))
            .any(|y| (x_start..x_end.min(self.width)).any(|x| is_lit(self.pixel(x, y))))
    }

    fn has_bright_in(&self, x_start: usize, x_end: usize, y_start: usize, y_end: usize) -> bool {
        (y_start..y_end.min(self.height))
            .any(|y| (x_start..x_end.min(self.width)).any(|x| is_bright(self.pixel(x, y))))
    }

    fn max_brightness_in(&self, x_start: usize, x_end: usize, y_start: usize, y_end: usize) -> u16 {
        (y_start..y_end.min(self.height))
            .flat_map(|y| (x_start..x_end.min(self.width)).map(move |x| brightness(self.pixel(x, y))))
            .max()
            .unwrap_or(0)
    }

    fn column_is_screen(&self, x: usize, y_start: usize, y_end: usize) -> bool {
        (y_start..y_end.min(self.height)).all(|y| !is_lit(self.pixel(x, y)))
    }
}

const fn is_lit(pixel: [u8; 4]) -> bool {
    pixel[0].abs_diff(SCREEN[0]) > 8 || pixel[1].abs_diff(SCREEN[1]) > 8 || pixel[2].abs_diff(SCREEN[2]) > 8
}

const fn is_bright(pixel: [u8; 4]) -> bool {
    pixel[0] >= 200 && pixel[1] >= 180 && pixel[2] <= 100
}

fn brightness(pixel: [u8; 4]) -> u16 {
    u16::from(pixel[0])
        .saturating_add(u16::from(pixel[1]))
        .saturating_add(u16::from(pixel[2]))
}

struct ScrollBarMetrics {
    left_x: usize,
    up_run: (usize, usize),
    track_run: (usize, usize),
    thumb_run: (usize, usize),
    down_run: (usize, usize),
    up_bright: bool,
    down_bright: bool,
    up_peak: u16,
    down_peak: u16,
}

fn contiguous_runs(flags: impl Iterator<Item = (usize, bool)>) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    let mut last = 0;
    for (index, active) in flags {
        if active {
            if start.is_none() {
                start = Some(index);
            }
            last = index;
        } else if let Some(begin) = start.take() {
            runs.push((begin, last.saturating_add(1)));
        }
    }
    if let Some(begin) = start {
        runs.push((begin, last.saturating_add(1)));
    }
    runs
}

fn find_scroll_bar(frame: &Frame) -> Option<ScrollBarMetrics> {
    let x_start = frame.scale_x(1230);
    let y_start = frame.scale_y(210);
    let y_end = frame.scale_y(650);
    let left_x = (x_start..frame.width).find(|&x| !frame.column_is_screen(x, y_start, y_end))?;
    let right_x = (left_x..frame.width)
        .rev()
        .find(|&x| !frame.column_is_screen(x, y_start, y_end))?
        .saturating_add(1);
    let bar_x =
        (left_x..right_x).max_by_key(|&x| (y_start..y_end).filter(|&y| is_lit(frame.pixel(x, y))).count())?;
    let runs = contiguous_runs((y_start..y_end).map(|y| (y, is_lit(frame.pixel(bar_x, y)))));
    let [up_run, track_run, down_run] = runs.as_slice() else {
        return None;
    };
    let (up_run, track_run, down_run) = (*up_run, *track_run, *down_run);
    let bright_runs =
        contiguous_runs((track_run.0..track_run.1).map(|y| (y, is_bright(frame.pixel(bar_x, y)))));
    let thumb_run = *bright_runs.first()?;
    Some(ScrollBarMetrics {
        left_x,
        up_run,
        track_run,
        thumb_run,
        down_run,
        up_bright: frame.has_bright_in(left_x, right_x, up_run.0, up_run.1),
        down_bright: frame.has_bright_in(left_x, right_x, down_run.0, down_run.1),
        up_peak: frame.max_brightness_in(left_x, right_x, up_run.0, up_run.1),
        down_peak: frame.max_brightness_in(left_x, right_x, down_run.0, down_run.1),
    })
}

struct RowBand {
    top: usize,
    bottom: usize,
    tiles_left: usize,
    tiles_right: usize,
}

fn find_tile_rows(frame: &Frame) -> Vec<RowBand> {
    let x_start = frame.scale_x(78);
    let x_end = frame.scale_x(1202);
    let y_start = frame.scale_y(215);
    let y_end = frame.scale_y(645);
    let min_tile_height = frame.scale_y(70);
    let bands =
        contiguous_runs((y_start..y_end).map(|y| (y, (x_start..x_end).any(|x| is_lit(frame.pixel(x, y))))));
    bands
        .into_iter()
        .filter(|(top, bottom)| bottom.saturating_sub(*top) >= min_tile_height)
        .filter_map(|(top, bottom)| {
            let min_column_height = bottom.saturating_sub(top) / 2;
            let tile_cols: Vec<usize> = (x_start..x_end)
                .filter(|&x| {
                    (top..bottom).filter(|&y| is_lit(frame.pixel(x, y))).count() >= min_column_height
                })
                .collect();
            let tiles_left = *tile_cols.first()?;
            let tiles_right = tile_cols.last()?.saturating_add(1);
            Some(RowBand {
                top,
                bottom,
                tiles_left,
                tiles_right,
            })
        })
        .collect()
}

fn tap(compositor: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Released, ButtonState::Pressed] {
        compositor.handle(&Event::Button { name, state });
    }
}

fn open_input(compositor: &mut Compositor) -> TestResult {
    compositor.handle(&Event::Speech {
        text: Text::new("Pop the hood.".into())?,
    });
    tap(compositor, ButtonName::DpadDown);
    tap(compositor, ButtonName::South);
    assert_eq!(compositor.settings().page, Page::Input, "Input page must be open");
    Ok(())
}

fn open_input_fixture(compositor: &mut Compositor) -> TestResult {
    open_input(compositor)?;
    compositor.show_fixture("input")?;
    for _ in 0..4 {
        tap(compositor, ButtonName::DpadUp);
    }
    assert_eq!(
        compositor.settings().input.focus.row,
        0,
        "Input fixture must start at the first row"
    );
    Ok(())
}

fn run_dispatch(state: DispatchState, input: DispatchInput) -> DispatchState {
    let depth = state.busy();
    let (mut state, mut effects) = step(state, input);
    while state.busy() > depth {
        let mut reply = DispatchInput::Resume;
        for effect in effects {
            if matches!(effect, Effect::ConfirmSecret(_)) {
                reply = DispatchInput::SecretConfirmation(false);
            } else if matches!(effect, Effect::ReadClock) {
                reply = DispatchInput::ClockRead(core::time::Duration::from_millis(16));
            } else if matches!(effect, Effect::QueryPlugin(_)) {
                reply = DispatchInput::PluginActive(false);
            } else if matches!(effect, Effect::DispatchPlugin { .. }) {
                reply = DispatchInput::PluginRequest(None);
            } else if matches!(effect, Effect::SpeechCommand(_)) {
                reply = DispatchInput::SpeechSent(true);
            } else if matches!(effect, Effect::Supervise) {
                reply = DispatchInput::Supervised(Vec::new());
            } else if matches!(effect, Effect::PollSpeech(_)) {
                reply = DispatchInput::SpeechPolled(Vec::new());
            } else if let Effect::Handle(event) = effect {
                state = run_dispatch(
                    state,
                    DispatchInput::Event {
                        event,
                        elapsed: core::time::Duration::ZERO,
                    },
                );
            }
        }
        (state, effects) = step(state, reply);
    }
    state
}

fn tap_dispatch(mut state: DispatchState, name: ButtonName) -> DispatchState {
    for button_state in [ButtonState::Released, ButtonState::Pressed] {
        state = run_dispatch(
            state,
            DispatchInput::Event {
                event: Event::Button {
                    name,
                    state: button_state,
                },
                elapsed: core::time::Duration::ZERO,
            },
        );
    }
    state
}

fn open_wallpaper(count: usize) -> Result<DispatchState, Box<dyn core::error::Error>> {
    let names = (0..count).map(|index| format!("wallpaper-{index}")).collect();
    let locked = vec![false; count];
    let state = run_dispatch(
        DispatchState::default(),
        DispatchInput::Wallpapers {
            names,
            locked,
            current: 0,
        },
    );
    let state = run_dispatch(
        state,
        DispatchInput::Event {
            event: Event::Speech {
                text: Text::new("Pop the hood.".into())?,
            },
            elapsed: core::time::Duration::ZERO,
        },
    );
    let state = tap_dispatch(state, ButtonName::DpadDown);
    let state = tap_dispatch(state, ButtonName::DpadDown);
    let state = tap_dispatch(state, ButtonName::South);
    assert_eq!(
        state.settings().page,
        Page::Wallpaper,
        "Wallpaper page must be open"
    );
    Ok(state)
}

fn many_controllers(count: usize) -> Vec<ControllerInfo> {
    let sightings = (0..count).map(|index| PadSighting {
        path: format!("/dev/input/event{index}").into(),
        name: format!("Pad {index}"),
        vendor: 0x045e,
        product: 0x0b13,
        uniq: String::new(),
        origin: Origin::Usb,
    });
    tehuti::controller::numbered_controllers(sightings)
}

fn wallpaper_bar(state: &DispatchState) -> Result<ScrollBarMetrics, Box<dyn core::error::Error>> {
    find_scroll_bar(&Frame::from_settings(state.settings(), (1920, 1080))?)
        .ok_or_else(|| "missing vertical scroll bar on Wallpaper".into())
}

fn assert_wallpaper_scroll_bar_matches_rows() -> TestResult {
    let mut wallpaper = open_wallpaper(13)?;
    let wp_top = wallpaper_bar(&wallpaper)?;
    let track = wp_top.track_run.1.saturating_sub(wp_top.track_run.0);
    let share = |rows: usize| track.saturating_mul(rows) / 13;
    let span = |bar: &ScrollBarMetrics| bar.thumb_run.1.saturating_sub(bar.thumb_run.0);
    assert!(
        span(&wp_top).abs_diff(share(5)) <= 3 && wp_top.thumb_run.0.abs_diff(wp_top.track_run.0) <= 2,
        "Wallpaper thumb must cover 5/13 of track from top"
    );
    for _ in 0..5 {
        wallpaper = tap_dispatch(wallpaper, ButtonName::DpadDown);
    }
    let wp_middle = wallpaper_bar(&wallpaper)?;
    assert!(
        span(&wp_middle).abs_diff(share(5)) <= 3 && wp_middle.thumb_run.0 > wp_top.thumb_run.0,
        "Wallpaper thumb must keep 5/13 share and move down in middle"
    );
    for _ in 0..5 {
        wallpaper = tap_dispatch(wallpaper, ButtonName::DpadDown);
    }
    let wp_end = wallpaper_bar(&wallpaper)?;
    assert!(
        wp_end.thumb_run.0 > wp_middle.thumb_run.0 && wp_end.thumb_run.1.abs_diff(wp_end.track_run.1) <= 2,
        "Wallpaper thumb must reach bottom of track when last row is in view"
    );
    for _ in 0..2 {
        wallpaper = tap_dispatch(wallpaper, ButtonName::DpadDown);
    }
    let wp_last = wallpaper_bar(&wallpaper)?;
    assert!(
        span(&wp_last).abs_diff(share(3)) <= 3 && wp_last.thumb_run.1.abs_diff(wp_last.track_run.1) <= 2,
        "Wallpaper thumb must match 3/13 of track at the last wallpaper"
    );
    Ok(())
}

fn assert_wallpaper_scroll_arrows() -> TestResult {
    let mut wallpaper = open_wallpaper(13)?;
    let wp_top = find_scroll_bar(&Frame::from_settings(wallpaper.settings(), (1920, 1080))?)
        .ok_or("missing Wallpaper scroll bar at top")?;
    assert!(
        !wp_top.up_bright && wp_top.down_bright,
        "Wallpaper at top must show only the down arrow bright"
    );
    assert!(
        wp_top.up_peak > brightness(SCREEN) && wp_top.up_peak < wp_top.down_peak,
        "Wallpaper dim up arrow must still be drawn and dimmer than the bright down arrow"
    );
    for _ in 0..5 {
        wallpaper = tap_dispatch(wallpaper, ButtonName::DpadDown);
    }
    let wp_middle = find_scroll_bar(&Frame::from_settings(wallpaper.settings(), (1920, 1080))?)
        .ok_or("missing Wallpaper scroll bar in middle")?;
    assert!(
        wp_middle.up_bright && wp_middle.down_bright,
        "Wallpaper in middle must show both arrows bright"
    );
    for _ in 0..5 {
        wallpaper = tap_dispatch(wallpaper, ButtonName::DpadDown);
    }
    let wp_bottom = find_scroll_bar(&Frame::from_settings(wallpaper.settings(), (1920, 1080))?)
        .ok_or("missing Wallpaper scroll bar at bottom")?;
    assert!(
        wp_bottom.up_bright && !wp_bottom.down_bright,
        "Wallpaper at bottom must show only the up arrow bright"
    );
    assert!(
        wp_bottom.down_peak > brightness(SCREEN) && wp_bottom.down_peak < wp_bottom.up_peak,
        "Wallpaper dim down arrow must still be drawn and dimmer than the bright up arrow"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn settings_scroll_bar_matches_the_rows_in_view() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    open_input_fixture(&mut compositor)?;

    let at_top = find_scroll_bar(&Frame::from_compositor(&compositor, (1920, 1080))?)
        .ok_or("missing vertical scroll bar at first row")?;
    let track_len = at_top.track_run.1.saturating_sub(at_top.track_run.0);
    let thumb_len = at_top.thumb_run.1.saturating_sub(at_top.thumb_run.0);
    let expected_share = track_len.saturating_mul(3) / 6;
    assert!(
        thumb_len.abs_diff(expected_share) <= 3,
        "bright bar length {thumb_len} must match 3/6 of track {track_len}"
    );
    assert!(
        at_top.thumb_run.0.abs_diff(at_top.track_run.0) <= 2,
        "thumb must start at top of track when first row is in view"
    );

    for _ in 0..3 {
        tap(&mut compositor, ButtonName::DpadDown);
    }
    let at_middle = find_scroll_bar(&Frame::from_compositor(&compositor, (1920, 1080))?)
        .ok_or("missing vertical scroll bar at fourth row")?;
    let middle_thumb_len = at_middle.thumb_run.1.saturating_sub(at_middle.thumb_run.0);
    assert!(
        middle_thumb_len.abs_diff(expected_share) <= 3,
        "bright bar length {middle_thumb_len} must stay 3/6 of track at middle row"
    );
    assert!(
        at_middle.thumb_run.0 > at_top.thumb_run.0,
        "thumb must move down when row 4 scrolls into view"
    );

    tap(&mut compositor, ButtonName::DpadDown);
    tap(&mut compositor, ButtonName::DpadDown);
    let at_bottom = find_scroll_bar(&Frame::from_compositor(&compositor, (1920, 1080))?)
        .ok_or("missing vertical scroll bar at last row")?;
    assert!(
        at_bottom.thumb_run.0 > at_middle.thumb_run.0,
        "thumb must move further down when last row scrolls into view"
    );
    assert!(
        at_bottom.thumb_run.1.abs_diff(at_bottom.track_run.1) <= 2,
        "thumb must reach bottom of track when last row is in view"
    );
    assert_wallpaper_scroll_bar_matches_rows()
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn settings_scroll_arrows_are_dim_at_each_end() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    open_input_fixture(&mut compositor)?;

    let at_top = find_scroll_bar(&Frame::from_compositor(&compositor, (1920, 1080))?)
        .ok_or("missing scroll bar at top")?;
    assert!(
        !at_top.up_bright && at_top.down_bright,
        "with rows hidden only below, only the down arrow must be bright"
    );
    assert!(
        at_top.up_peak > brightness(SCREEN) && at_top.up_peak < at_top.down_peak,
        "dim up arrow must still be drawn and dimmer than the bright down arrow"
    );
    assert!(
        at_top.up_run.1 < at_top.track_run.0 && at_top.down_run.0 > at_top.track_run.1,
        "up arrow sits above the bar and down arrow sits below it"
    );

    for _ in 0..3 {
        tap(&mut compositor, ButtonName::DpadDown);
    }
    let at_middle = find_scroll_bar(&Frame::from_compositor(&compositor, (1920, 1080))?)
        .ok_or("missing scroll bar at middle")?;
    assert!(
        at_middle.up_bright && at_middle.down_bright,
        "with rows hidden both above and below, both arrows must be bright"
    );

    tap(&mut compositor, ButtonName::DpadDown);
    tap(&mut compositor, ButtonName::DpadDown);
    let at_bottom = find_scroll_bar(&Frame::from_compositor(&compositor, (1920, 1080))?)
        .ok_or("missing scroll bar at bottom")?;
    assert!(
        at_bottom.up_bright && !at_bottom.down_bright,
        "with rows hidden only above, only the up arrow must be bright"
    );
    assert!(
        at_bottom.down_peak > brightness(SCREEN) && at_bottom.down_peak < at_bottom.up_peak,
        "dim down arrow must still be drawn and dimmer than the bright up arrow"
    );
    assert_wallpaper_scroll_arrows()
}

fn row_arrow_presence(frame: &Frame, row_index: usize) -> Result<(bool, bool), Box<dyn core::error::Error>> {
    let rows = find_tile_rows(frame);
    let band = rows.get(row_index).ok_or("expected visible tile row")?;
    let right_limit = find_scroll_bar(frame).map_or(frame.width, |bar| bar.left_x);
    let has_left = frame.has_bright_in(0, band.tiles_left, band.top, band.bottom);
    let has_right = frame.has_bright_in(band.tiles_right, right_limit, band.top, band.bottom);
    Ok((has_left, has_right))
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn settings_row_arrows_show_the_side_with_hidden_tiles() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.configure_controllers(many_controllers(12));
    open_input(&mut compositor)?;

    let at_start = Frame::from_compositor(&compositor, (1920, 1080))?;
    assert_eq!(
        row_arrow_presence(&at_start, 0)?,
        (false, true),
        "at start of a 12-tile row, only the right arrow must show"
    );

    for _ in 0..9 {
        tap(&mut compositor, ButtonName::DpadRight);
    }
    let in_middle = Frame::from_compositor(&compositor, (1920, 1080))?;
    assert_eq!(
        row_arrow_presence(&in_middle, 0)?,
        (true, true),
        "scrolled into the middle of a 12-tile row, both left and right arrows must show"
    );

    for _ in 0..2 {
        tap(&mut compositor, ButtonName::DpadRight);
    }
    let at_end = Frame::from_compositor(&compositor, (1920, 1080))?;
    assert_eq!(
        row_arrow_presence(&at_end, 0)?,
        (true, false),
        "at the end of a 12-tile row, only the left arrow must show"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn settings_pages_that_fit_have_no_scroll_indicators() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut overflowing = Compositor::new(&display.handle())?;
    open_input_fixture(&mut overflowing)?;
    let overflowing_frame = Frame::from_compositor(&overflowing, (1920, 1080))?;
    assert!(
        find_scroll_bar(&overflowing_frame).is_some(),
        "an overflowing page must draw the vertical scroll bar"
    );
    assert_eq!(
        row_arrow_presence(&overflowing_frame, 0)?,
        (false, false),
        "a row whose tiles all fit must draw no row arrows"
    );
    assert_eq!(
        row_arrow_presence(&overflowing_frame, 2)?,
        (false, true),
        "the overflowing audio source row must draw its right arrow"
    );

    let mut fitting = Compositor::new(&display.handle())?;
    open_input(&mut fitting)?;
    let fitting_frame = Frame::from_compositor(&fitting, (1920, 1080))?;
    assert!(
        find_scroll_bar(&fitting_frame).is_none(),
        "a page whose rows all fit must draw no scroll bar"
    );
    let y_start = fitting_frame.scale_y(215);
    let y_end = fitting_frame.scale_y(645);
    assert!(
        !fitting_frame.has_lit_in(0, fitting_frame.scale_x(78), y_start, y_end),
        "a fitting page must draw no left arrows"
    );
    assert!(
        !fitting_frame.has_lit_in(fitting_frame.scale_x(1202), fitting_frame.width, y_start, y_end),
        "a fitting page must draw no vertical scroll bar or arrows"
    );
    let rows = find_tile_rows(&fitting_frame);
    assert!(!rows.is_empty(), "fitting page must still draw its tile rows");
    for band in &rows {
        assert!(
            !fitting_frame.has_lit_in(band.tiles_right, fitting_frame.width, band.top, band.bottom),
            "no fitting row may draw a right arrow"
        );
    }

    let fitting_wallpaper = open_wallpaper(3)?;
    let wallpaper_frame = Frame::from_settings(fitting_wallpaper.settings(), (1920, 1080))?;
    assert!(
        find_scroll_bar(&wallpaper_frame).is_none(),
        "a Wallpaper page whose rows all fit must draw no scroll bar"
    );
    assert!(
        !wallpaper_frame.has_lit_in(
            wallpaper_frame.scale_x(1202),
            wallpaper_frame.width,
            y_start,
            y_end
        ),
        "a fitting Wallpaper page must draw no vertical scroll bar or arrows"
    );
    Ok(())
}

fn assert_indicators_clear_of_tiles(frame: &Frame, label: &str) -> TestResult {
    let bar = find_scroll_bar(frame).ok_or("scroll bar must be drawn")?;
    let rows = find_tile_rows(frame);
    let first = rows.first().ok_or("first tile row must be visible")?;

    let left_arrow_right = (0..first.tiles_left)
        .rev()
        .find(|&x| !frame.column_is_screen(x, first.top, first.bottom))
        .ok_or("left row arrow must be drawn")?
        .saturating_add(1);
    assert!(
        left_arrow_right < first.tiles_left
            && (left_arrow_right..first.tiles_left).all(|x| frame.column_is_screen(
                x,
                first.top,
                first.bottom
            )),
        "{label}: left row arrow must be separated from tiles by clear background"
    );

    let right_arrow_left = (first.tiles_right..bar.left_x)
        .find(|&x| !frame.column_is_screen(x, first.top, first.bottom))
        .ok_or("right row arrow must be drawn")?;
    let right_arrow_right = (right_arrow_left..bar.left_x)
        .rev()
        .find(|&x| !frame.column_is_screen(x, first.top, first.bottom))
        .ok_or("right row arrow end must exist")?
        .saturating_add(1);
    assert!(
        first.tiles_right < right_arrow_left
            && (first.tiles_right..right_arrow_left).all(|x| frame.column_is_screen(
                x,
                first.top,
                first.bottom
            )),
        "{label}: right row arrow must be separated from tiles by clear background"
    );
    assert!(
        right_arrow_right < bar.left_x
            && (right_arrow_right..bar.left_x).all(|x| frame.column_is_screen(x, first.top, first.bottom)),
        "{label}: right row arrow must be separated from the vertical bar"
    );

    for band in &rows {
        assert!(
            band.tiles_right < bar.left_x,
            "{label}: vertical scroll bar must sit clear of every tile row"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn settings_scroll_indicators_never_cover_a_tile() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.configure_controllers(many_controllers(12));
    open_input(&mut compositor)?;
    for _ in 0..9 {
        tap(&mut compositor, ButtonName::DpadRight);
    }

    for size in [(1280, 720), (1920, 1080), (3840, 2160)] {
        for scale in [1, 2] {
            let frame = Frame::rendered_at(&compositor, size, scale)?;
            let label = format!("{}x{} scale {scale}", size.0, size.1);
            assert_indicators_clear_of_tiles(&frame, &label)?;
        }
    }
    Ok(())
}
