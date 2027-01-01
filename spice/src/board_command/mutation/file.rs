//! File a saved Draft, or explicitly recover legacy work with no release gate.
//! Filing a controlled candidate never activates it. An ordinary Draft advances
//! if its construction passes validation, optionally taking a claim in the
//! same write. A construction refusal on ordinary filing leaves a diagnostic
//! on the submitted Draft; authority refusals write nothing.

use super::super::preparation::nesting;
use super::activation::{AdvanceRefusal, Destination};
use super::*;

pub(in crate::board_command) fn task_file(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    file: &TaskFile,
    repository: Option<Host<'_>>,
) -> Outcome<CommandAnswer> {
    let snapshot = match validated_working_snapshot(
        bus,
        repository.map(|host| host.repository),
        command.actor().clone(),
        std::slice::from_ref(&file.task),
    ) {
        Ok(snapshot) => snapshot,
        Err(outcome) => return outcome,
    };
    let Some(entry) = task_entry(&snapshot.entries, &file.task) else {
        return refusal(
            "task::unknown",
            Some(file.task.to_string()),
            "read board and name one current task handle",
        );
    };
    if let Err(outcome) = admit_file_entry(&snapshot, entry, command, file) {
        return outcome;
    }
    let recovered_from = if file.recover {
        match admit_recovery(&snapshot, entry, command) {
            Ok(parent) => Some(parent),
            Err(outcome) => return outcome,
        }
    } else if let Some(preparation) = &entry.statement().preparation {
        return file_candidate(bus, command, &snapshot, entry, file, preparation);
    } else {
        None
    };
    file_work(
        bus,
        command,
        &snapshot,
        entry,
        file,
        repository,
        recovered_from,
    )
}

fn file_work(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    file: &TaskFile,
    repository: Option<Host<'_>>,
    recovered_from: Option<&BoardTask>,
) -> Outcome<CommandAnswer> {
    let mut statement = entry.statement().clone();
    if let Some(topic) = &file.topic {
        statement.topic = match exact_topic(topic) {
            Ok(topic) => topic,
            Err(outcome) => return outcome,
        };
    }
    let activates_oops_design = statement
        .intent
        .is_some_and(wire::TaskIntent::is_opportunistic_design)
        && statement
            .topic
            .path
            .as_ref()
            .is_some_and(|topic| topic.as_str() == wire::OOPS_DESIGN_TOPIC);
    if !activates_oops_design
        && let Some(topic) = &statement.topic.path
        && let Err(outcome) = refuse_reserved_oops_topic(topic)
    {
        return outcome;
    }
    let Some(entering) = entry.workflow().flow.get(1) else {
        return refusal(
            "task::flow-invalid",
            Some(entry.handle().to_string()),
            "declare at least one phase after draft",
        );
    };
    let destination = match Destination::resolve(bus, snapshot, &statement, entering) {
        Ok(destination) => destination,
        Err(outcome) => return outcome,
    };
    let activation = match activation::validate(
        snapshot,
        command,
        repository,
        statement,
        entry.workflow(),
        &destination,
        &[],
    ) {
        Ok(activation) => activation,
        Err(AdvanceRefusal::Construction(outcome)) if recovered_from.is_none() => {
            return submit_draft(bus, command, snapshot, entry, file, outcome);
        }
        Err(refused) => return refused.into_outcome(),
    };
    advance_draft(
        bus,
        command,
        snapshot,
        entry,
        file,
        repository,
        activation,
        &destination,
        recovered_from,
    )
}

