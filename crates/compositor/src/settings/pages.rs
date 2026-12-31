//! The Display and Input pages: rows of equal square tiles.

use super::{
    AMBER, CYAN, WHITE,
    canvas::{Arrow, Canvas},
    tiles::{
        DISPLAY_SIDE, FOCUS_BORDER, Grid, LABEL_LINES, VerticalScroll, ellipsize, fit_label, text_width_limit,
    },
};
use tehuti_core::{
    dispatch::{
        CONTROLLER_ROW, CONTROLLER_SETTINGS_ROW, InputSettings, MICROPHONE_ROW, MicKind, MicrophoneChoice,
        Origin, PadKind, REMOTE_ROW, SPEECH_ENGINE_ROW, SPEECH_LOCATION_ROW, Settings, SpeechEngine,
        SpeechLocation, TALK_OPTIONS,
    },
    tiles::{Focus, clamp},
};

const FACE: [u8; 4] = [36, 26, 14, 255];
const FACE_FOCUSED: [u8; 4] = [65, 43, 12, 255];
const EDGE: [u8; 4] = [90, 70, 40, 255];
/// The corner radius of every tile, in reference pixels.
const TILE_RADIUS: usize = 14;
const DIM: [u8; 4] = [120, 110, 95, 255];
/// The origin line on a pad tile: quiet, but readable.
const ORIGIN_TEXT: [u8; 4] = [190, 175, 150, 255];
/// The outline of the pad whose settings row has focus: dimmer than the focus outline.
const SELECTED: [u8; 4] = [150, 128, 36, 255];
const SCREEN: [u8; 4] = [20, 14, 8, 255];

/// A tile's box in reference pixels: left, top, width, height.
type Area = (usize, usize, usize, usize);

fn line_height(points: usize) -> usize {
    points.saturating_mul(6).checked_div(5).unwrap_or(points)
}

fn remote_label(languages: &[String]) -> String {
    let name = match languages {
        [only] => match only.as_str() {
            "da" => Some("dansk"),
            "de" => Some("deutsch"),
            "en" => Some("english"),
            "es" => Some("español"),
            "fr" => Some("français"),
            "is" => Some("íslenska"),
            "it" => Some("italiano"),
            "nl" => Some("nederlands"),
            "no" => Some("norsk"),
            "pt" => Some("português"),
            "sv" => Some("svenska"),
            _ => None,
        },
        _ => None,
    };
    name.map_or_else(|| languages.join(" "), str::to_owned)
        .to_uppercase()
}

impl Canvas {
    /// Draws the frame of tile (`row`, `col`) and returns its corner, or none when the row lacks it.
    fn tile_frame(
        &mut self,
        grid: &Grid,
        cell: (usize, usize),
        focus: Focus,
        marked: bool,
    ) -> Option<(usize, usize)> {
        let (x, y) = grid.origin(cell.0, cell.1)?;
        let side = grid.side();
        let focused = focus.row == cell.0 && focus.col == cell.1;
        let edge = if focused { CYAN } else { EDGE };
        let thickness = if focused { FOCUS_BORDER } else { 2 };
        self.rounded_rectangle((x, y, side, side), TILE_RADIUS, edge);
        self.tile_face(
            (
                x.saturating_add(thickness),
                y.saturating_add(thickness),
                side.saturating_sub(thickness.saturating_mul(2)),
                side.saturating_sub(thickness.saturating_mul(2)),
            ),
            TILE_RADIUS.saturating_sub(thickness),
            if focused { FACE_FOCUSED } else { FACE },
        );
        if marked {
            self.rectangle(
                x.saturating_add(side).saturating_sub(20),
                y.saturating_add(8),
                10,
                10,
                CYAN,
            );
        }
        Some((x, y))
    }

    /// Centres up to three wrapped lines in `area`.
    fn tile_text(&mut self, area: Area, lines: &[String], points: usize, colour: [u8; 4]) {
        if let Some((name, rest)) = lines.split_first() {
            self.tile_label(area, (name, true), rest, points, colour);
        }
    }

