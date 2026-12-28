#![cfg(test)]

use core::{cell::Cell, error::Error, time::Duration};
use std::{fs, time::Instant};

use smithay::{
    input::keyboard::Keycode,
    reexports::{calloop::EventLoop, wayland_server::Display},
};
use tehuti::state::Compositor;

type TestResult = Result<(), Box<dyn Error>>;

const NO_KEYS: &[bool] = &[];

struct Log {
    before_exit: Vec<String>,
    after_exit: Vec<String>,
}

fn session(turns: impl IntoIterator<Item = (u64, &'static [bool])>) -> Result<Log, Box<dyn Error>> {
    let file = tempfile::NamedTempFile::new()?;
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_target(false)
        .with_level(false)
        .with_ansi(false)
        .with_writer(file.as_file().try_clone()?)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let read = || -> std::io::Result<Vec<String>> {
        Ok(fs::read_to_string(file.path())?
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("event loop stall"))
            .map(str::to_owned)
            .collect())
    };
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let clock = Cell::new(Instant::now());
    let mut event_loop = EventLoop::try_new()?;
    let finish = compositor.monitor_loop_stalls(&event_loop.handle(), || clock.get())?;
    clock.set(
        clock
            .get()
            .checked_add(Duration::from_secs(30))
            .ok_or("idle gap")?,
    );
    for (millis, keys) in turns {
        event_loop.dispatch(Duration::ZERO, &mut compositor)?;
        for &pressed in keys {
            compositor.host_key(Keycode::new(38), pressed);
        }
        clock.set(
            clock
                .get()
                .checked_add(Duration::from_millis(millis))
                .ok_or("turn")?,
        );
    }
    let before_exit = read()?;
    finish();
    Ok(Log {
        before_exit,
        after_exit: read()?,
    })
}

fn turns(durations: &[u64]) -> impl Iterator<Item = (u64, &'static [bool])> {
    durations.iter().map(|&millis| (millis, NO_KEYS))
}

#[test]
fn long_loop_turns_are_counted_by_length() -> TestResult {
    let log = session(turns(&[49, 50, 120, 250, 900]))?;
    assert_eq!(
        log.after_exit,
        [
            "event loop stall duration_ms=250 key_down=false",
            "event loop stall duration_ms=900 key_down=false",
            "event loop stalls ms_50_99=1 ms_100_199=1 ms_200_399=1 ms_400_plus=1 longest_ms=900",
        ]
    );
    Ok(())
}

#[test]
fn a_quiet_period_writes_no_stall_line() -> TestResult {
    let quiet = |count| core::iter::repeat_n((30, NO_KEYS), count);
    let log = session(
        quiet(19_000)
            .chain(turns(&[90]))
            .chain(quiet(19_997))
            .chain(turns(&[1])),
    )?;
    assert_eq!(
        log.before_exit,
        ["event loop stalls ms_50_99=1 ms_100_199=0 ms_200_399=0 ms_400_plus=0 longest_ms=90"]
    );
    assert_eq!(log.after_exit, log.before_exit);
    Ok(())
}

#[test]
fn a_stall_with_a_key_down_is_marked() -> TestResult {
    let log = session([
        (250, &[true, false][..]),
        (250, &[]),
        (1, &[true]),
        (250, &[]),
        (250, &[false]),
        (250, &[]),
        (1, &[]),
    ])?;
    assert_eq!(
        log.before_exit,
        [
            "event loop stall duration_ms=250 key_down=true",
            "event loop stall duration_ms=250 key_down=false",
            "event loop stall duration_ms=250 key_down=true",
            "event loop stall duration_ms=250 key_down=true",
            "event loop stall duration_ms=250 key_down=false",
        ]
    );
    Ok(())
}

#[test]
fn stalls_are_written_when_the_session_ends() -> TestResult {
    let log = session(turns(&[120, 50]))?;
    assert!(
        log.before_exit.is_empty(),
        "unfinished period: {:?}",
        log.before_exit
    );
    assert_eq!(
        log.after_exit,
        ["event loop stalls ms_50_99=1 ms_100_199=1 ms_200_399=0 ms_400_plus=0 longest_ms=120"]
    );
    Ok(())
}

#[test]
fn each_threshold_starts_a_new_group() -> TestResult {
    let log = session(turns(&[99, 100, 199, 200, 399, 400]))?;
    assert_eq!(
        log.after_exit,
        [
            "event loop stall duration_ms=200 key_down=false",
            "event loop stall duration_ms=399 key_down=false",
            "event loop stall duration_ms=400 key_down=false",
            "event loop stalls ms_50_99=1 ms_100_199=2 ms_200_399=2 ms_400_plus=1 longest_ms=400",
        ]
    );
    Ok(())
}
