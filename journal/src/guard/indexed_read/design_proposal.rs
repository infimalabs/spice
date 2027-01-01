use rusqlite::OptionalExtension;
use wire::{Seq, rooms::SubmittedPass};

use super::{GuardError, JournalRead};

impl JournalRead<'_> {
    /// The exact outstanding proposal preserved during the schema crossing.
    pub fn normalized_design_proposal(
        &self,
        pass: Seq,
    ) -> Result<Option<SubmittedPass>, GuardError> {
        let position = i64::try_from(pass.get())
            .map_err(|_| GuardError::Invalid("proposal position exceeds SQLite".to_owned()))?;
        let body = self
            .connection
            .query_row(
                "SELECT body FROM normalized_design_proposals WHERE pass = ?1",
                [position],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()
            .map_err(GuardError::Store)?;
        body.as_deref()
            .map(wire::decode)
            .transpose()
            .map_err(|error| GuardError::Invalid(format!("normalized proposal {pass}: {error}")))
    }
}
