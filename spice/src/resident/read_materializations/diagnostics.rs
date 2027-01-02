use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};

use wire::intent::ReplayStatus;

/// One disposable observation. A reader never holds the generation's publication
/// lock. If copying races publication, neither side waits and a missed write
/// cannot expose the previous observation under the new revision.
pub(super) struct Diagnostics {
    revision: AtomicU64,
    slot: Mutex<(u64, ReplayStatus)>,
}

impl Diagnostics {
    pub(super) const fn new() -> Self {
        Self {
            revision: AtomicU64::new(0),
            slot: Mutex::new((0, ReplayStatus::InitialReplay)),
        }
    }

    /// Called only by the owner while its step lock serializes publishers.
    pub(super) fn publish(&self, status: ReplayStatus) {
        let revision = self
            .revision
            .fetch_add(1, Ordering::Release)
            .wrapping_add(1);
        if let Ok(mut slot) = self.slot.try_lock() {
            *slot = (revision, status);
        }
    }

    pub(super) fn read(&self) -> ReplayStatus {
        match self.slot.try_lock() {
            Ok(slot) if slot.0 == self.revision.load(Ordering::Acquire) => slot.1,
            Err(TryLockError::WouldBlock) => ReplayStatus::PublicationBusy,
            Ok(_) | Err(TryLockError::Poisoned(_)) => ReplayStatus::PublicationUnavailable,
        }
    }
}

#[cfg(test)]
#[test]
fn a_missed_publication_never_revives_retired_evidence() {
    let diagnostics = Diagnostics::new();
    let reader = diagnostics.slot.lock().unwrap();
    assert_eq!(diagnostics.read(), ReplayStatus::PublicationBusy);
    diagnostics.publish(ReplayStatus::PolicyChanged);
    drop(reader);
    assert_eq!(diagnostics.read(), ReplayStatus::PublicationUnavailable);
    diagnostics.publish(ReplayStatus::NoCompletedLivePage);
    assert_eq!(diagnostics.read(), ReplayStatus::NoCompletedLivePage);
}
