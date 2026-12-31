#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
//! The launcher table follows edits to the applications directories.

#![cfg(test)]

use smithay::reexports::wayland_server::Display;
use std::{env, fs, path::Path, process::Command};
use tehuti::{desktop, destinations::Paths, state::Compositor};
use tehuti_protocol::{Event, Text};

const USER_FLATPAK: &str = "data/flatpak/exports/share";
const SYSTEM_FLATPAK: &str = "var/lib/flatpak/exports/share";
const SNAP: &str = "var/lib/snapd/desktop";
const PACKAGES: [(&str, &str); 3] = [
    (USER_FLATPAK, "Clover"),
    (SYSTEM_FLATPAK, "Dahlia"),
    (SNAP, "Fern"),
];

fn isolated(settings: &[Option<&str>], check: impl FnOnce(&Path)) {
    if let Some(root) = env::var_os("TEHUTI_TEST_DATA_ROOT") {
        check(Path::new(&root));
        return;
    }
    for setting in settings {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut command = Command::new(env::current_exe().unwrap());
        if let Some(dirs) = setting {
            let paths = dirs.split(':').map(|dir| root.join(dir));
            let _configured = command.env("XDG_DATA_DIRS", env::join_paths(paths).unwrap());
        } else {
            let _unset = command.env_remove("XDG_DATA_DIRS");
        }
        let result = command
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("TEHUTI_TEST_DATA_ROOT", root)
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success() && output.contains("1 passed"), "{output}");
    }
}

fn entry(data: &Path, entry_id: &str, name: &str) {
    let apps = data.join("applications");
    fs::create_dir_all(&apps).unwrap();
    fs::write(
        apps.join(format!("{entry_id}.desktop")),
        format!("[Desktop Entry]\nType=Application\nName={name}\nKeywords=botanical;\nExec=example\n"),
    )
    .unwrap();
}

fn launcher_rows() -> Vec<String> {
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    compositor.configure_destinations(Paths::default());
    compositor.handle(&Event::Speech {
        text: Text::new("open botanical".into()).unwrap(),
    });
    let mut rows: Vec<_> = compositor
        .choice_list()
        .unwrap()
        .candidates()
        .iter()
        .map(|row| row.candidate.name.clone())
        .collect();
    rows.sort();
    rows
}

fn check_every_folder(root: &Path) {
    entry(&root.join("data"), "aster", "Aster");
    let system = if env::var_os("XDG_DATA_DIRS").is_some() {
        "system"
    } else {
        "usr/share"
    };
    entry(&root.join(system), "birch", "Birch");
    for (folder, name) in PACKAGES {
        entry(&root.join(folder), name, name);
    }
    assert_eq!(launcher_rows(), ["Aster", "Birch", "Clover", "Dahlia", "Fern"]);
}

#[test]
fn an_application_is_found_in_every_package_folder() {
    isolated(
        &[Some("system:system:data:var/lib/flatpak/exports/share")],
        |root| {
            check_every_folder(root);
            assert_eq!(
                Paths::default().data,
                ["data", "system", SYSTEM_FLATPAK, USER_FLATPAK, SNAP].map(|dir| root.join(dir))
            );
        },
    );
}

#[test]
fn package_folders_are_searched_without_a_data_dirs_variable() {
    isolated(&[None, Some("system")], |root| {
        check_every_folder(root);
        if env::var_os("XDG_DATA_DIRS").is_none() {
            assert_eq!(
                Paths::default().data,
                [
                    "data",
                    "usr/local/share",
                    "usr/share",
                    USER_FLATPAK,
                    SYSTEM_FLATPAK,
                    SNAP
                ]
                .map(|dir| root.join(dir))
            );
        }
    });
}

#[test]
fn an_application_in_two_folders_is_listed_once() {
    isolated(&[Some("system")], |root| {
        entry(&root.join(USER_FLATPAK), "garden", "Aster");
        entry(&root.join(SNAP), "garden", "Fern");
        assert_eq!(launcher_rows(), ["Aster"]);
        assert_eq!(desktop::installed_entries(), ["garden.desktop"]);
        assert_eq!(tehuti::speech_vocabulary::load(&[]), ["Aster"]);
    });
}

#[test]
fn speech_vocabulary_knows_package_applications() {
    isolated(&[Some("system")], |root| {
        for (folder, name) in PACKAGES {
            entry(&root.join(folder), name, name);
        }
        assert_eq!(tehuti::speech_vocabulary::load(&[]), ["Clover", "Dahlia", "Fern"]);
    });
}

#[test]
fn package_artwork_and_launch_commands_use_the_application_folders() {
    isolated(&[Some("system")], |root| {
        let snap = root.join(SNAP);
        let icons = snap.join("icons");
        let wallpapers = snap.join("tehuti/wallpapers");
        fs::create_dir_all(&icons).unwrap();
        fs::create_dir_all(&wallpapers).unwrap();
        let icon = icons.join("fern.png");
        let image = image::RgbaImage::new(2, 2);
        image.save(&icon).unwrap();
        image.save(wallpapers.join("apteribis.png")).unwrap();
        assert_eq!(tehuti::desktop_hints::resolve_icon("fern"), Some(icon));
        assert_eq!(tehuti::wallpaper::Collection::from_env().names(), ["apteribis"]);
        let command = desktop::launch_for("fern.desktop", "test".as_ref())
            .unwrap()
            .command();
        let dirs = command
            .get_envs()
            .find(|(key, _)| *key == "XDG_DATA_DIRS")
            .unwrap()
            .1
            .unwrap();
        assert_eq!(env::split_paths(dirs).collect::<Vec<_>>(), Paths::default().data);
    });
}

