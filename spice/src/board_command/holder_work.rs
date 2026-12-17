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
    if let Some(stamp) = snapshot.facts.reserved_capture_source(lane, root) {
        let task = snapshot
            .answer
            .tasks
            .iter()
            .find(|task| task.statement.body.born == *stamp);
        return Err(refusal(
            "git::handoff-source-reserved",
            Some(task.map_or_else(
                || stamp.to_string(),
                |task| task.statement.body.handle.to_string(),
            )),
            "leave this source worktree intact and retry the task from another clean lane",
        ));
    }
    Ok(())
}

type ParkedChoice = (Option<Seq>, body::TaskParkedCommits);

/// Select one transfer without treating older unreceipted facts as new work.
pub(super) fn parked_choice(
    facts: &bus::TaskFacts,
    task: &TaskStamp,
    latest: Option<Seq>,
) -> Result<Option<ParkedChoice>, ()> {
    let legacy = legacy_parked(facts, latest);
    match (facts.parked_captures(task), legacy) {
        ([], legacy) => Ok(legacy.map(|parked| (None, parked))),
        ([(handoff, parked)], None) => Ok(Some((Some(handoff.lapse), parked.clone()))),
        _ => Err(()),
    }
}

fn legacy_parked(facts: &bus::TaskFacts, latest: Option<Seq>) -> Option<body::TaskParkedCommits> {
    latest.and_then(|head| {
        let fact = &facts.at(head)?.fact;
        if let Some(freed) = fact.read::<body::ClaimFreed>() {
            return freed.parked;
        }
        let lapsed = fact.read::<body::ClaimLapsed>()?;
        if lapsed.capture_source.is_some() {
            return None;
        }
        lapsed.parked
    })
}

pub(super) fn parked_for_claim(
    snapshot: &ValidatedSnapshot,
    selected: &Entry,
) -> Result<Option<ParkedChoice>, Outcome<CommandAnswer>> {
    parked_choice(
        &snapshot.facts,
        selected.born(),
        selected.latest_claim().map(|held| held.claim().fact),
    )
    .map_err(|()| {
        ambiguous_handoff(format!(
            "{} has multiple parked captures",
            selected.handle()
        ))
    })
}

pub(super) fn task_captures<'a>(
    snapshot: &'a ValidatedSnapshot,
    selected: &Entry,
) -> &'a [wire::intent::TaskCapture] {
    snapshot.facts.capture_failures(selected.born())
}

pub(super) fn select_retry<'a>(
    snapshot: &'a ValidatedSnapshot,
    selected: &Entry,
) -> Result<Option<&'a wire::intent::TaskCapture>, Outcome<CommandAnswer>> {
    let capture = match task_captures(snapshot, selected) {
        [] => return Ok(None),
        [capture] => capture,
        captures => {
            return Err(ambiguous_handoff(format!(
                "{} has {} failed captures from different claims",
                selected.handle(),
                captures.len(),
            )));
        }
    };
    if parked_for_claim(snapshot, selected)?.is_some() {
        return Err(ambiguous_handoff(format!(
            "{} has both parked work and an unresolved failed capture",
            selected.handle(),
        )));
    }
    Ok(Some(capture))
}

/// Find the source a failed lapse retained. A missing or moved source refuses
/// before the destination is touched; it does not fall back to an empty claim.
pub(super) fn retry_source(
    host: Host<'_>,
    snapshot: &ValidatedSnapshot,
    selected: &Entry,
) -> Result<Option<(Seq, Source)>, Outcome<CommandAnswer>> {
    let Some(capture) = select_retry(snapshot, selected)? else {
        return Ok(None);
    };
    resolve_capture(host, snapshot, selected.born(), capture)
        .map(|source| Some((capture.lapse, source)))
}

pub(super) enum ExactCapture<'a> {
    Parked(&'a body::TaskParkedCommits),
    Failed(&'a wire::intent::TaskCapture),
}

pub(super) fn explicit_capture<'a>(
    snapshot: &'a ValidatedSnapshot,
    destination: &Entry,
    lapse: Seq,
) -> Result<(&'a TaskStamp, ExactCapture<'a>), Outcome<CommandAnswer>> {
    let (task, capture) = snapshot
        .facts
        .parked_by_lapse(lapse)
        .map(|(task, parked)| (task, ExactCapture::Parked(parked)))
        .or_else(|| {
            snapshot
                .facts
                .capture_by_lapse(lapse)
                .map(|(task, failure)| (task, ExactCapture::Failed(failure)))
        })
        .ok_or_else(|| {
            refusal(
                "git::handoff-not-retained",
                Some(lapse.to_string()),
                "choose a still-retained lapse from `spice task show SOURCE --full`",
            )
        })?;
    let latest = destination.latest_claim().map(|held| held.claim().fact);
    if legacy_parked(&snapshot.facts, latest).is_some()
        || (task != destination.born()
            && (!task_captures(snapshot, destination).is_empty()
                || !snapshot
                    .facts
                    .parked_captures(destination.born())
                    .is_empty()))
    {
        return Err(ambiguous_handoff(format!(
            "{} already has work from a different transfer",
            destination.handle(),
        )));
    }
    Ok((task, capture))
}

pub(super) fn resolve_capture(
    host: Host<'_>,
    snapshot: &ValidatedSnapshot,
    task: &TaskStamp,
    capture: &wire::intent::TaskCapture,
) -> Result<Source, Outcome<CommandAnswer>> {
    if snapshot.answer.tasks.iter().any(|task| {
        task.active_claims()
            .any(|held| held.claim.body.lane == capture.lane)
    }) {
        return Err(handoff_refusal(format!(
            "the outgoing lane {} holds another claim",
            capture.lane
        )));
    }
    let source = capture
        .failure
        .worktree
        .as_deref()
        .ok_or_else(|| "the lapse could not identify its original worktree".to_owned())
        .and_then(|worktree| {
            find_source(
                host,
                snapshot,
                task,
                capture.lane,
                capture.claimed,
                Some(worktree),
            )
        });
    source.map_err(|reason| {
        handoff_refusal(format!(
            "{}; original capture refused: {}",
            reason, capture.failure.reason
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

pub(super) fn ambiguous_handoff(detail: String) -> Outcome<CommandAnswer> {
    refusal(
        "git::handoff-ambiguous",
        Some(detail),
        "leave the source worktrees intact; inspect the source task, then run `spice task capture DEST --from-handoff LAPSE` from a clean lane",
    )
}
