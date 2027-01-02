//! Live replay gives foreground app reads shorter turns on the journal writer.

use std::time::Duration;

use bus::{BusReadError, BusReader, ReplayTurn};
use journal::FactReadBudget;
use kens::contention::Evidence as Wait;
use kens::decision::{Decision, HoldReason, Sample, Tracker, Transition, Unsettled};
use kens::evidence::{Criterion, Evidence};
use wire::Seq;
use wire::intent::{ReplayAdjustment, ReplayPageReason, ReplayReading};

use super::{CompletedPage, CurrentCatchUp, LivePageMode};

const FULL: FactReadBudget = FactReadBudget::RETAINED;
const WAIT_SHARE: u32 = 4;
const HEAVY_WAIT_SHARE: u32 = 2;
const SIGNIFICANT_WAIT: Duration = Duration::from_micros(750);
const QUIET_TURNS: u8 = 2;
type FactPage = journal::crossing::Packed<wire::Envelope<wire::AnyFact>>;

#[derive(Debug)]
pub(super) struct PageChoice {
    pub(super) budget: FactReadBudget,
    pub(super) reason: ReplayPageReason,
}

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
    ) -> Result<(FactPage, Option<ReplayTurn>, PageChoice), BusReadError> {
        let start = journal::FactPageStart::At(catch_up.next);
        let horizon = catch_up.authority;
        match self {
            Self::Pinned(budget) => reader.app_facts(start, horizon, *budget).map(|page| {
                (
                    page,
                    None,
                    PageChoice {
                        budget: *budget,
                        reason: ReplayPageReason::Pinned,
                    },
                )
            }),
            Self::Adaptive(replay) => {
                let choice = match replay {
                    Some(replay) => replay.next_budget(admitted, catch_up.steps, catch_up.last),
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
                        PageChoice {
                            budget: quantum.budget(),
                            reason: ReplayPageReason::Initial,
                        }
                    }
                };
                reader
                    .observed_replay_page(start, horizon, choice.budget)
                    .map(|(page, turn)| (page, turn, choice))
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
        last: Option<CompletedPage>,
    ) -> PageChoice {
        let Some((source, turn)) = last.and_then(|page| page.turn.map(|turn| (page.span, turn)))
        else {
            return self.hold_without_reading(
                admitted,
                completed_pages,
                ReplayPageReason::Missing {
                    source: last.map(|page| page.span),
                },
            );
        };
        let (target, reading, observed, needed, quiet_turns) = match turn.evidence {
            Wait::Quiet => {
                let quiet_turns = self.quiet_turns.saturating_add(1);
                (
                    self.quantum.wider(),
                    ReplayReading::Quiet {
                        consecutive: quiet_turns,
                        required: QUIET_TURNS,
                    },
                    quiet_turns.into(),
                    QUIET_TURNS.into(),
                    quiet_turns,
                )
            }
            Wait::Contended(wait) => {
                let elapsed = turn.elapsed;
                let required = SIGNIFICANT_WAIT.max(elapsed / WAIT_SHARE);
                (
                    self.quantum.narrower(elapsed, wait),
                    ReplayReading::Contended {
                        elapsed,
                        wait,
                        required,
                    },
                    wait.as_nanos(),
                    required.as_nanos(),
                    0,
                )
            }
            Wait::Unknown => {
                return self.hold_without_reading(
                    admitted,
                    completed_pages,
                    ReplayPageReason::Inconclusive { source },
                );
            }
        };
        let decision = if target == self.quantum {
            self.tracker
                .record_hold(&admitted, completed_pages)
                .map(Decision::Hold)
        } else {
            self.tracker.decide(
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
            )
        };
        let adjustment = match decision {
            Ok(Decision::Propose(quantum)) => {
                self.quantum = quantum;
                self.quiet_turns = 0;
                match reading {
                    ReplayReading::Quiet { .. } => ReplayAdjustment::Restored,
                    ReplayReading::Contended { .. } => ReplayAdjustment::Narrowed,
                }
            }
            Ok(Decision::Hold(HoldReason::Duplicate)) | Err(_) => ReplayAdjustment::Ineligible,
            Ok(_) => {
                self.quiet_turns = quiet_turns;
                ReplayAdjustment::Held
            }
        };
        PageChoice {
            budget: self.quantum.budget(),
            reason: ReplayPageReason::Observed {
                source,
                reading,
                adjustment,
            },
        }
    }

    fn hold_without_reading(
        &mut self,
        admitted: Seq,
        completed_pages: u64,
        reason: ReplayPageReason,
    ) -> PageChoice {
        if self.tracker.record_hold(&admitted, completed_pages) == Ok(HoldReason::NoTransition) {
            self.quiet_turns = 0;
        }
        PageChoice {
            budget: self.quantum.budget(),
            reason,
        }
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
        let span = wire::intent::ReplayPageSpan {
            sequence: 1,
            start: Seq::new(2).unwrap(),
            target: Seq::new(2048).unwrap(),
            through: Seq::new(257).unwrap(),
        };
        let reading = |evidence| {
            Some(CompletedPage {
                span,
                turn: Some(ReplayTurn { elapsed, evidence }),
            })
        };
        let busy = reading(Wait::Contended(Duration::from_millis(3)));
        let quiet = reading(Wait::Quiet);
        let half = Quantum::Half.budget();
        let heavy = reading(Wait::Contended(Duration::from_millis(6)));
        let short = Quantum::Short.budget();
        let mut choose = |sequence, last: Option<CompletedPage>| {
            replay.next_budget(
                admitted,
                sequence,
                last.map(|mut page| {
                    page.span.sequence = sequence;
                    page
                }),
            )
        };
        let first = choose(1, busy);
        assert_eq!(first.budget, half);
        assert_eq!(
            first.reason,
            ReplayPageReason::Observed {
                source: span,
                reading: ReplayReading::Contended {
                    elapsed,
                    wait: Duration::from_millis(3),
                    required: Duration::from_millis(2),
                },
                adjustment: ReplayAdjustment::Narrowed,
            }
        );
        assert_eq!(choose(2, busy).budget, short);
        assert_eq!(choose(3, quiet).budget, short);
        assert!(matches!(
            choose(3, quiet).reason,
            ReplayPageReason::Observed {
                adjustment: ReplayAdjustment::Ineligible,
                ..
            }
        ));
        let unknown = choose(4, reading(Wait::Unknown));
        assert_eq!(unknown.budget, short);
        assert!(matches!(
            unknown.reason,
            ReplayPageReason::Inconclusive {
                source: wire::intent::ReplayPageSpan { sequence: 4, .. }
            }
        ));
        assert_eq!(choose(5, quiet).budget, short);
        let recovered = choose(6, quiet);
        assert_eq!(recovered.budget, half);
        assert!(matches!(
            recovered.reason,
            ReplayPageReason::Observed {
                reading: ReplayReading::Quiet {
                    consecutive: 2,
                    required: 2
                },
                adjustment: ReplayAdjustment::Restored,
                ..
            }
        ));
        assert_eq!(choose(7, quiet).budget, half);
        assert_eq!(choose(8, quiet).budget, FULL);
        assert_eq!(choose(9, heavy).budget, short);
    }

    fn completed_page(sequence: u64, evidence: Option<Wait>) -> CompletedPage {
        CompletedPage {
            span: wire::intent::ReplayPageSpan {
                sequence,
                start: Seq::new(2).unwrap(),
                target: Seq::new(2048).unwrap(),
                through: Seq::new(257).unwrap(),
            },
            turn: evidence.map(|evidence| ReplayTurn {
                elapsed: Duration::from_millis(8),
                evidence,
            }),
        }
    }

    #[test]
    fn contention_at_the_shortest_budget_breaks_recovery_once() {
        let admitted = Seq::new(1).unwrap();
        let mut replay = Replay::new(admitted, Quantum::Short);
        let quiet = Some(Wait::Quiet);
        let busy = Some(Wait::Contended(Duration::from_millis(3)));
        let mut choose = |scope, sequence, reading| {
            replay.next_budget(scope, sequence, Some(completed_page(sequence, reading)))
        };
        let short = Quantum::Short.budget();
        assert_eq!(choose(admitted, 1, quiet).budget, short);
        let held = choose(admitted, 2, busy);
        assert_eq!(held.budget, short);
        assert!(matches!(
            held.reason,
            ReplayPageReason::Observed {
                adjustment: ReplayAdjustment::Held,
                ..
            }
        ));
        let duplicate = choose(admitted, 2, quiet);
        assert_eq!(duplicate.budget, short);
        assert!(matches!(
            duplicate.reason,
            ReplayPageReason::Observed {
                adjustment: ReplayAdjustment::Ineligible,
                ..
            }
        ));
        assert_eq!(choose(admitted, 3, quiet).budget, short);
        for (scope, sequence, reading) in [
            (admitted, 2, quiet),
            (admitted, 3, quiet),
            (admitted, 2, busy),
            (admitted, 3, busy),
            (Seq::new(2).unwrap(), 4, quiet),
            (Seq::new(2).unwrap(), 4, busy),
        ] {
            let refused = choose(scope, sequence, reading);
            assert_eq!(refused.budget, short);
            assert!(matches!(
                refused.reason,
                ReplayPageReason::Observed {
                    adjustment: ReplayAdjustment::Ineligible,
                    ..
                }
            ));
        }
        assert_eq!(choose(admitted, 4, quiet).budget, Quantum::Half.budget());
    }

    #[test]
    fn unavailable_turns_break_recovery_only_once_in_the_active_scope() {
        let admitted = Seq::new(1).unwrap();
        for unavailable in [None, Some(Wait::Unknown)] {
            let mut replay = Replay::new(admitted, Quantum::Short);
            let quiet = Some(Wait::Quiet);
            let mut choose = |scope, sequence, reading| {
                replay.next_budget(scope, sequence, Some(completed_page(sequence, reading)))
            };
            let short = Quantum::Short.budget();
            assert_eq!(choose(admitted, 1, quiet).budget, short);
            assert_eq!(choose(admitted, 2, unavailable).budget, short);
            assert_eq!(choose(admitted, 2, quiet).budget, short);
            assert_eq!(choose(admitted, 3, quiet).budget, short);
            assert_eq!(choose(admitted, 2, unavailable).budget, short);
            assert_eq!(choose(admitted, 3, unavailable).budget, short);
            assert_eq!(choose(Seq::new(2).unwrap(), 4, unavailable).budget, short);
            assert_eq!(choose(admitted, 4, quiet).budget, Quantum::Half.budget());
        }
    }
}