mod applications_watch {
    use core::time::Duration;
    use smithay::reexports::{calloop, wayland_server::Display};
    use std::time::Instant;
    use tehuti::{
        applications_watch::{self, ApplicationsWatch},
        contexts::DEBOUNCE,
        destinations::Paths,
        state::Compositor,
    };

    struct Looped {
        watch: Option<ApplicationsWatch>,
    }

    fn names(compositor: &Compositor) -> Vec<String> {
        compositor
            .destinations()
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    fn changed_within(
        event_loop: &mut calloop::EventLoop<'static, Looped>,
        looped: &mut Looped,
        limit: Duration,
    ) -> bool {
        let start = Instant::now();
        let far = || Instant::now().checked_add(DEBOUNCE).unwrap();
        while start.elapsed() < limit {
            event_loop.dispatch(Duration::from_millis(20), looped).unwrap();
            if looped.watch.as_mut().unwrap().poll(far()) {
                return true;
            }
        }
        false
    }

    #[test]
    fn each_package_folder_reports_new_applications() {
        super::isolated(&[Some("system")], |root| {
            for (folder, _) in super::PACKAGES {
                std::fs::create_dir_all(root.join(folder).join("applications")).unwrap();
            }
            let display = Display::<Compositor>::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            compositor.configure_destinations(Paths::default());
            let mut event_loop = calloop::EventLoop::try_new().unwrap();
            let watch = ApplicationsWatch::insert(
                &event_loop.handle(),
                &compositor.destination_paths().data,
                |looped: &mut Looped| looped.watch.as_mut(),
            )
            .unwrap();
            let mut looped = Looped { watch: Some(watch) };
            for (folder, name) in super::PACKAGES {
                super::entry(&root.join(folder), name, name);
                assert!(
                    changed_within(&mut event_loop, &mut looped, Duration::from_secs(5)),
                    "{folder}"
                );
                compositor.refresh_destinations();
                assert!(names(&compositor).iter().any(|found| found == name), "{name}");
                assert!(
                    compositor
                        .destinations()
                        .app_names()
                        .contains(&(name.into(), name.into())),
                    "{name}"
                );
            }
        });
    }

    #[test]
    fn only_desktop_files_and_directories_count_as_changes() {
        assert!(applications_watch::relevant(
            Some(b"reader.desktop"),
            false,
            false
        ));
        assert!(applications_watch::relevant(Some(b"vendor"), true, false));
        assert!(applications_watch::relevant(None, false, true));
        assert!(!applications_watch::relevant(
            Some(b"mimeinfo.cache"),
            false,
            false
        ));
        assert!(!applications_watch::relevant(None, false, false));
    }

    #[test]
    fn a_desktop_file_added_after_start_ranks_without_another_trigger() {
        let root = tempfile::tempdir().unwrap();
        let applications = root.path().join("data/applications");
        std::fs::create_dir_all(applications.join("vendor")).unwrap();
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.configure_destinations(Paths {
            config: root.path().join("config"),
            projects: root.path().join("projects"),
            data: vec![root.path().join("data"), root.path().join("missing")],
        });
        assert!(!names(&compositor).contains(&"Reader".into()));
        let mut event_loop: calloop::EventLoop<'static, Looped> = calloop::EventLoop::try_new().unwrap();
        let watch = ApplicationsWatch::insert(
            &event_loop.handle(),
            &[root.path().join("data"), root.path().join("missing")],
            |looped: &mut Looped| looped.watch.as_mut(),
        )
        .unwrap();
        let mut looped = Looped { watch: Some(watch) };
        std::fs::write(applications.join("mimeinfo.cache"), "ignored").unwrap();
        assert!(
            !changed_within(&mut event_loop, &mut looped, Duration::from_millis(500)),
            "unrelated files do not rebuild"
        );
        std::fs::write(
            applications.join("vendor/reader.desktop"),
            "[Desktop Entry]\nType=Application\nName=Reader\nExec=reader\n",
        )
        .unwrap();
        assert!(changed_within(
            &mut event_loop,
            &mut looped,
            Duration::from_secs(5)
        ));
        compositor.refresh_destinations();
        assert!(names(&compositor).contains(&"Reader".into()));
    }

    #[test]
    fn an_applications_directory_created_after_start_is_watched() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.configure_destinations(Paths {
            config: root.path().join("config"),
            projects: root.path().join("projects"),
            data: vec![data.clone()],
        });
        let mut event_loop: calloop::EventLoop<'static, Looped> = calloop::EventLoop::try_new().unwrap();
        let watch = ApplicationsWatch::insert(
            &event_loop.handle(),
            core::slice::from_ref(&data),
            |looped: &mut Looped| looped.watch.as_mut(),
        )
        .unwrap();
        let mut looped = Looped { watch: Some(watch) };
        let applications = data.join("applications");
        std::fs::create_dir(&applications).unwrap();
        // The directory appearing is itself a change; wait for the watch to arm.
        assert!(changed_within(
            &mut event_loop,
            &mut looped,
            Duration::from_secs(5)
        ));
        std::fs::write(
            applications.join("reader.desktop"),
            "[Desktop Entry]\nType=Application\nName=Reader\nExec=reader\n",
        )
        .unwrap();
        assert!(
            changed_within(&mut event_loop, &mut looped, Duration::from_secs(5)),
            "a file in the new directory is noticed"
        );
        compositor.refresh_destinations();
        assert!(names(&compositor).contains(&"Reader".into()));
    }
}