/// Filing requires a pending, unheld Draft with exact statement and route.
fn admit_file_entry(
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    command: &wire::AdmittedCommand,
    file: &TaskFile,
) -> Result<(), Outcome<CommandAnswer>> {
    let heads = visible_task(snapshot, entry.born())?;
    for witness in [statement_witness(heads), workflow_witness(heads)] {
        if !command.expected().contains(&witness) {
            return Err(refusal(
                "task::witness-moved",
                Some(format!("{} current={witness:?}", entry.handle())),
                "read the board again and retry with the current statement and workflow witnesses",
            ));
        }
    }
    if !entry.is_draft() {
        return Err(refusal(
            "task::not-draft",
            Some(format!(
                "{} phase={}",
                entry.handle(),
                entry.workflow().phase
            )),
            "task file advances only a draft; advance active work with spice task done",
        ));
    }
    if !entry.workflow().status.is_pending() {
        return Err(refusal(
            "task::settled",
            Some(entry.handle().to_string()),
            "file only a pending draft",
        ));
    }
    if entry.is_held() {
        return Err(refusal(
            "task::draft-held",
            Some(entry.handle().to_string()),
            "a held draft advances through its holder's spice task done",
        ));
    }
    if entry.is_controlled() && (file.claim || file.topic.is_some()) {
        return Err(refusal(
            "task::claim-controlled",
            Some(file.task.to_string()),
            "file a planning candidate without --claim or --into; only its parent can release it",
        ));
    }
    Ok(())
}

/// Only the original standalone ordinary parent's positive settlement
/// establishes that no Plan or Design approval is being bypassed.
fn recoverable(entry: &Entry, preparation: &wire::TaskPreparation, parent: &BoardTask) -> bool {
    preparation.construction == *entry.born()
        && preparation.parent == preparation.controller
        && parent.workflow.body.concluded_positively()
        && !nesting::has_release(parent.statement.body.intent, &parent.workflow.body.flow)
}

fn admit_recovery<'a>(
    snapshot: &'a ValidatedSnapshot,
    entry: &Entry,
    command: &wire::AdmittedCommand,
) -> Result<&'a BoardTask, Outcome<CommandAnswer>> {
    if !command.holds(wire::principal::PrincipalRole::Operator) {
        return Err(refusal(
            "task::file-recovery-authority",
            Some(entry.handle().to_string()),
            "an operator must explicitly recover a stranded Draft",
        ));
    }
    if let Some(preparation) = &entry.statement().preparation {
        let parent = visible_task(snapshot, &preparation.parent)?;
        if recoverable(entry, preparation, parent) {
            return Ok(parent);
        }
    }
    Err(refusal(
        "task::file-recovery-ineligible",
        Some(entry.handle().to_string()),
        "recover only a Draft stranded under positively settled ordinary work; use normal filing or the controlling Plan or Design for other Drafts",
    ))
}

/// Mark the draft submitted and keep it, carrying the construction diagnostic
/// the author repairs; a row already submitted hears the refusal alone.
fn submit_draft(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    file: &TaskFile,
    outcome: Outcome<CommandAnswer>,
) -> Outcome<CommandAnswer> {
    if entry.workflow().submitted {
        return outcome;
    }
    let mut write = match prepare_mutation_write(command, entry, snapshot, None) {
        Ok(write) => write,
        Err(outcome) => return outcome,
    };
    if let Err(outcome) = activation::append_submitted(&mut write, entry) {
        return outcome;
    }
    let post = match activation::submitted_entry(entry) {
        Ok(post) => post,
        Err(outcome) => return outcome,
    };
    let mut answer = file_answer(snapshot, command, &post, None, None);
    answer.status = "submitted".to_owned();
    answer.diagnostic = Some(activation::diagnostic(&outcome));
    answer.next = match &outcome {
        Outcome::Refusal(refusal) => refusal
            .diagnostic()
            .and_then(wire::RefusalDiagnostic::detail)
            .map(Box::from),
        _ => None,
    };
    if let Err(error) = write.command_result(
        request(command, file.clone()),
        command.epoch(),
        answer.clone(),
    ) {
        return store_fault("task::submitted-receipt", error.to_string());
    }
    committed(bus, write, CommandAnswer::Task(Box::new(answer)))
}

