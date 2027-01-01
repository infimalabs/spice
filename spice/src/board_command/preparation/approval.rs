//! Frozen root ownership and the live eligibility check shared by intake and commit.

use std::collections::{BTreeMap, BTreeSet};

use wire::CanonicalUuid;
use wire::principal::PrincipalRole;
use wire::rooms::{ProposalApproval, ProposalDecisionRoute as Route, ProposalDuty, SubmittedPass};

use super::*;

pub(super) fn freeze(
    snapshot: &bus::TaskSnapshot,
    design: &journal::TaskHeads,
    outputs: &[&journal::TaskHeads],
    submitter: &Actor,
) -> Result<Option<ProposalApproval>, Outcome<CommandAnswer>> {
    let stamp = &design.statement().body().born;
    if let Some(parent) = &design.statement().body().preparation
        && snapshot.task_heads(&parent.parent).is_some_and(|heads| {
            heads
                .statement()
                .body()
                .intent
                .is_some_and(wire::TaskIntent::is_design)
        })
        && snapshot
            .facts()
            .execution_acceptance(stamp, &parent.parent)
            .is_some()
    {
        return Ok(None);
    }
    let facts = snapshot.facts();
    let approval = match facts.task_creator(stamp) {
        Some(Actor::Principal(principal)) => ProposalApproval::Operator {
            principal: *principal,
        },
        Some(Actor::Spice) => ProposalApproval::OperatorRecovery,
        Some(Actor::Lane(creator)) => {
            let birth = facts.iter().find_map(|row| {
                row.fact
                    .read::<body::TaskAdded>()
                    .filter(|added| added.task == *stamp)
            });
            let Some(team) = birth.and_then(|added| added.creation.creator_team()) else {
                // A retained lane-born Design without a recorded team must not
                // transfer rights to the lane's current team.
                return Ok(Some(ProposalApproval::OperatorRecovery));
            };
            let revisions: BTreeMap<_, _> = std::iter::once(design)
                .chain(outputs.iter().copied())
                .map(|heads| (&heads.statement().body().born, heads.statement().position()))
                .collect();
            let mut authors = BTreeSet::from([*creator]);
            if let Actor::Lane(lane) = submitter {
                authors.insert(*lane);
            }
            let round = design.completion().body().round;
            for row in facts.iter() {
                let Actor::Lane(lane) = row.actor else {
                    continue;
                };
                if row.fact.revised_tasks().any(|task| {
                    revisions
                        .get(task)
                        .is_some_and(|position| row.seq <= *position)
                }) || (row.fact.kind() == wire::FactKind::TaskArrived
                    && row
                        .fact
                        .read::<body::TaskArrived>()
                        .is_some_and(|arrived| arrived.task == *stamp && arrived.round == round))
                {
                    authors.insert(lane);
                }
            }
            ProposalApproval::Team { team, authors }
        }
        None => {
            return Err(store_fault(
                "preparation::creation-missing",
                format!("Design {stamp} has no recorded creator"),
            ));
        }
    };
    Ok(Some(approval))
}

fn team_member(row: &wire::LaneResidency, team: CanonicalUuid) -> bool {
    row.team == team
        && (row.occupant.is_some() && row.disposition == "occupied"
            || row.occupant.is_none() && row.disposition == "vacant")
}

fn independent<'a>(
    residency: &'a wire::ResidencyHead,
    team: CanonicalUuid,
    authors: &'a BTreeSet<CanonicalUuid>,
) -> impl Iterator<Item = &'a wire::LaneResidency> {
    residency
        .lanes
        .iter()
        .filter(move |row| team_member(row, team) && !authors.contains(&row.lane))
}

fn duty(
    approval: &ProposalApproval,
    actor: &Actor,
    operator: bool,
    residency: &wire::ResidencyHead,
    held: impl Fn(CanonicalUuid) -> bool,
) -> ProposalDuty {
    match approval {
        ProposalApproval::Operator { principal } => {
            if operator && *actor == Actor::Principal(*principal) {
                ProposalDuty::Owner
            } else {
                ProposalDuty::AwaitingOwner
            }
        }
        ProposalApproval::OperatorRecovery => {
            if operator {
                ProposalDuty::Takeover
            } else {
                ProposalDuty::NeedsOperator
            }
        }
        ProposalApproval::Team { team, authors } => {
            let has_peer = independent(residency, *team, authors).any(|row| !held(row.lane));
            if operator {
                return if has_peer {
                    ProposalDuty::Takeover
                } else {
                    ProposalDuty::TakeoverWithoutPeer
                };
            }
            if let Actor::Lane(lane) = actor
                && residency.lanes.iter().any(|row| {
                    row.lane == *lane
                        && row.occupant.is_some()
                        && team_member(row, *team)
                        && !held(row.lane)
                })
            {
                if !authors.contains(lane) {
                    return ProposalDuty::Peer;
                }
                if !has_peer {
                    return ProposalDuty::LastResort;
                }
            }
            if has_peer {
                ProposalDuty::AwaitingPeer
            } else {
                ProposalDuty::NeedsOperator
            }
        }
    }
}

