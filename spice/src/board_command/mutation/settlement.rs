//! Operator-decided terminal settlement of a task that need not be held.
//!
//! Withdrawal (`deleted`), closure (`completed`), and a Design's conclusion
//! (`completed`, done or collapsed) share one shape: the journal keeps the
//! statement, so each is a terminal workflow status rather than a removal. The
//! row stops being allocatable, stops blocking its dependents, and keeps its
//! history and its stated text readable.
//!
//! A live claim refuses each by default, because taking work away from a
//! lane mid-flight is a decision an operator makes deliberately, not one they
//! discover afterwards. `force_claimed` makes it for withdrawal and closure,
//! and then the fact names the actor whose claim was overridden and the claim
//! is freed in the same transaction -- a lane left holding a settled task
//! would renew its lease against a row nothing can ever advance. A Design is
//! never concluded over its holder. An interrupted first pass does not count
//! as completed research.

use super::*;

/// The one settlement a command asks for.
#[derive(Clone, Copy)]
enum Settlement<'a> {
    /// Withdraw a task from the board.
    Delete(&'a TaskDelete),
    /// Close a task on the operator's word, whatever phase remains.
    ///
    /// Completion ordinarily rests on the claimant's own proof; this is the
    /// operator's direct lever, so the stated validation stands in for it and
    /// the fact records the phase the closure cut short.
    Close(&'a TaskClose),
    /// Conclude an open, unheld Design done or collapsed on the operator's
    /// word.
    ///
    /// Every pending Draft still gated by the Design is withdrawn in the
    /// same transaction; finish never releases unselected work.
    Conclude(&'a TaskConclude),
}

impl Settlement<'_> {
    fn verb(self) -> &'static str {
        match self {
            Self::Delete(_) => "delete",
            Self::Close(_) => "close",
            Self::Conclude(_) => "conclude",
        }
    }

    fn handle(&self) -> &TaskHandle {
        match self {
            Self::Delete(delete) => &delete.task,
            Self::Close(close) => &close.task,
            Self::Conclude(conclude) => &conclude.task,
        }
    }

    fn force_claimed(self) -> bool {
        match self {
            Self::Delete(delete) => delete.force_claimed,
            Self::Close(close) => close.force_claimed,
            Self::Conclude(_) => false,
        }
    }

    fn outcome(self) -> wire::Settlement {
        match self {
            Self::Delete(_) => wire::Settlement::Deleted,
            Self::Close(_) => wire::Settlement::Closed,
            Self::Conclude(TaskConclude {
                conclusion: body::DesignConclusion::Done { .. },
                ..
            }) => wire::Settlement::Done,
            Self::Conclude(TaskConclude {
                conclusion: body::DesignConclusion::Collapsed { .. },
                ..
            }) => wire::Settlement::Collapsed,
        }
    }

    fn require_text(self, design: bool) -> Result<(), (&'static str, &'static str)> {
        match self {
            Self::Delete(delete) if !design && delete.reason.trim().is_empty() => Err((
                "task::delete-reason-empty",
                "state why the task leaves the board",
            )),
            Self::Close(close) if !design && close.validation.trim().is_empty() => Err((
                "task::close-validation-empty",
                "state the evidence or reason the task is complete",
            )),
            _ => Ok(()),
        }
    }

    fn claimed_refusal(self) -> (&'static str, &'static str) {
        match self {
            Self::Delete(_) => (
                "task::delete-claimed",
                "rerun with --force-claimed to withdraw work a lane is holding",
            ),
            Self::Close(_) => (
                "task::close-claimed",
                "rerun with --force-claimed to close work a lane is holding",
            ),
            Self::Conclude(_) => (
                "task::conclude-claimed",
                "the holder finishes the research pass with `spice task done` before conclusion",
            ),
        }
    }

    fn fact(
        self,
        write: &mut JournalWrite,
        entry: &Entry,
        claimed: Option<Actor>,
        cause: FactCause,
    ) -> Result<PendingFact, Outcome<CommandAnswer>> {
        let task = entry.born().clone();
        let built = match self {
            Self::Delete(delete) => write.fact(
                body::TaskDeleted {
                    task,
                    reason: optional_settlement_text(&delete.reason),
                    claimed,
                },
                cause,
            ),
            Self::Close(close) => write.fact(
                body::TaskClosed {
                    task,
                    validation: optional_settlement_text(&close.validation),
                    phase: entry.workflow().phase,
                    claimed,
                },
                cause,
            ),
            Self::Conclude(conclude) => write.fact(
                body::TaskConcluded {
                    task,
                    conclusion: match &conclude.conclusion {
                        body::DesignConclusion::Done { note } => body::DesignConclusion::finish(
                            body::DesignOutcome::Delivered,
                            note.clone().unwrap_or_default(),
                        ),
                        body::DesignConclusion::Collapsed { reason } => {
                            body::DesignConclusion::finish(
                                body::DesignOutcome::Failed,
                                reason.clone(),
                            )
                        }
                    },
                },
                cause,
            ),
        };
        built
            .map_err(|error| store_fault(format!("task::{}-build", self.verb()), error.to_string()))
    }

    fn receipt(
        self,
        write: &mut JournalWrite,
        command: &wire::AdmittedCommand,
        answer: wire::intent::TaskAnswer,
    ) -> Result<(), Outcome<CommandAnswer>> {
        let recorded = match self {
            Self::Delete(delete) => {
                write.command_result(request(command, delete.clone()), command.epoch(), answer)
            }
            Self::Close(close) => {
                write.command_result(request(command, close.clone()), command.epoch(), answer)
            }
            Self::Conclude(conclude) => {
                write.command_result(request(command, conclude.clone()), command.epoch(), answer)
            }
        };
        recorded.map_err(|error| {
            store_fault(format!("task::{}-receipt", self.verb()), error.to_string())
        })
    }
}

