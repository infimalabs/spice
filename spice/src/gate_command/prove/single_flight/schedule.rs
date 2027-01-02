use std::any::Any;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use gate::{CargoGateActivity, CargoGateShardKind, GateId};

const CPUS_PER_ACTION: usize = 3;
const MAX_PARALLEL_ACTIONS: usize = 2;

/// Host share one proof run may consume at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Budget {
    cpus: usize,
    ceiling: usize,
}

impl Budget {
    pub(super) fn detect() -> Self {
        let cpus = thread::available_parallelism().map_or(1, usize::from);
        Self {
            cpus,
            ceiling: MAX_PARALLEL_ACTIONS,
        }
    }

    #[cfg(test)]
    pub(super) const fn from_capacity(cpus: usize, ceiling: usize) -> Self {
        Self {
            cpus: if cpus == 0 { 1 } else { cpus },
            ceiling: if ceiling == 0 { 1 } else { ceiling },
        }
    }

    /// Current dispatch width. Running work is never cancelled when pressure
    /// rises; the next dispatch waits until the active count falls below this.
    pub(super) fn limit(self, load: Option<f64>) -> usize {
        let occupied = load
            .filter(|value| value.is_finite() && *value > 0.0)
            .map_or(0, |value| value.ceil().min(usize::MAX as f64) as usize);
        let headroom = self.cpus.saturating_sub(occupied);
        (headroom / CPUS_PER_ACTION).max(1).min(self.ceiling)
    }
}

/// Dispatch order only; the canonical report and evidence order are unchanged.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::gate_command::prove) enum Wave {
    Structural,
    FocusedCheck,
    FocusedTest,
    BroadCheck,
    BroadAnalysis,
    BroadTest,
}

impl Wave {
    pub(in crate::gate_command::prove) const fn for_gate(id: GateId) -> Self {
        match id {
            GateId::AppWebTypecheck => Self::BroadCheck,
            GateId::JavascriptUnused | GateId::CsharpUnusedCandidates | GateId::PythonTypecheck => {
                Self::BroadAnalysis
            }
            _ => Self::Structural,
        }
    }

    pub(in crate::gate_command::prove) const fn for_cargo(
        kind: CargoGateShardKind,
        directly_changed: bool,
    ) -> Self {
        match (kind, directly_changed) {
            (CargoGateShardKind::Typecheck, true) => Self::FocusedCheck,
            (CargoGateShardKind::Test, true) => Self::FocusedTest,
            (CargoGateShardKind::Typecheck, false) => Self::BroadCheck,
            (CargoGateShardKind::Test, false) => Self::BroadTest,
        }
    }

    pub(super) const fn parallel(self) -> bool {
        !matches!(self, Self::Structural | Self::BroadAnalysis)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Direct(usize),
    Load(Budget),
    Coalesced(usize),
}

impl Mode {
    pub(super) fn shared_prebuild(budget: Budget) -> Self {
        match budget.limit(None) {
            1 => Self::Direct(1),
            width => Self::Coalesced(width),
        }
    }

