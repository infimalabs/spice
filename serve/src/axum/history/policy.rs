use kens::decision::{Decision, Sample, Tracker, Transition, Unsettled};
use kens::evidence::{Criterion, Evidence};

/// How this surface selects the next-start cap for tape scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryPolicy {
    /// Respond to admitted foreground work on this surface.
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
}

/// Overlapping work, not the cost of the last ping or the size of one page.
/// One isolated foreground request does not reduce width; recovery requires
/// the current surface's observed foreground work to drain completely.
const CONTENDED: usize = 2;

#[derive(Debug)]
pub(super) struct Adaptive {
    epoch: u64,
    foreground: Option<usize>,
    sequence: u64,
    tracker: Tracker<u64>,
}

impl Adaptive {
    pub(super) const fn new(epoch: u64) -> Self {
        Self {
            epoch,
            foreground: None,
            sequence: 0,
            tracker: Tracker::new(epoch),
        }
    }

    pub(super) fn target(&mut self, current: HistoryWidth, foreground: usize) -> HistoryWidth {
        if self.foreground == Some(foreground) {
            return current;
        }
        self.foreground = Some(foreground);
        self.sequence += 1;
        let (target, criterion) = if current == HistoryWidth::MIN
            || (current != HistoryWidth::MAX && foreground < CONTENDED)
        {
            (HistoryWidth::MAX, Criterion::AtMost(0))
        } else {
            (HistoryWidth::MIN, Criterion::AtLeast(CONTENDED))
        };
        let decision = self.tracker.decide(
            &current,
            Sample {
                scope: &self.epoch,
                sequence: self.sequence,
                evidence: Evidence::Exact(foreground),
            },
            Transition::<_, _, ()> {
                target,
                criterion,
                on_overlap: Unsettled::Hold,
                on_unavailable: Unsettled::Hold,
            },
        );
        match decision.expect("local foreground samples have one monotonic scope") {
            Decision::Propose(width) => width,
            _ => current,
        }
    }
}
