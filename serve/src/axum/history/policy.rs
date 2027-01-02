use std::time::Duration;

use kens::contention::{Evidence, Observer, Reading, Report};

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
    pub(super) observer: Observer,
    recovery: u64,
}

impl Adaptive {
    pub(super) fn new() -> Self {
        Self {
            observer: Observer::new_shared(),
            recovery: 0,
        }
    }

    pub(super) fn observe(
        &mut self,
        width: HistoryWidth,
        report: Report,
    ) -> Option<(Reading, Option<HistoryWidth>)> {
        let reading = self.observer.accept(report)?;
        let next = match reading.evidence {
            Evidence::Contended(delay) if delay >= DISPATCH_PRESSURE => {
                self.recovery = 0;
                width.narrower()
            }
            Evidence::Quiet if let Some(target) = width.wider() => {
                self.recovery += 1;
                (self.recovery >= RECOVERY_TURNS).then_some(target)
            }
            _ => None,
        };
        Some((reading, next))
    }
}
