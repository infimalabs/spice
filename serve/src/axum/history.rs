//! Resident-wide admission for durable history scans.
//!
//! A policy changes only the number of scans that can start next. Demand and
//! the FIFO belong to this surface; a started scan owns its slot until it exits.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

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
                    state.epoch = state.epoch.checked_add(1).expect("history policy epoch");
                    state.adaptive = Some(Adaptive::new(state.epoch));
                    self.0.activity.observe(true);
                }
                HistoryPolicy::Adaptive => {}
                HistoryPolicy::Pinned(target) => {
                    self.0.activity.observe(false);
                    state.adaptive = None;
                    state.target = target;
                }
            }
            ((), state.wake_front(&self.0.activity))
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
            activity: ForegroundActivity::default(),
            state: Mutex::new(State {
                demand: 0,
                running: 0,
                tickets: 0,
                epoch: 0,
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
            let wake = state.wake_front(&scheduler.activity);
            (
                Some(HistoryDemand {
                    scheduler: Arc::clone(scheduler),
                    waiting: Some(ticket),
                }),
                wake,
            )
        })
    }

    /// Keep a live occupancy guard, independent of how history width is selected.
    pub(super) fn foreground(&self) -> Foreground {
        let scheduler = &self.scheduler;
        if scheduler.activity.enter() {
            scheduler.refresh();
        }
        Foreground(Arc::clone(scheduler))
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
    activity: ForegroundActivity,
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

    fn refresh(&self) {
        self.change(|state| ((), state.wake_front(&self.activity)));
    }
}

/// The live count and the notification bit share an atomic so a transition
/// concurrent with unpinning is either in the initial read or triggers a refresh.
/// The mutex owns the policy and the FIFO; the atomic publishes neither.
#[derive(Debug, Default)]
struct ForegroundActivity(AtomicUsize);

impl ForegroundActivity {
    const OBSERVING: usize = 1;
    const OPERATION: usize = 2;

    fn observe(&self, enabled: bool) {
        if enabled {
            self.0.fetch_or(Self::OBSERVING, Ordering::Relaxed);
        } else {
            self.0.fetch_and(!Self::OBSERVING, Ordering::Relaxed);
        }
    }

    fn enter(&self) -> bool {
        self.0.fetch_add(Self::OPERATION, Ordering::Relaxed) & Self::OBSERVING != 0
    }

    fn leave(&self) -> bool {
        self.0.fetch_sub(Self::OPERATION, Ordering::Relaxed) & Self::OBSERVING != 0
    }

    fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed) / Self::OPERATION
    }
}

#[derive(Debug)]
struct State {
    demand: usize,
    running: usize,
    tickets: u64,
    epoch: u64,
    target: HistoryWidth,
    adaptive: Option<Adaptive>,
    waiting: VecDeque<Waiter>,
}

impl State {
    fn reconcile(&mut self, activity: &ForegroundActivity) {
        if let Some(adaptive) = &mut self.adaptive {
            self.target = adaptive.target(self.target, activity.count());
        }
    }

    fn wake_front(&mut self, activity: &ForegroundActivity) -> Option<Waker> {
        if self.waiting.is_empty() {
            return None;
        }
        self.reconcile(activity);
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
        activity: &ForegroundActivity,
    ) -> (Poll<()>, Option<Waker>) {
        let oldest = self
            .waiting
            .front()
            .is_some_and(|waiter| waiter.ticket == ticket);
        if oldest {
            // A foreground transition can reach the live counter before its
            // notifier gets the scheduler lock, so read it before starting.
            self.reconcile(activity);
        }
        if oldest && self.running < self.target.get() {
            self.waiting.pop_front();
            self.running += 1;
            // No observation changed; give another admitted waiter its turn.
            let wake = (self.running < self.target.get())
                .then(|| self.waiting.front_mut()?.waker.take())
                .flatten();
            return (Poll::Ready(()), wake);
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
        poll_fn(|context| {
            scheduler.change(|state| state.start(ticket, context, &scheduler.activity))
        })
        .await;
        self.waiting = None;
        ScanSlot(Arc::clone(&self.scheduler))
    }

    pub(super) async fn run<T: Send + 'static>(
        mut self,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, String> {
        let slot = self.start().await;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            read()
        })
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
                if index == 0 {
                    state.wake_front(&self.scheduler.activity)
                } else {
                    None
                }
            });
            ((), wake)
        });
    }
}

struct ScanSlot(Arc<Scheduler>);

impl Drop for ScanSlot {
    fn drop(&mut self) {
        self.0.change(|state| {
            state.running -= 1;
            ((), state.wake_front(&self.0.activity))
        });
    }
}

#[derive(Debug)]
pub(super) struct Foreground(Arc<Scheduler>);

impl Drop for Foreground {
    fn drop(&mut self) {
        if self.0.activity.leave() {
            self.0.refresh();
        }
    }
}

#[cfg(test)]
mod tests;
