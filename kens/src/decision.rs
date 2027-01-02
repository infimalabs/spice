//! A proposal is advice about one alternative, not an applied change.

use crate::evidence::{Assessment, Criterion, Evidence, Gap, Invalid};

/// An observation of a completed event in the owner's decision scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample<'a, S, T> {
    pub scope: &'a S,
    /// An owner-assigned sequence increasing with distinct events in this scope.
    /// Reusing the latest sequence identifies the same event, not new evidence.
    pub sequence: u64,
    pub evidence: Evidence<T>,
}

/// The condition for moving from the current setting to `target`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition<M, T, R> {
    pub target: M,
    pub criterion: Criterion<T>,
    pub on_overlap: Unsettled<R>,
    pub on_unavailable: Unsettled<R>,
}

/// What the owner permits when evidence does not settle the condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsettled<R> {
    Hold,
    Recheck(R),
    Refuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision<M, R> {
    Hold(HoldReason),
    Recheck {
        gap: Gap,
        at: R,
    },
    /// The entire observation reaches the owner's switching condition.
    Propose(M),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldReason {
    NotReached,
    Unsettled(Gap),
    Duplicate,
    NoTransition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    WrongScope,
    OlderSample,
    AlreadyApplied,
    Invalid(Invalid),
    RequiredEvidence(Gap),
}

/// Retains only event coverage. The owner independently tracks which proposal,
/// if any, it applied. Create a new tracker when the owner changes scope.
#[derive(Debug)]
pub struct Tracker<S> {
    scope: S,
    last: Option<u64>,
}

impl<S: Eq> Tracker<S> {
    pub const fn new(scope: S) -> Self {
        Self { scope, last: None }
    }

    /// Consume an observation when the owner has no transition to evaluate.
    pub fn record_hold(&mut self, scope: &S, sequence: u64) -> Result<HoldReason, Refusal> {
        if scope != &self.scope {
            return Err(Refusal::WrongScope);
        }
        if !self.is_fresh(sequence)? {
            return Ok(HoldReason::Duplicate);
        }
        self.last = Some(sequence);
        Ok(HoldReason::NoTransition)
    }

    /// Evaluate a new event. Refusals do not advance the watermark. A decision,
    /// including a proposal or a recheck, consumes the event but not the setting.
    pub fn decide<M: PartialEq, T: PartialOrd, R>(
        &mut self,
        applied: &M,
        sample: Sample<'_, S, T>,
        transition: Transition<M, T, R>,
    ) -> Result<Decision<M, R>, Refusal> {
        if sample.scope != &self.scope {
            return Err(Refusal::WrongScope);
        }
        if &transition.target == applied {
            return Err(Refusal::AlreadyApplied);
        }
        if !self.is_fresh(sample.sequence)? {
            return Ok(Decision::Hold(HoldReason::Duplicate));
        }
        let assessment = transition
            .criterion
            .assess(&sample.evidence)
            .map_err(Refusal::Invalid)?;
        let decision = match assessment {
            Assessment::Reached => Decision::Propose(transition.target),
            Assessment::NotReached => Decision::Hold(HoldReason::NotReached),
            Assessment::Unsettled(gap) => {
                let policy = match gap {
                    Gap::Overlap => transition.on_overlap,
                    Gap::Unavailable => transition.on_unavailable,
                };
                match policy {
                    Unsettled::Hold => Decision::Hold(HoldReason::Unsettled(gap)),
                    Unsettled::Recheck(at) => Decision::Recheck { gap, at },
                    Unsettled::Refuse => return Err(Refusal::RequiredEvidence(gap)),
                }
            }
        };
        self.last = Some(sample.sequence);
        Ok(decision)
    }

    fn is_fresh(&self, sequence: u64) -> Result<bool, Refusal> {
        match self.last {
            Some(last) if sequence < last => Err(Refusal::OlderSample),
            Some(last) if sequence == last => Ok(false),
            _ => Ok(true),
        }
    }
}
