//! The Git preparation an explicit claim runs, as owned inputs a resident can
//! hand to its remote worker.

use super::*;

/// The Git preparation an explicit claim runs on its lane, owning every input
/// it reads so a resident can run it as a remote step.
#[derive(Debug)]
pub(super) enum Preparation {
    /// Adopt the lane's loose commits into a captured implementation.
    Adopt,
    /// Restore the task's parked work, or advance a clean lane.
    Task(Option<wire::body::TaskParkedCommits>),
    /// Carry the displaced holder's work, read from its lane; `Err` names why
    /// none can be carried.
    Steal(Result<Option<(Repository, Option<GitBoundary>)>, String>),
}

impl Preparation {
    pub(super) fn run(
        self,
        lane: &Repository,
        ambient: &Ambient,
    ) -> Result<spice::task_git::ClaimPreparation, spice::task_git::Error> {
        match self {
            Self::Adopt => spice::task_git::prepare_explicit_claim(lane, ambient),
            Self::Task(parked) => {
                spice::task_git::prepare_task_claim(lane, ambient, parked.as_ref())
            }
            Self::Steal(holder) => {
                let carried = holder.and_then(|holder| {
                    holder
                        .map(|(holder, opening)| {
                            crate::board_command::holder_work::copy_lane_work(
                                &holder,
                                ambient,
                                opening.as_ref(),
                            )
                        })
                        .transpose()
                        .map(Option::flatten)
                });
                match carried {
                    Ok(Some(work)) => {
                        spice::task_git::prepare_task_claim(lane, ambient, Some(&work))
                    }
                    Ok(None) => spice::task_git::prepare_explicit_claim(lane, ambient),
                    Err(reason) => spice::task_git::prepare_explicit_claim(lane, ambient).map(
                        |mut prepared| {
                            prepared.uncarried = Some(reason);
                            prepared
                        },
                    ),
                }
            }
        }
    }
}

/// The displaced holder's lane and opening boundary, whose unpublished
/// commits and dirty work a steal copies; `Err` names why none can be carried.
pub(super) fn displaced_holder(
    resident: Host<'_>,
    snapshot: &ValidatedSnapshot,
    selected: &Entry,
) -> Result<Option<(Repository, Option<GitBoundary>)>, String> {
    let Some(victim) = selected.displaced_by_steal() else {
        return Ok(None);
    };
    let Some(won) = snapshot
        .facts
        .at(victim.claimed())
        .and_then(|envelope| envelope.fact.read::<body::ClaimWon>())
    else {
        return Ok(None);
    };
    let Some(row) = snapshot
        .answer
        .residency
        .body
        .lanes
        .iter()
        .find(|row| row.lane == won.lane)
    else {
        return Ok(None);
    };
    crate::board_command::holder_work::holder_lane(resident, &row.worktree)
        .map(|lane| Some((lane, won.git)))
}