    fn tile_label(
        &mut self,
        area: Area,
        (name, enabled): (&str, bool),
        rest: &[String],
        points: usize,
        colour: [u8; 4],
    ) {
        let state = if enabled { "" } else { "OFF" };
        let fitted = fit_label(name, state, rest, text_width_limit(area.2), |text| {
            self.measured_width(text, points)
        });
        self.tile_lines(area, &fitted, points, line_height(points), colour);
    }

    fn tile_lines(&mut self, area: Area, lines: &[String], points: usize, pitch: usize, colour: [u8; 4]) {
        let (left, top, width, height) = area;
        let last = lines.len().saturating_sub(1);
        let middle = (
            left.saturating_mul(2).saturating_add(width),
            top.saturating_mul(2).saturating_add(height),
        );
        for (index, line) in lines.iter().enumerate() {
            let twice = index.saturating_mul(2);
            let offset = twice.abs_diff(last).saturating_mul(pitch);
            let above = twice < last;
            let centre_y = if above {
                middle.1.saturating_sub(offset)
            } else {
                middle.1.saturating_add(offset)
            };
            self.centred_within(area, (middle.0, centre_y), line, points, colour);
        }
    }

    fn controller_name(
        &mut self,
        corner: (usize, usize),
        side: usize,
        name: &str,
        points: usize,
        colour: [u8; 4],
    ) {
        let (x, y) = corner;
        let lines = fit_label(name, "", &[], text_width_limit(side), |text| {
            self.measured_width(text, points)
        });
        let height = side / 4;
        let (down, pitch) = if lines.len() < LABEL_LINES {
            (side.saturating_mul(2) / 3, line_height(points))
        } else {
            (
                side.saturating_mul(63) / 100,
                line_height(points).min((height / LABEL_LINES).max(points)),
            )
        };
        self.tile_lines(
            (
                x,
                y.saturating_add(down.saturating_sub(FOCUS_BORDER)),
                side,
                height,
            ),
            &lines,
            points,
            pitch,
            colour,
        );
    }

    pub(super) fn display(&mut self, settings: &Settings) {
        let rows = settings.display_rows();
        let focus = clamp(&rows, settings.display_focus);
        let grid = Grid::new(&rows, 0, focus, Some(DISPLAY_SIDE));
        self.resolution_row(settings, &grid, focus);
        self.refresh_row(settings, &grid, focus);
        for (col, step) in settings.scale_steps().into_iter().enumerate() {
            let marked = step == settings.scale.get();
            if let Some(corner) = self.tile_frame(&grid, (2, col), focus, marked) {
                self.scale_tile(corner, grid.side(), step);
            }
        }
        for (col, font) in tehuti_core::bar::Font::ALL.into_iter().enumerate() {
            let marked = font == settings.bar_font;
            if let Some(corner) = self.tile_frame(&grid, (3, col), focus, marked) {
                self.font_tile(corner, grid.side(), font);
            }
        }
        for (col, item) in tehuti_core::bar_corner::Item::ALL.into_iter().enumerate() {
            let position = settings.bar_corner.position(item);
            if let Some((x, y)) =
                self.tile_frame(&grid, (Settings::CORNER_ROW, col), focus, position.is_some())
            {
                let order =
                    position.map_or_else(|| "OFF".to_owned(), |index| index.saturating_add(1).to_string());
                self.tile_text(
                    (x, y, grid.side(), grid.side()),
                    &[item.name().to_uppercase(), order],
                    24,
                    if position.is_some() { CYAN } else { WHITE },
                );
            }
        }
        if settings.modes.is_empty() {
            self.text(420, 190, "NO DRIVER MODES AVAILABLE", 2, AMBER);
        }
    }

