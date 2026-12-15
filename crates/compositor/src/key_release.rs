use smithay::reexports::calloop::{
    LoopHandle,
    timer::{TimeoutAction, Timer},
};

use crate::state::Compositor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRelease {
    WallClock,
    DriverClock,
}

impl KeyRelease {
    #[must_use]
    pub const fn for_session(test_driver: bool) -> Self {
        if test_driver {
            Self::DriverClock
        } else {
            Self::WallClock
        }
    }

    pub const fn configure(self, compositor: &mut Compositor) {
        if matches!(self, Self::WallClock) {
            compositor.time_taps_on_wall_clock();
        }
    }

    pub fn arm<D: 'static>(
        self,
        compositor: &mut Compositor,
        handle: &LoopHandle<'_, D>,
        compositor_of: fn(&mut D) -> &mut Compositor,
    ) {
        if self == Self::DriverClock {
            return;
        }
        let Some(delay) = compositor.take_release_request() else {
            return;
        };
        let armed = handle.insert_source(Timer::from_duration(delay), move |_, (), data| {
            compositor_of(data)
                .release_timer_fired()
                .map_or(TimeoutAction::Drop, TimeoutAction::ToDuration)
        });
        if armed.is_err() {
            tracing::warn!("key release timer failed; releasing now");
            compositor.release_timer_failed();
        }
    }
}