/// Dispatch one operator settlement: withdrawal, closure, or Design conclusion.
pub(in crate::board_command) fn dispatch_settlement(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    repository: Option<&Repository>,
) -> Option<Outcome<CommandAnswer>> {
    let settlement = match command.body() {
        wire::intent::Intent::TaskDelete(delete) => Settlement::Delete(delete),
        wire::intent::Intent::TaskClose(close) => Settlement::Close(close),
        wire::intent::Intent::TaskConclude(conclude) => Settlement::Conclude(conclude),
        _ => return None,
    };
    Some(settle(bus, command, settlement, repository))
}

/// The decision write one staged conclusion joins: its journal write, the
/// decision fact the conclusion follows, and the instant it settles at.
pub(in crate::board_command) struct DecisionWrite<'a> {
    pub(in crate::board_command) repository: Option<&'a Repository>,
    pub(in crate::board_command) write: &'a mut JournalWrite,
    pub(in crate::board_command) decided: PendingFact,
    pub(in crate::board_command) at: Instant,
}

/// Stage an accepted pass recommendation into the decision's own write,
/// with the proposal's admitted authority and the root settlement guards.
pub(in crate::board_command) fn stage_conclusion(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    conclude: &TaskConclude,
    decision: DecisionWrite<'_>,
    route: wire::rooms::ProposalDecisionRoute,
) -> Result<Vec<TaskHandle>, Outcome<CommandAnswer>> {
    let DecisionWrite {
        write,
        decided,
        at,
        repository,
    } = decision;
    let settlement = Settlement::Conclude(conclude);
    let snapshot = validated_working_snapshot(
        bus,
        repository,
        command.actor().clone(),
        std::slice::from_ref(settlement.handle()),
    )?;
    guard_task_projection(write, snapshot.answer.task_barrier.clone());
    let entry = admitted_entry(&snapshot, settlement)?;
    require_finishable_pass(&snapshot, entry, Some(route))?;
    guard_root_finish(write, entry);
    let oops_generation = prepare_oops_settlement(write, &snapshot, entry)?;
    stage_with_controlled(
        write,
        &snapshot,
        entry,
        settlement,
        Staging {
            cause: FactCause::Pending(decided),
            at,
            oops_generation,
        },
    )
    .map(|(_, closed, _)| closed)
}

