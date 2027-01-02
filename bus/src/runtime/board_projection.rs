//! Board projection tunes only the next pageable operation. The writer still
//! services queued requests at the same boundaries and in the same order.

use std::collections::VecDeque;
use std::sync::mpsc::{SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use journal::{FactReadBudget, Journal};
use kens::evidence::{Assessment, Criterion, Evidence};

use super::{BusReadError, REQUEST_CAPACITY, Request, TaskSnapshot, TaskSnapshotState};
use super::{task_snapshot::advance_task_snapshot, writer_requests};

/// Dispatch policy for the bus-owned board projection, independent of replay.
#[derive(Clone, Copy, Debug)]
pub enum BoardProjectionMode {
    Adaptive,
    /// Use the original one retained-budget step per writer turn.
    Pinned,
}

const RETAINED: FactReadBudget = FactReadBudget::RETAINED;
// A protected smaller page must be well below the retreat threshold before
// spending another turn measuring a wider page.
const HEADROOM: Duration = Duration::from_micros(400);
const PRESSURE: Duration = Duration::from_millis(2);

type TaskAnswer = SyncSender<Result<TaskSnapshot, BusReadError>>;

pub(super) struct BoardProjection {
    phases: Option<[Quantum; 2]>,
    tasks: Vec<TaskAnswer>,
    retained: VecDeque<Request>,
}

impl BoardProjection {
    pub(super) fn new(mode: BoardProjectionMode) -> Self {
        let phases = match mode {
            BoardProjectionMode::Adaptive => Some([Quantum::Half; 2]),
            BoardProjectionMode::Pinned => None,
        };
        Self {
            phases,
            tasks: Vec::new(),
            retained: VecDeque::new(),
        }
    }

    pub(super) fn next_request(
        &mut self,
        journal: &Journal,
        requests: &writer_requests::Receiver<Request>,
        state: &mut TaskSnapshotState,
    ) -> Option<Request> {
        loop {
            if !state.needs_step() {
                return self.retained.pop_front().or_else(|| requests.recv());
            }
            self.advance(journal, requests, state);
            if !state.needs_step() {
                for answer in self.tasks.drain(..) {
                    let _ = answer.send(state.current());
                }
            }
            match requests.try_recv() {
                Ok(request) if needs_board(&request) && self.retained.len() < REQUEST_CAPACITY => {
                    self.retained.push_back(request);
                }
                Ok(request) => return Some(request),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return None,
            }
        }
    }

    pub(super) fn answer_tasks(&mut self, state: &TaskSnapshotState, answer: TaskAnswer) {
        if state.needs_step() && self.tasks.len() < REQUEST_CAPACITY {
            self.tasks.push(answer);
        } else {
            let _ = answer.send(state.current());
        }
    }

    fn advance(
        &mut self,
        journal: &Journal,
        requests: &writer_requests::Receiver<Request>,
        state: &mut TaskSnapshotState,
    ) {
        if let Some(phases) = &mut self.phases
            && let Some(phase) = state.page_phase()
            && requests.any(runnable_during_projection)
        {
            let applied = &mut phases[phase as usize];
            let started = Instant::now();
            if advance_task_snapshot(journal, state, applied.budget()).is_ok() {
                *applied = applied.after(started.elapsed());
            }
            return;
        }
        // A queued write can discard the trust read we are about to start.
        // Use the existing protected budget for that work, not for the
        // indivisible allocation and publication after the last trust page.
        if self.phases.is_some()
            && state.warm_trust_read(Quantum::Half.budget())
            && requests.any(|request| {
                matches!(
                    request,
                    Request::Commit { .. } | Request::Transaction { .. }
                )
            })
        {
            let _ = advance_task_snapshot(journal, state, Quantum::Half.budget());
            return;
        }
        // Unopposed, unqualified or indivisible operations use the original
        // turn. A pin neither examines the queue for demand nor starts a clock.
        let _ = advance_task_snapshot(journal, state, RETAINED);
    }
}

fn needs_board(request: &Request) -> bool {
    matches!(
        request,
        Request::Steering { .. } | Request::AppHeads { .. } | Request::Occupant { .. }
    )
}

fn runnable_during_projection(request: &Request) -> bool {
    !needs_board(request) && !matches!(request, Request::Tasks { .. })
}

#[derive(Clone, Copy)]
pub(super) enum PagePhase {
    Facts,
    ColdTaskHeads,
}

#[derive(Clone, Copy)]
enum Quantum {
    Full,
    Half,
    Short,
}

impl Quantum {
    fn budget(self) -> FactReadBudget {
        let divisor = match self {
            Self::Full => return RETAINED,
            Self::Half => 2,
            Self::Short => 4,
        };
        // A smaller turn must still admit every indivisible row admitted by
        // the original byte ceiling.
        FactReadBudget::new(RETAINED.rows() / divisor, RETAINED.decoded_bytes())
            .expect("a fraction of the retained row limit is positive")
    }

    fn after(self, elapsed: Duration) -> Self {
        let evidence = Evidence::Exact(elapsed);
        match self {
            Self::Full | Self::Half
                if Criterion::AtLeast(PRESSURE).assess(&evidence) == Ok(Assessment::Reached) =>
            {
                match self {
                    Self::Full => Self::Half,
                    _ => Self::Short,
                }
            }
            Self::Short | Self::Half
                if Criterion::Below(HEADROOM).assess(&evidence) == Ok(Assessment::Reached) =>
            {
                match self {
                    Self::Short => Self::Half,
                    _ => Self::Full,
                }
            }
            _ => self,
        }
    }
}

#[cfg(test)]
mod tests;
