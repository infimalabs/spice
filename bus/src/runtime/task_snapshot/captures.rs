//! Handoff captures outlive the claim heads the journal prunes on a new win.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use journal::crossing::body::{ClaimLapsed, TaskCaptureSource, TaskParkedCommits};
use journal::crossing::intent::{TaskCapture, TaskParkedHandoff};
use journal::crossing::{Actor, CanonicalUuid, Seq, TaskStamp};

use super::{Indexes, TaskFacts};

type ParkedCapture = (TaskParkedHandoff, TaskParkedCommits);
pub(super) type ParkedCaptures = HashMap<TaskStamp, Vec<ParkedCapture>>;

impl Indexes {
    pub(super) fn record_capture(&mut self, lapse: Seq, actor: &Actor, ended: ClaimLapsed) {
        // Older successful lapses used the last claim head as their receipt.
        // Indexing those facts again could resurrect already replayed work.
        if let Some(source) = ended.capture_source
            && let Some(parked) = ended.parked
        {
            Arc::make_mut(&mut self.parked_captures)
                .entry(ended.task)
                .or_default()
                .push((TaskParkedHandoff { lapse, source }, parked));
            return;
        }
        let Some(failure) = ended.capture_failure else {
            return;
        };
        let source = ended.capture_source.or_else(|| {
            // Older lapse facts named only the occupant. A lane actor can hold
            // at most one claim, so its current win on this task supplies the
            // missing reference before a later win replaces it.
            let Actor::Lane(lane) = *actor else {
                return None;
            };
            let (claimed, task, _) = self.claims.get(actor)?;
            (task == &ended.task).then_some(TaskCaptureSource {
                claimed: *claimed,
                lane,
            })
        });
        if let Some(source) = source {
            Arc::make_mut(&mut self.capture_failures)
                .entry(ended.task)
                .or_default()
                .push(TaskCapture {
                    lane: source.lane,
                    claimed: source.claimed,
                    lapse,
                    failure,
                });
        }
    }

    fn locate_capture(&self, lapse: Seq) -> Option<(&TaskStamp, usize)> {
        self.capture_failures.iter().find_map(|(task, captures)| {
            captures
                .iter()
                .position(|capture| capture.lapse == lapse)
                .map(|index| (task, index))
        })
    }

    fn locate_parked(
        &self,
        lapse: Seq,
        preferred: Option<&TaskStamp>,
    ) -> Option<(&TaskStamp, usize)> {
        let position =
            |row: &[ParkedCapture]| row.iter().position(|(handoff, _)| handoff.lapse == lapse);
        if let Some((task, row)) =
            preferred.and_then(|task| self.parked_captures.get_key_value(task))
            && let Some(index) = position(row)
        {
            return Some((task, index));
        }
        self.parked_captures
            .iter()
            .find_map(|(task, row)| position(row).map(|index| (task, index)))
    }

    pub(super) fn consume_capture(&mut self, destination: &TaskStamp, lapse: Seq) {
        if let Some((task, index)) = self
            .locate_parked(lapse, Some(destination))
            .map(|(task, index)| (task.clone(), index))
        {
            let parked = Arc::make_mut(&mut self.parked_captures);
            let row = parked.get_mut(&task).expect("observed parked row");
            row.remove(index);
            if row.is_empty() {
                parked.remove(&task);
            }
            return;
        }
        let Some((task, index)) = self
            .locate_capture(lapse)
            .map(|(task, index)| (task.clone(), index))
        else {
            return;
        };
        let failures = Arc::make_mut(&mut self.capture_failures);
        let row = failures.get_mut(&task).expect("observed failed row");
        row.remove(index);
        if row.is_empty() {
            failures.remove(&task);
        }
    }
}

impl TaskFacts {
    /// Successful captures awaiting a durable replay receipt.
    #[must_use]
    pub fn parked_captures(&self, task: &TaskStamp) -> &[(TaskParkedHandoff, TaskParkedCommits)] {
        self.indexes
            .parked_captures
            .get(task)
            .map_or(&[], Vec::as_slice)
    }

    /// Identify a successful parked capture by its repository-wide lapse position.
    #[must_use]
    pub fn parked_by_lapse(&self, lapse: Seq) -> Option<(&TaskStamp, &TaskParkedCommits)> {
        let (task, index) = self.indexes.locate_parked(lapse, None)?;
        Some((task, &self.parked_captures(task)[index].1))
    }

    /// Failed captures not yet consumed by an exact successor win.
    #[must_use]
    pub fn capture_failures(&self, task: &TaskStamp) -> &[TaskCapture] {
        self.indexes
            .capture_failures
            .get(task)
            .map_or(&[], Vec::as_slice)
    }

    /// Identify an unresolved capture by its repository-wide lapse position.
    #[must_use]
    pub fn capture_by_lapse(&self, lapse: Seq) -> Option<(&TaskStamp, &TaskCapture)> {
        let (task, index) = self.indexes.locate_capture(lapse)?;
        Some((task, &self.capture_failures(task)[index]))
    }

    /// The oldest unresolved capture reserving this lane or worktree.
    #[must_use]
    pub fn reserved_capture_source(&self, lane: CanonicalUuid, root: &Path) -> Option<&TaskStamp> {
        self.indexes
            .capture_failures
            .iter()
            .filter_map(|(task, captures)| {
                captures
                    .iter()
                    .find(|capture| {
                        capture.lane == lane
                            || capture.failure.worktree.as_deref().map(Path::new) == Some(root)
                    })
                    .map(|capture| (capture.lapse, task))
            })
            .min_by_key(|(lapse, _)| *lapse)
            .map(|(_, task)| task)
    }
}