    fn resolution_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let side = grid.side();
        let points = side.checked_div(10).unwrap_or(8).max(8);
        let active = settings.modes.get(settings.current);
        let active_resolution = active.and_then(|mode| mode.split('@').next());
        for (col, name) in settings.resolutions().iter().enumerate() {
            let marked = Some(name.as_str()) == active_resolution;
            if let Some((x, y)) = self.tile_frame(grid, (0, col), focus, marked) {
                let (width, height) = name.split_once('x').unwrap_or((name.as_str(), ""));
                if let (Ok(width), Ok(height)) = (width.parse::<usize>(), height.parse::<usize>()) {
                    self.shape((x, y), side, (width, height));
                }
                let numbers = format!("{width} X {height}");
                let below = y.saturating_add(side).saturating_sub(side / 5);
                self.tile_text((x, below, side, side / 5), &[numbers], points, WHITE);
            }
        }
    }

    /// An outline with the display's aspect ratio, as large as the tile's upper part allows.
    fn shape(&mut self, corner: (usize, usize), side: usize, ratio: (usize, usize)) {
        if ratio.0 == 0 || ratio.1 == 0 {
            return;
        }
        let room = (side.saturating_sub(side / 4), side.saturating_sub(side / 2));
        let width = room
            .0
            .min(room.1.saturating_mul(ratio.0).checked_div(ratio.1).unwrap_or(0));
        let height = room
            .1
            .min(room.0.saturating_mul(ratio.1).checked_div(ratio.0).unwrap_or(0));
        let left = corner.0.saturating_add(side.saturating_sub(width) / 2);
        let top = corner
            .1
            .saturating_add(side / 12)
            .saturating_add(room.1.saturating_sub(height) / 2);
        let thickness = 3;
        self.rectangle(left, top, width, thickness, CYAN);
        self.rectangle(
            left,
            top.saturating_add(height).saturating_sub(thickness),
            width,
            thickness,
            CYAN,
        );
        self.rectangle(left, top, thickness, height, CYAN);
        self.rectangle(
            left.saturating_add(width).saturating_sub(thickness),
            top,
            thickness,
            height,
            CYAN,
        );
    }

    /// The refresh rates of the resolution that has focus.
    fn refresh_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let side = grid.side();
        let points = side.checked_div(10).unwrap_or(8).max(8);
        let modes = settings.refresh_modes(settings.display_resolution);
        for (col, mode) in modes.into_iter().enumerate() {
            if let Some((x, y)) = self.tile_frame(grid, (1, col), focus, mode == settings.current) {
                let rate = settings
                    .modes
                    .get(mode)
                    .and_then(|name| name.split_once('@'))
                    .map_or("", |(_, rate)| rate);
                if let Ok(hertz) = rate.parse::<f32>() {
                    let width = side.saturating_sub(side / 4);
                    let left = x.saturating_add(side.saturating_sub(width) / 2);
                    let middle = y.saturating_add(side.saturating_mul(2) / 5);
                    self.wave_across((left, middle), width, hertz);
                }
                let below = y.saturating_add(side).saturating_sub(side / 5);
                self.tile_text((x, below, side, side / 5), &[format!("{rate} HZ")], points, WHITE);
            }
        }
    }

    /// A small screen with the strip of it that a bar at this scale covers, and the scale.
    fn scale_tile(&mut self, corner: (usize, usize), side: usize, step: u32) {
        let (x, y) = corner;
        let inset = side.checked_div(6).unwrap_or(0);
        let inner = side.saturating_sub(inset.saturating_mul(2));
        let screen_height = inner.saturating_mul(3).checked_div(5).unwrap_or(0);
        let left = x.saturating_add(inset);
        let top = y.saturating_add(inset);
        self.rectangle(left, top, inner, screen_height, SCREEN);
        let share = usize::try_from(step).unwrap_or(usize::MAX);
        let strip = screen_height
            .saturating_mul(share)
            .checked_div(10)
            .unwrap_or(0)
            .clamp(2, screen_height.max(2));
        self.rectangle(
            left,
            top.saturating_add(screen_height).saturating_sub(strip),
            inner,
            strip,
            CYAN,
        );
        let below = top.saturating_add(screen_height);
        let remaining = y.saturating_add(side).saturating_sub(below);
        let points = side.checked_div(7).unwrap_or(8).max(8);
        self.tile_text((x, below, side, remaining), &[format!("{step}X")], points, WHITE);
    }

    /// One large sample, drawn by the font the tile stands for at its physical size, and the font's name.
    fn font_tile(&mut self, corner: (usize, usize), side: usize, font: tehuti_core::bar::Font) {
        let (x, y) = corner;
        let middle = (
            x.saturating_add(side / 2),
            y.saturating_add(side.saturating_mul(2) / 5),
        );
        self.sample_text(middle, "Aa", font, side / 2, WHITE);
        let points = side.checked_div(10).unwrap_or(8).max(8);
        let below = y.saturating_add(side).saturating_sub(side / 5);
        self.tile_text(
            (x, below, side, side / 5),
            &[font.label().to_uppercase()],
            points,
            CYAN,
        );
    }

    pub(super) fn input(&mut self, settings: &Settings, speech: &str, cpu_forced: bool) {
        let rows = settings.input.rows();
        let focus = clamp(&rows, settings.input.focus);
        let grid = Grid::input(&rows, focus);
        self.controller_row(settings, &grid, focus);
        self.controller_settings_row(settings, &grid, focus);
        self.microphone_row(settings, &grid, focus);
        self.speech_engine_row(settings, &grid, focus);
        self.speech_location_row(settings, &grid, focus);
        self.remote_row(settings, &grid, focus);
        if let Some(corner) = self.tile_frame(
            &grid,
            (InputSettings::MODALITY_LOG_ROW, 0),
            focus,
            settings.modality_log,
        ) {
            let side = grid.side();
            self.input_icon(
                corner,
                side,
                if settings.modality_log {
                    "toggle-on"
                } else {
                    "toggle-off"
                },
                WHITE,
            );
            self.tile_foot(
                corner,
                side,
                if settings.modality_log {
                    "ACTIVITY LOG ON"
                } else {
                    "ACTIVITY LOG OFF"
                },
                8,
                WHITE,
            );
        }
        self.scroll_indicators(&grid);
        self.text(760, 58, "SPEECH RUNS ON", 2, WHITE);
        let fallback = speech.split_once(" / ").is_some_and(|(device, compute)| {
            let cpu_fallback = device == "CPU" && !cpu_forced;
            !compute.starts_with("TINYASR_")
                && (cpu_fallback || settings.input.speech_engine == SpeechEngine::TinyAsr)
        });
        let speech: String = speech.chars().take(30).collect();
        self.text(760, 88, &speech, 3, if fallback { AMBER } else { CYAN });
    }

    pub(super) fn vertical_scroll_indicator(&mut self, vertical: VerticalScroll) {
        let radius = vertical.track.2 / 2;
        self.rounded_rectangle(vertical.track, radius, EDGE);
        self.rounded_rectangle(vertical.thumb, radius, CYAN);
        self.arrow(
            vertical.up_arrow,
            Arrow::Upward,
            if vertical.more_above() { CYAN } else { EDGE },
        );
        self.arrow(
            vertical.down_arrow,
            Arrow::Downward,
            if vertical.more_below() { CYAN } else { EDGE },
        );
    }

    fn scroll_indicators(&mut self, grid: &Grid) {
        if let Some(vertical) = grid.vertical_scroll() {
            self.vertical_scroll_indicator(vertical);
        }
        for row in grid.row_scrolls() {
            if let Some(left) = row.left_arrow {
                self.arrow(left, Arrow::Leftward, CYAN);
            }
            if let Some(right) = row.right_arrow {
                self.arrow(right, Arrow::Rightward, CYAN);
            }
        }
    }

    fn pad_drawing(&mut self, corner: (usize, usize), side: usize, kind: PadKind, colour: [u8; 4]) {
        let icon = match kind {
            PadKind::Xbox => "xbox",
            PadKind::PlayStation => "dualsense",
            PadKind::Switch => "switch",
            PadKind::Generic => "generic-pad",
        };
        self.input_icon(corner, side, icon, colour);
    }

    /// The origin glyph in a tile's corner; nothing when the source is unknown.
    fn connection_glyph(&mut self, corner: (usize, usize), side: usize, connection: Origin, colour: [u8; 4]) {
        if let Some(icon) = connection.glyph() {
            self.svg_icon(corner, side.saturating_mul(2) / 7, icon, colour);
        }
    }

    /// Artwork centred in the upper part of a tile, leaving the bottom for words.
    fn input_icon(&mut self, corner: (usize, usize), side: usize, icon: &'static str, colour: [u8; 4]) {
        let art = side.saturating_mul(4) / 7;
        self.svg_icon(
            (
                corner.0.saturating_add(side.saturating_sub(art) / 2),
                corner.1.saturating_add(side / 6),
            ),
            art,
            icon,
            colour,
        );
    }

    /// One small line centred on the bottom of a tile.
    fn tile_foot(&mut self, corner: (usize, usize), side: usize, text: &str, points: usize, colour: [u8; 4]) {
        let middle = (
            corner.0.saturating_mul(2).saturating_add(side),
            corner
                .1
                .saturating_add(side)
                .saturating_sub(FOCUS_BORDER)
                .saturating_sub(points)
                .saturating_mul(2),
        );
        let fitted = ellipsize(text, side.saturating_sub(TILE_RADIUS), |line| {
            self.measured_width(line, points)
        });
        self.centred_within((corner.0, corner.1, side, side), middle, &fitted, points, colour);
    }

    /// A thin outline around a tile, for the pad that the focused settings row edits.
    fn selected_outline(&mut self, corner: (usize, usize), side: usize) {
        let (x, y) = corner;
        self.rounded_rectangle((x, y, side, side), TILE_RADIUS, SELECTED);
        self.tile_face(
            (
                x.saturating_add(3),
                y.saturating_add(3),
                side.saturating_sub(6),
                side.saturating_sub(6),
            ),
            TILE_RADIUS.saturating_sub(3),
            FACE,
        );
    }

    fn mic_drawing(&mut self, corner: (usize, usize), side: usize, kind: MicKind, colour: [u8; 4]) {
        let icon = match kind {
            MicKind::Headset => "headset",
            MicKind::Usb => "usb-mic",
            MicKind::Builtin => "builtin",
            MicKind::Network => "network",
            MicKind::Phone => "phone",
            MicKind::Generic => "mic",
        };
        self.input_icon(corner, side, icon, colour);
    }

    fn controller_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let input = &settings.input;
        let side = grid.side();
        let points = side.checked_div(14).unwrap_or(8).max(8);
        if let Some((x, y)) = grid.origin(CONTROLLER_ROW, 0) {
            self.text(x, y.saturating_sub(28), "CONTROLLERS", 2, AMBER);
        }
        for (col, controller) in input.controllers.iter().enumerate() {
            let enabled = input.controller_enabled(&controller.key);
            let Some((x, y)) = self.tile_frame(grid, (CONTROLLER_ROW, col), focus, enabled) else {
                continue;
            };
            let asking = input.pending_disable.as_deref() == Some(controller.key.as_str());
            let colour = if asking {
                AMBER
            } else if enabled {
                WHITE
            } else {
                DIM
            };
            if focus.row == CONTROLLER_SETTINGS_ROW && input.controller_cursor == col {
                self.selected_outline((x, y), side);
            }
            self.pad_drawing(
                (x, y.saturating_sub(FOCUS_BORDER / 2)),
                side,
                controller.kind(),
                colour,
            );
            self.controller_name((x, y), side, &controller.label, points, colour);
            self.tile_foot(
                (x, y),
                side,
                controller.origin.caption(),
                points.max(8),
                if asking { AMBER } else { ORIGIN_TEXT },
            );
            self.connection_glyph(
                (x.saturating_add(8), y.saturating_add(8)),
                side,
                controller.origin,
                colour,
            );
            if input.controller_in_use(&controller.key) {
                self.rectangle(
                    x.saturating_add(side).saturating_sub(40),
                    y.saturating_add(8),
                    10,
                    10,
                    AMBER,
                );
            }
        }
    }

    /// The open controller's own settings: ENABLED, then its push-to-talk button.
    fn controller_settings_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let input = &settings.input;
        let Some(controller) = input.selected_controller() else {
            return;
        };
        let side = grid.side();
        let points = side.checked_div(10).unwrap_or(8).max(8);
        let enabled = input.controller_enabled(&controller.key);
        if let Some((x, y)) = grid.origin(CONTROLLER_SETTINGS_ROW, 0) {
            let heading = controller.spoken_name().to_uppercase();
            self.text(x, y.saturating_sub(28), &heading, 2, AMBER);
        }
        if let Some((x, y)) = self.tile_frame(grid, (CONTROLLER_SETTINGS_ROW, 0), focus, enabled) {
            let colour = if enabled { WHITE } else { DIM };
            self.input_icon(
                (x, y),
                side,
                if enabled { "toggle-on" } else { "toggle-off" },
                colour,
            );
            self.tile_foot(
                (x, y),
                side,
                if enabled { "ENABLED" } else { "OFF" },
                points,
                colour,
            );
        }
        self.talk_tiles(settings, grid, focus, points);
        let deadzone = (CONTROLLER_SETTINGS_ROW, InputSettings::DEADZONE_COLUMN);
        if let Some((x, y)) = self.tile_frame(grid, deadzone, focus, true) {
            let percent = input
                .deadzone(&controller.key)
                .checked_div(10)
                .unwrap_or_default();
            self.input_icon((x, y), side, "deadzone", WHITE);
            self.tile_foot((x, y), side, &format!("DEADZONE {percent}%"), points, WHITE);
        }
        let recentre = (CONTROLLER_SETTINGS_ROW, InputSettings::RECENTRE_COLUMN);
        let measured = input.controller_recentres.contains_key(&controller.key);
        if let Some((x, y)) = self.tile_frame(grid, recentre, focus, measured) {
            let words = if measured { "RECENTRE SET" } else { "RECENTRE" };
            self.input_icon((x, y), side, "recentre", WHITE);
            self.tile_foot((x, y), side, words, points, WHITE);
        }
    }

    fn talk_tiles(&mut self, settings: &Settings, grid: &Grid, focus: Focus, points: usize) {
        let input = &settings.input;
        let Some(controller) = input.selected_controller() else {
            return;
        };
        let side = grid.side();
        let learned = input.pressed_buttons.get(&controller.key);
        let tile = (CONTROLLER_SETTINGS_ROW, InputSettings::PRESS_BUTTON_COLUMN);
        if let Some(corner) = self.tile_frame(grid, tile, focus, learned.is_some()) {
            let family = controller
                .controls
                .as_ref()
                .map_or_default(|controls| controls.family);
            let label = learned.map_or_else(
                || "TALK OTHER".to_owned(),
                |button| {
                    if let tehuti_protocol::ButtonName::PadCode(code) = button {
                        format!("TALK #{code}")
                    } else {
                        format!("TALK {}", family.label(*button).to_uppercase())
                    }
                },
            );
            self.input_icon(corner, side, "generic-pad", WHITE);
            self.tile_foot(corner, side, &label, points, WHITE);
        }
        for (index, option) in TALK_OPTIONS.into_iter().enumerate() {
            let col = index.saturating_add(1);
            let marked = learned.is_none() && input.talk_choice() == option;
            if let Some((x, y)) = self.tile_frame(grid, (CONTROLLER_SETTINGS_ROW, col), focus, marked) {
                let icon = match option {
                    None => "button-view",
                    Some(tehuti_protocol::ButtonName::Record) => "button-share",
                    Some(_) => "button-menu",
                };
                let label = InputSettings::talk_label(option);
                self.input_icon((x, y), side, icon, WHITE);
                self.tile_foot((x, y), side, &format!("TALK {label}"), points, WHITE);
            }
        }
    }

    /// The hosts that could send a remote microphone; confirm connects.
    fn remote_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let side = grid.side();
        let points = side.checked_div(14).unwrap_or(8).max(8);
        for (col, host) in settings.input.remote_hosts.iter().enumerate() {
            if let Some((x, y)) = self.tile_frame(grid, (REMOTE_ROW, col), focus, false) {
                let host = ellipsize(&host.to_uppercase(), text_width_limit(side), |line| {
                    self.measured_width(line, points)
                });
                let lines = ["ADD REMOTE".to_owned(), host];
                self.input_icon((x, y), side, "remote", WHITE);
                let below = y.saturating_add(side.saturating_mul(7) / 10);
                self.tile_text((x, below, side, side / 4), &lines, points, WHITE);
            }
        }
    }

    fn speech_engine_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let side = grid.side();
        if let Some((left, top)) = grid.origin(SPEECH_ENGINE_ROW, 0) {
            self.text(left, top.saturating_sub(28), "SPEECH ENGINE", 2, AMBER);
        }
        let test = (SPEECH_ENGINE_ROW, SpeechEngine::OPTIONS.len());
        if let Some((left, top)) = self.tile_frame(grid, test, focus, false) {
            self.svg_icon(
                (left.saturating_add(side / 4), top.saturating_add(8)),
                side / 2,
                "engine",
                CYAN,
            );
            self.tile_text(
                (left, top.saturating_add(side / 2), side, side / 2),
                &["TEST SPEECH".into()],
                14,
                WHITE,
            );
        }
        for (column, engine) in SpeechEngine::OPTIONS.into_iter().enumerate() {
            let marked = engine == settings.input.speech_engine;
            if let Some((left, top)) = self.tile_frame(grid, (SPEECH_ENGINE_ROW, column), focus, marked) {
                self.tile_text(
                    (left, top, side, side),
                    &[engine.name().to_uppercase()],
                    12,
                    WHITE,
                );
            }
        }
    }

    fn speech_location_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let side = grid.side();
        if settings.input.remote_languages.is_empty() {
            return;
        }
        if let Some((left, top)) = grid.origin(SPEECH_LOCATION_ROW, 0) {
            self.text(left, top.saturating_sub(28), "SPEECH LOCATION", 2, AMBER);
        }
        let languages = remote_label(&settings.input.remote_languages);
        for (column, location) in SpeechLocation::OPTIONS.into_iter().enumerate() {
            let marked = location == settings.input.speech_location;
            if let Some((left, top)) = self.tile_frame(grid, (SPEECH_LOCATION_ROW, column), focus, marked) {
                let lines = match location {
                    SpeechLocation::Local => vec!["THIS".to_owned(), "MACHINE".to_owned()],
                    SpeechLocation::Remote => vec!["REMOTE".to_owned(), languages.clone()],
                };
                self.tile_text((left, top, side, side), &lines, 12, WHITE);
            }
        }
    }

    fn microphone_row(&mut self, settings: &Settings, grid: &Grid, focus: Focus) {
        let input = &settings.input;
        let side = grid.side();
        let points = side.checked_div(14).unwrap_or(8).max(8);
        if let Some((x, y)) = grid.origin(MICROPHONE_ROW, 0) {
            self.text(x, y.saturating_sub(28), "AUDIO SOURCES", 2, AMBER);
        }
        for (col, choice) in input.microphone_options().iter().enumerate() {
            let marked = *choice == input.microphone;
            if let Some((x, y)) = self.tile_frame(grid, (MICROPHONE_ROW, col), focus, marked) {
                let label = input.microphone_tile_label(choice);
                let microphone = match choice {
                    MicrophoneChoice::Named(node) => {
                        input.microphones.iter().find(|known| known.name == *node)
                    }
                    MicrophoneChoice::All | MicrophoneChoice::Auto => None,
                };
                let enabled = match choice {
                    MicrophoneChoice::Named(node) => input.microphone_enabled(node),
                    MicrophoneChoice::All | MicrophoneChoice::Auto => true,
                };
                let colour = if enabled { WHITE } else { DIM };
                match (choice, microphone) {
                    (MicrophoneChoice::All, _) => self.input_icon((x, y), side, "all", colour),
                    (MicrophoneChoice::Auto, _) => self.input_icon((x, y), side, "auto", colour),
                    (MicrophoneChoice::Named(_), Some(known)) if known.relay.is_some() => {
                        self.input_icon((x, y), side, "relay", colour);
                    }
                    (MicrophoneChoice::Named(_), Some(known)) => {
                        self.mic_drawing((x, y), side, known.kind(), colour);
                    }
                    (MicrophoneChoice::Named(_), None) => {
                        self.mic_drawing((x, y), side, MicKind::Generic, DIM);
                    }
                }
                let source = microphone.map(tehuti_core::dispatch::Microphone::source);
                let mut lines = Vec::new();
                if let Some(source) = &source {
                    lines.push(if source.kind.loops_back() {
                        "HEARS ITSELF".to_owned()
                    } else {
                        source.kind.label().to_owned()
                    });
                    lines.extend(
                        microphone
                            .and_then(|known| known.relay)
                            .map(|state| state.label().to_owned()),
                    );
                }
                let colour = if source.as_ref().is_some_and(|known| known.kind.loops_back()) {
                    AMBER
                } else {
                    colour
                };
                let below = y.saturating_add(side.saturating_mul(7) / 10);
                let area = (x, below, side, side / 4);
                self.tile_label(area, (&label, enabled), &lines, points, colour);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Canvas, Focus, Grid, WHITE};
    use crate::text_faults::{Kind, Surface, faults_of};

    #[test]
    fn a_caption_that_touches_its_tile_border_is_reported() {
        let focus = Focus::default();
        let grid = Grid::new(&[1], 0, focus, Some(100));
        for (height, touches) in [(92, true), (91, false)] {
            let mut canvas = Canvas::named((1280, 720), Surface::Settings).expect("canvas");
            let (x, y) = canvas.tile_frame(&grid, (0, 0), focus, false).expect("tile");
            canvas.centred_within(
                (x, y, 100, 100),
                (
                    x.saturating_mul(2).saturating_add(100),
                    y.saturating_add(height).saturating_mul(2),
                ),
                "ENABLED",
                10,
                WHITE,
            );
            let faults = faults_of(Surface::Settings);
            assert_eq!(faults.len(), usize::from(touches), "{faults:?}");
            if touches {
                assert_eq!(faults[0].kind, Kind::Edge, "touching the inside edge");
                assert_eq!(faults[0].text, "ENABLED", "the offending caption");
            }
        }
    }

    #[test]
    fn captions_of_one_tile_that_touch_are_reported() {
        let focus = Focus::default();
        let grid = Grid::new(&[1], 0, focus, Some(100));
        for (apart, touches) in [(6, true), (12, false)] {
            let mut canvas = Canvas::named((1280, 720), Surface::Settings).expect("canvas");
            let (x, y) = canvas.tile_frame(&grid, (0, 0), focus, false).expect("tile");
            for (text, height) in [("CONTROLLER", 60), ("USB CABLE", 60_usize.saturating_add(apart))] {
                canvas.centred_within(
                    (x, y, 100, 100),
                    (
                        x.saturating_mul(2).saturating_add(100),
                        y.saturating_add(height).saturating_mul(2),
                    ),
                    text,
                    10,
                    WHITE,
                );
            }
            let faults = faults_of(Surface::Settings);
            assert_eq!(faults.len(), usize::from(touches), "{faults:?}");
            if touches {
                assert_eq!(faults[0].kind, Kind::Overlap, "captions touch");
                assert_eq!(faults[0].text, "USB CABLE", "the later caption");
            }
        }
    }
}
