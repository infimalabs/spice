//! Closing one shared phase round from its durable arrivals.
//!
//! Ordinary rounds close when their arrival barrier is met. A Design round
//! must close through its final validated arrival, never through a change
//! in staffing.

use std::borrow::Borrow;
use std::error::Error;
use std::fmt;
use std::num::NonZeroU32;

use journal::{BuildError, FactCause, JournalWrite, PendingFact};
use wire::{AnyFact, Instant, Phase, Seq, TaskStamp, body};

use crate::{Entry, PhaseRefusal, Transition, TransitionKind};

/// What a round's accepted arrivals contribute to its completion: every
/// participant in arrival order, and a disposition only if all brought one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoundEvidence {
    participants: Vec<body::RoundParticipant>,
    disposition: RoundDisposition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum RoundDisposition {
    Empty,
    Agreed(body::PlanDisposition),
    Conflicting,
    Constructive,
}

impl RoundEvidence {
    /// Read and check every accepted arrival of `entry`'s current round
    /// through `fact`, which answers the retained fact at a position.
    ///
    /// # Errors
    ///
    /// Refuses an arrival whose fact is absent, is not `task::arrived`, or
    /// names another task, round, claim, or lane than its completion head.
    /// A failing `fact` answers [`RoundError::Read`].
    pub fn read<B, E>(
        entry: &Entry,
        mut fact: impl FnMut(Seq) -> Result<Option<B>, E>,
    ) -> Result<Self, RoundError<E>>
    where
        B: Borrow<AnyFact>,
    {
        let completion = entry.completion();
        let mut evidence = Self {
            participants: Vec::with_capacity(completion.arrivals.len() + 1),
            disposition: RoundDisposition::Empty,
        };
        for arrival in &completion.arrivals {
            let found = fact(arrival.fact)
                .map_err(RoundError::Read)?
                .ok_or(RoundError::Missing(arrival.fact))?;
            let arrived = found
                .borrow()
                .read::<body::TaskArrived>()
                .ok_or(RoundError::NotArrival(arrival.fact))?;
            if arrived.task != *entry.born()
                || arrived.round != completion.round
                || arrived.claimed != arrival.claimed
                || arrived.lane != arrival.lane
            {
                return Err(RoundError::Disagrees(arrival.fact));
            }
            evidence.arrive(
                body::RoundParticipant {
                    claimed: arrival.claimed,
                    actor: arrival.actor.clone(),
                    lane: arrival.lane,
                    occupant: arrived.occupant,
                    validation: arrived.validation,
                    git: arrived.git,
                    source: arrived.source,
                },
                arrived.disposition,
            );
        }
        Ok(evidence)
    }

    /// Add a participant arriving in the same write. Construction takes
    /// precedence even when earlier participants disagreed.
    pub fn arrive(
        &mut self,
        participant: body::RoundParticipant,
        disposition: Option<body::PlanDisposition>,
    ) {
        match (&self.disposition, disposition) {
            (_, None) => self.disposition = RoundDisposition::Constructive,
            (RoundDisposition::Empty, Some(current)) => {
                self.disposition = RoundDisposition::Agreed(current);
            }
            (RoundDisposition::Agreed(prior), Some(current)) if *prior != current => {
                self.disposition = RoundDisposition::Conflicting;
            }
            _ => {}
        }
        self.participants.push(participant);
    }
}

/// One satisfied round ready to close: its evidence and the ladder transition
/// after it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Closure {
    task: TaskStamp,
    phase: Phase,
    round: Seq,
    participants: Vec<body::RoundParticipant>,
    disposition: Option<body::PlanDisposition>,
    proposal: Option<wire::rooms::SubmittedPass>,
    transition: Transition,
    completion: wire::CompletionHead,
}

impl Closure {
    /// The ordinary closure `post` owes after a staffing change. A Design
    /// can only close when `done` adds its final validated arrival.
    ///
    /// # Errors
    ///
    /// Refuses as [`RoundEvidence::read`] and [`Self::new`] do.
    pub fn owed<B, E>(
        post: &Entry,
        at: Instant,
        fact: impl FnMut(Seq) -> Result<Option<B>, E>,
    ) -> Result<Option<Self>, RoundError<E>>
    where
        B: Borrow<AnyFact>,
    {
        if !closure_ready(
            post,
            post.completion().target(&post.workflow().phase),
            post.is_held(),
        ) {
            return Ok(None);
        }
        let evidence = RoundEvidence::read(post, fact)?;
        Self::new(post, evidence, at).map(Some)
    }

