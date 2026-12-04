//! Switching the active pad moves the one virtual pad without leaving buttons held.

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::{collections::VecDeque, io, path::Path, rc::Rc};

    use evdev::{AbsoluteAxisCode, EventType, InputEvent, KeyCode, SynchronizationCode};
    use proptest::prelude::*;
    use tehuti::controller::{DpadHat, EvdevPad, MirrorSink, PadDevice, sync_mirrors};

    /// One frame as (type, code, value) triples, tagged with the pad that sent it.
    type Sent = (&'static str, Vec<(u16, u16, i32)>);

    /// Every frame each virtual pad sent, and how many existed at once.
    #[derive(Debug, Default)]
    #[expect(clippy::struct_excessive_bools, reason = "independent fault switches")]
    struct Log {
        frames: Vec<Sent>,
        live: usize,
        most_live: usize,
        created: usize,
        refuse: bool,
        /// The physical pad is unplugged: reads fail with ENODEV.
        gone: bool,
        /// Reads fail with this errno instead, when set.
        read_errno: Option<i32>,
        /// Writes to a virtual pad fail.
        write_fails: bool,
        unsigned_axes: bool,
        calibrated: bool,
        brake_gas: bool,
        grabs: usize,
        ungrabs: usize,
    }

    struct Sink(&'static str, Rc<RefCell<Log>>);

    impl MirrorSink for Sink {
        fn emit(&mut self, frame: &[InputEvent]) -> io::Result<()> {
            if self.1.borrow().write_fails {
                return Err(io::Error::from_raw_os_error(5));
            }
            let frame = frame
                .iter()
                .map(|event| (event.event_type().0, event.code(), event.value()))
                .collect();
            self.1.borrow_mut().frames.push((self.0, frame));
            Ok(())
        }
    }

    impl Drop for Sink {
        fn drop(&mut self) {
            let mut log = self.1.borrow_mut();
            log.live = log.live.saturating_sub(1);
        }
    }

    /// A synthetic pad: queued raw events and the keys its kernel state reports held.
    struct Synthetic {
        name: &'static str,
        raw: Rc<RefCell<VecDeque<InputEvent>>>,
        held: Rc<RefCell<Vec<u16>>>,
        hat: Rc<core::cell::Cell<i32>>,
        rest: Rc<core::cell::Cell<i32>>,
        log: Rc<RefCell<Log>>,
    }

    impl PadDevice for Synthetic {
        fn input_id(&self) -> evdev::InputId {
            if self.log.borrow().calibrated && !self.log.borrow().brake_gas {
                return evdev::InputId::new(evdev::BusType::BUS_USB, 0x054c, 0x09cc, 1);
            }
            tehuti::controller::virtual_pad_identity()
        }
        fn grab(&mut self) -> io::Result<()> {
            let mut log = self.log.borrow_mut();
            log.grabs = log.grabs.saturating_add(1);
            Ok(())
        }
        fn get_key_state(&self) -> io::Result<Vec<u16>> {
            Ok(self.held.borrow().clone())
        }
        fn get_absinfo(&self) -> io::Result<Vec<(AbsoluteAxisCode, evdev::AbsInfo)>> {
            if self.log.borrow().calibrated {
                use AbsoluteAxisCode as Axis;
                let brake_gas = self.log.borrow().brake_gas;
                let (right_x, right_y, left_trigger, right_trigger) = if brake_gas {
                    (Axis::ABS_Z, Axis::ABS_RZ, Axis::ABS_BRAKE, Axis::ABS_GAS)
                } else {
                    (Axis::ABS_RX, Axis::ABS_RY, Axis::ABS_Z, Axis::ABS_RZ)
                };
                return Ok(vec![
                    (Axis::ABS_X, evdev::AbsInfo::new(32767, 0, 65535, 0, 0, 0)),
                    (Axis::ABS_Y, evdev::AbsInfo::new(32767, 0, 65535, 0, 0, 0)),
                    (right_x, evdev::AbsInfo::new(32767, 0, 65535, 0, 0, 0)),
                    (right_y, evdev::AbsInfo::new(32767, 0, 65535, 0, 0, 0)),
                    (left_trigger, evdev::AbsInfo::new(0, 0, 1023, 0, 0, 0)),
                    (right_trigger, evdev::AbsInfo::new(10, 10, 2056, 0, 0, 0)),
                ]);
            }
            if self.log.borrow().unsigned_axes {
                return Ok([
                    AbsoluteAxisCode::ABS_X,
                    AbsoluteAxisCode::ABS_Y,
                    AbsoluteAxisCode::ABS_Z,
                    AbsoluteAxisCode::ABS_RX,
                    AbsoluteAxisCode::ABS_RY,
                    AbsoluteAxisCode::ABS_RZ,
                ]
                .into_iter()
                .map(|axis| (axis, evdev::AbsInfo::new(32767, 0, 65535, 0, 0, 0)))
                .collect());
            }
            Ok(vec![
                (
                    AbsoluteAxisCode::ABS_HAT0X,
                    evdev::AbsInfo::new(self.hat.get(), -1, 1, 0, 0, 0),
                ),
                (
                    AbsoluteAxisCode::ABS_X,
                    evdev::AbsInfo::new(self.rest.get(), -100, 100, 0, 0, 0),
                ),
                (AbsoluteAxisCode::ABS_Z, evdev::AbsInfo::new(0, 0, 255, 0, 0, 0)),
            ])
        }
        fn drain(&mut self, _hat: &mut DpadHat) -> io::Result<Vec<tehuti_protocol::Event>> {
            Ok(Vec::new())
        }
        fn ungrab(&mut self) -> io::Result<()> {
            let mut log = self.log.borrow_mut();
            log.ungrabs = log.ungrabs.saturating_add(1);
            Ok(())
        }
        fn virtual_pad(&self) -> io::Result<Box<dyn MirrorSink>> {
            let mut log = self.log.borrow_mut();
            log.created = log.created.saturating_add(1);
            if log.refuse {
                return Err(io::Error::from_raw_os_error(22));
            }
            log.live = log.live.saturating_add(1);
            log.most_live = log.most_live.max(log.live);
            let calibrated = log.calibrated;
            drop(log);
            let sink = Sink(self.name, Rc::clone(&self.log));
            if calibrated {
                return Ok(Box::new(tehuti::controller::VirtualPadSink::new(
                    sink,
                    self.input_id(),
                    self.get_absinfo()?,
                )));
            }
            Ok(Box::new(sink))
        }
        fn fetch_raw(&mut self) -> io::Result<Vec<InputEvent>> {
            if self.log.borrow().gone {
                return Err(io::Error::from_raw_os_error(19));
            }
            if let Some(errno) = self.log.borrow().read_errno {
                return Err(io::Error::from_raw_os_error(errno));
            }
            let mut raw = self.raw.borrow_mut();
            let count = raw.len().min(2);
            Ok(raw.drain(..count).collect())
        }
    }

    struct Handles {
        raw: Rc<RefCell<VecDeque<InputEvent>>>,
        held: Rc<RefCell<Vec<u16>>>,
        hat: Rc<core::cell::Cell<i32>>,
        rest: Rc<core::cell::Cell<i32>>,
    }

    fn pad(name: &'static str, log: &Rc<RefCell<Log>>) -> (EvdevPad<Synthetic>, Handles) {
        let raw = Rc::default();
        let held = Rc::default();
        let hat = Rc::default();
        let rest: Rc<core::cell::Cell<i32>> = Rc::default();
        let device = |queue: &Rc<_>, keys: &Rc<_>| Synthetic {
            name,
            raw: Rc::clone(queue),
            held: Rc::clone(keys),
            hat: Rc::clone(&hat),
            rest: Rc::clone(&rest),
            log: Rc::clone(log),
        };
        let mut pad = EvdevPad::new(device(&raw, &held), device(&raw, &held), DpadHat::default());
        // These tests follow raw values through the mirror; the deadzone has its own tests below.
        pad.set_deadzone(0);
        (pad, Handles { raw, held, hat, rest })
    }

    fn queue(handles: &Handles, code: KeyCode, value: i32) {
        handles.raw.borrow_mut().extend(press(code, value));
    }

    fn press(code: KeyCode, value: i32) -> [InputEvent; 2] {
        [
            InputEvent::new(EventType::KEY.0, code.code(), value),
            InputEvent::new(EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0),
        ]
    }

    #[test]
    fn creation_failure_falls_back_once_per_source_pad() {
        let log = Rc::new(RefCell::new(Log {
            refuse: true,
            ..Log::default()
        }));
        let (mut first, _) = pad("first", &log);
        let (mut second, _) = pad("second", &log);
        let paths = [Path::new("event1"), Path::new("event2")];
        let mut failures = Vec::new();
        for active in [Path::new("event1"), Path::new("event2"), Path::new("event1")] {
            for mirrored in [true, true, false, true] {
                let result = sync_mirrors(
                    &mut [
                        (Path::new("event1"), &mut first),
                        (Path::new("event2"), &mut second),
                    ],
                    mirrored,
                    Some(active),
                    &mut None,
                    &|_| false,
                );
                for path in &result.failed {
                    if path == Path::new("event1") {
                        first.set_passthrough(true).unwrap();
                    } else {
                        second.set_passthrough(true).unwrap();
                    }
                }
                failures.extend(result.failed);
            }
        }
        assert_eq!(failures, paths.map(Path::to_path_buf));
        assert_eq!(log.borrow().created, 2);
        for pad in [&mut first, &mut second] {
            pad.set_passthrough(true).unwrap();
            for _ in 0..100 {
                pad.set_passthrough(true).unwrap();
            }
        }
        assert_eq!(log.borrow().grabs, 0);
        assert_eq!(log.borrow().ungrabs, 2);
        assert!(!first.mirrored() && !second.mirrored());
        for _ in 0..100 {
            let again = sync_mirrors(
                &mut [(paths[0], &mut first)],
                true,
                Some(paths[0]),
                &mut None,
                &|_| false,
            );
            assert!(again.failed.is_empty() && !again.started);
            first.pump_mirror(&mut |_, _| false).unwrap();
        }
        assert_eq!(log.borrow().created, 2, "a refused virtual pad is never retried");
    }

    /// Every key the application sees is up and every stick and trigger rests.
    fn neutral(log: &Log) -> bool {
        shown(log).iter().all(|(_, value)| *value == 0)
    }

    proptest! {
        /// Laws 1 to 3: one virtual pad for the session, neutral while no pad is present,
        /// and input flows again after each reconnect without a focus change.
        #[test]
        fn the_virtual_pad_outlives_any_number_of_read_failures(
            drops in 1_usize..6,
            reads_while_gone in 1_usize..20,
        ) {
            let log = Rc::new(RefCell::new(Log::default()));
            let mut spare = None;
            for round in 0..=drops {
                let path = Path::new("/dev/input/event1");
                let (mut current, handles) = pad("pad", &log);
                let sync = sync_mirrors(&mut [(path, &mut current)], true, Some(path), &mut spare, &|_| false);
                prop_assert!(sync.failed.is_empty() && current.mirrored() && spare.is_none());
                queue(&handles, KeyCode::BTN_EAST, 1);
                current.pump_mirror(&mut |_, _| false).unwrap();
                let east = shown(&log.borrow()).get(&(EventType::KEY.0, KeyCode::BTN_EAST.code())).copied();
                prop_assert_eq!(
                    east,
                    Some(1),
                    "input flows after reconnect {}", round
                );
                if round == drops {
                    prop_assert_eq!(log.borrow().live, 1, "one virtual pad is live");
                    break;
                }
                queue(&handles, KeyCode::BTN_SOUTH, 1);
                handles.raw.borrow_mut().extend(axis(AbsoluteAxisCode::ABS_X, 80));
                current.pump_mirror(&mut |_, _| false).unwrap();
                log.borrow_mut().gone = true;
                prop_assert!(current.pump_mirror(&mut |_, _| false).is_err());
                for _ in 0..reads_while_gone {
                    prop_assert!(current.pump_mirror(&mut |_, _| false).is_ok(), "the drop is reported once");
                }
                prop_assert!(!current.mirrored());
                prop_assert!(neutral(&log.borrow()), "{:?}", shown(&log.borrow()));
                spare = current.detach_virtual_pad();
                prop_assert!(spare.is_some());
                prop_assert!(neutral(&log.borrow()));
                log.borrow_mut().gone = false;
            }
            let log = log.borrow();
            prop_assert_eq!(log.created, 1, "the virtual pad is made once");
            prop_assert_eq!(log.most_live, 1, "never two at once");
        }
    }

    #[test]
    fn a_dropped_pad_releases_the_plugin_buttons_it_held() {
        let log = Rc::new(RefCell::new(Log::default()));
        let path = Path::new("/dev/input/event1");
        let (mut only, handles) = pad("pad", &log);
        let consumed = |button: tehuti_protocol::ButtonName| button == tehuti_protocol::ButtonName::Start;
        let _sync = sync_mirrors(&mut [(path, &mut only)], true, Some(path), &mut None, &consumed);
        let seen = RefCell::new(Vec::new());
        let mut step = |button, state| {
            seen.borrow_mut().push((button, state));
            consumed(button)
        };
        queue(&handles, KeyCode::BTN_START, 1);
        only.pump_mirror(&mut step).unwrap();
        log.borrow_mut().gone = true;
        assert!(only.pump_mirror(&mut step).is_err());
        assert!(only.pump_mirror(&mut step).is_ok());
        assert_eq!(
            seen.borrow().last(),
            Some(&(
                tehuti_protocol::ButtonName::Start,
                tehuti_protocol::ButtonState::Released
            ))
        );
        assert!(never_sent(&log.borrow(), KeyCode::BTN_START));
    }

    #[test]
    fn focus_leaving_and_returning_keeps_the_same_virtual_pad() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut only, handles) = pad("only", &log);
        let path = Path::new("/dev/input/event1");
        let mut sync = |mirrored| {
            sync_mirrors(&mut [(path, &mut only)], mirrored, Some(path), &mut None, &|_| {
                false
            })
        };

        assert!(sync(true).started);
        assert!(!sync(false).started);
        assert_eq!(sync(true).failed, Vec::<std::path::PathBuf>::new());

        let log = log.borrow();
        assert_eq!(log.created, 1, "the application never sees the pad unplugged");
        assert_eq!(log.live, 1);
        drop(handles);
    }

    #[test]
    fn one_wakeup_emits_the_whole_backlog_after_focus_returns() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut only, handles) = pad("only", &log);
        assert!(only.set_mirror(true, &|_| false).unwrap());
        assert!(!only.set_mirror(false, &|_| false).unwrap());
        assert!(only.set_mirror(true, &|_| false).unwrap());
        log.borrow_mut().frames.clear();
        for value in [1, 0, 1, 0] {
            queue(&handles, KeyCode::BTN_SOUTH, value);
        }

        only.pump_mirror(&mut |_, _| false).unwrap();

        let values: Vec<_> = log
            .borrow()
            .frames
            .iter()
            .flat_map(|(_, frame)| frame)
            .filter(|(kind, code, _)| *kind == EventType::KEY.0 && *code == KeyCode::BTN_SOUTH.code())
            .map(|(_, _, value)| *value)
            .collect();
        assert_eq!(values, [1, 0, 1, 0]);
        assert_eq!(log.borrow().created, 1);
    }

    #[test]
    fn discovery_never_accepts_tehutis_own_mirror() {
        use evdev::BusType;
        use tehuti::controller::accepts_pad;

        for bus in [BusType::BUS_USB, BusType::BUS_VIRTUAL] {
            for opt_in in [None, Some("Tehuti"), Some("pad"), Some("Tehuti virtual pad")] {
                assert!(!accepts_pad(bus, None, Some("Tehuti virtual pad"), opt_in));
            }
        }
    }

    const GAMEPAD_BUTTONS: [KeyCode; 16] = [
        KeyCode::BTN_EAST,
        KeyCode::BTN_C,
        KeyCode::BTN_Z,
        KeyCode::BTN_TL,
        KeyCode::BTN_TR,
        KeyCode::BTN_TL2,
        KeyCode::BTN_TR2,
        KeyCode::BTN_SELECT,
        KeyCode::BTN_START,
        KeyCode::BTN_MODE,
        KeyCode::BTN_THUMBL,
        KeyCode::BTN_THUMBR,
        KeyCode::BTN_DPAD_UP,
        KeyCode::BTN_DPAD_DOWN,
        KeyCode::BTN_DPAD_LEFT,
        KeyCode::BTN_DPAD_RIGHT,
    ];

    /// The `ABS_X` the application sees after the pad sends `raw` with this deadzone.
    fn forwarded_x(deadzone: u16, raw: i32) -> Option<i32> {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut controller, handles) = pad("pad", &log);
        controller.set_deadzone(deadzone);
        assert!(controller.set_mirror(true, &|_| false).unwrap());
        handles
            .raw
            .borrow_mut()
            .extend(axis(AbsoluteAxisCode::ABS_X, raw));
        controller.pump_mirror(&mut |_, _| false).unwrap();
        shown(&log.borrow())
            .get(&(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0))
            .copied()
    }

    #[test]
    fn a_pad_resting_off_centre_reads_as_centred_inside_its_deadzone_and_still_reaches_the_ends() {
        let centred = forwarded_x(250, 0);
        assert!(centred.is_some());
        assert_eq!(
            forwarded_x(250, 20),
            centred,
            "20% off centre is inside a 25% deadzone"
        );
        assert_ne!(
            forwarded_x(0, 20),
            centred,
            "without a deadzone the drift passes through"
        );
        assert_eq!(
            forwarded_x(250, 100),
            forwarded_x(0, 100),
            "full travel still reaches the end"
        );
    }

    #[test]
    fn a_measured_rest_is_applied_to_what_the_game_is_sent() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut controller, handles) = pad("pad", &log);
        handles.rest.set(20);
        assert!(controller.set_mirror(true, &|_| false).unwrap());
        // Without a request the saved rest is used and nothing is measured.
        assert_eq!(controller.calibrate(0, [0; 4], false).unwrap(), None);
        // The tile asked: the pad measures its rest, 20 of a 100 half travel.
        assert_eq!(
            controller.calibrate(0, [0; 4], true).unwrap(),
            Some([200, 0, 0, 0])
        );
        handles.raw.borrow_mut().extend(axis(AbsoluteAxisCode::ABS_X, 20));
        controller.pump_mirror(&mut |_, _| false).unwrap();
        let resting = shown(&log.borrow())
            .get(&(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0))
            .copied();
        assert_eq!(
            resting,
            forwarded_x(0, 0),
            "the drifted rest reaches the game as the middle"
        );
        // A later start applies the saved rest without measuring.
        let (mut again, _) = pad("pad", &log);
        assert_eq!(again.calibrate(0, [200, 0, 0, 0], false).unwrap(), None);
    }

    #[test]
    fn mirror_drops_non_gamepad_input_from_held_state_and_live_frames() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut controller, handles) = pad("pad", &log);
        handles.held.borrow_mut().extend([
            KeyCode::KEY_RECORD.code(),
            KeyCode::BTN_LEFT.code(),
            KeyCode::BTN_SOUTH.code(),
        ]);
        assert!(controller.set_mirror(true, &|_| false).unwrap());
        for code in [KeyCode::KEY_RECORD, KeyCode::BTN_LEFT]
            .into_iter()
            .chain(GAMEPAD_BUTTONS)
        {
            queue(&handles, code, 1);
            queue(&handles, code, 0);
        }
        handles.raw.borrow_mut().extend([
            InputEvent::new(EventType::RELATIVE.0, 0, 3),
            InputEvent::new(EventType::MISC.0, 4, 42),
            InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, 123),
            InputEvent::new(EventType::SYNCHRONIZATION.0, 0, 0),
        ]);
        controller.pump_mirror(&mut |_, _| false).unwrap();
        let inputs = tehuti::input::InputSource::drain(&mut controller).unwrap();
        assert!(inputs.contains(&tehuti_protocol::Event::Button {
            name: tehuti_protocol::ButtonName::Record,
            state: tehuti_protocol::ButtonState::Pressed,
        }));
        assert!(!controller.set_mirror(false, &|_| false).unwrap());
        let log = log.borrow();
        assert!(never_sent(&log, KeyCode::KEY_RECORD));
        assert!(never_sent(&log, KeyCode::BTN_LEFT));
        let events: Vec<_> = log.frames.iter().flat_map(|(_, frame)| frame).copied().collect();
        assert!(events.contains(&(EventType::KEY.0, KeyCode::BTN_SOUTH.code(), 1)));
        assert!(events.contains(&(EventType::KEY.0, KeyCode::BTN_SOUTH.code(), 0)));
        for button in GAMEPAD_BUTTONS {
            for value in [1, 0] {
                assert!(events.contains(&(EventType::KEY.0, button.code(), value)));
            }
        }
        assert!(events.contains(&(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, 123)));
        assert!(events.iter().all(|(kind, _, _)| {
            [
                EventType::KEY.0,
                EventType::ABSOLUTE.0,
                EventType::SYNCHRONIZATION.0,
            ]
            .contains(kind)
        }));
    }

    #[test]
    fn switching_releases_the_old_mirror_and_seeds_the_new_one() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut first, first_handles) = pad("first", &log);
        let (mut second, second_handles) = pad("second", &log);
        let (first_path, second_path) = (Path::new("/dev/input/event1"), Path::new("/dev/input/event2"));

        let first_sync = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(first_path),
            &mut None,
            &|_| false,
        );
        assert!(first_sync.started && first_sync.failed.is_empty());
        queue(&first_handles, KeyCode::BTN_SOUTH, 1);
        first.pump_mirror(&mut |_, _| false).unwrap();

        // The second pad's press reached the core before its mirror existed; its kernel state still holds it.
        second_handles.held.borrow_mut().push(KeyCode::BTN_EAST.code());
        let second_sync = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(second_path),
            &mut None,
            &|_| false,
        );
        assert!(second_sync.started && second_sync.failed.is_empty());

        let log = log.borrow();
        assert_eq!(log.most_live, 1, "the application never sees two virtual pads");
        assert!(!first.mirrored() && second.mirrored());
        let key = |code: KeyCode, value| (EventType::KEY.0, code.code(), value);
        let sent = |name| -> Vec<_> {
            log.frames
                .iter()
                .filter(|(from, _)| *from == name)
                .map(|(_, frame)| frame.clone())
                .collect()
        };
        assert!(
            sent("first")
                .last()
                .is_some_and(|frame| frame.contains(&key(KeyCode::BTN_SOUTH, 0))),
            "the old mirror lets go of the held button: {:?}",
            log.frames
        );
        assert!(
            sent("second")
                .first()
                .is_some_and(|frame| frame.contains(&key(KeyCode::BTN_EAST, 1))),
            "the new mirror starts out holding what its pad holds: {:?}",
            log.frames
        );
    }

    #[test]
    fn a_switch_keeps_a_plugin_button_from_the_game_and_its_release_reaches_the_plugin() {
        use tehuti_core::vpad::Verdict;
        use tehuti_protocol::{ButtonName, ButtonState};

        let log = Rc::new(RefCell::new(Log::default()));
        let (mut first, first_handles) = pad("first", &log);
        let (mut second, second_handles) = pad("second", &log);
        let (first_path, second_path) = (Path::new("/dev/input/event1"), Path::new("/dev/input/event2"));
        let filter = RefCell::new(start_override());
        // What the plugin receives: one entry per input the filter hands it.
        let plugin = RefCell::new(Vec::new());
        let mut step = |button: ButtonName, state: ButtonState| {
            let verdict = filter.borrow_mut().step(button, state, &[0], &[]);
            if verdict == Verdict::Plugin(0) {
                plugin.borrow_mut().push((button, state));
            }
            verdict != Verdict::Pass
        };
        let consumed = |button: ButtonName| filter.borrow().consumed(button);

        let _started = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(first_path),
            &mut None,
            &consumed,
        );
        queue(&first_handles, KeyCode::BTN_START, 1);
        first.pump_mirror(&mut step).unwrap();
        let before = filter.borrow().clone();

        second_handles.held.borrow_mut().push(KeyCode::BTN_START.code());
        let switched = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(second_path),
            &mut None,
            &consumed,
        );
        assert!(switched.started && second.mirrored());
        assert_eq!(
            *filter.borrow(),
            before,
            "seeding the new mirror only reads the filter"
        );
        assert_eq!(
            *plugin.borrow(),
            [(ButtonName::Start, ButtonState::Pressed)],
            "no extra press reaches the plugin"
        );

        queue(&second_handles, KeyCode::BTN_START, 0);
        second.pump_mirror(&mut step).unwrap();
        assert_eq!(
            plugin.borrow().last(),
            Some(&(ButtonName::Start, ButtonState::Released)),
            "the release still reaches the plugin"
        );
        assert!(
            never_sent(&log.borrow(), KeyCode::BTN_START),
            "the game never sees the plugin's button: {:?}",
            log.borrow().frames
        );
    }

    #[test]
    fn releasing_a_plugin_button_on_the_old_pad_reaches_the_plugin_once() {
        use tehuti_core::vpad::Verdict;
        use tehuti_protocol::{ButtonName, ButtonState};

        let log = Rc::new(RefCell::new(Log::default()));
        let (mut first, first_handles) = pad("first", &log);
        let (mut second, second_handles) = pad("second", &log);
        let (first_path, second_path) = (Path::new("event1"), Path::new("event2"));
        let mut filter = start_override();
        let mut plugin = Vec::new();
        let _started = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(first_path),
            &mut None,
            &|button| filter.consumed(button),
        );
        queue(&first_handles, KeyCode::BTN_START, 1);
        first
            .pump_mirror(&mut |button, state| {
                let verdict = filter.step(button, state, &[0], &[]);
                if verdict == Verdict::Plugin(0) {
                    plugin.push((button, state));
                }
                verdict != Verdict::Pass
            })
            .unwrap();
        second_handles.held.borrow_mut().push(KeyCode::BTN_EAST.code());
        let _switched = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(second_path),
            &mut None,
            &|button| filter.consumed(button),
        );
        assert!(!first.mirrored() && second.mirrored());
        queue(&first_handles, KeyCode::BTN_START, 0);
        for _ in 0..2 {
            first
                .pump_mirror(&mut |button, state| {
                    let verdict = filter.step(button, state, &[], &[]);
                    if verdict == Verdict::Plugin(0) {
                        plugin.push((button, state));
                    }
                    verdict != Verdict::Pass
                })
                .unwrap();
        }
        assert_eq!(
            plugin,
            [
                (ButtonName::Start, ButtonState::Pressed),
                (ButtonName::Start, ButtonState::Released),
            ]
        );
        assert!(!filter.consumed(ButtonName::Start));
        filter.clear(0);
        assert_eq!(
            filter.step(ButtonName::Start, ButtonState::Pressed, &[], &[]),
            Verdict::Pass
        );
        assert!(never_sent(&log.borrow(), KeyCode::BTN_START));
    }

    proptest::proptest! {
    #[test]
    fn push_to_talk_keeps_completed_chords_from_the_game_without_stuck_buttons(
        chord in proptest::sample::select(vec!["['record']", "['record', 'west']"]),
        reverse in proptest::bool::ANY,
        release_reverse in proptest::bool::ANY,
    ) {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = talk_compositor(&display.handle(), chord);
        assert!(compositor.virtual_pad());
        compositor.speech_input(tehuti_core::speech::SpeechInput::Available);
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut pad, handles) = pad("game", &log);
        assert!(pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button)).unwrap());
        let mut keys = vec![KeyCode::KEY_RECORD];
        if chord.contains("west") {
            keys.push(KeyCode::BTN_WEST);
        }
        if reverse {
            keys.reverse();
        }
        for (index, key) in keys.iter().enumerate() {
            queue(&handles, *key, 1);
            pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                .unwrap();
            route(&mut compositor, &mut pad).unwrap();
            // Share is not a virtual pad button, so only a gamepad key leaks from an incomplete chord.
            if index.saturating_add(1) < keys.len() && *key != KeyCode::KEY_RECORD {
                assert!(!never_sent(&log.borrow(), *key));
            } else {
                assert!(never_sent(&log.borrow(), *key), "completing press is kept");
            }
        }
        assert!(compositor.voice_bar().segments().iter().any(|segment| segment.text == "Listening…"));
        let mut releases = keys.clone();
        if release_reverse {
            releases.reverse();
        }
        for key in &releases {
            queue(&handles, *key, 0);
            pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                .unwrap();
            route(&mut compositor, &mut pad).unwrap();
        }
        assert!(!compositor.voice_bar().segments().iter().any(|segment| segment.text == "Listening…"));
        let sent: Vec<_> = log
            .borrow()
            .frames
            .iter()
            .flat_map(|(_, frame)| frame.iter().copied())
            .filter(|(kind, _, _)| *kind == EventType::KEY.0)
            .collect();
        let expected = if keys.len() == 1 || keys[0] == KeyCode::KEY_RECORD {
            Vec::new()
        } else {
            vec![
                (EventType::KEY.0, keys[0].code(), 1),
                (EventType::KEY.0, keys[0].code(), 0),
            ]
        };
        assert_eq!(sent, expected, "only an incomplete chord reaches the game");
    }
    }

    #[test]
    fn guide_taps_in_a_passthrough_context_follow_the_four_step_level_cycle() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = talk_compositor_with(&display.handle(), "['record']", "guide = 'both'");
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut pad, handles) = pad("game", &log);
        assert!(
            pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button))
                .unwrap()
        );
        // (forwarded to the stream, local level afterwards): local starts at the app level.
        let steps = [(true, false), (false, true), (true, false), (false, true)];
        for (step, (forwarded, app_level)) in steps.into_iter().enumerate() {
            let guide_frames = |sent: &Log| {
                sent.frames
                    .iter()
                    .filter(|(_, frame)| frame.iter().any(|(_, code, _)| *code == KeyCode::BTN_MODE.code()))
                    .count()
            };
            let before = guide_frames(&log.borrow());
            for value in [1, 0] {
                queue(&handles, KeyCode::BTN_MODE, value);
                pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                    .unwrap();
                route(&mut compositor, &mut pad).unwrap();
            }
            let sent = guide_frames(&log.borrow()) > before;
            assert_eq!(sent, forwarded, "step {step}: forwarding");
            assert_eq!(
                compositor.pad_passthrough(),
                app_level,
                "step {step}: local level"
            );
        }
    }

    #[test]
    fn a_guide_tap_into_the_columns_level_never_reaches_a_game_that_does_not_ask_for_it() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = talk_compositor(&display.handle(), "['record']");
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut pad, handles) = pad("game", &log);
        assert!(
            pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button))
                .unwrap()
        );
        for (step, app_level) in [false, true, false, true].into_iter().enumerate() {
            for value in [1, 0] {
                queue(&handles, KeyCode::BTN_MODE, value);
                pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                    .unwrap();
                route(&mut compositor, &mut pad).unwrap();
            }
            assert_eq!(
                compositor.pad_passthrough(),
                app_level,
                "step {step}: local level"
            );
        }
        assert!(
            never_sent(&log.borrow(), KeyCode::BTN_MODE),
            "Guide stays with Tehuti"
        );
    }

    #[test]
    fn in_app_mode_guide_reaches_only_the_game_and_the_escape_chord_stays_with_tehuti() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = talk_compositor_with(&display.handle(), "['record']", "guide = 'app'");
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut pad, handles) = pad("game", &log);
        assert!(
            pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button))
                .unwrap()
        );
        for (key, value) in [
            (KeyCode::BTN_MODE, 1),
            (KeyCode::BTN_MODE, 0),
            (KeyCode::BTN_MODE, 1),
            (KeyCode::BTN_START, 1),
            (KeyCode::BTN_START, 0),
            (KeyCode::BTN_MODE, 0),
        ] {
            queue(&handles, key, value);
            pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                .unwrap();
            route(&mut compositor, &mut pad).unwrap();
        }
        assert!(compositor.pad_passthrough(), "Tehuti ignored the Guide taps");
        assert_eq!(
            values(&log.borrow(), KeyCode::BTN_MODE),
            vec![1, 0, 1, 0],
            "the game got Guide"
        );
        assert!(
            never_sent(&log.borrow(), KeyCode::BTN_START),
            "the chord's Start is never forwarded"
        );
    }

    #[test]
    fn the_chord_start_stays_out_whichever_button_is_released_first() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        for guide_first in [true, false] {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = talk_compositor_with(&display.handle(), "['record']", "guide = 'app'");
            let log = Rc::new(RefCell::new(Log::default()));
            let (mut pad, handles) = pad("game", &log);
            assert!(
                pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button))
                    .unwrap()
            );
            let releases = if guide_first {
                [(KeyCode::BTN_MODE, 0), (KeyCode::BTN_START, 0)]
            } else {
                [(KeyCode::BTN_START, 0), (KeyCode::BTN_MODE, 0)]
            };
            // Both presses arrive in one batch, before the core has seen either.
            queue(&handles, KeyCode::BTN_MODE, 1);
            queue(&handles, KeyCode::BTN_START, 1);
            pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                .unwrap();
            route(&mut compositor, &mut pad).unwrap();
            for (key, value) in releases {
                queue(&handles, key, value);
                pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                    .unwrap();
                route(&mut compositor, &mut pad).unwrap();
            }
            assert!(
                never_sent(&log.borrow(), KeyCode::BTN_START),
                "guide_first {guide_first}: neither Start press nor release reaches the stream"
            );
            assert_eq!(values(&log.borrow(), KeyCode::BTN_MODE), vec![1, 0]);
        }
    }

    #[test]
    fn a_long_guide_hold_at_the_app_level_reaches_the_game_as_a_held_press() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = talk_compositor_with(&display.handle(), "['record']", "guide = 'both'");
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut pad, handles) = pad("game", &log);
        assert!(
            pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button))
                .unwrap()
        );
        let guide_values = |sent: &Log| -> Vec<i32> {
            sent.frames
                .iter()
                .flat_map(|(_, frame)| frame.iter())
                .filter(|(_, code, _)| *code == KeyCode::BTN_MODE.code())
                .map(|(_, _, value)| *value)
                .collect()
        };
        queue(&handles, KeyCode::BTN_MODE, 1);
        pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
            .unwrap();
        route(&mut compositor, &mut pad).unwrap();
        // Tehuti's own hold handling runs while the press stays down; the stream sees only the press.
        for _ in 0..3 {
            compositor.advance_time();
        }
        assert_eq!(
            guide_values(&log.borrow()),
            vec![1],
            "press forwarded at once, held"
        );
        queue(&handles, KeyCode::BTN_MODE, 0);
        pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
            .unwrap();
        route(&mut compositor, &mut pad).unwrap();
        assert_eq!(
            guide_values(&log.borrow()),
            vec![1, 0],
            "release forwarded on release"
        );
    }

    fn values(log: &Log, key: KeyCode) -> Vec<i32> {
        log.frames
            .iter()
            .flat_map(|(_, frame)| frame.iter())
            .filter(|(kind, code, _)| *kind == EventType::KEY.0 && *code == key.code())
            .map(|(_, _, value)| *value)
            .collect()
    }

    /// Plays `steps` (key, value) through a mirrored pad in a passthrough context and returns what the game saw.
    fn play(steps: &[(KeyCode, i32)]) -> Rc<RefCell<Log>> {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{input::route, state::Compositor};

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = talk_compositor(&display.handle(), "['record']");
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut pad, handles) = pad("game", &log);
        assert!(
            pad.set_mirror(true, &|button| compositor.virtual_pad_consumed(button))
                .unwrap()
        );
        for (key, value) in steps {
            queue(&handles, *key, *value);
            pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                .unwrap();
            route(&mut compositor, &mut pad).unwrap();
        }
        log
    }

    #[test]
    fn menu_and_view_together_tap_guide_on_the_stream() {
        for order in [
            [
                (KeyCode::BTN_START, 1),
                (KeyCode::BTN_SELECT, 1),
                (KeyCode::BTN_SELECT, 0),
                (KeyCode::BTN_START, 0),
            ],
            [
                (KeyCode::BTN_SELECT, 1),
                (KeyCode::BTN_START, 1),
                (KeyCode::BTN_START, 0),
                (KeyCode::BTN_SELECT, 0),
            ],
            [
                (KeyCode::BTN_START, 1),
                (KeyCode::BTN_SELECT, 1),
                (KeyCode::BTN_START, 0),
                (KeyCode::BTN_SELECT, 0),
            ],
        ] {
            let log = play(&order);
            let log = log.borrow();
            assert_eq!(values(&log, KeyCode::BTN_MODE), vec![1, 0]);
            let (first, second) = (order[0].0, order[1].0);
            assert_eq!(
                values(&log, first),
                vec![1, 0],
                "the first button is forwarded as normal"
            );
            assert!(never_sent(&log, second), "the completing button stays out");
        }
    }

    #[test]
    fn menu_and_view_held_keep_guide_pressed_until_the_chord_ends() {
        let held = play(&[(KeyCode::BTN_START, 1), (KeyCode::BTN_SELECT, 1)]);
        assert_eq!(
            values(&held.borrow(), KeyCode::BTN_MODE),
            vec![1],
            "held as long as the chord"
        );
        let released = play(&[
            (KeyCode::BTN_START, 1),
            (KeyCode::BTN_SELECT, 1),
            (KeyCode::BTN_SELECT, 0),
        ]);
        assert_eq!(values(&released.borrow(), KeyCode::BTN_MODE), vec![1, 0]);
    }

    #[test]
    fn menu_or_view_alone_is_forwarded_as_normal() {
        for key in [KeyCode::BTN_START, KeyCode::BTN_SELECT] {
            let log = play(&[(key, 1), (key, 0)]);
            let log = log.borrow();
            assert_eq!(values(&log, key), vec![1, 0]);
            assert!(never_sent(&log, KeyCode::BTN_MODE));
        }
    }

    fn talk_compositor(
        display: &smithay::reexports::wayland_server::DisplayHandle,
        chord: &str,
    ) -> tehuti::state::Compositor {
        talk_compositor_with(display, chord, "")
    }

    fn talk_compositor_with(
        display: &smithay::reexports::wayland_server::DisplayHandle,
        chord: &str,
        extra_pad: &str,
    ) -> tehuti::state::Compositor {
        use tehuti::state::Compositor;
        use tehuti_protocol::Event;

        let mut compositor = Compositor::new(display).unwrap();
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(&format!(
                "app_id = 'game'\nbuttons = {{}}\n[pad]\npassthrough = true\nvirtual = true\n{extra_pad}\npush_to_talk = {chord}"
            ))
            .unwrap(),
        ]);
        compositor.handle(&Event::Focus {
            app_id: Some("game".into()),
            title: String::new(),
        });
        compositor
    }

    /// A filter where plugin 0 takes Start.
    fn start_override() -> tehuti_core::vpad::Filter {
        let mut filter = tehuti_core::vpad::Filter::default();
        filter.set(
            0,
            vec![tehuti_protocol::PadOverride {
                button: tehuti_protocol::ButtonName::Start,
                held: Vec::new(),
            }],
        );
        filter
    }

    fn never_sent(log: &Log, key: KeyCode) -> bool {
        log.frames
            .iter()
            .all(|(_, frame)| frame.iter().all(|(_, code, _)| *code != key.code()))
    }

    #[test]
    fn a_held_dpad_is_seeded_and_released() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut held, handles) = pad("dpad", &log);
        let path = Path::new("/dev/input/event1");
        handles.hat.set(-1);

        let sync = sync_mirrors(&mut [(path, &mut held)], true, Some(path), &mut None, &|_| false);
        assert!(sync.started);
        let _gone = sync_mirrors(&mut [(path, &mut held)], true, None, &mut None, &|_| false);

        let hat = (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_HAT0X.0);
        let values: Vec<i32> = log
            .borrow()
            .frames
            .iter()
            .flat_map(|(_, frame)| frame.clone())
            .filter(|(kind, code, _)| (*kind, *code) == hat)
            .map(|(_, _, value)| value)
            .collect();
        assert_eq!(
            values,
            [-1, 0],
            "the virtual pad shows the held D-pad, then lets go"
        );
    }

    fn axis(code: AbsoluteAxisCode, value: i32) -> [InputEvent; 2] {
        [
            InputEvent::new(EventType::ABSOLUTE.0, code.0, value),
            InputEvent::new(EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0),
        ]
    }

    /// What the application sees on the virtual pad after every frame so far.
    fn shown(log: &Log) -> std::collections::BTreeMap<(u16, u16), i32> {
        let mut state = std::collections::BTreeMap::new();
        for (_, frame) in &log.frames {
            for (kind, code, value) in frame {
                if *kind != EventType::SYNCHRONIZATION.0 {
                    let _previous = state.insert((*kind, *code), *value);
                }
            }
        }
        state
    }

    /// One pad mirrored with South held and the stick and trigger pushed, then unplugged.
    fn unplugged(log: &Rc<RefCell<Log>>) -> Option<tehuti::controller::VirtualPad> {
        let path = Path::new("/dev/input/event1");
        let (mut first, handles) = pad("first", log);
        let started = sync_mirrors(&mut [(path, &mut first)], true, Some(path), &mut None, &|_| false);
        assert!(started.started);
        queue(&handles, KeyCode::BTN_SOUTH, 1);
        handles.raw.borrow_mut().extend(axis(AbsoluteAxisCode::ABS_X, 80));
        handles
            .raw
            .borrow_mut()
            .extend(axis(AbsoluteAxisCode::ABS_Z, 200));
        first.pump_mirror(&mut |_, _| false).unwrap();
        first.detach_virtual_pad()
    }

    #[test]
    fn unsigned_source_axes_rest_in_virtual_ranges() {
        for transition in ["park", "mirror off", "detach"] {
            let log = Rc::new(RefCell::new(Log {
                unsigned_axes: true,
                ..Log::default()
            }));
            let (mut controller, handles) = pad("pad", &log);
            if transition == "park" {
                assert!(controller.park_virtual_pad().unwrap());
            } else {
                assert!(controller.set_mirror(true, &|_| false).unwrap());
                for code in [
                    AbsoluteAxisCode::ABS_X,
                    AbsoluteAxisCode::ABS_Y,
                    AbsoluteAxisCode::ABS_Z,
                    AbsoluteAxisCode::ABS_RX,
                    AbsoluteAxisCode::ABS_RY,
                    AbsoluteAxisCode::ABS_RZ,
                ] {
                    handles.raw.borrow_mut().extend(axis(code, 65535));
                }
                controller.pump_mirror(&mut |_, _| false).unwrap();
                log.borrow_mut().frames.clear();
                if transition == "mirror off" {
                    assert!(!controller.set_mirror(false, &|_| false).unwrap());
                } else {
                    assert!(controller.detach_virtual_pad().is_some());
                }
            }
            let state = shown(&log.borrow());
            for code in [
                AbsoluteAxisCode::ABS_X,
                AbsoluteAxisCode::ABS_Y,
                AbsoluteAxisCode::ABS_Z,
                AbsoluteAxisCode::ABS_RX,
                AbsoluteAxisCode::ABS_RY,
                AbsoluteAxisCode::ABS_RZ,
            ] {
                assert_eq!(
                    state.get(&(EventType::ABSOLUTE.0, code.0)),
                    Some(&0),
                    "{transition}: {code:?} must rest in the advertised virtual range"
                );
            }
        }
    }

    #[test]
    fn unplug_releases_buttons_centres_sticks_and_rests_triggers() {
        let log = Rc::new(RefCell::new(Log::default()));
        let spare = unplugged(&log);
        assert!(spare.is_some());
        let log = log.borrow();
        assert_eq!(log.live, 1, "the virtual pad outlives the unplugged pad");
        assert_eq!(
            log.frames.last(),
            Some(&(
                "first",
                vec![
                    (EventType::KEY.0, KeyCode::BTN_SOUTH.code(), 0),
                    (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, 0),
                    (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Y.0, 0),
                    (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Z.0, 0),
                    (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_RX.0, 0),
                    (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_RY.0, 0),
                    (EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_RZ.0, 0),
                    (EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0),
                ]
            )),
            "{:?}",
            log.frames
        );
    }

    #[test]
    fn a_reconnected_pad_takes_over_the_same_virtual_pad() {
        let log = Rc::new(RefCell::new(Log::default()));
        let mut spare = unplugged(&log);
        let path = Path::new("/dev/input/event7");
        let (mut second, _handles) = pad("second", &log);
        let sync = sync_mirrors(&mut [(path, &mut second)], true, Some(path), &mut spare, &|_| {
            false
        });
        assert!(sync.failed.is_empty() && second.mirrored() && spare.is_none());
        let log = log.borrow();
        assert_eq!(log.created, 1, "no second virtual pad is made");
        assert_eq!((log.live, log.most_live), (1, 1));
    }

    #[test]
    fn input_from_the_reconnected_pad_reaches_the_original_virtual_pad() {
        let log = Rc::new(RefCell::new(Log::default()));
        let mut spare = unplugged(&log);
        let path = Path::new("/dev/input/event7");
        let (mut second, handles) = pad("second", &log);
        let _sync = sync_mirrors(&mut [(path, &mut second)], true, Some(path), &mut spare, &|_| {
            false
        });
        queue(&handles, KeyCode::BTN_EAST, 1);
        second.pump_mirror(&mut |_, _| false).unwrap();
        assert_eq!(
            log.borrow().frames.last(),
            Some(&(
                "first",
                // `VirtualDevice::emit` appends the SYN_REPORT itself.
                vec![(EventType::KEY.0, KeyCode::BTN_EAST.code(), 1)]
            ))
        );
    }

    #[test]
    fn a_virtual_pad_write_error_keeps_the_physical_pad_and_discards_the_virtual_one() {
        let log = Rc::new(RefCell::new(Log::default()));
        let path = Path::new("/dev/input/event1");
        let (mut only, handles) = pad("pad", &log);
        let _sync = sync_mirrors(&mut [(path, &mut only)], true, Some(path), &mut None, &|_| false);
        log.borrow_mut().write_fails = true;
        queue(&handles, KeyCode::BTN_SOUTH, 1);
        let _result = only.pump_mirror(&mut |_, _| false);
        assert!(!only.lost(), "the physical pad still works");
        assert!(only.mirror_unavailable());
        assert!(
            only.detach_virtual_pad().is_none(),
            "a possibly broken pad is not kept"
        );
    }

    #[test]
    fn a_read_error_other_than_device_gone_loses_the_pad_and_keeps_the_virtual_pad() {
        let log = Rc::new(RefCell::new(Log::default()));
        let path = Path::new("/dev/input/event1");
        let (mut only, _handles) = pad("pad", &log);
        let _sync = sync_mirrors(&mut [(path, &mut only)], true, Some(path), &mut None, &|_| false);
        log.borrow_mut().read_errno = Some(5);
        assert!(only.pump_mirror(&mut |_, _| false).is_err());
        assert!(only.lost());
        let kept = only.detach_virtual_pad();
        assert!(kept.is_some());
        assert_eq!(log.borrow().live, 1);
    }

    #[test]
    fn a_drop_with_no_mirror_and_no_held_button_is_lost_quietly() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (mut only, _handles) = pad("pad", &log);
        log.borrow_mut().gone = true;
        assert!(only.pump_mirror(&mut |_, _| panic!("nothing was held")).is_ok());
        assert!(only.detach_virtual_pad().is_none());
    }

    #[test]
    fn one_of_two_pads_dropping_leaves_the_other_and_one_virtual_pad() {
        let log = Rc::new(RefCell::new(Log::default()));
        let (first_path, second_path) = (Path::new("/dev/input/event1"), Path::new("/dev/input/event2"));
        let (mut first, _a) = pad("first", &log);
        let (mut second, handles) = pad("second", &log);
        let _sync = sync_mirrors(
            &mut [(first_path, &mut first), (second_path, &mut second)],
            true,
            Some(second_path),
            &mut None,
            &|_| false,
        );
        queue(&handles, KeyCode::BTN_SOUTH, 1);
        second.pump_mirror(&mut |_, _| false).unwrap();
        assert_eq!(log.borrow().most_live, 1);
        log.borrow_mut().read_errno = Some(19);
        assert!(second.pump_mirror(&mut |_, _| false).is_err());
        let mut spare = second.detach_virtual_pad();
        log.borrow_mut().read_errno = None;
        let _resync = sync_mirrors(
            &mut [(first_path, &mut first)],
            true,
            Some(first_path),
            &mut spare,
            &|_| false,
        );
        assert!(first.mirrored() && spare.is_none());
        let log = log.borrow();
        assert_eq!((log.created, log.live, log.most_live), (1, 1, 1));
    }

    #[test]
    fn switching_mirroring_off_keeps_the_spare_virtual_pad() {
        let log = Rc::new(RefCell::new(Log::default()));
        let mut spare = unplugged(&log);
        let path = Path::new("/dev/input/event7");
        let (mut second, _handles) = pad("second", &log);
        let _sync = sync_mirrors(&mut [(path, &mut second)], false, Some(path), &mut spare, &|_| {
            false
        });
        assert!(spare.is_none() && !second.mirrored());
        let log = log.borrow();
        assert_eq!(
            (log.created, log.live),
            (1, 1),
            "the application keeps the same virtual pad"
        );
    }

    proptest! {
        /// Law 1 of #609: a held pad has the virtual pad before it sends any event,
        /// whatever context has focus and whether or not a pad was ever active.
        #[test]
        fn a_held_pad_has_the_virtual_pad_before_any_event(
            mirrored in proptest::bool::ANY,
            active in proptest::option::of(proptest::bool::ANY),
        ) {
            let log = Rc::new(RefCell::new(Log::default()));
            let path = Path::new("/dev/input/event1");
            let stale = Path::new("/dev/input/event9");
            let (mut only, _handles) = pad("only", &log);
            let active = active.map(|current| if current { path } else { stale });
            let sync = sync_mirrors(&mut [(path, &mut only)], mirrored, active, &mut None, &|_| false);
            prop_assert!(sync.failed.is_empty());
            let log = log.borrow();
            prop_assert_eq!((log.created, log.live), (1, 1));
            prop_assert!(neutral(&log), "{:?}", shown(&log));
        }

        /// Laws 2 to 4 of #609: one virtual pad for the whole session, across focus changes,
        /// pad mode changes, drops and replugs; at rest while no passthrough context has focus.
        #[test]
        fn one_virtual_pad_for_the_session_at_rest_outside_passthrough(
            steps in proptest::collection::vec((0_u8..4, proptest::bool::ANY, -100_i32..=100), 0..32),
        ) {
            let log = Rc::new(RefCell::new(Log::default()));
            let path = Path::new("/dev/input/event1");
            let mut spare = None;
            let mut current = Some(pad("pad", &log));
            let first = current.as_mut().map(|(only, _)| {
                sync_mirrors(&mut [(path, only)], false, None, &mut spare, &|_| false)
            });
            prop_assert!(first.is_some_and(|sync| sync.failed.is_empty()));
            for (kind, flag, value) in steps {
                match (kind, current.as_mut()) {
                    (0, Some((only, _))) => {
                        let active = flag.then_some(path);
                        let _sync = sync_mirrors(&mut [(path, only)], value > 0, active, &mut spare, &|_| false);
                        if value <= 0 {
                            prop_assert!(neutral(&log.borrow()), "{:?}", shown(&log.borrow()));
                        }
                    }
                    (0, None) => {
                        let _sync = sync_mirrors::<Synthetic>(&mut [], flag, Some(path), &mut spare, &|_| false);
                    }
                    (1, Some((only, handles))) => {
                        queue(handles, KeyCode::BTN_SOUTH, i32::from(flag));
                        handles.raw.borrow_mut().extend(axis(AbsoluteAxisCode::ABS_X, value));
                        only.pump_mirror(&mut |_, _| false).unwrap();
                        if !only.mirrored() {
                            prop_assert!(neutral(&log.borrow()), "{:?}", shown(&log.borrow()));
                        }
                    }
                    (2, Some((only, _))) => {
                        log.borrow_mut().gone = true;
                        let _lost = only.pump_mirror(&mut |_, _| false);
                        if let Some(kept) = only.detach_virtual_pad() {
                            spare = Some(kept);
                        }
                        log.borrow_mut().gone = false;
                        current = None;
                        prop_assert!(neutral(&log.borrow()), "{:?}", shown(&log.borrow()));
                    }
                    (3, None) => current = Some(pad("pad", &log)),
                    _ => {}
                }
                prop_assert_eq!(log.borrow().live, 1, "the virtual pad never goes away");
            }
            let log = log.borrow();
            prop_assert_eq!(log.created, 1, "nothing recreates the virtual pad");
            prop_assert_eq!(log.most_live, 1, "never two at once");
        }
    }

    #[test]
    fn a_refused_virtual_pad_outside_passthrough_is_tried_once_and_keeps_the_grab() {
        let log = Rc::new(RefCell::new(Log {
            refuse: true,
            ..Log::default()
        }));
        let path = Path::new("/dev/input/event1");
        let (mut only, _handles) = pad("only", &log);
        for round in 0..100 {
            let sync = sync_mirrors(&mut [(path, &mut only)], round % 2 == 1, None, &mut None, &|_| {
                false
            });
            assert!(
                sync.failed.is_empty(),
                "no passthrough is forced outside a passthrough context"
            );
        }
        assert!(only.mirror_unavailable());
        assert_eq!(log.borrow().created, 1, "a refused virtual pad is never retried");
    }

    proptest! {
        #[test]
        fn unplugging_leaves_nothing_held(
            series in proptest::collection::vec((0_usize..4, -100_i32..=100), 0..24),
            parked in proptest::bool::ANY,
        ) {
            let codes = [KeyCode::BTN_SOUTH, KeyCode::BTN_EAST, KeyCode::BTN_TL];
            let log = Rc::new(RefCell::new(Log::default()));
            let path = Path::new("/dev/input/event1");
            let (mut only, handles) = pad("only", &log);
            let _started = sync_mirrors(&mut [(path, &mut only)], true, Some(path), &mut None, &|_| false);
            for (input, value) in series {
                let events = codes
                    .get(input)
                    .map_or_else(|| axis(AbsoluteAxisCode::ABS_X, value), |code| press(*code, i32::from(value > 0)));
                handles.raw.borrow_mut().extend(events);
            }
            only.pump_mirror(&mut |_, _| false).unwrap();
            if parked {
                let _left = sync_mirrors(&mut [(path, &mut only)], false, Some(path), &mut None, &|_| false);
            }
            prop_assert!(only.detach_virtual_pad().is_some());
            let log = log.borrow();
            let state = shown(&log);
            prop_assert!(state.values().all(|value| *value == 0), "{state:?}");
            prop_assert_eq!(log.created, 1);
        }
    }
    fn shown_axes(log: &Rc<RefCell<Log>>) -> Vec<(u16, i32)> {
        log.borrow()
            .frames
            .iter()
            .flat_map(|(_, frame)| frame.iter())
            .filter(|(kind, _, _)| *kind == EventType::ABSOLUTE.0)
            .map(|(_, code, value)| (*code, *value))
            .collect()
    }

    fn assert_axis_travel(
        pad: &mut EvdevPad<Synthetic>,
        handles: &Handles,
        log: &Rc<RefCell<Log>>,
        axes: [AbsoluteAxisCode; 4],
    ) {
        use AbsoluteAxisCode as Axis;
        for (source, target, values) in [
            (axes[0], Axis::ABS_RX, [(0, -32768), (65535, 32767), (32767, 0)]),
            (axes[1], Axis::ABS_RY, [(0, -32768), (65535, 32767), (32767, 0)]),
            (axes[2], Axis::ABS_Z, [(0, 0), (1023, 255), (0, 0)]),
            (axes[3], Axis::ABS_RZ, [(10, 0), (2056, 255), (10, 0)]),
        ] {
            for (value, expected) in values {
                log.borrow_mut().frames.clear();
                handles.raw.borrow_mut().extend([
                    InputEvent::new(EventType::ABSOLUTE.0, source.0, value),
                    InputEvent::new(EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0),
                ]);
                pad.pump_mirror(&mut |_, _| false).unwrap();
                assert_eq!(shown_axes(log), [(target.0, expected)]);
            }
        }
    }

    fn assert_face_mapping(
        pad: &mut EvdevPad<Synthetic>,
        handles: &Handles,
        log: &Rc<RefCell<Log>>,
        brake_gas: bool,
    ) {
        log.borrow_mut().frames.clear();
        queue(handles, KeyCode::BTN_NORTH, 1);
        queue(handles, KeyCode::BTN_NORTH, 0);
        pad.pump_mirror(&mut |_, _| false).unwrap();
        let target = if brake_gas {
            KeyCode::BTN_NORTH
        } else {
            KeyCode::BTN_WEST
        };
        let keys: Vec<_> = log
            .borrow()
            .frames
            .iter()
            .flat_map(|(_, frame)| frame.iter())
            .filter(|(kind, _, _)| *kind == EventType::KEY.0)
            .copied()
            .collect();
        assert_eq!(
            keys,
            [(EventType::KEY.0, target.0, 1), (EventType::KEY.0, target.0, 0)]
        );
    }

    #[test]
    fn both_layouts_keep_sticks_and_triggers_separate_and_neutral() {
        use AbsoluteAxisCode as Axis;
        let log = Rc::new(RefCell::new(Log {
            calibrated: true,
            ..Log::default()
        }));
        let mut kept = None;
        for brake_gas in [true, false, true] {
            log.borrow_mut().brake_gas = brake_gas;
            log.borrow_mut().frames.clear();
            let (mut pad, handles) = pad("source", &log);
            let axes = if brake_gas {
                [Axis::ABS_Z, Axis::ABS_RZ, Axis::ABS_BRAKE, Axis::ABS_GAS]
            } else {
                [Axis::ABS_RX, Axis::ABS_RY, Axis::ABS_Z, Axis::ABS_RZ]
            };
            let neutral = [
                (Axis::ABS_X.0, 0),
                (Axis::ABS_Y.0, 0),
                (Axis::ABS_Z.0, 0),
                (Axis::ABS_RX.0, 0),
                (Axis::ABS_RY.0, 0),
                (Axis::ABS_RZ.0, 0),
            ];
            let shown = || shown_axes(&log);
            if let Some(virtual_pad) = kept.take() {
                pad.adopt_virtual_pad(virtual_pad);
                assert!(!pad.park_virtual_pad().unwrap());
                assert_eq!(shown(), []);
            } else {
                assert!(pad.park_virtual_pad().unwrap());
                assert_eq!(shown(), neutral);
            }
            log.borrow_mut().frames.clear();
            assert!(pad.set_mirror(true, &|_| false).unwrap());
            assert_eq!(shown(), []);
            assert_axis_travel(&mut pad, &handles, &log, axes);
            assert_face_mapping(&mut pad, &handles, &log, brake_gas);
            log.borrow_mut().frames.clear();
            assert!(!pad.set_mirror(false, &|_| false).unwrap());
            assert_eq!(shown(), neutral);
            kept = pad.detach_virtual_pad();
            assert!(kept.is_some());
            assert_eq!(log.borrow().created, 1);
            assert_eq!(log.borrow().live, 1);
        }
    }
}
