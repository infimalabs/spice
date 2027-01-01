//! Exact pending proposal pins. Candidate lookups are by the changed task, not by scanning Designs.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use wire::{Seq, TaskStamp, rooms::SubmittedPass};

pub(crate) fn pin(
    transaction: &Transaction<'_>,
    design: &TaskStamp,
    pass: i64,
    proposal: &SubmittedPass,
) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT INTO pending_design_passes(design, pass) VALUES (?1, ?2)",
        params![design.as_str(), pass],
    )?;
    let mut insert = transaction.prepare(
        "INSERT INTO pending_design_pins(subject, pass, statement, workflow) VALUES (?1, ?2, ?3, ?4)",
    )?;
    insert.execute(params![
        design.as_str(),
        pass,
        sql(proposal.statement)?,
        None::<i64>
    ])?;
    for output in &proposal.outputs {
        insert.execute(params![
            output.task.as_str(),
            pass,
            sql(output.statement)?,
            sql(output.workflow)?
        ])?;
    }
    Ok(())
}

pub(crate) fn unpin(
    connection: &Connection,
    design: &str,
    pass: Option<i64>,
) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM pending_design_passes WHERE design = ?1 AND (?2 IS NULL OR pass = ?2)",
        params![design, pass],
    )?;
    Ok(())
}

pub(crate) fn pending_pass(connection: &Connection, design: &str) -> rusqlite::Result<Option<i64>> {
    connection
        .query_row(
            "SELECT pass FROM pending_design_passes WHERE design = ?1",
            [design],
            |row| row.get(0),
        )
        .optional()
}

pub(crate) fn moved(
    connection: &Connection,
    changes: &BTreeMap<String, (Seq, bool)>,
) -> rusqlite::Result<BTreeMap<(String, i64), Seq>> {
    let mut moved = BTreeMap::new();
    if changes.is_empty() {
        return Ok(moved);
    }
    let mut query = connection.prepare(
        "SELECT d.design, p.pass FROM pending_design_pins p
         JOIN pending_design_passes d ON d.pass = p.pass
         LEFT JOIN task_heads t ON t.stamp = p.subject
         LEFT JOIN workflow_heads w ON w.stamp = p.subject
         WHERE p.subject = ?1 AND (
             t.head_seq <> p.statement OR
             (p.workflow IS NOT NULL AND (w.head_seq <> p.workflow OR ?2))
         )",
    )?;
    for (subject, (cause, images_changed)) in changes {
        for row in query.query_map(params![subject, images_changed], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })? {
            moved.entry(row?).or_insert(*cause);
        }
    }
    Ok(moved)
}

fn sql(seq: Seq) -> rusqlite::Result<i64> {
    i64::try_from(seq.get()).map_err(|_| {
        rusqlite::Error::ToSqlConversionFailure("proposal sequence exceeds SQLite".into())
    })
}
