use super::*;
use wire::{
    Phase, Seq, TaskStamp,
    body::TaskRoundCompleted,
    rooms::{DesignProposalRetired, PreparationDecided, RoomSource, TaskImagesChanged},
};

pub(super) type Changes = BTreeMap<String, (Seq, bool)>;

pub(super) fn settle(
    transaction: &Transaction<'_>,
    write: &JournalWrite,
    prepared: &[PreparedFact],
    mut changes: Changes,
) -> Result<Seq, CommitError> {
    let last = prepared.last().expect("nonempty write").seq;
    for (proposed, fact) in write.facts.iter().zip(prepared) {
        track(transaction, &proposed.fact, fact, &mut changes)?;
    }
    for proposed in &write.facts {
        if matches!(
            proposed.fact.kind(),
            wire::FactKind::TaskClosed
                | wire::FactKind::TaskDeleted
                | wire::FactKind::TaskConcluded
        ) && let Some(task) = proposed.fact.task_subject()
        {
            crate::design_proposals::unpin(transaction, task.as_str(), None)
                .map_err(sqlite_fault)?;
        }
    }
    let moved = crate::design_proposals::moved(transaction, &changes).map_err(sqlite_fault)?;
    if moved.is_empty() {
        return Ok(last);
    }
    let mut retired = JournalWrite::new(
        write.actor.clone(),
        write.origin.clone(),
        write.at,
        wire::Producer::ResidentRecognition,
    );
    for ((design, pass), cause) in moved {
        crate::design_proposals::unpin(transaction, &design, Some(pass)).map_err(sqlite_fault)?;
        let design = design.parse::<TaskStamp>().map_err(invalid)?;
        retired
            .fact(
                DesignProposalRetired {
                    design,
                    pass: decode_seq(pass).map_err(invalid)?,
                },
                FactCause::Existing(cause),
            )
            .map_err(invalid)?;
    }
    let assigned = assign_positions(Some(last), retired.facts.len())?;
    let prepared = prepare_facts(&retired, &assigned, Some(last))?;
    insert_facts(transaction, &retired, &prepared)?;
    Ok(*assigned.last().expect("retired at least one pass"))
}

fn track(
    transaction: &Transaction<'_>,
    fact: &wire::AnyFact,
    prepared: &PreparedFact,
    changes: &mut BTreeMap<String, (Seq, bool)>,
) -> Result<(), CommitError> {
    if let Some(completed) = fact.read::<TaskRoundCompleted>()
        && completed.phase == Phase::Design
        && let Some(proposal) = completed
            .proposal
            .as_ref()
            .filter(|proposal| proposal.approval.is_some())
    {
        crate::design_proposals::pin(
            transaction,
            &completed.task,
            to_sql(prepared.seq)?,
            proposal,
        )
        .map_err(sqlite_fault)?;
    }
    if let Some(decided) = fact.read::<PreparationDecided>()
        && let RoomSource::Journal { fact } = &decided.decision.source
    {
        let pass = i64::try_from(fact.get()).map_err(invalid)?;
        let design = decided.decision.decision.controller.as_str();
        if decided.route.is_some()
            && crate::design_proposals::pending_pass(transaction, design).map_err(sqlite_fault)?
                != Some(pass)
        {
            return Err(CommitError::Refused(GuardRefusal::new(
                "preparation::pass-moved",
            )));
        }
        crate::design_proposals::unpin(transaction, design, Some(pass)).map_err(sqlite_fault)?;
    }
    if let Some(images) = fact.read::<TaskImagesChanged>() {
        transaction
            .execute(
                "INSERT INTO task_image_publications(task, publication) VALUES (?1, ?2)
             ON CONFLICT(task) DO UPDATE SET publication = excluded.publication",
                params![images.task.as_str(), images.publication.to_string()],
            )
            .map_err(sqlite_fault)?;
        changes.insert(images.task.to_string(), (prepared.seq, true));
    }
    Ok(())
}

fn invalid(error: impl std::fmt::Display) -> CommitError {
    CommitError::Fault(CommitFault::new(error.to_string()))
}
