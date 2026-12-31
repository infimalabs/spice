//! The operator's settlement of a task, as its detail reads it back.

use wire::body::{DesignConclusion, DesignOutcome};
use wire::intent::TaskDetailAnswer;
use wire::{Actor, Instant, Phase, Seq};

/// How the operator settled a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettlementAct<'a> {
    /// Closed by the operator while its workflow held `phase`.
    Closed { phase: &'a Phase },
    /// Finished as delivered, or because the Design's premise failed.
    Finished(DesignOutcome),
    /// Withdrawn from the board.
    Deleted,
}

/// A terminal task settlement and the text recorded on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettlementRecord<'a> {
    /// Closed, withdrawn, or finished.
    pub act: SettlementAct<'a>,
    /// Position of the settling fact.
    pub position: Seq,
    /// Commit time recorded by the journal.
    pub at: &'a Instant,
    /// Principal that settled the task.
    pub author: &'a Actor,
    /// The closure validation, withdrawal reason, or finish note.
    pub text: &'a str,
    /// Whose live claim the settlement overrode, when it overrode one.
    pub claimed: Option<&'a Actor>,
}

impl<'a> SettlementRecord<'a> {
    /// The terminal settlement `detail` reads back.
    #[must_use]
    pub fn of(detail: &'a TaskDetailAnswer) -> Option<Self> {
        if let Some(closure) = &detail.closure {
            return Some(Self {
                act: SettlementAct::Closed {
                    phase: &closure.phase,
                },
                position: closure.position,
                at: &closure.at,
                author: &closure.author,
                text: &closure.validation,
                claimed: closure.claimed.as_ref(),
            });
        }
        if let Some(step) = &detail.finish
            && let wire::intent::TaskStep::Concluded { conclusion } = &step.step
        {
            let outcome = match conclusion {
                DesignConclusion::Done { .. } => DesignOutcome::Delivered,
                DesignConclusion::Collapsed { .. } => DesignOutcome::Failed,
            };
            return Some(Self {
                act: SettlementAct::Finished(outcome),
                position: step.position,
                at: &step.at,
                author: &step.author,
                text: conclusion.note().unwrap_or_default(),
                claimed: None,
            });
        }
        detail.deletion.as_ref().map(|deletion| Self {
            act: SettlementAct::Deleted,
            position: deletion.position,
            at: &deletion.at,
            author: &deletion.author,
            text: &deletion.reason,
            claimed: deletion.claimed.as_ref(),
        })
    }

    /// The card heading naming who settled the task, by `author`, and how.
    #[must_use]
    pub fn heading(&self, author: &str) -> String {
        match self.act {
            SettlementAct::Closed { phase } => format!("Closed by {author} at {phase}"),
            SettlementAct::Deleted => format!("Deleted by {author}"),
            SettlementAct::Finished(DesignOutcome::Delivered) => {
                format!("Finished by {author} as delivered")
            }
            SettlementAct::Finished(DesignOutcome::Failed) => {
                format!("Finished by {author}: premise failed")
            }
        }
    }
}
