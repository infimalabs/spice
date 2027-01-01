//! Resident-wide admission for durable history scans.
//!
//! A policy changes only the number of scans that can start next. Demand and
//! the FIFO belong to this surface; a started scan owns its slot until it exits.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use kens::contention::{Demand, Observer, Report};
use tokio::task::{JoinHandle, spawn_blocking};

mod policy;

use policy::Adaptive;
pub use policy::{HistoryPolicy, HistoryWidth};

const HISTORY_DEMAND: usize = 256;

/// Select history policy without replacing the live queue or interrupting scans.
#[derive(Clone, Debug)]
pub struct HistoryPolicyControl(Arc<Scheduler>);

impl HistoryPolicyControl {
    /// Apply a policy to future starts. A pin stops collecting pressure samples.
    pub fn set(&self, policy: HistoryPolicy) {
        self.0.change(|state| {
            match policy {
                HistoryPolicy::Adaptive if state.adaptive.is_none() => {
                    state.restart_adaptation();
                    self.0.observing.store(true, Ordering::Release);
                }
                HistoryPolicy::Adaptive => {}
                HistoryPolicy::Pinned(target) => {
                    self.0.observing.store(false, Ordering::Release);
                    state.adaptive = None;
                    state.target = target;
                }
            }
            ((), state.wake_front())
        });
    }
}

#[derive(Debug)]
pub(super) struct HistoryLimits {
    scheduler: Arc<Scheduler>,
}

impl HistoryLimits {
    pub(super) fn new() -> Self {
        Self::with(HistoryPolicy::Adaptive, HISTORY_DEMAND)
    }

    fn with(policy: HistoryPolicy, demand_limit: usize) -> Self {
        let control = HistoryPolicyControl(Arc::new(Scheduler {
            demand_limit,
            observing: AtomicBool::new(false),
            state: Mutex::new(State {
                demand: 0,
                running: 0,
                tickets: 0,
                target: HistoryWidth::MAX,
                adaptive: None,
                waiting: VecDeque::new(),
            }),
        }));
        control.set(policy);
        Self {
            scheduler: control.0,
        }
    }

    pub(super) fn policy_control(&self) -> HistoryPolicyControl {
        HistoryPolicyControl(Arc::clone(&self.scheduler))
    }

    /// Admit one request's demand, or refuse if outstanding demand is full.
    pub(super) fn admit(&self) -> Option<HistoryDemand> {
        let scheduler = &self.scheduler;
        scheduler.change(|state| {
            if state.demand == scheduler.demand_limit {
                return (None, None);
            }
            state.demand += 1;
            state.tickets = state.tickets.checked_add(1).expect("history ticket");
            let ticket = state.tickets;
            state.waiting.push_back(Waiter {
                ticket,
                waker: None,
            });
            let wake = state.wake_front();
            (
                Some(HistoryDemand {
                    scheduler: Arc::clone(scheduler),
                    waiting: Some(ticket),
                }),
                wake,
            )
        })
    }

    /// Run in Tokio's existing blocking pool. Only a sampled request needs
    /// a submission witness.
    pub(super) fn spawn_foreground<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> JoinHandle<T> {
        let Some(probe) = self.blocking_probe() else {
            return spawn_blocking(work);
        };
        let submitted = Arc::new(OnceLock::<Instant>::new());
        let witness = Arc::clone(&submitted);
        let task = spawn_blocking(move || {
            let entered = Instant::now();
            probe.dispatched(witness.get().copied(), entered);
            work()
        });
        // The pool has accepted the job by now. An earlier worker entry
        // needs no handoff and cannot produce a corroborated wait.
        let _ = submitted.set(Instant::now());
        task
    }

    fn blocking_probe(&self) -> Option<BlockingProbe> {
        let scheduler = &self.scheduler;
        if !scheduler.observing.load(Ordering::Acquire) {
            return None;
        }
        let demand = scheduler.change(|state| {
            let demand = state.adaptive.as_ref().and_then(|adaptive| {
                (state.running != 0 && !state.waiting.is_empty()).then(|| adaptive.observer.admit())
            });
            (demand, None)
        })?;
        Some(BlockingProbe {
            scheduler: Arc::clone(scheduler),
            demand,
        })
    }

    #[cfg(test)]
    pub(super) fn pinned_for_test(reads: usize, demand: usize) -> Self {
        Self::with(
            HistoryPolicy::Pinned(HistoryWidth::new(reads).expect("legal fixture target")),
            demand,
        )
    }

    #[cfg(test)]
    pub(super) fn idle_reads(&self) -> usize {
        let state = self.scheduler.state.lock().expect("history scheduler lock");
        state.target.get().saturating_sub(state.running)
    }
}

#[derive(Debug)]
struct Scheduler {
    demand_limit: usize,
    observing: AtomicBool,
    state: Mutex<State>,
}

impl Scheduler {
    fn change<T>(&self, change: impl FnOnce(&mut State) -> (T, Option<Waker>)) -> T {
        let (result, wake) = change(&mut self.state.lock().expect("history scheduler lock"));
        if let Some(wake) = wake {
            wake.wake();
        }
        result
    }
}

