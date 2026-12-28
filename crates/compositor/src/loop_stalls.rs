use core::{cell::Cell, time::Duration};
use std::{rc::Rc, time::Instant};

use smithay::reexports::calloop::{
    self, Dispatcher, EventIterator, EventSource, LoopHandle, Poll, PostAction, Readiness, Token,
    TokenFactory,
};

use super::Compositor;

const PERIOD: Duration = Duration::from_secs(600);

struct Stalls {
    since: Instant,
    counts: [u64; 4],
    longest: Duration,
}

impl Stalls {
    const fn new(since: Instant) -> Self {
        Self {
            since,
            counts: [0; 4],
            longest: Duration::ZERO,
        }
    }

    fn record(&mut self, duration: Duration, now: Instant) -> Option<Self> {
        let [short, medium, long, very_long] = &mut self.counts;
        let bucket = match duration.as_millis() {
            0..50 => None,
            50..100 => Some(short),
            100..200 => Some(medium),
            200..400 => Some(long),
            _ => Some(very_long),
        };
        if let Some(count) = bucket {
            *count = count.saturating_add(1);
            self.longest = self.longest.max(duration);
        }
        (now.saturating_duration_since(self.since) >= PERIOD)
            .then(|| core::mem::replace(self, Self::new(now)))
    }
}

fn log_summary(stalls: &Stalls) {
    if !stalls.longest.is_zero() {
        let [ms_50_99, ms_100_199, ms_200_399, ms_400_plus] = stalls.counts;
        tracing::info!(
            ms_50_99,
            ms_100_199,
            ms_200_399,
            ms_400_plus,
            longest_ms = stalls.longest.as_millis(),
            "event loop stalls"
        );
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum Keys {
    #[default]
    Idle,
    Down,
    ReleasedThisTurn,
}

#[derive(Debug, Default, Clone)]
pub(super) struct KeyActivity(Rc<Cell<Keys>>);

impl KeyActivity {
    pub(super) fn note(&self, held: bool) {
        self.0.set(if held { Keys::Down } else { Keys::ReleasedThisTurn });
    }

    fn finish_turn(&self) -> bool {
        let keys = self.0.get();
        if matches!(keys, Keys::ReleasedThisTurn) {
            self.0.set(Keys::Idle);
        }
        !matches!(keys, Keys::Idle)
    }
}

struct Monitor<Clock> {
    now: Clock,
    woke: Option<Instant>,
    keys: KeyActivity,
    stalls: Stalls,
}

impl<Clock: Fn() -> Instant> Monitor<Clock> {
    fn finish_turn(&mut self) {
        let Some(woke) = self.woke.take() else {
            return;
        };
        let now = (self.now)();
        let duration = now.saturating_duration_since(woke);
        let key_down = self.keys.finish_turn();
        if duration >= Duration::from_millis(200) {
            tracing::info!(duration_ms = duration.as_millis(), key_down, "event loop stall");
        }
        if let Some(period) = self.stalls.record(duration, now) {
            log_summary(&period);
        }
    }
}

impl<Clock: Fn() -> Instant> EventSource for Monitor<Clock> {
    type Event = ();
    type Metadata = ();
    type Ret = ();
    type Error = calloop::Error;

    const NEEDS_EXTRA_LIFECYCLE_EVENTS: bool = true;

    fn before_handle_events(&mut self, _: EventIterator<'_>) {
        self.woke = Some((self.now)());
    }

    fn before_sleep(&mut self) -> calloop::Result<Option<(Readiness, Token)>> {
        self.finish_turn();
        Ok(None)
    }

    fn register(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn reregister(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn unregister(&mut self, _: &mut Poll) -> calloop::Result<()> {
        Ok(())
    }

    fn process_events<F>(&mut self, _: Readiness, _: Token, _: F) -> calloop::Result<PostAction>
    where
        F: FnMut((), &mut ()),
    {
        Ok(PostAction::Continue)
    }
}

impl Compositor {
    /// # Errors
    /// Returns the error if calloop cannot register the monitor.
    pub fn monitor_loop_stalls<'a, Data: 'a, Clock: Fn() -> Instant + 'a>(
        &self,
        handle: &LoopHandle<'a, Data>,
        now: Clock,
    ) -> calloop::Result<impl FnOnce() + 'a + use<'a, Data, Clock>> {
        let source = Monitor {
            stalls: Stalls::new(now()),
            now,
            woke: None,
            keys: self.key_activity.clone(),
        };
        let dispatcher = Dispatcher::new(source, |(), (), _| {});
        let token = handle.register_dispatcher(dispatcher.clone())?;
        let handle = handle.clone();
        Ok(move || {
            handle.remove(token);
            let mut monitor = dispatcher.as_source_mut();
            monitor.finish_turn();
            log_summary(&monitor.stalls);
        })
    }
}
