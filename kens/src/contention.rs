//! Derive contention from acquired service events, not their delivery order.
//!
//! Open a scope for one resource under one applied policy. The owner marks
//! admitted demand and real service boundaries. It still decides what to run.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the acquired interval establishes about eligible foreground demand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Evidence {
    Quiet,
    Contended(Duration),
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    pub elapsed: Duration,
    pub evidence: Evidence,
}

/// A captured reading can be consumed only once, in its acquiring scope.
#[derive(Debug)]
pub struct Report {
    origin: Observer,
    acquisition: Acquisition,
    reading: Reading,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Acquisition {
    Writer(u64),
    Shared(Instant),
}

/// Clones refer to the same resource and applied policy. Start a new observer
/// rather than reinterpreting outstanding reports when the policy changes.
#[derive(Clone, Debug, Default)]
pub struct Observer(Arc<Scope>);

#[derive(Debug, Default)]
struct Scope {
    shared: bool,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    pending: usize,
    shared_completion: Option<Instant>,
    shared_retirement: Option<Instant>,
    exclusive: Option<Window>,
    acquired: u64,
    accepted: Option<Acquisition>,
}

#[derive(Debug)]
struct Window {
    oldest: Option<Instant>,
    ambiguous: bool,
}

impl Observer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a scope whose workers report independently captured boundaries.
    #[must_use]
    pub fn new_shared() -> Self {
        Self(Arc::new(Scope {
            shared: true,
            state: Mutex::default(),
        }))
    }

    /// Acquire only once the foreground request has been admitted to this resource.
    #[must_use]
    pub fn admit(&self) -> Demand {
        self.admit_at(Instant::now)
    }

    /// Acquire with the resource's clock, read at the observation boundary.
    #[must_use]
    pub fn admit_at(&self, now: impl FnOnce() -> Instant) -> Demand {
        let mut state = self.0.state.lock().expect("contention observer lock");
        let queued = now();
        state.pending += 1;
        if let Some(window) = &mut state.exclusive {
            window.oldest.get_or_insert(queued);
        }
        Demand {
            origin: Some(self.clone()),
            queued,
        }
    }

    /// Begin a service turn on a resource with concurrent workers.
    #[must_use]
    pub fn shared(self) -> Service {
        assert!(self.0.shared, "shared service needs a shared scope");
        Service {
            origin: Some(self),
            started: Instant::now(),
            exclusive: false,
        }
    }

    /// Enter the sole writer's measured service interval. Demand present at
    /// entry can wait at most the page's own service time.
    #[must_use]
    pub fn exclusive(&self) -> Service {
        self.exclusive_at(Instant::now)
    }

    fn exclusive_at(&self, now: impl FnOnce() -> Instant) -> Service {
        assert!(!self.0.shared, "exclusive service needs a writer scope");
        let mut state = self.0.state.lock().expect("contention observer lock");
        assert!(
            state.exclusive.is_none(),
            "exclusive service already active"
        );
        let started = now();
        state.exclusive = Some(Window {
            oldest: (state.pending != 0).then_some(started),
            ambiguous: false,
        });
        Service {
            origin: Some(self.clone()),
            started,
            exclusive: true,
        }
    }

    /// Whether these handles refer to the same resource and applied policy.
    #[must_use]
    pub fn same_scope(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Discard readings from another resource, a retired policy, or an older
    /// acquisition which arrived after a newer reading was consumed.
    pub fn accept(&self, report: Report) -> Option<Reading> {
        if !self.same_scope(&report.origin) {
            return None;
        }
        let mut state = self.0.state.lock().expect("contention observer lock");
        if state
            .accepted
            .is_some_and(|accepted| report.acquisition <= accepted)
        {
            return None;
        }
        state.accepted = Some(report.acquisition);
        Some(report.reading)
    }
}

/// One outstanding foreground request. Dropping it retires demand without
/// treating the cancellation as a dispatch.
#[derive(Debug)]
pub struct Demand {
    origin: Option<Observer>,
    queued: Instant,
}

impl Demand {
    /// Capture at dispatch, before any owner/reporting lock.
    pub fn dispatch(self) -> Report {
        self.dispatch_at(Instant::now())
    }

