#![cfg(test)]

use smithay::{input::keyboard::Keycode, reexports::wayland_server::Display};
use tehuti::{choice_list::raster, destinations::Paths, state::Compositor};
use tehuti_core::{choice_list::List, pad::PadFamily};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

fn session() -> (Display<Compositor>, Compositor, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let display = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    compositor.configure_destinations(Paths {
        config: root.path().into(),
        projects: root.path().join("projects"),
        data: Vec::new(),
    });
    (display, compositor, root)
}

fn empty_launcher(compositor: &Compositor) -> &List {
    let list = compositor
        .choice_list()
        .filter(|list| list.is_open())
        .expect("open launcher");
    assert!(
        list.candidates().is_empty(),
        "unexpected matches for {}",
        list.slots().heard
    );
    list
}

#[test]
fn launcher_shows_its_verb_query_and_scope() {
    let (_display, mut compositor, _root) = session();
    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: String::new(),
    });
    for state in [ButtonState::Pressed, ButtonState::Released] {
        compositor.handle(&Event::Button {
            name: ButtonName::Guide,
            state,
        });
    }
    compositor.say(Text::new("open browser".into()).unwrap());
    let slots = compositor.choice_list().unwrap().slots();
    assert_eq!(slots.title, "Open browser");
    assert_eq!(slots.scopes, ["Columns · editor"]);
}

#[test]
fn an_unmatched_open_names_what_was_heard() {
    let (_display, mut compositor, _root) = session();
    compositor.say(Text::new("open firefox".into()).unwrap());
    assert_eq!(empty_launcher(&compositor).footer(), "No app called firefox");
}

#[test]
fn unmatched_projects_and_creations_name_the_kind_searched() {
    for (phrase, message) in [
        ("work on orchid", "No project called orchid"),
        ("new sketch", "No way to create sketch"),
        ("new", "Nothing to create"),
    ] {
        let (_display, mut compositor, _root) = session();
        compositor.say(Text::new(phrase.into()).unwrap());
        assert_eq!(empty_launcher(&compositor).footer(), message, "{phrase}");
    }
}

#[test]
fn an_unmatched_typed_search_names_the_text() {
    const META: u32 = 125;
    const SPACE: u32 = 57;
    const FIREFOX: [u32; 7] = [33, 23, 19, 18, 33, 24, 45];
    let (_display, mut compositor, _root) = session();
    let mut key = |code: u32, pressed| compositor.host_key(Keycode::new(code.saturating_add(8)), pressed);
    key(META, true);
    key(SPACE, true);
    key(SPACE, false);
    key(META, false);
    for code in FIREFOX {
        key(code, true);
        key(code, false);
    }
    assert_eq!(empty_launcher(&compositor).footer(), "No app called firefox");
}

#[test]
fn a_long_unmatched_name_stays_inside_the_launcher() {
    let (_display, mut compositor, _root) = session();
    let name = "m".repeat(80);
    compositor.say(Text::new(format!("open {name}")).unwrap());
    let list = empty_launcher(&compositor);
    assert_eq!(list.slots().heard, name);
    let render = |view: &List| raster(view, PadFamily::Letters, (1280, 720)).unwrap();
    let pixels = render(list);
    let mut reference = list.clone();
    reference.decorate(format!("No app called {}…", "m".repeat(18)), 0);
    assert!(
        pixels == render(&reference),
        "the last visible character must be a complete ellipsis"
    );

    reference.decorate(" ".into(), 0);
    let blank = render(&reference);
    let mut ink = false;
    for (index, (actual, background)) in pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(blank.as_chunks::<4>().0)
        .enumerate()
    {
        if actual != background {
            let (x, y) = (index % 1280, index / 1280);
            assert!(
                (352..928).contains(&x) && (218..249).contains(&y),
                "footer outside its inset at {x},{y}"
            );
            ink = true;
        }
    }
    assert!(ink, "the footer must be visible");
}