    /// Whether releasing this actor's claim can close the ordinary round using
    /// existing arrivals. This previews staffing only; actual settlement
    /// still validates the arrival evidence.
    #[must_use]
    pub fn may_close_on_release(entry: &Entry, actor: &wire::Actor) -> bool {
        let mut active = entry.active_claims();
        if active
            .next()
            .is_none_or(|held| held.claim().actor != *actor)
            || active.next().is_some()
        {
            return false;
        }
        let completion = entry.completion();
        let phase = &entry.workflow().phase;
        let target = completion
            .retraction(phase, completion.arrivals.len())
            .unwrap_or_else(|| completion.target(phase));
        closure_ready(entry, target, false)
    }

    /// Close `entry`'s current round with `evidence`, advancing its ladder as
    /// the agreed disposition directs.
    ///
    /// # Errors
    ///
    /// Refuses conflicting dispositions in a round without construction, or
    /// when the workflow cannot leave the completed round.
    pub fn new<E>(
        entry: &Entry,
        evidence: RoundEvidence,
        at: Instant,
    ) -> Result<Self, RoundError<E>> {
        let disposition = match evidence.disposition {
            RoundDisposition::Agreed(disposition) => Some(disposition),
            RoundDisposition::Conflicting => return Err(RoundError::DispositionConflict),
            RoundDisposition::Empty | RoundDisposition::Constructive => None,
        };
        let transition =
            Transition::after_round(entry, at, disposition.is_some()).map_err(RoundError::Phase)?;
        Ok(Self {
            task: entry.born().clone(),
            phase: entry.workflow().phase,
            round: entry.completion().round,
            participants: evidence.participants,
            disposition,
            proposal: None,
            transition,
            completion: entry.completion().clone(),
        })
    }

    /// Record the exact proposal validated by the final Design arrival.
    #[must_use]
    pub fn with_proposal(mut self, proposal: Option<wire::rooms::SubmittedPass>) -> Self {
        self.proposal = proposal;
        self
    }

    /// The workflow change this closure commits.
    #[must_use]
    pub const fn transition(&self) -> &Transition {
        &self.transition
    }

    /// Append the round's completion, its phase change when the ladder
    /// advances, and the next workflow head, caused by `cause`. A Design pass
    /// leaves the workflow in place and reopens the round. Answers the
    /// completion fact.
    ///
    /// # Errors
    ///
    /// Returns the journal's build error when a fact cannot be staged.
    pub fn append(
        self,
        write: &mut JournalWrite,
        next: Option<Box<str>>,
        cause: FactCause,
    ) -> Result<PendingFact, BuildError> {
        let status = if self.transition.next().status.is_pending() {
            body::TaskCompletionStatus::Pending
        } else {
            body::TaskCompletionStatus::Completed
        };
        let completed = write.fact(
            body::TaskRoundCompleted {
                task: self.task.clone(),
                phase: self.phase,
                round: self.round,
                participants: self.participants,
                status,
                next,
                disposition: self.disposition,
                proposal: self.proposal,
            },
            cause,
        )?;
        let workflow_fact = match self.transition.kind() {
            TransitionKind::Advance { to, .. } => write.fact(
                body::TaskPhased {
                    task: self.task.clone(),
                    phase: *to,
                },
                FactCause::Pending(completed),
            )?,
            TransitionKind::Complete { .. } => completed,
            TransitionKind::Pass { .. } => {
                let completion = self.completion;
                write.completion_head(self.task, completed, move |fact| completion.reopened(fact));
                return Ok(completed);
            }
        };
        let workflow = self.transition.next().clone();
        write.workflow_head(self.task, workflow_fact, move |_| workflow);
        Ok(completed)
    }
}

fn is_design_pass(entry: &Entry) -> bool {
    wire::intent::is_open_design(entry.statement().intent, entry.workflow())
}

fn closure_ready(entry: &Entry, target: NonZeroU32, held: bool) -> bool {
    !held && !is_design_pass(entry) && entry.completion().arrivals.len() >= target.get() as usize
}

/// Whether a staffing change would leave a Design with no final holder
/// and no capacity for one. Reopen its arrival accounting in that write.
#[must_use]
pub fn restart_design_after_staffing(post: &Entry, completion: &wire::CompletionHead) -> bool {
    full_unheld_design(post, completion, post.is_held())
}

