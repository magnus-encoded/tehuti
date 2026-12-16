use super::*;
use proptest::prelude::*;

fn entries(count: usize) -> Vec<Entry> {
    (0..count)
        .map(|index| Entry::new(format!("entry {index}")))
        .collect()
}

fn open(count: usize) -> Open {
    Open::new(Choice::new("Pick", entries(count)))
}

fn shown(open: &Open, family: PadFamily) -> Vec<(ButtonName, Option<usize>)> {
    open.slots(family)
        .into_iter()
        .map(|(slot, entry)| (slot.button(), entry))
        .collect()
}

#[test]
fn up_to_four_fixed_entries_use_the_diamond() {
    for count in 1..=4 {
        assert_eq!(open(count).layout(), Layout::Diamond, "{count} entries");
    }
}

#[test]
fn five_to_eight_fixed_entries_use_the_double_diamond() {
    for count in 5..=8 {
        assert_eq!(open(count).layout(), Layout::DoubleDiamond, "{count} entries");
    }
}

#[test]
fn more_than_eight_fixed_entries_use_the_list() {
    assert_eq!(
        open(9).layout(),
        Layout::List,
        "nine entries overflow both diamonds"
    );
}

#[test]
fn named_sets_use_the_list_even_when_small() {
    let choice = Choice::new("Output", entries(2)).named();
    assert_eq!(choice.layout(), Layout::List, "outputs are a named set");
}

#[test]
fn a_hint_that_fits_wins_and_one_that_does_not_is_ignored() {
    let fits = Choice::new("Pick", entries(3)).with_layout(Layout::List);
    assert_eq!(fits.layout(), Layout::List, "a list holds three entries");
    let overflows = Choice::new("Pick", entries(6)).with_layout(Layout::Diamond);
    assert_eq!(
        overflows.layout(),
        Layout::DoubleDiamond,
        "a diamond cannot hold six entries"
    );
}

#[test]
fn a_diamond_fills_south_east_west_north_and_dims_the_rest() {
    assert_eq!(
        shown(&open(2), PadFamily::Letters),
        vec![
            (ButtonName::South, Some(0)),
            (ButtonName::East, Some(1)),
            (ButtonName::West, None),
            (ButtonName::North, None),
        ],
        "the most likely entry sits on South"
    );
}

#[test]
fn a_double_diamond_fills_the_face_buttons_before_the_dpad() {
    assert_eq!(
        shown(&open(6), PadFamily::Letters),
        vec![
            (ButtonName::South, Some(0)),
            (ButtonName::East, Some(1)),
            (ButtonName::West, Some(2)),
            (ButtonName::North, Some(3)),
            (ButtonName::DpadDown, Some(4)),
            (ButtonName::DpadRight, Some(5)),
            (ButtonName::DpadLeft, None),
            (ButtonName::DpadUp, None),
        ],
        "d-pad slots fill after all four face buttons"
    );
}

#[test]
fn yes_no_is_a_two_slot_diamond_with_yes_on_south_and_no_on_east() {
    let open = Open::new(Choice::yes_no(
        "Delete?",
        Entry::new("Delete"),
        Entry::new("Keep"),
    ));
    assert_eq!(open.layout(), Layout::Diamond, "a confirmation is a diamond");
    assert_eq!(
        shown(&open, PadFamily::Letters),
        vec![
            (ButtonName::South, Some(0)),
            (ButtonName::East, Some(1)),
            (ButtonName::West, None),
            (ButtonName::North, None),
        ],
        "yes on A, no on B, the rest empty"
    );
}

#[test]
fn yes_no_follows_the_pad_family_confirm_and_back_buttons() {
    let open = Open::new(Choice::yes_no("Delete?", Entry::new("Yes"), Entry::new("No")));
    let family = PadFamily::Nintendo;
    let yes = open
        .slots(family)
        .into_iter()
        .find(|(_, entry)| *entry == Some(0))
        .map(|(slot, _)| slot.button());
    assert_eq!(yes, Some(family.button(Role::Confirm)), "yes sits on confirm");
}

#[test]
fn yes_no_answers_yes_on_confirm_and_no_on_back() {
    for (role, answer) in [(Role::Confirm, 0), (Role::Back, 1)] {
        for family in [PadFamily::Letters, PadFamily::Nintendo] {
            let mut open = Open::new(Choice::yes_no("Quit?", Entry::new("Quit"), Entry::new("Stay")));
            open.press(family.button(role), family);
            assert_eq!(open.outcome(), Outcome::Picked(answer), "{role:?} on {family:?}");
        }
    }
}