fn file_candidate(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    file: &TaskFile,
    preparation: &wire::TaskPreparation,
) -> Outcome<CommandAnswer> {
    let stage = || {
        let parent = visible_task(snapshot, &preparation.parent)?;
        nesting::admit_child(
            &preparation.parent,
            parent.statement.body.intent,
            &parent.workflow.body.flow,
            entry.statement().intent,
            &entry.workflow().flow,
        )?;
        let mut expected = vec![statement_witness(parent), workflow_witness(parent)];
        if !nesting::accepts_candidates(parent.statement.body.intent, &parent.workflow.body) {
            let detail = if recoverable(entry, preparation, parent) {
                format!(
                    "an operator can recover this Draft with `spice task file {} --recover`",
                    entry.handle()
                )
            } else {
                "file candidates only under a pending Plan or open Design".to_owned()
            };
            return Err(refusal(
                "task::file-parent-not-open",
                Some(parent.statement.body.handle.to_string()),
                detail,
            ));
        }
        let author = planning::owns_unclaimed_draft(parent, command.actor());
        if author {
            expected.push(claim_witness(parent));
        } else if !command.holds(wire::principal::PrincipalRole::Operator) {
            let parent_entry = snapshot
                .entries
                .iter()
                .find(|row| row.born() == &preparation.parent)
                .expect("validated parent row has an entry");
            let denied = || {
                refusal(
                    "task::file-authority",
                    Some(parent.statement.body.handle.to_string()),
                    "hold the current parent claim or file as operator",
                )
            };
            let active = board::Active::admit(parent_entry, command.actor(), current_instant()?)
                .map_err(|_| denied())?;
            let held = parent.held_by(command.actor()).ok_or_else(denied)?;
            if active.epoch() != command.epoch() {
                return Err(denied());
            }
            expected.push(held.witness(&preparation.parent));
            expected.push(held.lease_witness(&preparation.parent).ok_or_else(denied)?);
            expected.push(client::residency_witness(
                &snapshot.answer,
                active.lane(),
                held.claim.body.occupant,
            ));
        }
        if !preparation.is_parked(entry.workflow()) {
            expected.extend_from_slice(command.expected());
            check_witnesses(bus, expected)?;
            return Err(refusal(
                "task::already-filed",
                Some(entry.handle().to_string()),
                "this Draft is already filed; its parent controls release",
            ));
        }
        planning::refuse_disposed_construction(snapshot, entry.statement(), &[])?;
        let mut write = prepare_mutation_write(command, entry, snapshot, None)?;
        guard(&mut write, expected);
        guard_task_projection(&mut write, snapshot.answer.task_barrier.clone());
        activation::append_submitted(&mut write, entry)?;
        let post = activation::submitted_entry(entry)?;
        let mut answer = file_answer(snapshot, command, &post, None, None);
        answer.status = "candidate".to_owned();
        write
            .command_result(
                request(command, file.clone()),
                command.epoch(),
                answer.clone(),
            )
            .map_err(|error| store_fault("task::submitted-receipt", error.to_string()))?;
        Ok::<_, Outcome<CommandAnswer>>((write, answer))
    };
    match stage() {
        Ok((write, answer)) => committed(bus, write, CommandAnswer::Task(Box::new(answer))),
        Err(outcome) => outcome,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one advance names every authority the validator admitted"
)]
fn advance_draft(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    file: &TaskFile,
    repository: Option<Host<'_>>,
    activation: activation::Activation,
    destination: &Destination,
    recovered_from: Option<&BoardTask>,
) -> Outcome<CommandAnswer> {
    let generation = match oops::activation_generation(bus, &activation.statement) {
        Ok(generation) => generation,
        Err(outcome) => return outcome,
    };
    let post = match Entry::new(
        activation.statement.clone(),
        activation.workflow.clone(),
        entry.completion().clone(),
        entry.claim_bodies(),
    ) {
        Ok(post) => post
            .with_design(entry.design())
            .with_creator_team(entry.creator_team()),
        Err(error) => {
            return refusal(
                "task::advance-refused",
                Some(error.to_string()),
                "advance the row into a valid topic with a valid flow and dependencies",
            );
        }
    };
    let atomic_claim =
        match prepare_mutation_claim(bus, command, repository, snapshot, &post, file.claim) {
            Ok(claim) => claim,
            Err(outcome) => return outcome,
        };
    let claim_answer = atomic_claim.as_ref().map(|claim| claim.answer.clone());
    let next = claim_answer
        .as_ref()
        .and_then(|claim| claim.next.clone())
        .or_else(|| next_action(snapshot, &post));
    let mut write = match prepare_mutation_write(command, entry, snapshot, atomic_claim.as_ref()) {
        Ok(write) => write,
        Err(outcome) => return outcome,
    };
    activation.guard(&mut write);
    destination.guard(&mut write);
    if let Some(parent) = recovered_from {
        guard(
            &mut write,
            vec![statement_witness(parent), workflow_witness(parent)],
        );
    }
    if let Some((witness, advanced)) = generation {
        guard(&mut write, vec![witness]);
        if let Err(error) = write.fact(advanced, FactCause::Root) {
            return store_fault("task::oops-generation-build", error.to_string());
        }
    }
    let placement = destination.placement();
    let cause = if activation.statement != *entry.statement() {
        match append_statement_edit(&mut write, entry, activation.statement) {
            Ok(edited) => FactCause::Pending(edited),
            Err(outcome) => return outcome,
        }
    } else {
        FactCause::Root
    };
    if let Err(outcome) =
        activation::append_advance(&mut write, entry.born(), activation.workflow, cause)
    {
        return outcome;
    }
    let prepared_claim_git = match atomic_claim {
        Some(claim) => match claim.prepared.append(&mut write, command, &post) {
            Ok(prepared) => prepared,
            Err(outcome) => return outcome,
        },
        None => None,
    };
    let mut answer = file_answer(snapshot, command, &post, claim_answer, next);
    answer.placement = placement;
    if let Err(error) = write.command_result(
        request(command, file.clone()),
        command.epoch(),
        answer.clone(),
    ) {
        if let Some(prepared) = prepared_claim_git
            && let Err(rollback) = prepared.rollback()
        {
            return task_git_outcome(rollback);
        }
        return store_fault("task::advance-receipt", error.to_string());
    }
    let body = CommandAnswer::Task(Box::new(answer));
    if let Some(prepared) = prepared_claim_git {
        committed_with_task_git(bus, write, body, PreparedTaskGit::Claim(prepared))
    } else {
        committed(bus, write, body)
    }
}