fn route(
    approval: &ProposalApproval,
    actor: &Actor,
    operator: bool,
    residency: &wire::ResidencyHead,
    takeover: bool,
    held: impl Fn(CanonicalUuid) -> bool,
) -> Option<Route> {
    match (duty(approval, actor, operator, residency, held), takeover) {
        (ProposalDuty::Owner, false) => Some(Route::Owner),
        (ProposalDuty::Peer, false) => Some(Route::Peer),
        (ProposalDuty::LastResort, false) => Some(Route::LastResort),
        (duty, true) if duty.takeover() => Some(Route::OperatorTakeover),
        _ => None,
    }
}

pub(in crate::board_command) fn decorate(
    bus: &Bus,
    snapshot: &bus::TaskSnapshot,
    actor: &Actor,
    residency: &wire::ResidencyHead,
    rows: &mut [BoardTask],
) -> Result<(), Outcome<CommandAnswer>> {
    if !rows.iter().any(|row| row.design_proposal.is_some()) {
        return Ok(());
    }
    let operator = is_operator(bus, actor)?;
    for row in rows {
        row.design_decision_duty = row
            .design_proposal
            .as_ref()
            .and_then(|pass| pass.approval.as_ref())
            .map(|approval| {
                duty(approval, actor, operator, residency, |lane| {
                    snapshot.facts().lane_held(lane)
                })
            });
    }
    Ok(())
}

fn is_operator(bus: &Bus, actor: &Actor) -> Result<bool, Outcome<CommandAnswer>> {
    if !matches!(actor, Actor::Principal(_)) {
        return Ok(false);
    }
    let actor = actor.clone();
    bus.read(move |read| {
        Ok(read
            .principal_roles()?
            .holds(&actor, PrincipalRole::Operator))
    })
    .map_err(|error| store_fault("preparation::roles-unreadable", error.to_string()))
}

fn pending(snapshot: &bus::TaskSnapshot) -> impl Iterator<Item = (&TaskHead, Seq, &SubmittedPass)> {
    snapshot.allocation_frontier().filter_map(|heads| {
        let statement = heads.statement().body();
        if !wire::intent::is_open_design(statement.intent, heads.workflow().body()) {
            return None;
        }
        let facts = snapshot.facts();
        let pass = facts.design(statement).pass?;
        Some((statement, pass, facts.design_proposal(&statement.born)?))
    })
}

pub(in crate::board_command) fn next_duty(
    bus: &Bus,
    snapshot: &bus::TaskSnapshot,
    actor: &Actor,
) -> Result<Option<NextWorkState>, Outcome<CommandAnswer>> {
    let Some(residency) = snapshot.residency() else {
        return Ok(None);
    };
    let Some((_, pass, statement, proposal, duty)) = pending(snapshot)
        .filter_map(|(statement, pass, proposal)| {
            let kind = duty(
                proposal.approval.as_ref()?,
                actor,
                false,
                residency.body(),
                |lane| snapshot.facts().lane_held(lane),
            );
            let rank = match kind {
                ProposalDuty::Peer => false,
                ProposalDuty::LastResort => true,
                _ => return None,
            };
            Some((rank, pass, statement, proposal, kind))
        })
        .min_by_key(|(last_resort, pass, ..)| (*last_resort, *pass))
    else {
        return Ok(None);
    };
    let controller = statement.born.clone();
    let (room, decision) = bus
        .read(move |read| {
            let room = read.room_publication_head(&controller)?;
            // Begin at this pass's fact code. The command still witnesses absence in its write.
            for code in pass.get()..=u64::MAX {
                let decision = wire::rooms::DecisionRef {
                    controller: controller.clone(),
                    decision: wire::SequenceCode::new(code),
                };
                if read
                    .proposal_head(&ProposalRef::Decision { decision })?
                    .is_none()
                {
                    return Ok((room, wire::SequenceCode::new(code)));
                }
            }
            Err(GuardError::Invalid(
                "no free proposal decision identity".to_owned(),
            ))
        })
        .map_err(|error| store_fault("preparation::decision-unreadable", error.to_string()))?;
    Ok(Some(NextWorkState::DesignDecision {
        task: statement.handle(wire::Phase::Design),
        pass,
        proposal: proposal.clone(),
        room,
        decision,
        duty,
    }))
}