    fn limit(self, prebuild_owned: bool, load: &mut impl FnMut() -> Option<f64>) -> usize {
        match self {
            Self::Direct(width) => width,
            Self::Load(budget) => budget.limit(load()),
            // This test wave shares one prebuild. A second worker may wait
            // for it, but cannot start another compiler or release a slot.
            Self::Coalesced(width) if prebuild_owned => width,
            Self::Coalesced(_) => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Hold {
    reason: HoldReason,
    running: usize,
    limit: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HoldReason {
    SharedPrebuild,
    SharedCapacity,
    LoadCapacity,
    DirectCapacity,
}

impl Hold {
    fn new(mode: Mode, prebuild_owned: bool, running: usize, limit: usize) -> Self {
        let reason = match mode {
            Mode::Coalesced(_) if !prebuild_owned => HoldReason::SharedPrebuild,
            Mode::Coalesced(_) => HoldReason::SharedCapacity,
            Mode::Load(_) => HoldReason::LoadCapacity,
            Mode::Direct(_) => HoldReason::DirectCapacity,
        };
        Self {
            reason,
            running,
            limit,
        }
    }
}

impl fmt::Display for Hold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self.reason {
            HoldReason::SharedPrebuild => "awaiting shared build ownership",
            HoldReason::SharedCapacity => "shared-build dispatch cap",
            HoldReason::LoadCapacity => "host-load dispatch cap",
            HoldReason::DirectCapacity => "direct dispatch cap",
        };
        write!(
            f,
            "{reason} ({}/{} actions dispatched)",
            self.running, self.limit
        )
    }
}

pub(super) type ExplainHold<'a, A> = dyn Fn(&A, Hold) + 'a;

enum Event<R> {
    PrebuildOwned(usize),
    Completed(usize, thread::Result<R>),
}

pub(super) struct PrebuildWitness<R> {
    index: usize,
    reported: AtomicBool,
    events: mpsc::Sender<Event<R>>,
}

impl<R> PrebuildWitness<R> {
    pub(super) fn observe(&self, activity: &CargoGateActivity<'_>) {
        if matches!(
            activity,
            CargoGateActivity::Prebuild | CargoGateActivity::TestExecutable(_)
        ) && !self.reported.swap(true, Ordering::Relaxed)
        {
            let _ = self.events.send(Event::PrebuildOwned(self.index));
        }
    }
}

/// Execute one dependency-independent wave under a dynamic host bound and
/// return results in canonical input order.
///
/// Once a result `halts`, no further action starts; running actions finish
/// and the dispatched prefix is returned.
pub(super) fn execute<A, R>(
    actions: Vec<A>,
    mode: Mode,
    mut load: impl FnMut() -> Option<f64>,
    explain: Option<&ExplainHold<'_, A>>,
    execute: impl Fn(A, Option<PrebuildWitness<R>>) -> R + Sync,
    halts: impl Fn(&R) -> bool,
) -> Result<Vec<R>, WorkerPanic>
where
    A: Send,
    R: Send,
{
    let total = actions.len();
    let mut pending = actions.into_iter().enumerate();
    let mut next = pending.next();
    let mut results = (0..total).map(|_| None).collect::<Vec<_>>();
    let mut active = [None; MAX_PARALLEL_ACTIONS];
    let mut panic = None;
    let mut halted = false;
    let mut prebuild_owned = false;
    let mut last_hold = None;

    thread::scope(|scope| {
        let (events, mailbox) = mpsc::channel();
        let mut received = None;
        loop {
            // Consume all outstanding results before making another start
            // decision, including a refusal that follows a phase notification.
            while let Some(event) = received.take().or_else(|| mailbox.try_recv().ok()) {
                match event {
                    Event::PrebuildOwned(index) => {
                        prebuild_owned |= active.contains(&Some(index));
                    }
                    Event::Completed(index, outcome) => {
                        let slot = active
                            .iter_mut()
                            .find(|slot| **slot == Some(index))
                            .expect("only a dispatched worker completes");
                        *slot = None;
                        match outcome {
                            Ok(result) => {
                                halted |= halts(&result);
                                results[index] = Some(result);
                            }
                            Err(payload) => {
                                let detail = panic_detail(payload.as_ref());
                                if panic
                                    .as_ref()
                                    .is_none_or(|current: &WorkerPanic| index < current.index)
                                {
                                    panic = Some(WorkerPanic { index, detail });
                                }
                            }
                        }
                    }
                }
            }
            if next.is_some() && panic.is_none() && !halted {
                let limit = mode.limit(prebuild_owned, &mut load);
                let running = active.iter().flatten().count();
                for _ in running..limit {
                    let Some((index, action)) = next.take() else {
                        break;
                    };
                    next = pending.next();
                    *active
                        .iter_mut()
                        .find(|slot| slot.is_none())
                        .expect("hard proof ceiling") = Some(index);
                    let events = events.clone();
                    let can_witness =
                        next.is_some() && matches!(mode, Mode::Coalesced(_)) && !prebuild_owned;
                    let execute = &execute;
                    scope.spawn(move || {
                        let prebuild = can_witness.then(|| PrebuildWitness {
                            index,
                            reported: AtomicBool::new(false),
                            events: events.clone(),
                        });
                        let outcome =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                execute(action, prebuild)
                            }));
                        let _ = events.send(Event::Completed(index, outcome));
                    });
                }
                if let (Some(explain), Some((index, action))) = (explain, &next) {
                    let hold =
                        Hold::new(mode, prebuild_owned, active.iter().flatten().count(), limit);
                    if last_hold != Some((*index, hold)) {
                        last_hold = Some((*index, hold));
                        explain(action, hold);
                    }
                }
            }
            if active.iter().all(Option::is_none) {
                break;
            }
            received = Some(
                mailbox
                    .recv()
                    .expect("every worker reports before its scope ends"),
            );
        }
    });

