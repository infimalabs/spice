//! Lane start failures the lifecycle reports to connected operator apps.

use std::collections::BTreeMap;

use wire::{CanonicalUuid, Outcome, ResidentFault};

/// Publishes each lane's start failure once.
///
/// The lifecycle retries a failed lane on later sweeps, and an unchanged
/// failure would otherwise be reported on every one. A lane reports again
/// after it starts, after it stops being a lifecycle target, or when its
/// failure changes.
#[derive(Debug, Default)]
pub(super) struct FaultReports {
    feed: serve::stream::FaultFeed,
    reported: BTreeMap<CanonicalUuid, ResidentFault>,
}

impl FaultReports {
    /// The broadcast these reports reach operator apps through.
    pub(super) fn feed(&self) -> serve::stream::FaultFeed {
        self.feed.clone()
    }

    /// Report one failure unless its lane already reported exactly it.
    pub(super) fn report(&mut self, fault: ResidentFault) {
        if let Some(lane) = fault.lane {
            if self.reported.get(&lane) == Some(&fault) {
                return;
            }
            self.reported.insert(lane, fault.clone());
        }
        self.feed.publish(fault);
    }

    /// Report the refusal or fault that stopped one lane's start. A retryable
    /// refusal is a transient race the next sweep answers, not a failure.
    pub(super) fn failed(&mut self, lane: CanonicalUuid, failure: &Outcome<()>) {
        let transient = match failure {
            Outcome::Refusal(refusal) => super::start_refusal_is_retryable(refusal.reason()),
            Outcome::Fault(_) => false,
            Outcome::Reply(_) => true,
        };
        if transient {
            return;
        }
        let (reason, detail) = super::super::steering::lifecycle_failure(failure);
        self.report(ResidentFault {
            lane: Some(lane),
            reason,
            detail,
        });
    }

    /// The lane started, so its next failure is news.
    pub(super) fn recovered(&mut self, lane: CanonicalUuid) {
        self.reported.remove(&lane);
    }

    /// Forget lanes the lifecycle no longer tries to start.
    pub(super) fn retain(&mut self, mut target: impl FnMut(CanonicalUuid) -> bool) {
        self.reported.retain(|lane, _| target(*lane));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(byte: u8) -> CanonicalUuid {
        CanonicalUuid::new(uuid::Uuid::from_bytes([byte; 16]))
    }

    fn fault(lane: CanonicalUuid, reason: &str) -> ResidentFault {
        ResidentFault {
            lane: Some(lane),
            reason: reason.to_owned(),
            detail: Some("detail".to_owned()),
        }
    }

    fn drain(
        received: &mut tokio::sync::broadcast::Receiver<std::sync::Arc<ResidentFault>>,
    ) -> Vec<ResidentFault> {
        std::iter::from_fn(|| received.try_recv().ok())
            .map(|fault| (*fault).clone())
            .collect()
    }

    #[test]
    fn an_unchanged_lane_failure_reports_once_until_the_lane_recovers_or_leaves() {
        let mut reports = FaultReports::default();
        let mut received = reports.feed().subscribe();
        let (first, second) = (lane(1), lane(2));

        reports.report(fault(first, "lane::supervisor-start-failed"));
        reports.report(fault(first, "lane::supervisor-start-failed"));
        reports.report(fault(second, "lane::supervisor-start-failed"));
        assert_eq!(
            drain(&mut received),
            [
                fault(first, "lane::supervisor-start-failed"),
                fault(second, "lane::supervisor-start-failed"),
            ],
            "a repeated failure is not news; another lane's is"
        );

        reports.report(fault(first, "lane::trust-required"));
        assert_eq!(
            drain(&mut received),
            [fault(first, "lane::trust-required")],
            "a changed failure reports again"
        );

        reports.recovered(first);
        reports.retain(|lane| lane != second);
        reports.report(fault(first, "lane::trust-required"));
        reports.report(fault(second, "lane::supervisor-start-failed"));
        assert_eq!(
            drain(&mut received),
            [
                fault(first, "lane::trust-required"),
                fault(second, "lane::supervisor-start-failed"),
            ],
            "a recovered lane and a lane that left the targets report afresh"
        );
    }

    #[test]
    fn moved_authority_refusals_are_retried_silently_while_terminal_ones_report() {
        let mut reports = FaultReports::default();
        let mut received = reports.feed().subscribe();
        let refusal = |reason: &str| {
            Outcome::Refusal(wire::Refusal::bare(
                wire::RefusalDiagnostic::new(reason.to_owned(), None, None, None)
                    .with_detail("fixture diagnostic"),
            ))
        };

        reports.failed(lane(1), &refusal("lifecycle::wake-inbox-moved"));
        reports.failed(lane(2), &refusal("lane::session-authority-missing"));
        assert_eq!(
            drain(&mut received)
                .into_iter()
                .map(|fault| (fault.lane, fault.reason))
                .collect::<Vec<_>>(),
            [(Some(lane(2)), "lane::session-authority-missing".to_owned())]
        );
    }
}