/// All vacant independent candidates when no occupied independent peer can
/// take the proposal at intake. Lifecycle, not approval, ranks these seats
/// after applying current launch gates and backoff.
pub(crate) fn vacant_peers(snapshot: &bus::TaskSnapshot) -> BTreeSet<CanonicalUuid> {
    let Some(residency) = snapshot.residency() else {
        return BTreeSet::new();
    };
    let mut candidates = BTreeSet::new();
    for (_, _, proposal) in pending(snapshot) {
        let Some(ProposalApproval::Team { team, authors }) = proposal.approval.as_ref() else {
            continue;
        };
        let peers = || {
            independent(residency.body(), *team, authors)
                .filter(|row| !snapshot.facts().lane_held(row.lane))
        };
        if !peers().any(|row| row.occupant.is_some()) {
            candidates.extend(peers().map(|row| row.lane));
        }
    }
    candidates
}

pub(in crate::board_command) struct AdmittedDecision {
    pub(in crate::board_command) route: Route,
    occupant: Option<CanonicalUuid>,
}

pub(in crate::board_command) fn admit(
    bus: &Bus,
    snapshot: &bus::TaskSnapshot,
    command: &wire::AdmittedCommand,
    request: &PreparationDecide,
) -> Result<AdmittedDecision, Outcome<CommandAnswer>> {
    let target = &request.decision.decision.controller;
    let denied = || {
        refusal(
            "preparation::decision-not-authorized",
            Some(target.to_string()),
            "only the named owner or a currently eligible team decision-maker may decide; operator recovery requires --takeover",
        )
    };
    let approval = snapshot
        .facts()
        .design_proposal(target)
        .and_then(|pass| pass.approval.as_ref())
        .ok_or_else(denied)?;
    let residency = snapshot.residency().ok_or_else(denied)?;
    let operator = is_operator(bus, command.actor())?;
    let route = route(
        approval,
        command.actor(),
        operator,
        residency.body(),
        request.takeover,
        |lane| snapshot.facts().lane_held(lane),
    )
    .ok_or_else(denied)?;
    if matches!(route, Route::Peer | Route::LastResort)
        && matches!(
            request.decision.outcome,
            DecisionOutcome::Concluded { .. } | DecisionOutcome::Collapsed { .. }
        )
    {
        return Err(refusal(
            "preparation::finish-authority",
            Some(target.to_string()),
            "resolve or return the proposal; Finish requires explicit Design settlement",
        ));
    }
    let occupant = match command.actor() {
        Actor::Lane(lane) => residency
            .body()
            .lanes
            .iter()
            .find(|row| row.lane == *lane)
            .and_then(|row| row.occupant),
        _ => None,
    };
    Ok(AdmittedDecision { route, occupant })
}

pub(in crate::board_command) fn guard_resolution(
    write: &mut JournalWrite,
    actor: &Actor,
    request: &PreparationDecide,
    admitted: AdmittedDecision,
) {
    let wire::rooms::RoomSource::Journal { fact } = &request.decision.source else {
        unreachable!("completed-pass verification establishes a journal source");
    };
    let pass = Seq::new(fact.get()).expect("a completed pass has a nonzero position");
    let task = request.decision.decision.controller.clone();
    let actor = actor.clone();
    let takeover = request.takeover;
    write.guard(JournalGuard::new(move |read| {
        let rows = read.facts_at(&[pass], journal::FactReadBudget::RETAINED)?;
        let completed = rows
            .first()
            .and_then(|row| row.fact.read::<body::TaskRoundCompleted>())
            .filter(|round| round.task == task && round.phase == wire::Phase::Design)
            .ok_or_else(|| GuardError::refused("preparation::pass-moved"))?;
        let approval = recorded_approval(read, pass, completed.proposal)?;
        let residency = read
            .residency_head()?
            .ok_or_else(|| GuardError::refused("preparation::residency-moved"))?;
        let operator = read
            .principal_roles()?
            .holds(&actor, PrincipalRole::Operator);
        let mut held = BTreeSet::new();
        if let ProposalApproval::Team { team, .. } = &approval {
            for row in residency
                .body()
                .lanes
                .iter()
                .filter(|row| team_member(row, *team))
            {
                if row.occupant.is_some()
                    && actor == Actor::Lane(row.lane)
                    && row.occupant != admitted.occupant
                {
                    return Err(GuardError::refused("preparation::decision-seat-moved"));
                }
                if read.current_lane_hold(row.lane)?.is_some() {
                    held.insert(row.lane);
                }
            }
        }
        if route(
            &approval,
            &actor,
            operator,
            residency.body(),
            takeover,
            |lane| held.contains(&lane),
        ) != Some(admitted.route)
        {
            return Err(GuardError::refused("preparation::decision-authority-moved"));
        }
        Ok(())
    }));
}

fn recorded_approval(
    read: &journal::JournalRead<'_>,
    pass: Seq,
    submitted: Option<SubmittedPass>,
) -> Result<ProposalApproval, GuardError> {
    if let Some(approval) = submitted.and_then(|proposal| proposal.approval) {
        return Ok(approval);
    }
    read.normalized_design_proposal(pass)?
        .and_then(|proposal| proposal.approval)
        .ok_or_else(|| GuardError::refused("preparation::exact-proposal-required"))
}