/// Stage the validated final holder's finish in the round's own write.
/// The completion path consumes this claim, including any parked commits.
pub(in crate::board_command) fn stage_local_conclusion(
    write: &mut JournalWrite,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    actor: &Actor,
    conclusion: body::DesignConclusion,
    decided: PendingFact,
) -> Result<PendingFact, Outcome<CommandAnswer>> {
    let at = write.at();
    let post = super::super::progress::freed_projection(
        entry,
        actor,
        entry.statement().clone(),
        entry.workflow().clone(),
    );
    let conclude = TaskConclude {
        task: post.handle().clone(),
        conclusion,
    };
    stage_with_controlled(
        write,
        snapshot,
        &post,
        Settlement::Conclude(&conclude),
        Staging {
            cause: FactCause::Pending(decided),
            at,
            oops_generation: None,
        },
    )
    .map(|(_, _, settled)| settled)
}

/// Stage the closure of every output a decision rejected, with each pending
/// subtree it controls, into the decision's own `write`. A rejected output
/// is settled by the operator's veto rather than left pending behind its
/// Design; a held one refuses the decision and names its holder.
pub(in crate::board_command) fn stage_rejection(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    rejected: &[TaskHandle],
    validation: &str,
    decision: DecisionWrite<'_>,
) -> Result<Vec<TaskHandle>, Outcome<CommandAnswer>> {
    let DecisionWrite {
        write,
        decided: cause,
        at,
        repository,
    } = decision;
    let snapshot = validated_working_snapshot(bus, repository, command.actor().clone(), rejected)?;
    guard_task_projection(write, snapshot.answer.task_barrier.clone());
    let mut closed = Vec::with_capacity(rejected.len());
    for handle in rejected {
        if task_entry(&snapshot.entries, handle).is_some_and(|entry| {
            !entry.workflow().status.is_pending() || closed.contains(entry.handle())
        }) {
            continue;
        }
        let close = TaskClose {
            task: handle.clone(),
            validation: validation.to_owned(),
            force_claimed: false,
        };
        let settlement = Settlement::Close(&close);
        let entry = admitted_entry(&snapshot, settlement)?;
        let controlled = board::controlled_pending(&snapshot.entries, entry.born());
        require_controlled_unheld(&controlled, settlement)?;
        let (_, settled) = stage(
            write,
            entry,
            settlement,
            Staging {
                cause: FactCause::Pending(cause),
                at,
                oops_generation: None,
            },
        )?;
        closed.push(entry.handle().clone());
        for controlled in controlled {
            if closed.contains(controlled.handle()) {
                continue;
            }
            let close = TaskClose {
                task: controlled.handle().clone(),
                validation: validation.to_owned(),
                force_claimed: false,
            };
            stage(
                write,
                controlled,
                Settlement::Close(&close),
                Staging {
                    cause: FactCause::Pending(settled),
                    at,
                    oops_generation: None,
                },
            )?;
            closed.push(controlled.handle().clone());
        }
    }
    Ok(closed)
}

