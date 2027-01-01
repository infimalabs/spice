//! Live replay gives foreground app reads shorter turns on the journal writer.

use std::time::Duration;

use bus::{BusReadError, BusReader, ReplayTurn};
use journal::FactReadBudget;
use kens::contention::Evidence as Wait;
use kens::decision::{Decision, HoldReason, Sample, Tracker, Transition, Unsettled};
use kens::evidence::{Criterion, Evidence};
use wire::Seq;

use super::{CurrentCatchUp, LivePageMode};

const FULL: FactReadBudget = FactReadBudget::RETAINED;
const WAIT_SHARE: u32 = 4;
const HEAVY_WAIT_SHARE: u32 = 2;
const SIGNIFICANT_WAIT: Duration = Duration::from_micros(750);
const QUIET_TURNS: u8 = 2;
type FactPage = journal::crossing::Packed<wire::Envelope<wire::AnyFact>>;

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
    pub(super) fn read(
        &mut self,
        reader: &BusReader,
        admitted: Seq,
        catch_up: CurrentCatchUp,
    ) -> Result<(FactPage, Option<ReplayTurn>), BusReadError> {
        let start = journal::FactPageStart::At(catch_up.next);
        let horizon = catch_up.authority;
        match self {
            Self::Pinned(budget) => reader
                .app_facts(start, horizon, *budget)
                .map(|page| (page, None)),
            Self::Adaptive(replay) => {
                let budget = match replay {
                    Some(replay) => replay.next_budget(admitted, catch_up.steps, catch_up.turn),
                    None => {
                        // Probe the first large turn before committing to a
                        // quantum without any foreground evidence.
                        let large_replay = catch_up.steps == 0
                            && horizon.get() - admitted.get() > FULL.rows() as u64;
                        let quantum = if large_replay {
                            Quantum::Half
                        } else {
                            Quantum::Full
                        };
                        *replay = Some(Replay::new(admitted, quantum));
                        quantum.budget()
                    }
                };
                reader.observed_replay_page(start, horizon, budget)
            }
        }
    }

    pub(super) fn finish(&mut self) {
        if let Self::Adaptive(replay) = self {
            *replay = None;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quantum {
    Full,
    Half,
    Short,
}

impl Quantum {
    fn narrower(self, elapsed: Duration, wait: Duration) -> Self {
        // A long, directly attributed wait need not spend another turn at
        // half size. A moderate wait only buys one step.
        if wait >= (SIGNIFICANT_WAIT * HEAVY_WAIT_SHARE).max(elapsed / HEAVY_WAIT_SHARE) {
            return Self::Short;
        }
        match self {
            Self::Full => Self::Half,
            Self::Half | Self::Short => Self::Short,
        }
    }

    const fn wider(self) -> Self {
        match self {
            Self::Full | Self::Half => Self::Full,
            Self::Short => Self::Half,
        }
    }

    fn budget(self) -> FactReadBudget {
        let divisor = match self {
            Self::Full => return FULL,
            Self::Half => 2,
            Self::Short => 4,
        };
        FactReadBudget::new(FULL.rows() / divisor, FULL.decoded_bytes() / divisor)
            .expect("a fraction of the admitted page work is valid")
    }
}

pub(super) struct Replay {
    tracker: Tracker<Seq>,
    quantum: Quantum,
    quiet_turns: u8,
}

impl Replay {
    fn new(admitted: Seq, quantum: Quantum) -> Self {
        Self {
            tracker: Tracker::new(admitted),
            quantum,
            quiet_turns: 0,
        }
    }

    fn next_budget(
        &mut self,
        admitted: Seq,
        completed_pages: u64,
        turn: Option<ReplayTurn>,
    ) -> FactReadBudget {
        let (target, observed, needed, quiet_turns) = match turn {
            Some(ReplayTurn {
                evidence: Wait::Quiet,
                ..
            }) => {
                let quiet_turns = self.quiet_turns.saturating_add(1);
                (
                    self.quantum.wider(),
                    quiet_turns.into(),
                    QUIET_TURNS.into(),
                    quiet_turns,
                )
            }
            Some(ReplayTurn {
                elapsed,
                evidence: Wait::Contended(wait),
            }) => (
                self.quantum.narrower(elapsed, wait),
                wait.as_nanos(),
                SIGNIFICANT_WAIT.max(elapsed / WAIT_SHARE).as_nanos(),
                0,
            ),
            None
            | Some(ReplayTurn {
                evidence: Wait::Unknown,
                ..
            }) => {
                self.quiet_turns = 0;
                return self.quantum.budget();
            }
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
            if let Decision::Propose(quantum) = decision {
                self.quantum = quantum;
                self.quiet_turns = 0;
            } else {
                self.quiet_turns = quiet_turns;
            }
        }
        self.quantum.budget()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_contention_shrinks_then_quiet_turns_restore_without_counting_retries() {
        let admitted = Seq::new(1).unwrap();
        let mut replay = Replay::new(admitted, Quantum::Full);
        let elapsed = Duration::from_millis(8);
        let reading = |evidence| Some(ReplayTurn { elapsed, evidence });
        let busy = reading(Wait::Contended(Duration::from_millis(3)));
        let quiet = reading(Wait::Quiet);
        let half = Quantum::Half.budget();
        let heavy = reading(Wait::Contended(Duration::from_millis(6)));
        let short = Quantum::Short.budget();
        assert_eq!(replay.next_budget(admitted, 1, busy), half);
        assert_eq!(replay.next_budget(admitted, 2, busy), short);
        assert_eq!(replay.next_budget(admitted, 3, quiet), short);
        assert_eq!(replay.next_budget(admitted, 3, quiet), short);
        assert_eq!(
            replay.next_budget(admitted, 4, reading(Wait::Unknown)),
            short
        );
        assert_eq!(replay.next_budget(admitted, 5, quiet), short);
        assert_eq!(replay.next_budget(admitted, 6, quiet), half);
        assert_eq!(replay.next_budget(admitted, 7, quiet), half);
        assert_eq!(replay.next_budget(admitted, 8, quiet), FULL);
        assert_eq!(replay.next_budget(admitted, 9, heavy), short);
    }
}
