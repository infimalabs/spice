use std::time::Duration;

use kens::decision::{Decision, Sample, Tracker, Transition, Unsettled};
use kens::evidence::{Criterion, Evidence};

/// How this surface selects the next-start cap for tape scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryPolicy {
    /// Respond to foreground dispatch pressure at the shared blocking pool.
    Adaptive,
    /// Use the supplied legal width without observing foreground work.
    Pinned(HistoryWidth),
}

/// A positive number of starts within the hard history scan ceiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryWidth(usize);

impl HistoryWidth {
    const MIN: Self = Self(1);
    pub(super) const MAX: Self = Self(4);

    /// Admit a caller-supplied cap inside Serve's hard history bounds.
    #[must_use]
    pub fn new(reads: usize) -> Option<Self> {
        (Self::MIN.0..=Self::MAX.0)
            .contains(&reads)
            .then_some(Self(reads))
    }

    pub(super) const fn get(self) -> usize {
        self.0
    }

    fn narrower(self) -> Option<Self> {
        (self != Self::MIN).then(|| Self(self.0 - 1))
    }

    fn wider(self) -> Option<Self> {
        (self != Self::MAX).then(|| Self(self.0 + 1))
    }
}

/// Tolerate normal dispatch jitter; a tape scan can hold a thread far longer.
const DISPATCH_PRESSURE: Duration = Duration::from_millis(4);
const RECOVERY_TURNS: u64 = 2;

#[derive(Debug)]
pub(super) struct Adaptive {
    pub(super) epoch: u64,
    pub(super) completed: u64,
    pending: usize,
    recovery: u64,
    sequence: u64,
    tracker: Tracker<u64>,
}

impl Adaptive {
    pub(super) const fn new(epoch: u64) -> Self {
        Self {
            epoch,
            completed: 0,
            pending: 0,
            recovery: 0,
            sequence: 0,
            tracker: Tracker::new(epoch),
        }
    }

    pub(super) fn queued(&mut self) {
        self.pending += 1;
    }

    pub(super) fn dispatched(
        &mut self,
        width: HistoryWidth,
        completed_at_submission: u64,
        delay: Duration,
    ) -> Option<HistoryWidth> {
        self.pending -= 1;
        if self.completed == completed_at_submission {
            return None;
        }
        let Some(target) = width.narrower() else {
            // At the floor there is no proposal to reset the recovery state.
            if delay >= DISPATCH_PRESSURE {
                self.recovery = 0;
            }
            return None;
        };
        self.propose(width, target, delay, Criterion::AtLeast(DISPATCH_PRESSURE))
    }

    pub(super) fn scan_completed(
        &mut self,
        width: HistoryWidth,
        started_in: Option<u64>,
    ) -> Option<HistoryWidth> {
        self.completed += 1;
        let target = width.wider()?;
        // Finishing work from an earlier, larger width is not a quiet turn at
        // the width we're trying now.
        if self.pending != 0 || started_in != Some(self.epoch) {
            return None;
        }
        self.recovery += 1;
        self.propose(
            width,
            target,
            self.recovery,
            Criterion::AtLeast(RECOVERY_TURNS),
        )
    }

    fn propose<T: PartialOrd>(
        &mut self,
        width: HistoryWidth,
        target: HistoryWidth,
        observation: T,
        criterion: Criterion<T>,
    ) -> Option<HistoryWidth> {
        self.sequence += 1;
        let decision = self.tracker.decide(
            &width,
            Sample {
                scope: &self.epoch,
                sequence: self.sequence,
                evidence: Evidence::Exact(observation),
            },
            Transition::<_, _, ()> {
                target,
                criterion,
                on_overlap: Unsettled::Hold,
                on_unavailable: Unsettled::Hold,
            },
        );
        match decision.expect("history observes distinct ordered events at one width") {
            Decision::Propose(width) => Some(width),
            _ => None,
        }
    }
}
