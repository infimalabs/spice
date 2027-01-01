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
    sequence: u64,
    reading: Reading,
}

/// Clones refer to the same resource and applied policy. Start a new observer
/// rather than reinterpreting outstanding reports when the policy changes.
#[derive(Clone, Debug, Default)]
pub struct Observer(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    pending: usize,
    completions: u64,
    exclusive: Option<Window>,
    acquired: u64,
    accepted: u64,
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

    /// Acquire only once the foreground request has been admitted to this resource.
    #[must_use]
    pub fn admit(&self) -> Demand {
        self.admit_at(Instant::now)
    }

    /// Acquire with the resource's clock, read at the observation boundary.
    #[must_use]
    pub fn admit_at(&self, now: impl FnOnce() -> Instant) -> Demand {
        let mut state = self.0.lock().expect("contention observer lock");
        let queued = now();
        state.pending += 1;
        if let Some(window) = &mut state.exclusive {
            window.oldest.get_or_insert(queued);
        }
        Demand {
            origin: Some(self.clone()),
            queued,
            after: state.completions,
        }
    }

    /// Begin a service turn on a resource with concurrent workers.
    #[must_use]
    pub fn shared(self) -> Service {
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
        let mut state = self.0.lock().expect("contention observer lock");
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
        let mut state = self.0.lock().expect("contention observer lock");
        if report.sequence <= state.accepted {
            return None;
        }
        state.accepted = report.sequence;
        Some(report.reading)
    }
}

/// One outstanding foreground request. Dropping it retires demand without
/// treating the cancellation as a dispatch.
#[derive(Debug)]
pub struct Demand {
    origin: Option<Observer>,
    queued: Instant,
    after: u64,
}

impl Demand {
    /// Capture at dispatch, before any owner/reporting lock.
    pub fn dispatch(self) -> Report {
        self.dispatch_at(Instant::now)
    }

    /// Capture with the same clock used to acquire the demand.
    pub fn dispatch_at(mut self, now: impl FnOnce() -> Instant) -> Report {
        let origin = self.origin.take().expect("admitted demand");
        let (sequence, reading) = {
            let mut state = origin.0.lock().expect("contention observer lock");
            let elapsed = now().saturating_duration_since(self.queued);
            state.pending -= 1;
            let evidence = if state.completions > self.after {
                Evidence::Contended(elapsed)
            } else {
                Evidence::Unknown
            };
            (state.acquire(), Reading { elapsed, evidence })
        };
        Report {
            origin,
            sequence,
            reading,
        }
    }
}

impl Drop for Demand {
    fn drop(&mut self) {
        if let Some(origin) = &self.origin {
            let mut state = origin.0.lock().expect("contention observer lock");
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
        self.complete_at(Instant::now)
    }

    fn complete_at(mut self, now: impl FnOnce() -> Instant) -> Report {
        let origin = self.origin.take().expect("started service");
        let completed = self.exclusive.then(now);
        let (sequence, reading) = {
            let mut state = origin.0.lock().expect("contention observer lock");
            let (finished, evidence) = if let Some(finished) = completed {
                let window = state.exclusive.take().expect("exclusive interval");
                (finished, window.evidence(finished))
            } else {
                state.completions += 1;
                let evidence = if state.pending == 0 {
                    Evidence::Quiet
                } else {
                    Evidence::Unknown
                };
                (Instant::now(), evidence)
            };
            let reading = Reading {
                elapsed: finished.saturating_duration_since(self.started),
                evidence,
            };
            (state.acquire(), reading)
        };
        Report {
            origin,
            sequence,
            reading,
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if self.exclusive
            && let Some(origin) = &self.origin
        {
            origin.0.lock().expect("contention observer lock").exclusive = None;
        }
    }
}

impl State {
    fn acquire(&mut self) -> u64 {
        self.acquired += 1;
        self.acquired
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
