//! The Git preparation an explicit claim runs, as owned inputs a resident can
//! hand to its remote worker.

use super::*;
use crate::board_command::holder_work;

/// The Git preparation an explicit claim runs on its lane, owning every input
/// it reads so a resident can run it as a remote step.
#[derive(Debug)]
pub(super) enum Preparation {
    /// Adopt the lane's loose commits into a captured implementation.
    Adopt,
    /// Restore the task's parked work, or advance a clean lane.
    Task(Option<wire::body::TaskParkedCommits>),
    /// Retry work from the outgoing lane rather than treating a failed copy as empty.
    Carry {
        source: holder_work::Source,
        adopt_if_clean: bool,
    },
}

impl Preparation {
    fn steal(
        displaced: Option<holder_work::Source>,
        retry: Option<holder_work::Source>,
        parked: Option<body::TaskParkedCommits>,
        selected: &Entry,
    ) -> Result<Self, Outcome<CommandAnswer>> {
        if let Some(source) = displaced {
            if retry.is_some() || parked.is_some() {
                return Err(holder_work::ambiguous_handoff(format!(
                    "{} has retained work as well as an active outgoing claim",
                    selected.handle(),
                )));
            }
            return Ok(Self::Carry {
                source,
                adopt_if_clean: true,
            });
        }
        Ok(match retry {
            Some(source) => Self::Carry {
                source,
                adopt_if_clean: false,
            },
            None if parked.is_some() => Self::Task(parked),
            None => Self::Adopt,
        })
    }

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
            Self::Carry {
                source,
                adopt_if_clean,
            } => {
                let parked = source.capture(ambient)?;
                if adopt_if_clean && parked.is_none() {
                    spice::task_git::prepare_explicit_claim(lane, ambient)
                } else {
                    spice::task_git::prepare_task_claim(lane, ambient, parked.as_ref())
                }
            }
        }
    }
}

/// A steal refuses rather than dropping work it cannot capture.
fn displaced_holder(
    resident: Host<'_>,
    snapshot: &ValidatedSnapshot,
    selected: &Entry,
) -> Result<Option<holder_work::Source>, Outcome<CommandAnswer>> {
    selected
        .displaced_by_steal()
        .map(|victim| {
            holder_work::find_source(
                resident,
                snapshot,
                selected.born(),
                victim.claim().lane,
                victim.claimed(),
                None,
            )
            .map_err(holder_work::handoff_refusal)
        })
        .transpose()
}

pub(super) struct RetainedWork {
    pub(super) lapse: Option<Seq>,
    pub(super) parked: Option<body::TaskParkedCommits>,
    pub(super) retry: Option<holder_work::Source>,
}

impl RetainedWork {
    pub(super) fn resolve(
        resident: Host<'_>,
        snapshot: &ValidatedSnapshot,
        selected: &Entry,
        possession: Possession,
    ) -> Result<Self, Outcome<CommandAnswer>> {
        if let Possession::Handoff(lapse) = possession {
            let (task, capture) = holder_work::explicit_capture(snapshot, selected, lapse)?;
            let (parked, retry) = match capture {
                holder_work::ExactCapture::Parked(parked) => (Some(parked.clone()), None),
                holder_work::ExactCapture::Failed(failed) => (
                    None,
                    Some(holder_work::resolve_capture(
                        resident, snapshot, task, failed,
                    )?),
                ),
            };
            return Ok(Self {
                lapse: Some(lapse),
                parked,
                retry,
            });
        }
        let parked = holder_work::parked_for_claim(snapshot, selected)?;
        if let Some((lapse, source)) = holder_work::retry_source(resident, snapshot, selected)? {
            return Ok(Self {
                lapse: Some(lapse),
                parked: None,
                retry: Some(source),
            });
        }
        let (lapse, parked) = parked.map_or((None, None), |(lapse, parked)| (lapse, Some(parked)));
        Ok(Self {
            lapse,
            parked,
            retry: None,
        })
    }
}

pub(super) fn prepare_named_work(
    resident: Host<'_>,
    snapshot: &ValidatedSnapshot,
    selected: &Entry,
    possession: Possession,
    retry: Option<holder_work::Source>,
    parked: Option<body::TaskParkedCommits>,
    planning_capture: bool,
) -> Result<Preparation, Outcome<CommandAnswer>> {
    if possession == Possession::Steal {
        return Preparation::steal(
            displaced_holder(resident, snapshot, selected)?,
            retry,
            parked,
            selected,
        );
    }
    Ok(match retry {
        Some(source) => Preparation::Carry {
            source,
            adopt_if_clean: false,
        },
        None if possession == Possession::Capture && parked.is_none() && !planning_capture => {
            Preparation::Adopt
        }
        None => Preparation::Task(parked),
    })
}

pub(super) fn rollback_claim(
    prepared: Option<spice::task_git::ClaimPreparation>,
    outcome: Outcome<CommandAnswer>,
) -> Outcome<CommandAnswer> {
    if let Some(prepared) = prepared
        && let Err(error) = prepared.rollback()
    {
        return task_git_outcome(error);
    }
    outcome
}