#[derive(Debug)]
struct State {
    demand: usize,
    running: usize,
    tickets: u64,
    target: HistoryWidth,
    adaptive: Option<Adaptive>,
    waiting: VecDeque<Waiter>,
}

impl State {
    fn restart_adaptation(&mut self) {
        self.adaptive = Some(Adaptive::new());
    }

    fn apply_width(&mut self, next: Option<HistoryWidth>) {
        if let Some(next) = next {
            self.target = next;
            self.restart_adaptation();
        }
    }

    fn observe(&mut self, report: Report) {
        let next = self
            .adaptive
            .as_mut()
            .and_then(|adaptive| adaptive.observe(self.target, report));
        self.apply_width(next);
    }

    fn wake_front(&mut self) -> Option<Waker> {
        if self.running < self.target.get() {
            self.waiting.front_mut()?.waker.take()
        } else {
            None
        }
    }

    fn start(
        &mut self,
        ticket: u64,
        context: &Context<'_>,
    ) -> (Poll<Option<Observer>>, Option<Waker>) {
        let oldest = self
            .waiting
            .front()
            .is_some_and(|waiter| waiter.ticket == ticket);
        if oldest && self.running < self.target.get() {
            self.waiting.pop_front();
            self.running += 1;
            // No observation changed; give another admitted waiter its turn.
            let wake = (self.running < self.target.get())
                .then(|| self.waiting.front_mut()?.waker.take())
                .flatten();
            return (
                Poll::Ready(
                    self.adaptive
                        .as_ref()
                        .map(|adaptive| adaptive.observer.clone()),
                ),
                wake,
            );
        }
        let waiter = self
            .waiting
            .iter_mut()
            .find(|waiter| waiter.ticket == ticket)
            .expect("a pending request owns its FIFO position");
        if let Some(waker) = &mut waiter.waker {
            waker.clone_from(context.waker());
        } else {
            waiter.waker = Some(context.waker().clone());
        }
        (Poll::Pending, None)
    }
}

#[derive(Debug)]
struct Waiter {
    ticket: u64,
    waker: Option<Waker>,
}

/// One admitted request, which holds demand even while waiting for a slot.
pub(super) struct HistoryDemand {
    scheduler: Arc<Scheduler>,
    waiting: Option<u64>,
}

impl HistoryDemand {
    async fn start(&mut self) -> ScanSlot {
        let ticket = self.waiting.expect("the request has not started");
        let scheduler = &self.scheduler;
        let observer =
            poll_fn(|context| scheduler.change(|state| state.start(ticket, context))).await;
        self.waiting = None;
        ScanSlot {
            scheduler: Arc::clone(scheduler),
            observer,
            report: None,
        }
    }

    pub(super) async fn run<T: Send + 'static>(
        mut self,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, String> {
        let slot = self.start().await;
        tokio::task::spawn_blocking(move || slot.run(read))
            .await
            .map_err(|error| error.to_string())
    }
}

impl Drop for HistoryDemand {
    fn drop(&mut self) {
        self.scheduler.change(|state| {
            state.demand -= 1;
            let wake = self.waiting.and_then(|ticket| {
                let index = state
                    .waiting
                    .iter()
                    .position(|waiter| waiter.ticket == ticket)
                    .expect("an unstarted request still owns its queue position");
                state.waiting.remove(index);
                if index == 0 { state.wake_front() } else { None }
            });
            ((), wake)
        });
    }
}

struct ScanSlot {
    scheduler: Arc<Scheduler>,
    observer: Option<Observer>,
    report: Option<Report>,
}

impl ScanSlot {
    fn run<T>(self, read: impl FnOnce() -> T) -> T {
        self.run_at(read, Instant::now)
    }

    fn run_at<T>(mut self, read: impl FnOnce() -> T, now: impl FnOnce() -> Instant) -> T {
        let service = self.observer.take().map(Observer::shared);
        let result = read();
        self.report = service.map(|service| service.complete_at(now()));
        result
    }

    #[cfg(test)]
    fn complete_at(self, returned: Instant) {
        self.run_at(|| (), || returned);
    }

    #[cfg(test)]
    fn complete(self) {
        self.complete_at(Instant::now());
    }
}

impl Drop for ScanSlot {
    fn drop(&mut self) {
        self.scheduler.change(|state| {
            state.running -= 1;
            if let Some(report) = self.report.take() {
                state.observe(report);
            }
            ((), state.wake_front())
        });
    }
}

struct BlockingProbe {
    scheduler: Arc<Scheduler>,
    demand: Demand,
}

impl BlockingProbe {
    fn dispatched(self, submitted_by: Option<Instant>, entered: Instant) {
        if let Some(report) = self.demand.dispatch_at(submitted_by, entered) {
            self.scheduler.change(|state| {
                state.observe(report);
                ((), state.wake_front())
            });
        }
    }
}

#[cfg(test)]
mod tests;
