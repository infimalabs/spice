//! Resolve one accepted nested Design in its final holder's normal arrival.

use super::*;
use wire::rooms::{
    DecisionBasis, DecisionRef, OutputDecision, OutputVerdict, PreparationDecision, RoomSource,
};

pub(in crate::board_command) fn admit_finish_request(
    done: &TaskDone,
    entry: &Entry,
) -> Result<(), Outcome<CommandAnswer>> {
    if done.design_outcome.is_some()
        && (done.disposition.is_some()
            || !wire::intent::is_open_design(entry.statement().intent, entry.workflow()))
    {
        return Err(refusal(
            "preparation::local-finish-refused",
            Some(entry.handle().to_string()),
            "use --finish only on the final arrival of an accepted nested Design",
        ));
    }
    Ok(())
}

pub(in crate::board_command) struct LocalPass<'a> {
    entry: &'a Entry,
    decision: PreparationDecision,
    finish: Option<body::DesignConclusion>,
    parent: TaskStamp,
    acceptance: Seq,
}

impl<'a> LocalPass<'a> {
    pub(in crate::board_command) fn prepare(
        bus: &Bus,
        snapshot: &ValidatedSnapshot,
        entry: &'a Entry,
        done: &TaskDone,
        pass: Option<&PassCheckout>,
    ) -> Result<Option<Self>, Outcome<CommandAnswer>> {
        let Some(pass) = pass else {
            return no_local_finish(done);
        };
        let Some(preparation) = &entry.statement().preparation else {
            return no_local_finish(done);
        };
        let parent = planning::visible_task(snapshot, &preparation.parent)?;
        if !parent
            .statement
            .body
            .intent
            .is_some_and(wire::TaskIntent::is_design)
        {
            return no_local_finish(done);
        }
        let child = entry.born().clone();
        let accepted = bus
            .read(move |read| read.authorization_head(&child))
            .map_err(|error| {
                store_fault("preparation::acceptance-unreadable", error.to_string())
            })?;
        let Some(accepted) =
            accepted.filter(|head| head.body().decision.controller == preparation.parent)
        else {
            return no_local_finish(done);
        };
        let resolved = board::resolved_tasks(&snapshot.entries);
        if board::design_cycle(entry, &resolved)
            == Some(wire::rooms::DesignCycle::WaitingOnSelectedWork)
            || !board::dependencies_satisfied(entry, &resolved)
        {
            return Err(refusal(
                "preparation::controller-blocked",
                Some(entry.handle().to_string()),
                "settle its selected work and dependencies before resolving the Design",
            ));
        }
        if done.design_outcome.is_some() && !pass.proposal.outputs.is_empty() {
            return Err(refusal(
                "preparation::local-finish-offered",
                Some(entry.handle().to_string()),
                "release the filed work first, or withdraw it before finishing this Design",
            ));
        }
        let finish = done.design_outcome.map(|outcome| {
            body::DesignConclusion::finish(outcome, done.validation.trim().to_owned())
        });
        let outcome = match &finish {
            Some(finish) if !done.validation.trim().is_empty() => {
                DecisionOutcome::finish(finish.clone())
            }
            Some(_) => {
                return Err(refusal(
                    "task::finish-note-empty",
                    Some(entry.handle().to_string()),
                    "give --validation TEXT explaining the selected finish outcome",
                ));
            }
            None if pass.proposal.outputs.is_empty() => {
                return Err(refusal(
                    "preparation::local-outcome-required",
                    Some(entry.handle().to_string()),
                    "file a Plan or Design to release, or use --finish delivered|failed with a validation note",
                ));
            }
            None => DecisionOutcome::Resolved {
                outputs: pass
                    .proposal
                    .outputs
                    .iter()
                    .map(|revision| OutputDecision {
                        output: revision.task.clone(),
                        verdict: OutputVerdict::Accepted,
                        comment: None,
                    })
                    .collect(),
                comment: None,
            },
        };
        let Witness::Room { head, .. } = pass.room else {
            unreachable!("a pass carries its room witness")
        };
        let decision = PreparationDecision {
            decision: DecisionRef {
                controller: entry.born().clone(),
                decision: wire::SequenceCode::new(entry.completion().round.get()),
            },
            // The round's assigned position supplies the real source in this write.
            source: RoomSource::Journal {
                fact: wire::SequenceCode::new(Seq::FIRST.get()),
            },
            basis: DecisionBasis {
                statement: pass.proposal.statement,
                room: head,
                outputs: pass.proposal.outputs.clone(),
            },
            outcome,
        };
        Ok(Some(Self {
            entry,
            decision,
            finish,
            parent: preparation.parent.clone(),
            acceptance: accepted.position(),
        }))
    }

    pub(in crate::board_command) fn finishes(&self) -> bool {
        self.finish.is_some()
    }

    pub(in crate::board_command) fn append(
        self,
        bus: &Bus,
        command: &wire::AdmittedCommand,
        repository: Option<Host<'_>>,
        snapshot: &ValidatedSnapshot,
        write: &mut JournalWrite,
        submitted: PendingFact,
    ) -> Result<PendingFact, Outcome<CommandAnswer>> {
        let entry = self.entry;
        let child = entry.born().clone();
        let parent = self.parent;
        let accepted = self.acceptance;
        write.guard(JournalGuard::new(move |read| {
            if read.authorization_head(&child)?.is_some_and(|head| {
                head.position() == accepted && head.body().decision.controller == parent
            }) {
                Ok(())
            } else {
                Err(GuardError::refused("preparation::acceptance-moved"))
            }
        }));
        let finish = self.finish;
        let authorization = finish.is_none().then(|| ExecutionAuthorization {
            decision: self.decision.decision.clone(),
            selected_outputs: self
                .decision
                .basis
                .outputs
                .iter()
                .map(|revision| revision.task.clone())
                .collect(),
            output_revisions: self.decision.basis.outputs.clone(),
        });
        let decided = write
            .decide_after_pass(self.decision, submitted)
            .map_err(|error| store_fault("preparation::decision-invalid", error.to_string()))?;
        if let Some(conclusion) = finish {
            return super::super::mutation::stage_local_conclusion(
                write,
                snapshot,
                entry,
                command.actor(),
                conclusion,
                decided,
            );
        }
        if let Some(authorization) = authorization {
            let release = release::selected(
                bus,
                command,
                repository,
                &authorization.selected_outputs,
                entry.born(),
                &[],
                write,
            )?;
            write
                .fact(
                    ExecutionAuthorized { authorization },
                    FactCause::Pending(decided),
                )
                .map_err(|error| {
                    store_fault("preparation::authorization-invalid", error.to_string())
                })?;
            release.append(write)?;
        }
        Ok(submitted)
    }
}

fn no_local_finish<'a>(done: &TaskDone) -> Result<Option<LocalPass<'a>>, Outcome<CommandAnswer>> {
    if done.design_outcome.is_none() {
        return Ok(None);
    }
    Err(refusal(
        "preparation::local-finish-refused",
        Some(done.task.to_string()),
        "use --finish only on the final arrival of a Design released by its parent; root Designs finish through an operator decision",
    ))
}