    if let Some(panic) = panic {
        return Err(panic);
    }
    // Dispatch follows input order and every dispatched action reports, so
    // the empty slots are exactly the undispatched suffix.
    Ok(results.into_iter().flatten().collect())
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct WorkerPanic {
    pub(super) index: usize,
    pub(super) detail: String,
}

fn panic_detail(payload: &(dyn Any + Send)) -> String {
    payload.downcast_ref::<&str>().map_or_else(
        || {
            payload
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "non-text panic".to_owned())
        },
        |message| (*message).to_owned(),
    )
}

/// One-minute load average, when the host exposes it.
#[cfg(unix)]
pub(super) fn host_load() -> Option<f64> {
    let mut load = 0.0_f64;
    // SAFETY: `load` is writable for the one requested result and outlives the
    // call; `getloadavg` writes no more than the supplied count.
    let read = unsafe { libc::getloadavg(&raw mut load, 1) };
    (read == 1 && load.is_finite() && load >= 0.0).then_some(load)
}

#[cfg(not(unix))]
pub(super) const fn host_load() -> Option<f64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex};

    #[test]
    fn host_pressure_reduces_dispatch_without_crossing_the_ceiling() {
        let budget = Budget::from_capacity(12, 2);
        assert_eq!(budget.limit(Some(0.0)), 2);
        assert_eq!(budget.limit(Some(6.0)), 2);
        assert_eq!(budget.limit(Some(7.0)), 1);
        assert_eq!(budget.limit(Some(12.0)), 1);
        assert_eq!(Budget::from_capacity(2, 2).limit(None), 1);
    }

    #[test]
    fn shared_prebuild_owner_can_admit_a_sibling_before_build_completion() {
        let (permit_witness, witness_allowed) = mpsc::channel();
        let (release_owner, owner_release) = mpsc::channel();
        let (release_sibling, sibling_release) = mpsc::channel();
        let witness_allowed = Mutex::new(witness_allowed);
        let owner_release = Mutex::new(owner_release);
        let sibling_release = Mutex::new(sibling_release);
        let holds = std::cell::RefCell::new(Vec::new());
        let owner_entered = AtomicBool::new(false);
        let result = execute(
            vec![0_u8, 1, 2],
            Mode::shared_prebuild(Budget::from_capacity(8, 2)),
            || panic!("shared test prebuild does not sample host load"),
            Some(&|action, hold| {
                holds
                    .borrow_mut()
                    .push((*action, hold.reason, hold.running, hold.limit));
                match (*action, hold.reason) {
                    (1, HoldReason::SharedPrebuild) => permit_witness.send(()).unwrap(),
                    (2, HoldReason::SharedCapacity) => {
                        release_owner.send(()).unwrap();
                        release_sibling.send(()).unwrap();
                    }
                    _ => {}
                }
            }),
            |action, release| {
                if action == 0 {
                    witness_allowed
                        .lock()
                        .unwrap()
                        .recv_timeout(testing::DEADLOCK_GUARD)
                        .unwrap();
                    owner_entered.store(true, Ordering::Release);
                    release
                        .expect("first action can witness shared ownership")
                        .observe(&CargoGateActivity::Prebuild);
                    owner_release
                        .lock()
                        .unwrap()
                        .recv_timeout(testing::DEADLOCK_GUARD)
                        .unwrap();
                } else if action == 1 {
                    assert!(owner_entered.load(Ordering::Acquire));
                    sibling_release
                        .lock()
                        .unwrap()
                        .recv_timeout(testing::DEADLOCK_GUARD)
                        .unwrap();
                }
                action
            },
            |_| false,
        );
        assert_eq!(result, Ok(vec![0, 1, 2]));
        assert_eq!(
            holds.into_inner(),
            [
                (1, HoldReason::SharedPrebuild, 1, 1),
                (2, HoldReason::SharedCapacity, 2, 2)
            ]
        );
    }

    #[test]
    fn waiting_for_a_prebuild_does_not_witness_ownership() {
        let (events, mailbox) = mpsc::channel();
        let prebuild = PrebuildWitness::<()> {
            index: 0,
            reported: AtomicBool::new(false),
            events,
        };
        prebuild.observe(&CargoGateActivity::AwaitingPrebuild);
        assert!(matches!(mailbox.try_recv(), Err(mpsc::TryRecvError::Empty)));

        let mode = Mode::shared_prebuild(Budget::from_capacity(8, 2));
        assert_eq!(mode.limit(false, &mut || None), 1);
    }

    #[test]
    fn independent_actions_overlap_and_results_keep_canonical_order() {
        let released = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_release = Arc::clone(&released);
        let (started, starts) = mpsc::channel();
        let run = thread::spawn(move || {
            execute(
                vec![0_u8, 1],
                Mode::Load(Budget::from_capacity(8, 2)),
                || Some(0.0),
                None,
                move |action, _| {
                    started.send(action).expect("scheduler observes start");
                    let (lock, ready) = &*worker_release;
                    let mut release = lock.lock().expect("release lock");
                    while !*release {
                        release = ready.wait(release).expect("release wait");
                    }
                    1_u8 - action
                },
                |_| false,
            )
        });

        let first = starts
            .recv_timeout(testing::DEADLOCK_GUARD)
            .expect("first action starts");
        let second = starts
            .recv_timeout(testing::DEADLOCK_GUARD)
            .expect("second independent action overlaps");
        assert_ne!(first, second);
        let (lock, ready) = &*released;
        *lock.lock().expect("release lock") = true;
        ready.notify_all();
        assert_eq!(run.join().expect("scheduler thread joins"), Ok(vec![1, 0]));
    }

    #[test]
    fn a_worker_panic_names_its_action_and_stops_later_dispatch() {
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&dispatched);
        let result = execute(
            vec![0_u8, 1],
            Mode::Load(Budget::from_capacity(1, 2)),
            || Some(0.0),
            None,
            move |action, _| {
                observed.lock().expect("dispatch record").push(action);
                if action == 0 {
                    panic!("first action fails");
                }
                action
            },
            |_| false,
        );

        assert_eq!(
            result,
            Err(WorkerPanic {
                index: 0,
                detail: "first action fails".to_owned(),
            })
        );
        assert_eq!(
            *dispatched.lock().expect("dispatch record"),
            vec![0],
            "pending work is not dispatched after the failure"
        );
    }

    #[test]
    fn a_halting_result_stops_later_dispatch_and_returns_the_dispatched_prefix() {
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&dispatched);
        let result = execute(
            vec![0_u8, 1, 2],
            Mode::Load(Budget::from_capacity(1, 2)),
            || Some(0.0),
            None,
            move |action, _| {
                observed.lock().expect("dispatch record").push(action);
                action
            },
            |result| *result == 1,
        );

        assert_eq!(result, Ok(vec![0, 1]));
        assert_eq!(*dispatched.lock().expect("dispatch record"), vec![0, 1]);
    }

    #[test]
    fn observed_refusal_drains_the_running_sibling_without_starting_the_suffix() {
        let (observed_refusal, sibling_can_finish) = mpsc::channel();
        let sibling_can_finish = Mutex::new(sibling_can_finish);
        let refused = std::cell::Cell::new(false);
        let held_action = std::cell::Cell::new(None);
        let result = execute(
            vec![0_u8, 1, 2, 3],
            Mode::Direct(MAX_PARALLEL_ACTIONS),
            || Some(0.0),
            Some(&|action, hold| {
                assert!(
                    !refused.get(),
                    "diagnostics stop once the owner observes refusal"
                );
                assert_eq!(hold.reason, HoldReason::DirectCapacity);
                held_action.set(Some(*action));
            }),
            |action, _| {
                if action == 0 {
                    sibling_can_finish
                        .lock()
                        .expect("sibling release")
                        .recv_timeout(testing::DEADLOCK_GUARD)
                        .expect("the refusal is observed while the sibling is still running");
                }
                action
            },
            |result| {
                if *result != 1 {
                    return false;
                }
                refused.set(true);
                observed_refusal
                    .send(())
                    .expect("release the running sibling");
                true
            },
        );

        assert_eq!(result, Ok(vec![0, 1]));
        assert_eq!(held_action.get(), Some(2));
    }
}