#[test]
fn pressing_a_filled_slot_picks_its_entry() {
    let mut open = open(6);
    open.press(ButtonName::DpadRight, PadFamily::Letters);
    assert_eq!(open.outcome(), Outcome::Picked(5), "DpadRight is the sixth slot");
}

#[test]
fn pressing_an_empty_slot_leaves_the_choice_open() {
    let mut open = open(2);
    open.press(ButtonName::North, PadFamily::Letters);
    assert_eq!(
        open.outcome(),
        Outcome::Pending,
        "North is empty with two entries"
    );
}

#[test]
fn back_cancels_a_diamond_when_its_slot_is_empty() {
    let mut open = open(1);
    open.press(ButtonName::East, PadFamily::Letters);
    assert_eq!(
        open.outcome(),
        Outcome::Cancelled,
        "East is back and holds nothing"
    );
}

#[test]
fn view_cancels_a_full_diamond() {
    let mut open = open(4);
    open.press(ButtonName::Select, PadFamily::Letters);
    assert_eq!(
        open.outcome(),
        Outcome::Cancelled,
        "every face button holds an entry"
    );
}

#[test]
fn a_diamond_ignores_the_dpad() {
    let mut open = open(4);
    open.press(ButtonName::DpadDown, PadFamily::Letters);
    assert_eq!(
        open.outcome(),
        Outcome::Pending,
        "the d-pad belongs to the double diamond"
    );
}

#[test]
fn a_list_steps_with_the_dpad_and_picks_with_confirm() {
    let mut open = Open::new(Choice::new("App", entries(12)).named());
    for _ in 0..3 {
        open.press(ButtonName::DpadDown, PadFamily::Letters);
    }
    open.press(ButtonName::DpadUp, PadFamily::Letters);
    open.press(ButtonName::South, PadFamily::Letters);
    assert_eq!(open.outcome(), Outcome::Picked(2), "three down, one up");
}

#[test]
fn a_list_cancels_on_back() {
    let mut open = Open::new(Choice::new("App", entries(3)).named());
    open.press(ButtonName::East, PadFamily::Letters);
    assert_eq!(open.outcome(), Outcome::Cancelled, "B is back");
}

#[test]
fn an_empty_list_cannot_be_picked() {
    let mut open = Open::new(Choice::new("App", Vec::new()).named());
    open.press(ButtonName::South, PadFamily::Letters);
    assert_eq!(open.outcome(), Outcome::Pending, "nothing to pick");
}

#[test]
fn the_right_stick_scrolls_a_list_faster_the_deeper_it_is_pushed() {
    let second = Duration::from_secs(1);
    let mut gentle = Open::new(Choice::new("App", entries(100)).named());
    gentle.right_stick(400, second);
    let mut deep = Open::new(Choice::new("App", entries(100)).named());
    deep.right_stick(1000, second);
    let gentle_rows = gentle.selected().unwrap_or_default();
    let deep_rows = deep.selected().unwrap_or_default();
    assert!(
        gentle_rows > 1,
        "a gentle push still scrolls, moved {gentle_rows}"
    );
    assert!(
        deep_rows > gentle_rows,
        "deep {deep_rows} beats gentle {gentle_rows}"
    );
}

#[test]
fn the_right_stick_inside_the_deadzone_does_not_scroll() {
    let mut open = Open::new(Choice::new("App", entries(20)).named());
    open.right_stick(200, Duration::from_secs(5));
    assert_eq!(open.selected(), Some(0), "a resting stick stays put");
}

#[test]
fn the_right_stick_up_scrolls_back() {
    let mut open = Open::new(Choice::new("App", entries(50)).named());
    open.right_stick(1000, Duration::from_secs(1));
    let down = open.selected().unwrap_or_default();
    open.right_stick(-1000, Duration::from_millis(500));
    let after_up = open.selected().unwrap_or_default();
    assert!(after_up < down, "up from {down} reached {after_up}");
}

#[test]
fn many_small_stick_samples_still_scroll() {
    let mut open = Open::new(Choice::new("App", entries(50)).named());
    for _ in 0..60 {
        open.right_stick(1000, Duration::from_millis(16));
    }
    assert!(
        open.selected().unwrap_or_default() > 10,
        "a second of frames at full push scrolls far"
    );
}

