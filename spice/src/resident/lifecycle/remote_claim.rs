//! Finished remote Git steps of automatic claims, kept for their lane's next
//! attempt or abandoned when no claim will consume them.

use super::*;

impl Runtime {
    /// Keep a claim's finished remote step for its lane's next attempt.
    pub(in crate::resident) fn finish_remote(
        &mut self,
        lane: CanonicalUuid,
        finished: crate::board_command::Finished,
        diagnostic: &mut dyn std::io::Write,
    ) {
        self.launching.remove(&lane);
        if let Some(replaced) = self.finished.insert(lane, finished) {
            abandon(replaced, diagnostic);
        }
    }

    /// Abandon every kept claim step before the resident goes dark.
    pub(in crate::resident) fn abandon_remote(&mut self, diagnostic: &mut dyn std::io::Write) {
        for (_, finished) in std::mem::take(&mut self.finished) {
            abandon(finished, diagnostic);
        }
    }
}

/// Abandon kept claim steps for lanes no longer awaiting a wake.
pub(super) fn abandon_untargeted(
    finished: &mut BTreeMap<CanonicalUuid, crate::board_command::Finished>,
    targets: &[Target],
    diagnostic: &mut dyn std::io::Write,
) {
    let stale = finished.extract_if(.., |lane, _| {
        targets.iter().all(|target| target.lane != *lane)
    });
    for (_, finished) in stale {
        abandon(finished, diagnostic);
    }
}

/// Restore Git state a finished claim step prepared for a claim that will not
/// commit.
pub(super) fn abandon(
    finished: crate::board_command::Finished,
    diagnostic: &mut dyn std::io::Write,
) {
    if let Err(error) = finished.abandon() {
        let _ = writeln!(
            diagnostic,
            "lifecycle abandoned claim preparation was not restored: {error}"
        );
    }
}