fn settle(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    settlement: Settlement<'_>,
    repository: Option<&Repository>,
) -> Outcome<CommandAnswer> {
    let snapshot = match validated_working_snapshot(
        bus,
        repository,
        command.actor().clone(),
        std::slice::from_ref(settlement.handle()),
    ) {
        Ok(snapshot) => snapshot,
        Err(outcome) => return outcome,
    };
    let entry = match admitted_entry(&snapshot, settlement) {
        Ok(entry) => entry,
        Err(outcome) => return outcome,
    };
    if matches!(settlement, Settlement::Conclude(_))
        && let Err(outcome) = require_finishable_pass(&snapshot, entry, None)
    {
        return outcome;
    }
    if entry.is_draft() && !matches!(settlement, Settlement::Delete(_)) {
        return refusal(
            "task::draft-settlement-refused",
            Some(standing_detail(entry)),
            format!(
                "advance the draft with spice task file {handle}, or withdraw it with spice task delete {handle}",
                handle = entry.handle(),
            ),
        );
    }
    let at = match current_instant() {
        Ok(at) => at,
        Err(outcome) => return outcome,
    };
    let origin = match task_origin(entry.born()) {
        Ok(origin) => origin,
        Err(outcome) => return outcome,
    };
    let mut write = JournalWrite::new(command.actor().clone(), origin, at, Producer::CommandDoor);
    guard(&mut write, command.expected().to_vec());
    snapshot.guard_ownership(&mut write);
    guard_task_projection(&mut write, snapshot.answer.task_barrier.clone());
    if matches!(settlement, Settlement::Conclude(_)) {
        guard_root_finish(&mut write, entry);
    }
    let oops_generation = match prepare_oops_settlement(&mut write, &snapshot, entry) {
        Ok(generation) => generation,
        Err(outcome) => return outcome,
    };
    let (post, closed, _) = match stage_with_controlled(
        &mut write,
        &snapshot,
        entry,
        settlement,
        Staging {
            cause: FactCause::Root,
            at,
            oops_generation,
        },
    ) {
        Ok(staged) => staged,
        Err(outcome) => return outcome,
    };
    let answer = wire::intent::TaskAnswer {
        diagnostic: None,
        duplicates: Vec::new(),
        duplicates_omitted: 0,
        ownership: Some(snapshot.ownership(&post)),
        placement: None,
        created: Default::default(),
        taste: None,
        completion_contract: None,
        task: entry.handle().clone(),
        status: settlement.outcome().as_str().to_owned(),
        completion: None,
        claim: None,
        closed,
        next: next_action(&snapshot, &post),
    };
    if let Err(outcome) = settlement.receipt(&mut write, command, answer.clone()) {
        return outcome;
    }
    committed(bus, write, CommandAnswer::Task(Box::new(answer)))
}

/// Where one settlement stages in its write: the fact it follows, the instant
/// it settles at, and the oops generation it advances, if any.
struct Staging {
    cause: FactCause,
    at: Instant,
    oops_generation: Option<wire::OopsGenerationHead>,
}

/// Stage one terminal task and every pending subtree its disposition can no
/// longer release.
fn stage_with_controlled(
    write: &mut JournalWrite,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    settlement: Settlement<'_>,
    staging: Staging,
) -> Result<(Entry, Vec<TaskHandle>, PendingFact), Outcome<CommandAnswer>> {
    let controlled = board::controlled_pending(&snapshot.entries, entry.born());
    require_controlled_unheld(&controlled, settlement)?;
    let at = staging.at;
    let (post, settled) = stage(write, entry, settlement, staging)?;
    if controlled.is_empty() {
        return Ok((post, Vec::new(), settled));
    }
    let validation = controlled_validation(entry, settlement);
    let mut closed = Vec::with_capacity(controlled.len());
    for controlled in controlled {
        let close;
        let delete;
        let disposition = if matches!(settlement, Settlement::Conclude(_)) {
            delete = TaskDelete {
                task: controlled.handle().clone(),
                reason: validation.clone(),
                force_claimed: false,
            };
            Settlement::Delete(&delete)
        } else {
            close = TaskClose {
                task: controlled.handle().clone(),
                validation: validation.clone(),
                force_claimed: settlement.force_claimed(),
            };
            Settlement::Close(&close)
        };
        stage(
            write,
            controlled,
            disposition,
            Staging {
                cause: FactCause::Pending(settled),
                at,
                oops_generation: None,
            },
        )?;
        closed.push(controlled.handle().clone());
    }
    Ok((post, closed, settled))
}

