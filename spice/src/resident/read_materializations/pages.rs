//! Live replay gives foreground app reads shorter turns on the journal writer.

use bus::{BusReadError, BusReader};
use journal::FactReadBudget;
use kens::decision::{Decision, HoldReason, Sample, Tracker, Transition, Unsettled};
use kens::evidence::{Criterion, Evidence};
use wire::Seq;

use super::LivePageMode;

const FULL: FactReadBudget = FactReadBudget::RETAINED;
const FOREGROUND_DIVISOR: usize = 4;
const QUIET_TURNS: u8 = 2;

pub(super) enum PagePolicy {
    Pinned(FactReadBudget),
    Adaptive(Option<Replay>),
}

impl From<LivePageMode> for PagePolicy {
    fn from(mode: LivePageMode) -> Self {
        match mode {
            LivePageMode::Pinned(budget) => Self::Pinned(budget),
            LivePageMode::Adaptive => Self::Adaptive(None),
        }
    }
}

impl PagePolicy {
    pub(super) fn next(
        &mut self,
        reader: &BusReader,
        admitted: Seq,
        completed_pages: u64,
    ) -> Result<(Option<Seq>, FactReadBudget), BusReadError> {
        match self {
            Self::Pinned(budget) => reader.cursor().map(|cursor| (cursor, *budget)),
            Self::Adaptive(replay) => {
                let (cursor, reads) = reader.catch_up_cursor()?;
                // Count arrivals served between successive replay barriers, not
                // app callers still blocked on the board's independent index.
                let budget = if cursor.is_some_and(|cursor| cursor > admitted) {
                    match replay {
                        Some(replay) => replay.next_budget(admitted, completed_pages, reads),
                        None => {
                            *replay = Some(Replay::new(admitted, reads));
                            FULL
                        }
                    }
                } else {
                    FULL
                };
                Ok((cursor, budget))
            }
        }
    }

    pub(super) fn finish(&mut self) {
        if let Self::Adaptive(replay) = self {
            *replay = None;
        }
    }
}

#[derive(PartialEq, Eq)]
enum Quantum {
    Full,
    Short,
}

pub(super) struct Replay {
    tracker: Tracker<Seq>,
    previous_reads: u64,
    quantum: Quantum,
    quiet_turns: u8,
}

impl Replay {
    fn new(admitted: Seq, foreground_reads: u64) -> Self {
        Self {
            tracker: Tracker::new(admitted),
            previous_reads: foreground_reads,
            quantum: Quantum::Full,
            quiet_turns: 0,
        }
    }

    fn next_budget(&mut self, admitted: Seq, completed_pages: u64, reads: u64) -> FactReadBudget {
        let competing = reads != self.previous_reads;
        let quiet_turns = if competing {
            0
        } else {
            self.quiet_turns.saturating_add(1)
        };
        let (target, observed, needed) = match self.quantum {
            Quantum::Full => (Quantum::Short, u8::from(competing), 1),
            Quantum::Short => (Quantum::Full, quiet_turns, QUIET_TURNS),
        };
        let decision = self.tracker.decide(
            &self.quantum,
            Sample {
                scope: &admitted,
                sequence: completed_pages,
                evidence: Evidence::Exact(observed),
            },
            Transition {
                target,
                criterion: Criterion::AtLeast(needed),
                on_overlap: Unsettled::<()>::Hold,
                on_unavailable: Unsettled::Hold,
            },
        );
        if let Ok(decision) = decision
            && decision != Decision::Hold(HoldReason::Duplicate)
        {
            self.previous_reads = reads;
            self.quiet_turns = quiet_turns;
            if let Decision::Propose(quantum) = decision {
                self.quantum = quantum;
            }
        }
        match self.quantum {
            Quantum::Full => FULL,
            Quantum::Short => FactReadBudget::new(
                FULL.rows() / FOREGROUND_DIVISOR,
                FULL.decoded_bytes() / FOREGROUND_DIVISOR,
            )
            .expect("a fraction of the admitted page work is valid"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_does_not_consume_foreground_evidence_for_the_next_completed_page() {
        let admitted = Seq::new(1).unwrap();
        let mut replay = Replay::new(admitted, 0);
        let shortened = replay.next_budget(admitted, 1, 1);
        assert!(shortened.rows() < FULL.rows());
        assert_eq!(replay.next_budget(admitted, 2, 1), shortened);
        assert_eq!(replay.next_budget(admitted, 2, 2), shortened);
        assert_eq!(replay.next_budget(admitted, 3, 2), shortened);
        assert_eq!(replay.next_budget(admitted, 4, 2), shortened);
        assert_eq!(replay.next_budget(admitted, 5, 2), FULL);
    }
}
