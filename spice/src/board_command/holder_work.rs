//! Work an involuntarily released holder leaves in its lane, copied for the
//! task's next claim without touching that lane.

use super::*;

/// A task's outgoing worktree and the Git boundary of its exact claim.
#[derive(Debug)]
pub(crate) struct Source {
    lane: Repository,
    opening: Option<GitBoundary>,
    claimed: Seq,
}

impl Source {
    pub(crate) fn resolve(
        host: Host<'_>,
        facts: &bus::TaskFacts,
        row: &wire::LaneResidency,
        task: &TaskStamp,
        claimed: Seq,
    ) -> Result<Self, String> {
        let won = facts
            .at(claimed)
            .and_then(|envelope| envelope.fact.read::<body::ClaimWon>())
            .filter(|won| won.task == *task && won.lane == row.lane)
            .ok_or_else(|| format!("the outgoing claim {claimed} has no matching opening fact"))?;
        let lane = automatic_lifecycle::lane_repository(host, &row.worktree).map_err(|_| {
            format!(
                "{} no longer names the outgoing worktree in this repository",
                row.worktree
            )
        })?;
        Ok(Self {
            lane,
            opening: won.git,
            claimed,
        })
    }

    pub(crate) fn capture(
        &self,
        ambient: &Ambient,
    ) -> Result<Option<body::TaskParkedCommits>, spice::task_git::Error> {
        spice::task_git::copy_parked(&self.lane, ambient, self.opening.as_ref()).map_err(|error| {
            spice::task_git::Error::handoff_capture(self.lane.worktree_root(), self.claimed, &error)
        })
    }
}

/// An unresolved handoff keeps new tasks out of the source worktree. A clean
/// lane may retry the original task, but cannot claim unrelated source bytes.
pub(super) fn guard_destination(
    snapshot: &ValidatedSnapshot,
    lane: wire::CanonicalUuid,
    root: &std::path::Path,
) -> Result<(), Outcome<CommandAnswer>> {
    let reserved = snapshot.answer.tasks.iter().find(|task| {
        task.capture_failure.as_ref().is_some_and(|failure| {
            failure.worktree.as_deref().map(std::path::Path::new) == Some(root)
                || task
                    .latest_claim()
                    .is_some_and(|held| held.claim.body.lane == lane)
        })
    });
    if let Some(task) = reserved {
        return Err(refusal(
            "git::handoff-source-reserved",
            Some(task.statement.body.handle.to_string()),
            "leave this source worktree intact and retry the task from another clean lane",
        ));
    }
    Ok(())
}

pub(super) fn failed_capture<'a>(
    snapshot: &'a ValidatedSnapshot,
    selected: &Entry,
) -> Option<(&'a BoardTask, &'a body::TaskCaptureFailure)> {
    let task = snapshot
        .answer
        .tasks
        .iter()
        .find(|task| task.statement.body.born == *selected.born())?;
    task.capture_failure.as_ref().map(|failure| (task, failure))
}

/// Find the source a failed lapse retained. A missing or moved source refuses
/// before the destination is touched; it does not fall back to an empty claim.
pub(super) fn retry_source(
    host: Host<'_>,
    snapshot: &ValidatedSnapshot,
    selected: &Entry,
) -> Result<Option<Source>, Outcome<CommandAnswer>> {
    let Some((task, failure)) = failed_capture(snapshot, selected) else {
        return Ok(None);
    };
    let claim = &task
        .latest_claim()
        .expect("a capture failure has a lapsed claim")
        .claim
        .body;
    if snapshot.answer.tasks.iter().any(|task| {
        task.active_claims()
            .any(|held| held.claim.body.lane == claim.lane)
    }) {
        return Err(handoff_refusal(format!(
            "the outgoing lane {} holds another claim",
            claim.lane
        )));
    }
    let source = failure
        .worktree
        .as_deref()
        .ok_or_else(|| "the lapse could not identify its original worktree".to_owned())
        .and_then(|worktree| {
            find_source(
                host,
                snapshot,
                selected.born(),
                claim.lane,
                claim.claimed,
                Some(worktree),
            )
        });
    source.map(Some).map_err(|reason| {
        handoff_refusal(format!(
            "{}; original capture refused: {}",
            reason, failure.reason
        ))
    })
}

pub(super) fn find_source(
    host: Host<'_>,
    snapshot: &ValidatedSnapshot,
    task: &TaskStamp,
    lane: wire::CanonicalUuid,
    claimed: Seq,
    worktree: Option<&str>,
) -> Result<Source, String> {
    let row = snapshot
        .answer
        .residency
        .body
        .lanes
        .iter()
        .find(|row| row.lane == lane)
        .ok_or_else(|| format!("the outgoing lane {lane} has no recorded worktree"))?;
    if let Some(worktree) = worktree
        && worktree != row.worktree
    {
        return Err(format!(
            "the outgoing lane no longer names worktree {worktree}"
        ));
    }
    Source::resolve(host, &snapshot.facts, row, task, claimed)
}

pub(super) fn handoff_refusal(detail: String) -> Outcome<CommandAnswer> {
    refusal(
        "git::handoff-source-unavailable",
        Some(detail),
        "repair the outgoing worktree and retry the original task from another clean lane",
    )
}
