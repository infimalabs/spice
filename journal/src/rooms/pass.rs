//! Immediate final-holder decisions are available only to accepted nested Designs.

use wire::{
    Actor, AnyFact, Phase, Seq,
    body::{TaskArrived, TaskRoundCompleted},
    rooms::{
        DecisionOutcome, ExecutionAuthorization, PreparationDecided, PreparationDecision,
        RoomSource,
    },
};

use super::{Authority, Refusal, unsound};

pub(super) fn admit_public_route(
    actor: &Actor,
    route: wire::rooms::ProposalDecisionRoute,
) -> Result<(), Refusal> {
    use wire::rooms::ProposalDecisionRoute as Route;
    match (actor, route) {
        (Actor::Principal(_), Route::Owner | Route::OperatorTakeover)
        | (Actor::Lane(_), Route::Peer | Route::LastResort) => Ok(()),
        _ => unsound("a root Design decision route must name the authenticated actor kind"),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Row<'a> {
    pub(crate) seq: Seq,
    pub(crate) cause: Option<Seq>,
    pub(crate) actor: &'a Actor,
    pub(crate) fact: &'a AnyFact,
}

impl Row<'_> {
    fn directly_follows(self, previous: Self) -> bool {
        self.actor == previous.actor
            && self.cause == Some(previous.seq)
            && previous.seq.get().checked_add(1) == Some(self.seq.get())
    }
}

#[derive(Default)]
pub(crate) struct Recent<'a> {
    last: Option<Row<'a>>,
    prior: Option<Row<'a>>,
    public_decision: Option<Row<'a>>,
}

impl<'a> Recent<'a> {
    pub(crate) fn observe(&mut self, row: Row<'a>) {
        self.prior = self.last.replace(row);
        if row.fact.kind() == wire::FactKind::PreparationDecided
            && row
                .fact
                .read::<PreparationDecided>()
                .is_some_and(|fact| fact.route.is_some())
        {
            self.public_decision = Some(row);
        }
    }

    pub(super) fn admit_decision(
        &self,
        authority: &impl Authority,
        row: Row<'_>,
        decision: &PreparationDecision,
    ) -> Result<Seq, Refusal> {
        let refused = || {
            Refusal::Unsound(
                "a lane decision requires its own final arrival under a selected nested Design"
                    .to_owned(),
            )
        };
        let (Some(pass), Some(arrival)) = (self.last, self.prior) else {
            return Err(refused());
        };
        let completed = pass.fact.read::<TaskRoundCompleted>().ok_or_else(refused)?;
        let finished = arrival.fact.read::<TaskArrived>().ok_or_else(refused)?;
        let controller = &decision.decision.controller;
        if !matches!(row.actor, Actor::Lane(_))
            || !row.directly_follows(pass)
            || !pass.directly_follows(arrival)
            || decision.source
                != (RoomSource::Journal {
                    fact: wire::SequenceCode::new(pass.seq.get()),
                })
            || completed.phase != Phase::Design
            || finished.phase != Phase::Design
            || completed.task != *controller
            || finished.task != *controller
            || finished.operation.is_none()
            || finished.round != completed.round
            || !covers_arrival(&completed, &finished, row.actor)
            || !pins_submission(&completed, decision)
            || !local_outcome(&finished, &decision.outcome)
        {
            return Err(refused());
        }
        if !accepted_holder(authority, &finished, row.actor)? {
            return Err(refused());
        }
        Ok(finished.claimed)
    }

    pub(super) fn admit_authorization(
        &self,
        row: Row<'_>,
        authorization: &ExecutionAuthorization,
    ) -> Result<(), Refusal> {
        if self.public_decision.is_some_and(|source| {
            row.cause == Some(source.seq)
                && row.actor == source.actor
                && source
                    .fact
                    .read::<PreparationDecided>()
                    .is_some_and(|decided| decided.decision.decision == authorization.decision)
        }) {
            return Ok(());
        }
        if self.last.is_some_and(|previous| {
            matches!(row.actor, Actor::Lane(_))
                && row.directly_follows(previous)
                && previous
                    .fact
                    .read::<PreparationDecided>()
                    .is_some_and(|decided| decided.decision.decision == authorization.decision)
        }) {
            return Ok(());
        }
        unsound("a lane authorization must belong to its own admitted Design decision")
    }
}

fn accepted_holder(
    authority: &impl Authority,
    arrival: &TaskArrived,
    actor: &Actor,
) -> Result<bool, Refusal> {
    let task = &arrival.task;
    let Some(selection) = authority.task(task)?.flatten() else {
        return Ok(false);
    };
    Ok(authority
        .task_intent(task)?
        .flatten()
        .is_some_and(wire::TaskIntent::is_design)
        && authority
            .task_intent(&selection.parent)?
            .flatten()
            .is_some_and(wire::TaskIntent::is_design)
        && authority.selected_by(task, &selection.parent)?
        && authority.active_claims(task)?.iter().any(|claim| {
            claim.actor == *actor
                && claim.claimed == arrival.claimed
                && claim.lane == arrival.lane
                && claim.occupant == arrival.occupant
        }))
}

fn covers_arrival(completed: &TaskRoundCompleted, finished: &TaskArrived, actor: &Actor) -> bool {
    completed.participants.iter().any(|participant| {
        participant.actor == *actor
            && participant.claimed == finished.claimed
            && participant.occupant == finished.occupant
            && participant.lane == finished.lane
    })
}

fn pins_submission(completed: &TaskRoundCompleted, decision: &PreparationDecision) -> bool {
    completed.proposal.as_ref().is_some_and(|proposal| {
        proposal.statement == decision.basis.statement && proposal.outputs == decision.basis.outputs
    })
}

/// Local authority is admitted only when the decision and its direct effect
/// share the same write. Operator decisions retain their historical form.
pub(crate) fn require_consequence(row: Row<'_>, next: Option<Row<'_>>) -> Result<(), Refusal> {
    let Some(decision) = row
        .fact
        .read::<PreparationDecided>()
        .filter(|decided| decided.route.is_none() && matches!(row.actor, Actor::Lane(_)))
        .map(|fact| fact.decision)
    else {
        return Ok(());
    };
    if next.is_some_and(|next| {
        if next.cause != Some(row.seq) {
            return false;
        }
        match decision.outcome {
            DecisionOutcome::Resolved { .. } => next
                .fact
                .read::<wire::rooms::ExecutionAuthorized>()
                .is_some_and(|fact| fact.authorization.decision == decision.decision),
            _ => next
                .fact
                .read::<wire::body::TaskConcluded>()
                .is_some_and(|fact| {
                    fact.task == decision.decision.controller
                        && DecisionOutcome::finish(fact.conclusion) == decision.outcome
                }),
        }
    }) {
        Ok(())
    } else {
        unsound(
            "a nested Design decision must commit its authorization or finish in the same write",
        )
    }
}

fn local_outcome(arrival: &TaskArrived, outcome: &DecisionOutcome) -> bool {
    match (arrival.design_outcome, outcome) {
        (None, DecisionOutcome::Resolved { outputs, .. }) => {
            !outputs.is_empty()
                && outputs
                    .iter()
                    .all(|output| output.verdict == wire::rooms::OutputVerdict::Accepted)
        }
        (Some(wire::body::DesignOutcome::Delivered), DecisionOutcome::Concluded { note }) => {
            let text = arrival.validation.trim();
            note.as_deref() == (!text.is_empty()).then_some(text)
        }
        (Some(wire::body::DesignOutcome::Failed), DecisionOutcome::Collapsed { reason }) => {
            reason == arrival.validation.trim()
        }
        _ => false,
    }
}