fn full_unheld_design(entry: &Entry, completion: &wire::CompletionHead, held: bool) -> bool {
    is_design_pass(entry)
        && !held
        && completion.arrivals.len() >= completion.target(&entry.workflow().phase).get() as usize
}

/// Withdraw a join-grown target slot on release. If that or an earlier
/// target edit leaves a Design's round full but unsubmitted, reopen its
/// arrivals without losing its room evidence or work.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Retraction {
    task: TaskStamp,
    phase: Phase,
    target: Option<NonZeroU32>,
    completion: wire::CompletionHead,
    restart: bool,
}

impl Retraction {
    /// What staffing the entry owes once a claim has ended.
    #[must_use]
    pub fn owed(post: &Entry) -> Option<Self> {
        Self::with_active(post, post.active_claims().count())
    }

    /// What a Design owes when its deferring holder releases a claim.
    #[must_use]
    pub fn after_design_deferral(entry: &Entry, actor: &wire::Actor) -> Option<Self> {
        if !is_design_pass(entry) {
            return None;
        }
        let active = entry
            .active_claims()
            .filter(|held| held.claim().actor != *actor)
            .count();
        Self::with_active(entry, active)
    }

    fn with_active(post: &Entry, active: usize) -> Option<Self> {
        let phase = post.workflow().phase;
        let held = active != 0;
        let occupied = active + post.completion().arrivals.len();
        let target = post.completion().retraction(&phase, occupied);
        if target.is_none() && !full_unheld_design(post, post.completion(), held) {
            return None;
        }
        let mut completion = post.completion().clone();
        if let Some(target) = target {
            completion.set_target(phase, target);
        }
        let restart = full_unheld_design(post, &completion, held);
        if restart {
            completion.arrivals.clear();
        }
        Some(Self {
            task: post.born().clone(),
            phase,
            target,
            completion,
            restart,
        })
    }

    /// `post` with the resulting staffing and arrivals.
    #[must_use]
    pub fn apply(&self, post: Entry) -> Entry {
        post.with_completion(self.completion.clone())
    }

    /// Append the resulting completion head, recording any target reduction
    /// as a consequence of the release.
    ///
    /// # Errors
    ///
    /// Returns the journal's build error when the fact cannot be staged.
    pub fn append(self, write: &mut JournalWrite, released: PendingFact) -> Result<(), BuildError> {
        let fact = match self.target {
            Some(target) => write.fact(
                body::CompletionTargeted {
                    task: self.task.clone(),
                    phase: self.phase,
                    target,
                },
                FactCause::Pending(released),
            )?,
            None => released,
        };
        let completion = self.completion;
        let restart = self.restart;
        write.completion_head(self.task, fact, move |fact| {
            if restart {
                completion.reopened(fact)
            } else {
                completion
            }
        });
        Ok(())
    }
}

/// Why a round's evidence cannot close it.
#[derive(Debug)]
pub enum RoundError<E> {
    /// The fact source failed.
    Read(E),
    /// An accepted arrival names a fact the source does not hold.
    Missing(Seq),
    /// An accepted arrival names a fact that is not `task::arrived`.
    NotArrival(Seq),
    /// An arrival fact names another task, round, claim, or lane than its
    /// completion head.
    Disagrees(Seq),
    /// A round without construction records different Plan dispositions.
    DispositionConflict,
    /// The workflow cannot leave the completed round.
    Phase(PhaseRefusal),
}

impl<E: fmt::Display> fmt::Display for RoundError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "round evidence read failed: {error}"),
            Self::Missing(fact) => write!(formatter, "arrival fact {fact} is absent"),
            Self::NotArrival(fact) => write!(formatter, "fact {fact} is not task::arrived"),
            Self::Disagrees(fact) => write!(
                formatter,
                "arrival fact {fact} disagrees with its completion head"
            ),
            Self::DispositionConflict => {
                formatter.write_str("one shared round retained conflicting Plan dispositions")
            }
            Self::Phase(error) => write!(formatter, "completed round cannot advance: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for RoundError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            Self::Phase(error) => Some(error),
            Self::Missing(_)
            | Self::NotArrival(_)
            | Self::Disagrees(_)
            | Self::DispositionConflict => None,
        }
    }
}