#[test]
fn an_until_answered_choice_never_expires() {
    let mut open = open(2);
    open.opener_released();
    open.tick(Duration::from_secs(5000));
    assert_eq!(open.outcome(), Outcome::Pending, "it waits for an answer");
}

#[test]
fn a_release_window_choice_waits_while_its_opener_is_held() {
    let window = Duration::from_millis(500);
    let mut open = Open::new(Choice::new("Guide", entries(4)).with_timing(Timing::AfterRelease(window)));
    open.tick(Duration::from_secs(10));
    assert_eq!(open.outcome(), Outcome::Pending, "the opener is still held");
}

#[test]
fn a_release_window_choice_accepts_input_inside_the_window() {
    let window = Duration::from_millis(500);
    let mut open = Open::new(Choice::new("Guide", entries(4)).with_timing(Timing::AfterRelease(window)));
    open.opener_released();
    open.tick(Duration::from_millis(499));
    open.press(ButtonName::West, PadFamily::Letters);
    assert_eq!(open.outcome(), Outcome::Picked(2), "West inside the window");
}

#[test]
fn a_release_window_choice_expires_when_the_window_ends() {
    let window = Duration::from_millis(500);
    let mut open = Open::new(Choice::new("Guide", entries(4)).with_timing(Timing::AfterRelease(window)));
    open.opener_released();
    open.tick(Duration::from_millis(300));
    open.tick(Duration::from_millis(200));
    open.press(ButtonName::West, PadFamily::Letters);
    assert_eq!(open.outcome(), Outcome::Expired, "the window closed first");
}

#[test]
fn cancel_closes_an_open_choice_and_keeps_an_answer() {
    let mut pending = open(2);
    pending.cancel();
    assert_eq!(pending.outcome(), Outcome::Cancelled, "open choice cancels");
    let mut answered = open(2);
    answered.press(ButtonName::South, PadFamily::Letters);
    answered.cancel();
    assert_eq!(answered.outcome(), Outcome::Picked(0), "the answer stands");
}

fn button() -> impl Strategy<Value = ButtonName> {
    prop_oneof![
        Just(ButtonName::South),
        Just(ButtonName::East),
        Just(ButtonName::West),
        Just(ButtonName::North),
        Just(ButtonName::DpadUp),
        Just(ButtonName::DpadDown),
        Just(ButtonName::DpadLeft),
        Just(ButtonName::DpadRight),
        Just(ButtonName::Select),
        Just(ButtonName::Start),
        Just(ButtonName::LeftBumper),
    ]
}

fn family() -> impl Strategy<Value = PadFamily> {
    prop_oneof![
        Just(PadFamily::Letters),
        Just(PadFamily::Symbols),
        Just(PadFamily::Nintendo),
    ]
}

proptest! {
    #[test]
    fn a_pick_always_names_an_existing_entry(
        count in 0_usize..20,
        named in any::<bool>(),
        presses in prop::collection::vec(button(), 0..30),
        sticks in prop::collection::vec((any::<i16>(), 0_u64..200), 0..10),
        family in family(),
    ) {
        let choice = Choice::new("Pick", entries(count));
        let mut open = Open::new(if named { choice.named() } else { choice });
        for (y, millis) in sticks {
            open.right_stick(y.clamp(-1000, 1000), Duration::from_millis(millis));
        }
        for press in presses {
            open.press(press, family);
            if let Outcome::Picked(index) = open.outcome() {
                prop_assert!(index < count, "picked {} of {}", index, count);
            }
        }
        let visible = open.visible();
        prop_assert!(visible.end <= count, "visible {:?} of {}", visible, count);
        if let Some(selected) = open.selected() {
            prop_assert!(visible.contains(&selected), "{} off screen in {:?}", selected, visible);
        }
    }

    #[test]
    fn every_entry_of_a_diamond_sits_on_exactly_one_slot(count in 0_usize..=8, family in family()) {
        let open = open(count);
        let mut placed: Vec<usize> = open.slots(family).into_iter().filter_map(|(_, entry)| entry).collect();
        placed.sort_unstable();
        prop_assert_eq!(placed, (0..count).collect::<Vec<_>>(), "each entry once");
    }

    #[test]
    fn an_answered_choice_ignores_later_input(
        presses in prop::collection::vec(button(), 1..20),
        family in family(),
    ) {
        let mut open = open(3);
        open.press(ButtonName::South, family);
        let answer = open.outcome();
        for press in presses {
            open.press(press, family);
        }
        open.opener_released();
        open.tick(Duration::from_secs(45));
        prop_assert_eq!(open.outcome(), answer, "the first answer stands");
    }
}