/// Stage the settlement fact and the settled workflow, and free a forced
/// claim, returning the settled entry and its causal fact.
fn stage(
    write: &mut JournalWrite,
    entry: &Entry,
    settlement: Settlement<'_>,
    staging: Staging,
) -> Result<(Entry, PendingFact), Outcome<CommandAnswer>> {
    let Staging {
        cause,
        at,
        oops_generation,
    } = staging;
    let claimed = entry
        .active_claims()
        .next()
        .map(|held| held.claim().actor.clone());
    let released = entry
        .active_claims()
        .map(board::TaskClaim::claimed)
        .collect::<Vec<_>>();
    let post = projected_settled_entry(entry, settlement, at, claimed.is_some());
    let settled = settlement.fact(write, entry, claimed.clone(), cause)?;
    let workflow = post.workflow().clone();
    write.workflow_head(entry.born().clone(), settled, move |_| workflow);
    if let Some(generation) = oops_generation {
        let revision = generation.revision.checked_add(1).ok_or_else(|| {
            store_fault(
                "task::oops-generation-exhausted",
                "the OOPS generation revision cannot advance",
            )
        })?;
        write
            .fact(
                body::OopsGenerationAdvanced {
                    revision,
                    from: generation.design,
                    to: None,
                },
                FactCause::Pending(settled),
            )
            .map_err(|error| store_fault("task::oops-generation-build", error.to_string()))?;
    }
    for claimed in released {
        let claim = post
            .claim(claimed)
            .expect("a held claim remains as freed history")
            .claim()
            .clone();
        write.claim_head(entry.born().clone(), settled, move |fact| ClaimHead {
            fact,
            ..claim
        });
    }
    Ok((post, settled))
}

fn prepare_oops_settlement(
    write: &mut JournalWrite,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
) -> Result<Option<wire::OopsGenerationHead>, Outcome<CommandAnswer>> {
    if entry.statement().intent != Some(wire::TaskIntent::OpportunisticDesign) {
        return Ok(None);
    }
    let Some(observed) = snapshot.answer.oops_generation.as_ref() else {
        return Err(protocol_fault(
            "task::oops-generation-missing",
            "the current opportunistic Design has no generation authority",
        ));
    };
    if observed.body.design.as_ref() != Some(entry.born()) {
        return Err(refusal(
            "task::oops-generation-moved",
            Some(entry.handle().to_string()),
            "read the current OOPS generation and retry its settlement",
        ));
    }
    let position = observed.position;
    let design = observed.body.design.clone();
    write.guard(JournalGuard::new(move |read| {
        let current = read.oops_generation()?;
        if current.as_ref().map(journal::JournalHead::position) == Some(position)
            && current.and_then(|head| head.into_body().design) == design
        {
            Ok(())
        } else {
            Err(GuardError::refused(
                "task::oops-generation-moved: OOPS generation changed before settlement",
            ))
        }
    }));
    Ok(Some(observed.body.clone()))
}

fn require_controlled_unheld(
    controlled: &[&Entry],
    settlement: Settlement<'_>,
) -> Result<(), Outcome<CommandAnswer>> {
    let Some((entry, claim)) = controlled.iter().find_map(|entry| {
        entry
            .active_claims()
            .next()
            .map(|held| (*entry, held.claim()))
    }) else {
        return Ok(());
    };
    if settlement.force_claimed() {
        return Ok(());
    }
    let remedy = if matches!(settlement, Settlement::Conclude(_)) {
        "the holder checkpoints its work and runs `spice task free`; retry the Design conclusion once every controlled task is unheld"
    } else {
        "rerun with --force-claimed to settle the controller and take every controlled task from its holder"
    };
    Err(refusal(
        "task::controlled-descendant-claimed",
        Some(format!("{} held by {}", entry.handle(), claim.actor)),
        remedy,
    ))
}

