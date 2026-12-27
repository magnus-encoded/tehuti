#![cfg(test)]

use core::time::Duration;
use tehuti_core::launcher::{Destination, Launcher, Safety};

fn app(name: &str, keyword: Option<&str>) -> Destination {
    Destination {
        name: name.into(),
        extra_names: Vec::new(),
        keywords: keyword.map(str::to_owned).into_iter().collect(),
        route: name.into(),
        open: false,
        focused: false,
        safety: Safety::Launch,
        settings: false,
    }
}

fn opens(query: &str, apps: Vec<Destination>) -> Option<usize> {
    Launcher::new(query, apps, Some(1000)).tick(Duration::from_secs(5))
}

fn names(launcher: &Launcher) -> Vec<String> {
    launcher
        .list()
        .candidates()
        .iter()
        .map(|row| row.candidate.name.clone())
        .collect()
}

#[test]
fn a_spoken_name_ranks_above_the_same_keyword() {
    let library = app("Library", None);
    let games = app("Games", Some("library"));
    for apps in [vec![library.clone(), games.clone()], vec![games, library]] {
        assert_eq!(names(&Launcher::new("library", apps, None)), ["Library", "Games"]);
    }
}

#[test]
fn a_spoken_name_opens_although_another_app_has_it_as_a_keyword() {
    let apps = vec![app("Games", Some("library")), app("Library", None)];
    assert_eq!(opens("library", apps), Some(1));
}

#[test]
fn a_keyword_still_opens_the_only_app_that_has_it() {
    let apps = vec![app("Games", Some("library")), app("ChatGPT", Some("codex"))];
    assert_eq!(opens("codex", apps), Some(1));
}

#[test]
fn two_apps_with_the_same_spoken_name_still_ask() {
    assert_eq!(
        opens("library", vec![app("Library", None), app("Library", None)]),
        None
    );
    let keywords = vec![app("Games", Some("library")), app("Books", Some("library"))];
    assert_eq!(opens("library", keywords), None);
}

#[test]
fn an_open_window_does_not_lift_a_keyword_above_a_name() {
    let games = Destination {
        open: true,
        focused: true,
        ..app("Games", Some("library"))
    };
    let apps = vec![games, app("Library", None)];
    assert_eq!(
        names(&Launcher::new("library", apps.clone(), None)),
        ["Library", "Games"]
    );
    assert_eq!(opens("library", apps), Some(1));
}
