//! Index public proposals without recreating image history or settled decisions.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, Transaction, params};
use wire::rooms::SubmittedPass;

use super::super::{MigrationError, OpenError};
use super::v4::{open_designs, retained_proposals};

pub(super) fn cross(transaction: &Transaction<'_>) -> Result<(), OpenError> {
    transaction
        .execute_batch(
            "CREATE TABLE pending_design_passes (
            design TEXT PRIMARY KEY REFERENCES task_heads(stamp),
            pass INTEGER NOT NULL UNIQUE REFERENCES fact_envelopes(seq)
        ) STRICT;
        CREATE TABLE pending_design_pins (
            subject TEXT NOT NULL,
            pass INTEGER NOT NULL REFERENCES pending_design_passes(pass) ON DELETE CASCADE,
            statement INTEGER NOT NULL,
            workflow INTEGER,
            PRIMARY KEY(subject, pass)
        ) STRICT, WITHOUT ROWID;
        CREATE INDEX pending_design_pins_pass ON pending_design_pins(pass);
        CREATE TABLE recovered_proposal_retirements (
            pass INTEGER PRIMARY KEY REFERENCES fact_envelopes(seq),
            at INTEGER NOT NULL REFERENCES fact_envelopes(seq)
        ) STRICT;
        CREATE TABLE task_image_publications (
            task TEXT PRIMARY KEY,
            publication TEXT NOT NULL
        ) STRICT;",
        )
        .map_err(OpenError::Sqlite)?;
    let open = open_designs(transaction)?;
    if open.is_empty() {
        return Ok(());
    }
    let (cycles, _) = retained_proposals(transaction, &open)?;
    let mut changes = BTreeMap::new();
    for design in open {
        let Some(pass) = cycles.facts(&design, &[]).pass else {
            continue;
        };
        let position = i64::try_from(pass.get()).map_err(invalid)?;
        let normalized = transaction
            .query_row(
                "SELECT body FROM normalized_design_proposals WHERE pass = ?1",
                [position],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()
            .map_err(OpenError::Sqlite)?;
        let proposal = normalized
            .as_deref()
            .map(wire::decode::<SubmittedPass>)
            .transpose()
            .map_err(invalid)?;
        let Some(proposal) = proposal.as_ref().or_else(|| cycles.proposal(&design)) else {
            return Err(invalid(format_args!(
                "{design} has an unpinned outstanding pass"
            )));
        };
        if proposal.approval.is_none() {
            return Err(invalid(format_args!(
                "{design} has no retained approval route"
            )));
        }
        crate::design_proposals::pin(transaction, &design, position, proposal)
            .map_err(OpenError::Sqlite)?;
        changes.insert(design.to_string(), (pass, false));
        changes.extend(
            proposal
                .outputs
                .iter()
                .map(|output| (output.task.to_string(), (pass, false))),
        );
    }
    let moved = crate::design_proposals::moved(transaction, &changes).map_err(OpenError::Sqlite)?;
    if !moved.is_empty() {
        let cursor: i64 = transaction
            .query_row(
                "SELECT seq FROM cursor_head WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .map_err(OpenError::Sqlite)?;
        for ((design, pass), _) in moved {
            transaction
                .execute(
                    "INSERT INTO recovered_proposal_retirements VALUES (?1, ?2)",
                    params![pass, cursor],
                )
                .map_err(OpenError::Sqlite)?;
            crate::design_proposals::unpin(transaction, &design, Some(pass))
                .map_err(OpenError::Sqlite)?;
        }
    }
    Ok(())
}

fn invalid(error: impl std::fmt::Display) -> OpenError {
    MigrationError::DesignProposal {
        task: "stored authority".to_owned(),
        detail: error.to_string(),
    }
    .into()
}