    /// Reduce a worker-entry time captured before entering the observer.
    pub fn dispatch_at(mut self, dispatched: Instant) -> Report {
        let origin = self.origin.take().expect("admitted demand");
        assert!(origin.0.shared, "worker dispatch needs a shared scope");
        let reading = {
            let mut state = origin.0.state.lock().expect("contention observer lock");
            state.retire_shared(dispatched);
            let elapsed = dispatched.saturating_duration_since(self.queued);
            // A completion processed first can have returned after dispatch.
            // If that obscures an earlier completion, hold rather than guess.
            let evidence = if state
                .shared_completion
                .is_some_and(|completed| self.queued < completed && completed < dispatched)
            {
                Evidence::Contended(elapsed)
            } else {
                Evidence::Unknown
            };
            Reading { elapsed, evidence }
        };
        Report {
            origin,
            acquisition: Acquisition::Shared(dispatched),
            reading,
        }
    }
}

impl Drop for Demand {
    fn drop(&mut self) {
        if let Some(origin) = &self.origin {
            let cancelled = origin.0.shared.then(Instant::now);
            let mut state = origin.0.state.lock().expect("contention observer lock");
            if let Some(cancelled) = cancelled {
                state.retire_shared(cancelled);
                return;
            }
            state.pending -= 1;
            if let Some(window) = &mut state.exclusive {
                // Without keeping the request history we cannot reconstruct
                // the longest overlap after an in-window cancellation.
                window.ambiguous = true;
            }
        }
    }
}

/// A unit of service in one scope. Drop abandons it without reporting progress.
#[derive(Debug)]
pub struct Service {
    origin: Option<Observer>,
    started: Instant,
    exclusive: bool,
}

impl Service {
    /// Capture at completed service, before handing the result to its owner.
    pub fn complete(self) -> Report {
        self.complete_at(Instant::now())
    }

    /// Reduce a service-return time captured before entering the observer.
    pub fn complete_at(mut self, finished: Instant) -> Report {
        let origin = self.origin.take().expect("started service");
        let (acquisition, evidence) = {
            let mut state = origin.0.state.lock().expect("contention observer lock");
            if self.exclusive {
                let window = state.exclusive.take().expect("exclusive interval");
                (state.acquire(), window.evidence(finished))
            } else {
                state.shared_completion = state.shared_completion.max(Some(finished));
                let evidence = if state.pending == 0
                    && state
                        .shared_retirement
                        .is_none_or(|retired| retired < finished)
                {
                    Evidence::Quiet
                } else {
                    Evidence::Unknown
                };
                (Acquisition::Shared(finished), evidence)
            }
        };
        Report {
            origin,
            acquisition,
            reading: Reading {
                elapsed: finished.saturating_duration_since(self.started),
                evidence,
            },
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if self.exclusive
            && let Some(origin) = &self.origin
        {
            origin
                .0
                .state
                .lock()
                .expect("contention observer lock")
                .exclusive = None;
        }
    }
}

impl State {
    fn acquire(&mut self) -> Acquisition {
        self.acquired += 1;
        Acquisition::Writer(self.acquired)
    }

    fn retire_shared(&mut self, at: Instant) {
        self.pending -= 1;
        self.shared_retirement = self.shared_retirement.max(Some(at));
    }
}

impl Window {
    fn evidence(self, completed: Instant) -> Evidence {
        if self.ambiguous {
            return Evidence::Unknown;
        }
        self.oldest
            .and_then(|oldest| completed.checked_duration_since(oldest))
            .filter(|duration| !duration.is_zero())
            .map_or(Evidence::Quiet, Evidence::Contended)
    }
}

#[cfg(test)]
mod tests;
