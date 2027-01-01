use rusqlite::OptionalExtension;
use wire::{CanonicalUuid, Seq, TaskStamp, rooms::SubmittedPass};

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

    /// Exact pass still pending a public decision.
    pub fn pending_design_pass(&self, design: &TaskStamp) -> Result<Option<Seq>, GuardError> {
        let value = crate::design_proposals::pending_pass(self.connection, design.as_str())
            .map_err(GuardError::Store)?;
        super::super::commit::decode_optional_seq(value).map_err(GuardError::Invalid)
    }

    /// The boundary of an exact pass retired by the schema crossing.
    pub fn recovered_proposal_retirement(&self, pass: Seq) -> Result<Option<Seq>, GuardError> {
        let pass = i64::try_from(pass.get())
            .map_err(|_| GuardError::Invalid("proposal position exceeds SQLite".to_owned()))?;
        let value = self
            .connection
            .query_row(
                "SELECT at FROM recovered_proposal_retirements WHERE pass = ?1",
                [pass],
                |row| row.get(0),
            )
            .optional()
            .map_err(GuardError::Store)?;
        super::super::commit::decode_optional_seq(value).map_err(GuardError::Invalid)
    }

    /// Journal admission token for the task's last image publication.
    pub fn image_publication(&self, task: &TaskStamp) -> Result<Option<CanonicalUuid>, GuardError> {
        let value = self
            .connection
            .query_row(
                "SELECT publication FROM task_image_publications WHERE task = ?1",
                [task.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(GuardError::Store)?;
        value
            .map(|value| value.parse())
            .transpose()
            .map_err(|error: wire::IdentError| GuardError::Invalid(error.to_string()))
    }
}
