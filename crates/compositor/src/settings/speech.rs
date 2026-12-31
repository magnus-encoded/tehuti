use super::{AMBER, CYAN, Canvas, WHITE};
use crate::speech::{SpeechScreen, SpeechTrial};
use tehuti_core::dispatch::GuideStep;

const GREEN: [u8; 4] = [140, 228, 73, 255];
const RED: [u8; 4] = [100, 97, 255, 255];
const PANEL: [u8; 4] = [48, 33, 19, 255];
const TILES: [(&str, &str); 8] = [
    ("play", "Screenshot"),
    ("play", "Settings"),
    ("play", "Close tab"),
    ("play", "Sentence"),
    ("engine", "Noise"),
    ("silent", "Silence"),
    ("mic", "Free talk"),
    ("target", "Guide"),
];

impl Canvas {
    pub(super) fn test_speech(&mut self, screen: &SpeechScreen) {
        self.text(80, 92, "TEST SPEECH", 6, WHITE);
        if screen.guide.is_none() {
            self.svg_icon((812, 80), 56, "mic", CYAN);
            self.ellipsized_line((876, 90, 320, 48), &[(&screen.talk, WHITE)], 32);
        }
        self.rectangle(80, 166, 1120, 2, CYAN);
        if let Some(step) = screen.guide {
            self.guide_step(step, &screen.expected, &screen.talk);
        } else {
            for (column, (icon, name)) in TILES.into_iter().enumerate() {
                let left = 80_usize.saturating_add(column.saturating_mul(141));
                let focused = column == screen.selected;
                let colour = if focused { CYAN } else { WHITE };
                self.rounded_rectangle((left, 196, 132, 132), 16, if focused { CYAN } else { PANEL });
                self.rounded_rectangle((left.saturating_add(4), 200, 124, 124), 12, PANEL);
                self.svg_icon((left.saturating_add(38), 215), 56, icon, colour);
                self.centred(
                    (left.saturating_mul(2).saturating_add(132), 588),
                    name,
                    21,
                    colour,
                );
            }
        }
        if let Some(trial) = &screen.trial {
            self.speech_result(trial, &screen.expected);
        } else {
            self.speech_line(370, "target", &screen.expected, CYAN);
            if screen.busy {
                self.speech_line(445, "engine", &screen.interim, AMBER);
            }
        }
    }

    fn guide_step(&mut self, step: GuideStep, expected: &str, talk: &str) {
        let instruction = format!("Hold {talk} and say");
        let (number, title, icon) = match step {
            GuideStep::Play => (1_usize, "Play a sample", "play"),
            GuideStep::Speak => (2, instruction.as_str(), "mic"),
            GuideStep::Done => (3, "Done", "target"),
        };
        for index in 1_usize..=3 {
            let colour = if index <= number { CYAN } else { PANEL };
            self.rounded_rectangle(
                (810_usize.saturating_add(index.saturating_mul(100)), 98, 86, 12),
                6,
                colour,
            );
        }
        self.rounded_rectangle((80, 196, 1120, 132), 18, PANEL);
        self.svg_icon((110, 220), 84, icon, CYAN);
        self.line((228, 211, 900, 48), &[(title, WHITE)], 36);
        self.line((228, 262, 900, 48), &[(expected, CYAN)], 34);
    }

    fn speech_line(&mut self, top: usize, icon: &'static str, value: &str, colour: [u8; 4]) {
        self.svg_icon((86, top), 46, icon, colour);
        let value = if value.is_empty() { "—" } else { value };
        self.ellipsized_line((162, top, 870, 48), &[(value, colour)], 32);
    }

    fn speech_result(&mut self, result: &SpeechTrial, expected: &str) {
        self.speech_line(356, "target", expected, CYAN);
        self.speech_line(
            416,
            "mic",
            result.error.as_ref().unwrap_or(&result.transcript),
            WHITE,
        );
        self.speech_line(476, "action", &result.action_label(), WHITE);
        let (icon, colour) = if result.passed {
            ("pass", GREEN)
        } else {
            ("fail", RED)
        };
        self.svg_icon((1050, 367), 140, icon, colour);
        self.rounded_rectangle((80, 548, 1120, 78), 14, PANEL);
        self.ellipsized_line((790, 569, 290, 40), &[(&result.time_label(), WHITE)], 28);
        let Some(run) = &result.run else {
            self.line((163, 569, 260, 40), &[("—", WHITE)], 28);
            return;
        };
        self.svg_icon((100, 563), 48, "engine", CYAN);
        self.ellipsized_line((163, 569, 260, 40), &[(&run.engine, WHITE)], 28);
        match run.location.as_str() {
            "remote" => self.svg_icon((440, 563), 48, "server", CYAN),
            "local" => self.svg_icon((440, 563), 48, "computer", CYAN),
            _ => {}
        }
        self.ellipsized_line((504, 569, 260, 40), &[(&run.location, WHITE)], 28);
        if run.fallback {
            self.svg_icon((1110, 561), 52, "fallback", AMBER);
        }
    }
}