fn optional_settlement_text(text: &str) -> String {
    if text.trim().is_empty() {
        String::new()
    } else {
        text.to_owned()
    }
}

fn controlled_validation(controller: &Entry, settlement: Settlement<'_>) -> String {
    let detail = match settlement {
        Settlement::Delete(delete) if !delete.reason.trim().is_empty() => {
            format!("was deleted: {}", delete.reason.trim())
        }
        Settlement::Delete(_) => "was deleted".to_owned(),
        Settlement::Close(close) if !close.validation.trim().is_empty() => {
            format!("was closed: {}", close.validation.trim())
        }
        Settlement::Close(_) => "was closed".to_owned(),
        Settlement::Conclude(TaskConclude {
            conclusion: body::DesignConclusion::Done { .. },
            ..
        }) => "was concluded before selecting this output".to_owned(),
        Settlement::Conclude(TaskConclude {
            conclusion: conclusion @ body::DesignConclusion::Collapsed { .. },
            ..
        }) => conclusion.note().map_or_else(
            || "finished with a failed premise".to_owned(),
            |reason| format!("was collapsed: {}", reason.trim()),
        ),
    };
    format!("Controller {} {detail}", controller.handle())
}

/// The named, unsettled entry, refusing empty text, a settlement that does not
/// fit its intent, and an unforced live claim.
fn admitted_entry<'a>(
    snapshot: &'a ValidatedSnapshot,
    settlement: Settlement<'_>,
) -> Result<&'a Entry, Outcome<CommandAnswer>> {
    let Some(entry) = task_entry(&snapshot.entries, settlement.handle()) else {
        return Err(refusal(
            "task::unknown",
            Some(settlement.handle().to_string()),
            "read board and name one current task handle",
        ));
    };
    let design = entry
        .statement()
        .intent
        .is_some_and(wire::TaskIntent::is_design);
    if let Err((reason, remedy)) = settlement.require_text(design) {
        return Err(refusal(reason, Some(entry.handle().to_string()), remedy));
    }
    match settlement {
        Settlement::Conclude(_) if !design => {
            return Err(refusal(
                "task::conclude-not-design",
                Some(entry.handle().to_string()),
                "conclude only a Design; close or delete other work",
            ));
        }
        _ => {}
    }
    if entry.workflow().status.is_completed() {
        return Err(refusal(
            "task::settled",
            Some(entry.handle().to_string()),
            "a completed task is history and stays on the board",
        ));
    }
    if entry.workflow().status.is_deleted() {
        return Err(refusal(
            "task::already-deleted",
            Some(entry.handle().to_string()),
            "the task is already withdrawn; read its recorded reason",
        ));
    }
    if matches!(settlement, Settlement::Conclude(_))
        && !wire::intent::is_open_design(entry.statement().intent, entry.workflow())
    {
        return Err(refusal(
            "task::conclude-not-open",
            Some(entry.handle().to_string()),
            "conclude a Design only after it reaches its open design phase",
        ));
    }
    if let Some(held) = entry.active_claims().next()
        && !settlement.force_claimed()
    {
        let claim = held.claim();
        let (reason, remedy) = settlement.claimed_refusal();
        return Err(refusal(reason, Some(claim.actor.to_string()), remedy));
    }
    Ok(entry)
}