/// Publish the statement as the advance leaves it: placed and taste-reviewed.
pub(in crate::board_command) fn append_statement_edit(
    write: &mut JournalWrite,
    entry: &Entry,
    statement: TaskHead,
) -> Result<PendingFact, Outcome<CommandAnswer>> {
    let revision = u32::try_from(entry.statement().revision.get())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    let edited = write
        .fact(
            body::TaskEdited {
                task: entry.born().clone(),
                revision,
                dependencies: None,
                flow: None,
                intent: None,
            },
            FactCause::Root,
        )
        .map_err(|error| store_fault("task::edit-build", error.to_string()))?;
    write.task_head(edited, move |position| {
        published_statement(
            TaskHead {
                revision: position,
                ..statement
            },
            position,
        )
    });
    Ok(edited)
}

fn file_answer(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    post: &Entry,
    claim: Option<Box<wire::intent::ClaimAnswer>>,
    next: Option<Box<str>>,
) -> wire::intent::TaskAnswer {
    wire::intent::TaskAnswer {
        diagnostic: None,
        duplicates: Vec::new(),
        duplicates_omitted: 0,
        ownership: Some(snapshot.ownership(post)),
        placement: None,
        created: Default::default(),
        taste: answered_taste(command.actor(), post.statement().taste.as_ref()),
        completion_contract: Some(
            completion_contract(
                &post.statement().term,
                post.born(),
                post.statement().intent,
                snapshot.entries.iter(),
            )
            .into_boxed_str(),
        ),
        task: post.handle().clone(),
        status: post.workflow().phase.to_string(),
        completion: None,
        claim,
        closed: Vec::new(),
        next,
    }
}