#[test]
fn placed_entries_keep_their_slots_and_leave_the_rest_empty() {
    let open = Open::new(Choice::placed(
        "Guide",
        vec![
            (Slot::North, Entry::new("Close")),
            (Slot::West, Entry::new("Keyboard")),
        ],
    ));
    assert_eq!(open.layout(), Layout::Diamond, "face slots only");
    assert_eq!(
        shown(&open, PadFamily::Letters),
        vec![
            (ButtonName::South, None),
            (ButtonName::East, None),
            (ButtonName::West, Some(1)),
            (ButtonName::North, Some(0)),
        ],
        "each entry on the slot its caller named"
    );
}

#[test]
fn a_placed_dpad_entry_makes_a_double_diamond() {
    let mut open = Open::new(Choice::placed(
        "Guide",
        vec![(Slot::DpadLeft, Entry::new("Back"))],
    ));
    assert_eq!(
        open.layout(),
        Layout::DoubleDiamond,
        "the d-pad needs the double diamond"
    );
    open.press(ButtonName::DpadLeft, PadFamily::Letters);
    assert_eq!(
        open.outcome(),
        Outcome::Picked(0),
        "DpadLeft holds the only entry"
    );
}

#[test]
fn a_slot_placed_twice_keeps_its_first_entry() {
    let choice = Choice::placed(
        "Guide",
        vec![
            (Slot::South, Entry::new("first")),
            (Slot::South, Entry::new("second")),
        ],
    );
    assert_eq!(choice.entries(), [Entry::new("first")], "the second is dropped");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The confidence rule cases stay in one table."
)]
fn ranked_probabilities_choose_run_confirmation_or_an_offer() {
    use ConfidenceDecision::{Confirm, Offer, Run};
    use Layout::{Diamond, DoubleDiamond, List};

    let cases: &[(&str, &[f64], bool, ConfidenceDecision)] = &[
        ("clear winner", &[0.9, 0.1], false, Run(0)),
        ("run thresholds", &[0.8, 0.3], false, Run(0)),
        (
            "below run threshold",
            &[0.799, 0.1],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "below margin",
            &[0.8, 0.301],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "near tie",
            &[0.51, 0.49],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "destructive winner",
            &[0.9, 0.1],
            true,
            Confirm {
                index: 0,
                kind: Kind::Confirm,
            },
        ),
        (
            "destructive tie",
            &[0.51, 0.49],
            true,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "long flat tail",
            &[0.5, 0.3, 0.04, 0.04, 0.04, 0.04, 0.04],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "all below cutoff",
            &[0.04, 0.03, 0.02],
            false,
            Offer {
                kept: 0..0,
                layout: Diamond,
            },
        ),
        (
            "empty",
            &[],
            false,
            Offer {
                kept: 0..0,
                layout: Diamond,
            },
        ),
        ("single winner", &[1.0], false, Run(0)),
        (
            "single uncertain",
            &[0.6],
            false,
            Offer {
                kept: 0..1,
                layout: Diamond,
            },
        ),
        (
            "cutoff inclusive",
            &[0.5, 0.05],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "target reached",
            &[0.5, 0.45, 0.05],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "target crossed",
            &[0.5, 0.46, 0.05],
            false,
            Offer {
                kept: 0..2,
                layout: Diamond,
            },
        ),
        (
            "four kept",
            &[0.25; 4],
            false,
            Offer {
                kept: 0..4,
                layout: Diamond,
            },
        ),
        (
            "five kept",
            &[0.2; 5],
            false,
            Offer {
                kept: 0..5,
                layout: DoubleDiamond,
            },
        ),
        (
            "eight kept",
            &[0.125; 8],
            false,
            Offer {
                kept: 0..8,
                layout: DoubleDiamond,
            },
        ),
        (
            "nine kept",
            &[0.11; 9],
            false,
            Offer {
                kept: 0..9,
                layout: List,
            },
        ),
    ];
    for (name, probabilities, destructive, expected) in cases {
        assert_eq!(
            confidence_decision(probabilities, *destructive),
            *expected,
            "{name}"
        );
    }
}
