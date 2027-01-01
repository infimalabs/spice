//! Normalize exactly pinned outstanding proposals without rewriting the tape.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Transaction, params};
use wire::body::{TaskAdded, TaskArrived, TaskRoundCompleted};
use wire::principal::{PrincipalHead, PrincipalRole};
use wire::rooms::{DesignCycles, PreparationDecided, ProposalApproval};
use wire::{Actor, AnyFact, CanonicalUuid, Envelope, FactKind, TaskStamp, WorkflowHead};

use super::super::{MigrationError, OpenError};

pub(super) fn cross(transaction: &Transaction<'_>) -> Result<(), OpenError> {
    transaction
        .execute_batch(
            "CREATE TABLE normalized_design_proposals (
            pass INTEGER PRIMARY KEY REFERENCES fact_envelopes(seq),
            body BLOB NOT NULL
        ) STRICT;",
        )
        .map_err(OpenError::Sqlite)?;
    let open = open_designs(transaction)?;
    if open.is_empty() {
        return Ok(());
    }
    let (cycles, births) = retained_proposals(transaction, &open)?;
    let mut operator = None;
    for task in open {
        let Some(pass) = cycles.facts(&task, &[]).pass else {
            continue;
        };
        let refuse = |why: &str| MigrationError::DesignProposal {
            task: task.to_string(),
            detail: why.to_owned(),
        };
        let mut proposal = cycles
            .proposal(&task)
            .cloned()
            .ok_or_else(|| refuse("the pass did not record its exact offered revisions"))?;
        let principal = match operator {
            Some(principal) => principal,
            None => sole_operator(transaction)?.ok_or_else(|| {
                refuse("the old approval cannot be attributed to exactly one operator")
            })?,
        };
        operator = Some(principal);
        match births.get(&task) {
            Some(Actor::Principal(creator)) if *creator != principal => {
                return Err(refuse("the creator and the retained operator approval differ").into());
            }
            None => return Err(refuse("the Design's creation authority is missing").into()),
            _ => {}
        }
        proposal.approval = Some(ProposalApproval::Operator { principal });
        let body = wire::encode(&proposal).map_err(invalid)?;
        let position = i64::try_from(pass.get()).map_err(invalid)?;
        transaction
            .execute(
                "INSERT INTO normalized_design_proposals(pass, body) VALUES (?1, ?2)",
                params![position, body],
            )
            .map_err(OpenError::Sqlite)?;
    }
    Ok(())
}

pub(super) fn open_designs(
    transaction: &Transaction<'_>,
) -> Result<BTreeSet<TaskStamp>, OpenError> {
    let mut query = transaction
        .prepare("SELECT t.body, w.body FROM task_heads t JOIN workflow_heads w USING(stamp)")
        .map_err(OpenError::Sqlite)?;
    let mut rows = query.query([]).map_err(OpenError::Sqlite)?;
    let mut designs = BTreeSet::new();
    while let Some(row) = rows.next().map_err(OpenError::Sqlite)? {
        let bytes: Vec<u8> = row.get(0).map_err(OpenError::Sqlite)?;
        let statement =
            crate::topic::decode_stored_task_head(transaction, &bytes).map_err(invalid)?;
        let workflow: WorkflowHead = read_body(row, 1)?;
        if wire::intent::is_open_design(statement.intent, &workflow) {
            designs.insert(statement.born);
        }
    }
    Ok(designs)
}

pub(super) fn retained_proposals(
    transaction: &Transaction<'_>,
    open: &BTreeSet<TaskStamp>,
) -> Result<(DesignCycles, BTreeMap<TaskStamp, Actor>), OpenError> {
    let mut cycles = DesignCycles::default();
    let mut births = BTreeMap::new();
    let kinds = [
        FactKind::TaskAdded,
        FactKind::TaskArrived,
        FactKind::TaskRoundCompleted,
        FactKind::PreparationDecided,
    ];
    let mut query = transaction
        .prepare("SELECT envelope FROM fact_envelopes WHERE kind IN (?1, ?2, ?3, ?4) ORDER BY seq")
        .map_err(OpenError::Sqlite)?;
    let mut rows = query
        .query(kinds.map(FactKind::as_str))
        .map_err(OpenError::Sqlite)?;
    while let Some(row) = rows.next().map_err(OpenError::Sqlite)? {
        let row: Envelope<AnyFact> = read_body(row, 0)?;
        let task = match row.fact.kind() {
            FactKind::TaskAdded => {
                let Some(added) = row.fact.read::<TaskAdded>() else {
                    continue;
                };
                if open.contains(&added.task) && births.insert(added.task, row.actor).is_some() {
                    return Err(invalid("duplicate Design creation"));
                }
                continue;
            }
            FactKind::TaskArrived => row.fact.read::<TaskArrived>().map(|arrived| arrived.task),
            FactKind::TaskRoundCompleted => row
                .fact
                .read::<TaskRoundCompleted>()
                .map(|round| round.task),
            FactKind::PreparationDecided => row
                .fact
                .read::<PreparationDecided>()
                .map(|decision| decision.decision.decision.controller),
            _ => unreachable!("only Design proposal evidence is selected"),
        };
        if task.is_some_and(|task| open.contains(&task)) {
            // Proposal identity depends on the final arrival and its completion,
            // not on the holder list or how one of those holders originally won.
            cycles.observe(&row, |_| Ok::<bool, OpenError>(false))?;
        }
    }
    Ok((cycles, births))
}

fn sole_operator(transaction: &Transaction<'_>) -> Result<Option<CanonicalUuid>, OpenError> {
    let mut query = transaction
        .prepare("SELECT body FROM principal_heads")
        .map_err(OpenError::Sqlite)?;
    let mut rows = query.query([]).map_err(OpenError::Sqlite)?;
    let mut only = None;
    while let Some(row) = rows.next().map_err(OpenError::Sqlite)? {
        let head: PrincipalHead = read_body(row, 0)?;
        if head.holds(PrincipalRole::Operator) && only.replace(head.principal).is_some() {
            return Ok(None);
        }
    }
    Ok(only)
}

fn read_body<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    column: usize,
) -> Result<T, OpenError> {
    wire::decode(&row.get::<_, Vec<u8>>(column).map_err(OpenError::Sqlite)?).map_err(invalid)
}

fn invalid(error: impl std::fmt::Display) -> OpenError {
    MigrationError::DesignProposal {
        task: "stored authority".to_owned(),
        detail: error.to_string(),
    }
    .into()
}
