use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};

use journal::crossing::intent::{BoardProjectionPage, BoardProjectionStatus};

/// A read or copy racing the sole writer may miss the sample, but cannot turn
/// an older page into the latest completed one or delay the writer's turn.
#[derive(Debug, Default)]
pub(in crate::runtime) struct Publication {
    generation: AtomicU64,
    page: Mutex<Option<(u64, BoardProjectionPage)>>,
}

impl Publication {
    pub(super) fn publish(&self, page: BoardProjectionPage) {
        let generation = self
            .generation
            .fetch_add(1, Ordering::Release)
            .wrapping_add(1);
        if let Ok(mut slot) = self.page.try_lock() {
            *slot = Some((generation, page));
        }
    }

    pub(in crate::runtime) fn read(&self) -> BoardProjectionStatus {
        use BoardProjectionStatus as Status;
        match self.page.try_lock() {
            Ok(slot) => match (*slot, self.generation.load(Ordering::Acquire)) {
                (Some((published, page)), current) if published == current => {
                    Status::Completed { page }
                }
                (None, 0) => Status::NoCompletedPage,
                _ => Status::PublicationUnavailable,
            },
            Err(TryLockError::WouldBlock) => Status::PublicationBusy,
            Err(TryLockError::Poisoned(_)) => Status::PublicationUnavailable,
        }
    }
}

#[cfg(test)]
#[test]
fn a_missed_publication_cannot_report_the_previous_page_as_last() {
    use journal::crossing::Seq;
    use journal::crossing::intent::{BoardProjectionProgress, BoardProjectionReason};

    let publication = Publication::default();
    let first = BoardProjectionPage {
        target: Some(Seq::FIRST),
        progress: BoardProjectionProgress::TrustHeads {
            before: 0,
            through: 0,
        },
        budget_rows: journal::FactReadBudget::RETAINED.rows(),
        next_budget_rows: None,
        reason: BoardProjectionReason::Incumbent,
    };
    publication.publish(first);
    let newer = BoardProjectionPage {
        target: Seq::new(Seq::FIRST.get() + 1),
        ..first
    };
    let reader = publication.page.lock().unwrap();
    publication.publish(newer);
    assert_eq!(publication.read(), BoardProjectionStatus::PublicationBusy);
    drop(reader);
    assert_eq!(
        publication.read(),
        BoardProjectionStatus::PublicationUnavailable
    );
    publication.publish(newer);
    assert_eq!(
        publication.read(),
        BoardProjectionStatus::Completed { page: newer }
    );
}