fn require_finishable_pass(
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    route: Option<wire::rooms::ProposalDecisionRoute>,
) -> Result<(), Outcome<CommandAnswer>> {
    if task_heads_by_stamp(&snapshot.answer, entry.born())?
        .nested_acceptance
        .is_some()
    {
        return Err(nested_finish_refusal(entry.handle()));
    }
    let pass = entry.design();
    if pass.end == Some(wire::rooms::DesignPassEnd::Abandoned) && !pass.has_completed_pass() {
        return Err(refusal(
            "task::conclude-pass-interrupted",
            Some(entry.handle().to_string()),
            "resume research and submit the pass with the final `spice task done` arrival",
        ));
    }
    if pass.pass.is_some() {
        let Some(submitted) = snapshot.facts.design_proposal(entry.born()) else {
            return Err(refusal(
                "preparation::finish-offer-pending",
                Some(entry.handle().to_string()),
                "return the retained pass to research before finishing",
            ));
        };
        if submitted.outputs.is_empty()
            && (matches!(
                route,
                Some(
                    wire::rooms::ProposalDecisionRoute::Peer
                        | wire::rooms::ProposalDecisionRoute::LastResort
                )
            ) || matches!(submitted.approval,
                    Some(wire::rooms::ProposalApproval::Operator { principal })
                        if snapshot.answer.principal == Actor::Principal(principal)))
        {
            return Ok(());
        }
        return Err(refusal(
            "preparation::finish-offer-pending",
            Some(entry.handle().to_string()),
            "resolve or return the exact proposal under its recorded approval route before finishing",
        ));
    }
    Ok(())
}

/// The projection guard protects the containment and intent heads. Also
/// refuse if the parent accepted the Design since the settlement was planned.
fn guard_root_finish(write: &mut JournalWrite, entry: &Entry) {
    let Some(preparation) = &entry.statement().preparation else {
        return;
    };
    let parent = preparation.parent.clone();
    let child = entry.born().clone();
    write.guard(JournalGuard::new(move |read| {
        if read.authorization_head(&child)?.is_some_and(|head| {
            head.body().decision.controller == parent
        }) && read.task_head(&parent)?.is_some_and(|head| {
            head.body().intent.is_some_and(wire::TaskIntent::is_design)
        }) {
            return Err(GuardError::refused("task::finish-nested: an accepted nested Design must finish through its final holder"));
        }
        Ok(())
    }));
}

pub(in crate::board_command) fn nested_finish_refusal(task: &TaskHandle) -> Outcome<CommandAnswer> {
    refusal(
        "task::finish-nested",
        Some(task.to_string()),
        "the final holder finishes an accepted nested Design with `spice task done --finish delivered|failed`; return any retained pass to research",
    )
}

fn projected_settled_entry(
    entry: &Entry,
    settlement: Settlement<'_>,
    at: Instant,
    release_claim: bool,
) -> Entry {
    let mut workflow = entry.workflow().clone();
    let conclusion = match settlement {
        Settlement::Delete(_) => {
            wire::WorkflowConclusion::Negative(wire::WorkflowNegative::Deleted)
        }
        Settlement::Close(_)
        | Settlement::Conclude(TaskConclude {
            conclusion: body::DesignConclusion::Collapsed { .. },
            ..
        }) => wire::WorkflowConclusion::Negative(wire::WorkflowNegative::Closed),
        Settlement::Conclude(TaskConclude {
            conclusion: body::DesignConclusion::Done { .. },
            ..
        }) => {
            let review = match workflow.status.review() {
                Some(wire::WorkflowReview::Clean) => wire::WorkflowCompletionReview::Clean,
                Some(wire::WorkflowReview::Unassigned) => {
                    wire::WorkflowCompletionReview::Unassigned
                }
                None => unreachable!("admission accepts only a pending workflow"),
            };
            wire::WorkflowConclusion::Positive { review }
        }
    };
    workflow.status = wire::WorkflowStatus::Settled { at, conclusion };
    let claims = entry
        .claims()
        .iter()
        .map(|held| {
            let mut claim = held.claim().clone();
            if release_claim && held.is_active() {
                claim.disposition = ClaimDisposition::Freed;
            }
            (claim, held.lease().cloned())
        })
        .collect();
    Entry::new(
        entry.statement().clone(),
        workflow,
        entry.completion().clone(),
        claims,
    )
    .expect("settling an admitted task preserves a valid historical entry")
    .with_design(entry.design())
    .with_creator_team(entry.creator_team())
}
