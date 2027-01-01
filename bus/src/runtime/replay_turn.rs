use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Service time and the longest foreground wait attributable to one replay page.
#[derive(Clone, Copy, Debug)]
pub struct ReplayTurn {
    pub service: Duration,
    pub foreground_wait: Duration,
}

/// The writer opens a window only while a replay page is in service and the
/// board generation is ready. It closes the window before any other dispatch.
#[derive(Debug, Default)]
pub(super) struct ReplayObserver {
    awaiting_arrival: AtomicBool,
    earliest: Mutex<Option<Instant>>,
}

impl ReplayObserver {
    pub(super) fn foreground_arrival(&self) {
        self.note_arrival(Instant::now);
    }

    fn note_arrival(&self, now: impl FnOnce() -> Instant) {
        if self.awaiting_arrival.load(Ordering::Relaxed) {
            let mut earliest = self.earliest.lock().expect("replay observation lock");
            if earliest.is_none() && self.awaiting_arrival.load(Ordering::Relaxed) {
                *earliest = Some(now());
                self.awaiting_arrival.store(false, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn measure<T>(&self, read: impl FnOnce() -> T) -> (T, ReplayTurn) {
        let started = self.begin();
        let page = read();
        (page, self.finish(started, Instant::now()))
    }

    fn begin(&self) -> Instant {
        let start = Instant::now();
        self.awaiting_arrival.store(true, Ordering::Relaxed);
        start
    }

    fn finish(&self, started: Instant, completed: Instant) -> ReplayTurn {
        let mut earliest = self.earliest.lock().expect("replay observation lock");
        self.awaiting_arrival.store(false, Ordering::Relaxed);
        let foreground_wait = earliest.take().map_or(Duration::ZERO, |arrived| {
            completed.saturating_duration_since(arrived)
        });
        ReplayTurn {
            service: completed.duration_since(started),
            foreground_wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wait_inside_the_page_is_charged_and_next_turn_starts_clean() {
        let observer = ReplayObserver::default();
        observer.note_arrival(|| panic!("must not time arrivals between pages"));
        let start = observer.begin();
        observer.note_arrival(|| start + Duration::from_millis(2));
        observer.note_arrival(|| panic!("the longest wait is already determined"));
        let first = observer.finish(start, start + Duration::from_millis(8));
        assert_eq!(first.service, Duration::from_millis(8));
        assert_eq!(first.foreground_wait, Duration::from_millis(6));
        observer.note_arrival(|| panic!("must not carry waits into a later page"));
        assert_eq!(observer.measure(|| ()).1.foreground_wait, Duration::ZERO);
    }
}
