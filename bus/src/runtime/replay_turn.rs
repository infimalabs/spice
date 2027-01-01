use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Service time and the longest foreground wait attributable to one replay page.
#[derive(Clone, Copy, Debug)]
pub struct ReplayTurn {
    pub service: Duration,
    pub foreground_wait: Duration,
}

/// Foreground demand lives from admission to writer dispatch. A ready-board
/// replay page measures only its own overlap with that demand.
#[derive(Debug, Default)]
pub(super) struct ReplayObserver {
    state: Mutex<Observation>,
}

#[derive(Debug, Default)]
struct Observation {
    pending: usize,
    window: Option<Window>,
}

#[derive(Debug)]
struct Window {
    started: Instant,
    earliest: Option<Instant>,
}

/// Retire demand on dispatch, or if the queue drops the request.
#[derive(Debug)]
pub(super) struct ForegroundWait(Arc<ReplayObserver>);

impl Drop for ForegroundWait {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .expect("replay observation lock")
            .pending -= 1;
    }
}

impl ReplayObserver {
    pub(super) fn foreground_arrival(self: &Arc<Self>) -> ForegroundWait {
        self.arrive(Instant::now)
    }

    fn arrive(self: &Arc<Self>, now: impl FnOnce() -> Instant) -> ForegroundWait {
        let mut state = self.state.lock().expect("replay observation lock");
        state.pending += 1;
        if let Some(window) = &mut state.window
            && window.earliest.is_none()
        {
            window.earliest = Some(now());
        }
        ForegroundWait(Arc::clone(self))
    }

    pub(super) fn measure<T>(&self, read: impl FnOnce() -> T) -> (T, ReplayTurn) {
        self.begin(Instant::now);
        let page = read();
        (page, self.finish(Instant::now()))
    }

    fn begin(&self, now: impl FnOnce() -> Instant) {
        let mut state = self.state.lock().expect("replay observation lock");
        let started = now();
        state.window = Some(Window {
            started,
            earliest: (state.pending > 0).then_some(started),
        });
    }

    fn finish(&self, completed: Instant) -> ReplayTurn {
        let mut state = self.state.lock().expect("replay observation lock");
        let Window { started, earliest } =
            state.window.take().expect("a replay page is in service");
        let foreground_wait = earliest.map_or(Duration::ZERO, |arrived| {
            completed.saturating_duration_since(arrived)
        });
        ReplayTurn {
            service: completed.duration_since(started),
            foreground_wait,
        }
    }
}

#[cfg(test)]
mod tests;
