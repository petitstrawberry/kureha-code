//! Wakes the sleeping application when a worker has something for it.
//!
//! ScarletUI runs a cycle only for events, state changes and timers. Workers
//! call [`wake`] once a result can be collected, and the application asks
//! [`Pace`] when to look again for what depends on time, such as a hover delay.
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static WAKES: AtomicU64 = AtomicU64::new(0);

/// Asks for a cycle soon, from any thread.
pub fn wake() {
    WAKES.fetch_add(1, Ordering::Release);
    scarlet_ui::wake_application();
}

/// Wakes the application when dropped. Declared first in a worker, it also
/// covers early returns and panics, after the result was sent.
#[must_use]
pub struct WakeOnDrop;

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        wake();
    }
}

/// How soon to look again: often right after input or a result, while short
/// delays run, and rarely once nothing happens.
pub struct Pace {
    seen: u64,
    since: Instant,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            seen: WAKES.load(Ordering::Acquire),
            since: Instant::now(),
        }
    }
}

impl Pace {
    /// Something happened: short delays may be running from now on.
    pub fn stir(&mut self) {
        self.since = Instant::now();
    }

    /// The time until the next look.
    pub fn next(&mut self) -> Duration {
        let wakes = WAKES.load(Ordering::Acquire);
        if std::mem::replace(&mut self.seen, wakes) != wakes {
            self.stir();
        }
        Self::interval(self.since.elapsed())
    }

    fn interval(quiet: Duration) -> Duration {
        Duration::from_millis(match quiet.as_millis() {
            0..1_000 => 16,
            1_000..3_000 => 100,
            _ => 500,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pace_slows_down_until_something_happens() {
        let intervals = [0, 999, 1_000, 2_999, 3_000, 60_000]
            .map(|quiet| Pace::interval(Duration::from_millis(quiet)).as_millis());
        assert_eq!(intervals, [16, 16, 100, 100, 500, 500]);

        let mut pace = Pace::default();
        pace.since = Instant::now() - Duration::from_secs(10);
        drop(WakeOnDrop);
        assert_eq!(pace.next(), Duration::from_millis(16));
    }
}
