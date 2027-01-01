//! Validate the room authority and receipt for a guarded journal write.

use super::{CommitError, CommitFault, GuardRefusal, JournalWrite, PreparedFact, ProposedFact};
use crate::rooms::{self, Refusal, pass};
use rusqlite::Transaction;

/// A contribution requires the successful command receipt for its one fact.
pub(super) fn require_contribution_receipt(write: &JournalWrite) -> Result<(), CommitError> {
    let contributions = write
        .facts
        .iter()
        .filter_map(|proposed| proposed.fact.read::<wire::rooms::RoomContributed>())
        .collect::<Vec<_>>();
    let is_contribution_command = write
        .receipt
        .as_ref()
        .is_some_and(|receipt| receipt.command.kind == wire::CommandKind::RoomContribute);
    if contributions.is_empty() && !is_contribution_command {
        return Ok(());
    }
    if write.facts.len() != 1 || contributions.len() != 1 {
        return Err(room_refusal(Refusal::Unsound(
            "a room contribution receipt must span exactly one contribution fact".to_owned(),
        )));
    }
    let Some(receipt) = write.receipt.as_ref() else {
        return Err(room_refusal(Refusal::Unsound(
            "a room contribution fact has no command receipt".to_owned(),
        )));
    };
    if !is_contribution_command {
        return Err(room_refusal(Refusal::Unsound(
            "a room contribution fact has a receipt for another command".to_owned(),
        )));
    }
    let request =
        serde_json::from_value::<wire::intent::RoomContribute>(receipt.command.body.clone())
            .map_err(|error| {
                room_refusal(Refusal::Unsound(format!(
                    "room contribution request is not decodable: {error}"
                )))
            })?;
    let answer =
        serde_json::from_value::<wire::intent::RoomContributeAnswer>(receipt.result.clone())
            .map_err(|error| {
                room_refusal(Refusal::Unsound(format!(
                    "room contribution answer is not decodable: {error}"
                )))
            })?;
    if !contributions[0].matches_command(&write.actor, &request, &receipt.command.expected, &answer)
    {
        return Err(room_refusal(Refusal::Unsound(
            "room contribution fact does not match its command receipt".to_owned(),
        )));
    }
    Ok(())
}

pub(super) fn require_public_decision_receipt(write: &JournalWrite) -> Result<(), CommitError> {
    let mut decisions = write.facts.iter().filter_map(|proposed| {
        proposed
            .fact
            .read::<wire::rooms::PreparationDecided>()
            .filter(|fact| fact.route.is_some())
    });
    let receipt = write
        .receipt
        .as_ref()
        .filter(|receipt| receipt.command.kind == wire::CommandKind::PreparationDecide);
    let decision = decisions.next();
    if decision.is_none() && receipt.is_none() {
        return Ok(());
    }
    let mismatch = || {
        room_refusal(Refusal::Unsound(
            "a root Design decision requires the command receipt for its exact proposal and route"
                .to_owned(),
        ))
    };
    let (Some(decision), Some(receipt)) = (decision, receipt) else {
        return Err(mismatch());
    };
    let request =
        serde_json::from_value::<wire::rooms::PreparationDecide>(receipt.command.body.clone())
            .map_err(|_| mismatch())?;
    if decisions.next().is_some()
        || decision.decision != request.decision
        || request.takeover
            != (decision.route == Some(wire::rooms::ProposalDecisionRoute::OperatorTakeover))
    {
        return Err(mismatch());
    }
    Ok(())
}

/// Admit every room-authority consequence against stored authority before any
/// head moves, so an unsound reference refuses the whole write.
pub(super) fn admit_rooms(
    transaction: &Transaction<'_>,
    actor: &wire::Actor,
    facts: &[ProposedFact],
    prepared: &[PreparedFact],
) -> Result<(), CommitError> {
    let mut stored = rooms::Stored::new(transaction);
    let mut recent = pass::Recent::default();
    let row = |prepared: &PreparedFact, fact| pass::Row {
        seq: prepared.seq,
        cause: prepared.cause,
        actor,
        fact,
    };
    let mut rows = prepared
        .iter()
        .zip(facts)
        .map(|(prepared, proposed)| row(prepared, &proposed.fact))
        .peekable();
    while let Some(row) = rows.next() {
        pass::require_consequence(row, rows.peek().copied()).map_err(room_refusal)?;
        rooms::fold(&mut stored, row, &recent).map_err(room_refusal)?;
        recent.observe(row);
    }
    let proposed = || facts.iter().map(|proposed| &proposed.fact);
    rooms::require_packet_routes(proposed()).map_err(room_refusal)?;
    rooms::require_conversation_deliveries(transaction, proposed()).map_err(room_refusal)?;
    rooms::require_return_deliveries(transaction, proposed()).map_err(room_refusal)?;
    rooms::require_open_controllers(transaction, proposed()).map_err(room_refusal)?;
    Ok(())
}

pub(super) fn room_refusal(refusal: Refusal) -> CommitError {
    match refusal {
        Refusal::Unsound(detail) => CommitError::Refused(
            GuardRefusal::new(super::super::ROOM_AUTHORITY_REFUSED).with_detail(detail),
        ),
        other => CommitError::Fault(CommitFault::new(other.to_string())),
    }
}
