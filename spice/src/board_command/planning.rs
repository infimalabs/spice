use super::*;
use board::control::declares_plan;

/// The one open phase a Design walks until the operator concludes it.
const DESIGN_PHASE: &str = "design";

/// The flow a creation that names none walks. A Design's open questions are
/// its acceptance, which it must make explicit before leaving draft; a
/// creation without acceptance prepends no plan bookend.
pub(super) fn default_flow(intent: Option<wire::TaskIntent>, flow: Option<&str>) -> Option<&str> {
    flow.or(match intent {
        Some(wire::TaskIntent::Plan) => Some("plan,review"),
        Some(wire::TaskIntent::Design | wire::TaskIntent::OpportunisticDesign) => {
            Some(DESIGN_PHASE)
        }
        None => None,
    })
}

/// Admit a Design's typed routes, each with draft at index zero: the direct
/// Design flow, or one ordinary intake phase before it.
pub(super) fn admit_design_flow(
    intent: Option<wire::TaskIntent>,
    flow: &[wire::Phase],
) -> Result<(), Outcome<CommandAnswer>> {
    if intent.is_none_or(|intent| intent.admits_flow(flow)) {
        return Ok(());
    }
    let flow = flow.iter().map(|phase| phase.as_str()).collect::<Vec<_>>();
    Err(refusal(
        "task::design-flow",
        Some(flow.join(",")),
        "use one admitted Design route: design, plan,design, or review,design",
    ))
}

/// Whether `phase` constructs work: a parent in it is a planning context.
fn constructs_work(phase: &str) -> bool {
    matches!(phase, "plan" | DESIGN_PHASE)
}

/// Whether `entry` delivers planning rather than implementation: loose
/// commits and recovered work never become part of one.
pub(super) fn planning_deliverable(entry: &Entry) -> bool {
    entry.statement().intent.is_some()
        || declares_plan(entry.statement().intent, &entry.workflow().flow)
        || entry.workflow().phase.as_str() == "design"
}

pub(super) fn admit_capture(entry: &Entry) -> Result<(), Outcome<CommandAnswer>> {
    if planning_deliverable(entry) {
        return Err(refusal(
            "task::capture-planning",
            Some(entry.handle().to_string()),
            "capture implementation only into an execution task, not a planning deliverable",
        ));
    }
    Ok(())
}

pub(super) fn construction_owner<'a>(
    born: &'a wire::TaskStamp,
    preparation: Option<&'a wire::TaskPreparation>,
) -> &'a wire::TaskStamp {
    preparation.map_or(born, |preparation| &preparation.construction)
}

pub(super) fn preparation_parent<'a>(
    board: &'a BoardAnswer,
    add: &TaskAdd,
) -> Result<Option<&'a BoardTask>, Outcome<CommandAnswer>> {
    if let Some(parent) = &add.preparation {
        return task_heads(board, parent).map(Some);
    }
    if add.origin.is_some() || !matches!(board.principal, Actor::Lane(_)) {
        return Ok(None);
    }
    let mut held = board
        .tasks
        .iter()
        .filter(|task| task.held_by(&board.principal).is_some());
    let Some(parent) = held.next() else {
        return Ok(None);
    };
    if held.next().is_some() {
        return Err(protocol_fault(
            "claim::active-ambiguous",
            "creation has more than one ambient claim",
        ));
    }
    Ok((parent.statement.body.intent.is_some()
        || declares_plan(parent.statement.body.intent, &parent.workflow.body.flow)
        || constructs_work(parent.workflow.body.phase.as_str()))
    .then_some(parent))
}

/// Bind a created statement to its planning parent.
pub(super) fn admit_preparation(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    add: &TaskAdd,
    statement: &mut TaskHead,
    workflow: &mut WorkflowHead,
) -> Result<(), Outcome<CommandAnswer>> {
    if command.kind() != CommandKind::TaskAdd {
        return Ok(());
    }
    if let Some(parent) = preparation_parent(&snapshot.answer, add)? {
        if add.preparation.is_none() {
            require_expected(command, &claim_witness(parent))?;
        }
        super::preparation::nesting::admit_child(
            &parent.statement.body.born,
            parent.statement.body.intent,
            &parent.workflow.body.flow,
            statement.intent,
            &workflow.flow,
        )?;
        bind_preparation(snapshot, command, parent, statement)?;
        statement
            .preparation
            .as_mut()
            .expect("bound preparation")
            .filing_required = true;
        workflow.submitted = !add.draft;
        if workflow.submitted {
            refuse_disposed_construction(snapshot, statement, &[])?;
        }
    }
    Ok(())
}

/// Construction lineage is independent of execution prerequisites.
pub(super) fn bind_preparation(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    parent: &BoardTask,
    statement: &mut TaskHead,
) -> Result<(), Outcome<CommandAnswer>> {
    require_expected(command, &statement_witness(parent))?;
    require_expected(command, &workflow_witness(parent))?;
    if !parent.workflow.body.status.is_pending()
        || (parent.statement.body.intent.is_none()
            && !constructs_work(parent.workflow.body.phase.as_str())
            && !declares_plan(parent.statement.body.intent, &parent.workflow.body.flow))
        || (parent
            .statement
            .body
            .intent
            .is_some_and(wire::TaskIntent::is_design)
            && !wire::intent::is_open_design(parent.statement.body.intent, &parent.workflow.body))
    {
        return Err(refusal(
            "task::preparation-refused",
            Some(parent.statement.body.handle.to_string()),
            "associate a preparation Plan or ordinary output with a pending planning context",
        ));
    }
    statement.preparation = Some(wire::TaskPreparation {
        filing_required: false,
        parent: parent.statement.body.born.clone(),
        controller: if parent
            .statement
            .body
            .intent
            .is_some_and(wire::TaskIntent::is_design)
        {
            parent.statement.body.born.clone()
        } else {
            parent.statement.body.preparation.as_ref().map_or_else(
                || parent.statement.body.born.clone(),
                |preparation| {
                    if preparation.parent == preparation.controller {
                        return preparation.controller.clone();
                    }
                    // Retained Plans may name an older outer controller. New
                    // execution still belongs to their direct Design boundary.
                    snapshot
                        .answer
                        .tasks
                        .iter()
                        .find(|task| {
                            task.statement.body.born == preparation.parent
                                && task
                                    .statement
                                    .body
                                    .intent
                                    .is_some_and(wire::TaskIntent::is_design)
                        })
                        .map_or_else(
                            || preparation.controller.clone(),
                            |design| design.statement.body.born.clone(),
                        )
                },
            )
        },
        construction: statement.born.clone(),
    });
    Ok(())
}

pub(super) fn creation_stays_draft(
    add: &TaskAdd,
    statement: &TaskHead,
) -> Result<bool, Outcome<CommandAnswer>> {
    let draft = add.draft || statement.preparation.is_some();
    if draft && add.claim {
        return Err(refusal(
            "task::draft-claim-refused",
            None,
            "construct controlled drafts without claiming them",
        ));
    }
    Ok(draft)
}

pub(super) fn guard_candidate_creation(
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    write: &mut JournalWrite,
) {
    if entry.is_controlled() && entry.workflow().submitted {
        guard_task_projection(write, snapshot.answer.task_barrier.clone());
    }
}

pub(super) fn correction_preparation(entry: &BoardTask) -> Option<wire::TaskPreparation> {
    let statement = &entry.statement.body;
    if statement.intent.is_none()
        && !declares_plan(statement.intent, &entry.workflow.body.flow)
        && statement.preparation.is_none()
    {
        return None;
    }
    Some(wire::TaskPreparation {
        filing_required: false,
        parent: statement.born.clone(),
        controller: statement.preparation.as_ref().map_or_else(
            || statement.born.clone(),
            |preparation| preparation.controller.clone(),
        ),
        construction: construction_owner(&statement.born, statement.preparation.as_ref()).clone(),
    })
}
/// The reviewed parent of a Plan correction that reuses that parent's
/// construction authority instead of constructing a new planning branch.
///
/// Review-created corrections of a root Plan are the only current statements
/// whose preparation parent, controller, and construction owner are the same
/// other task.
pub(super) fn amended_plan_correction_parent<'a>(
    born: &wire::TaskStamp,
    intent: Option<wire::TaskIntent>,
    preparation: Option<&'a wire::TaskPreparation>,
) -> Option<&'a wire::TaskStamp> {
    let preparation = preparation?;
    (intent == Some(wire::TaskIntent::Plan)
        && preparation.parent != *born
        && preparation.controller == preparation.parent
        && preparation.construction == preparation.parent)
        .then_some(&preparation.parent)
}

/// Acceptance-bearing executable outputs associated through construction lineage.
pub(crate) fn plan_outputs<'a, T: TermRow + 'a>(
    born: &wire::TaskStamp,
    rows: impl Iterator<Item = &'a T> + Clone,
) -> Vec<&'a T> {
    rows.filter(|row| {
        row.preparation().is_some_and(|preparation| {
            (preparation.parent == *born || preparation.construction == *born)
                && !preparation.is_parked(row.workflow())
        }) && constructs(row.intent(), row.term(), row.workflow())
    })
    .collect()
}
/// One live child constructed directly under `born`, whether or not it carries
/// acceptance. Such a child blocks a no-construction disposition.
pub(crate) fn pending_child<'a, T: TermRow + 'a>(
    born: &wire::TaskStamp,
    rows: impl Iterator<Item = &'a T>,
) -> Option<&'a T> {
    rows.filter(|row| row.workflow().status.is_pending())
        .find(|row| {
            row.preparation().is_some_and(|preparation| {
                preparation.parent == *born && !preparation.is_parked(row.workflow())
            })
        })
}

/// Admit a successful completion of a task whose intent is Plan only through
/// linked executable work whose statement and workflow the command witnessed.
/// The Plan's own acceptance describes that work; it cannot stand in for it.
pub(super) fn require_output(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    entry: &Entry,
) -> Result<(), Outcome<CommandAnswer>> {
    require_ready_candidates(entry.born(), snapshot.answer.tasks.iter())?;
    let expected = command.expected();
    let outputs = plan_outputs(entry.born(), snapshot.answer.tasks.iter());
    if outputs.iter().any(|output| {
        expected.contains(&statement_witness(output))
            && expected.contains(&workflow_witness(output))
    }) {
        return Ok(());
    }
    let handle = entry.handle();
    if !outputs.is_empty() {
        return Err(refusal(
            "task::plan-witness-missing",
            Some(handle.to_string()),
            "read the current Plan and the work linked to it, then retry",
        ));
    }
    if amended_plan_correction_parent(
        entry.born(),
        entry.statement().intent,
        entry.statement().preparation.as_ref(),
    )
    .is_some()
    {
        if let Some(child) = pending_child(entry.born(), snapshot.answer.tasks.iter()) {
            let child = child.statement.body.handle.to_string();
            return Err(refusal(
                "task::plan-output-missing",
                Some(handle.to_string()),
                format!(
                    "Plan correction {handle} has live child {child}. Complete that child through \
                     its own contract, unlink it, or delete it; ordinary child work may instead \
                     gain substantive acceptance so the correction completes through it"
                ),
            ));
        }
        return Err(refusal(
            "task::plan-output-missing",
            Some(handle.to_string()),
            format!(
                "Plan correction {handle} has no constructed child output. Create one under the \
                 correction, or amend an acceptance-bearing child that its parent Plan already \
                 constructed and record `spice task done --disposition covered --cover HANDLE`"
            ),
        ));
    }
    Err(refusal(
        "task::plan-output-missing",
        Some(handle.to_string()),
        format!(
            "Plan {handle} has no constructed child output carrying acceptance. Create one \
             under it with `spice task add TITLE --pitch TEXT --term TEXT \
             --preparation {handle}`; a Plan whose need warrants no work records why with \
             `spice task done --disposition no-work|duplicate|covered|deferred \
             [--cover HANDLE|COMMIT]`"
        ),
    ))
}

/// A newly filed candidate may be edited before release, but cannot silently
/// disappear from a successful Plan completion.
pub(super) fn require_ready_candidates<'a, T: TermRow + 'a>(
    parent: &TaskStamp,
    rows: impl Iterator<Item = &'a T>,
) -> Result<(), Outcome<CommandAnswer>> {
    let incomplete = rows
        .filter(|row| {
            row.preparation().is_some_and(|preparation| {
                preparation.filing_required && preparation.candidate_for(parent, row.workflow())
            })
        })
        .find(|row| !constructs(row.intent(), row.term(), row.workflow()));
    match incomplete {
        Some(row) => Err(refusal(
            "task::plan-candidate-incomplete",
            Some(row.term_handle()),
            "give the filed Plan candidate an executable flow and substantive acceptance",
        )),
        None => Ok(()),
    }
}

/// Whether work in this state is accepted non-planning output that answers a
/// Plan's need, which contradicts a no-construction disposition.
fn constructs(
    intent: Option<wire::TaskIntent>,
    term: &[String],
    workflow: &wire::WorkflowHead,
) -> bool {
    (workflow.status.is_pending() || workflow.concluded_positively())
        && intent.is_none()
        && !declares_plan(intent, &workflow.flow)
        && substantive_term(term)
}

/// Refuse a created, filed, edited, or relinked statement whose post state
/// would give a pending Plan that already recorded a no-construction
/// disposition accepted output, so the disposition and constructed work never
/// both hold, in either order. Corrections carry preparation without
/// construction and pass.
pub(super) fn refuse_disposed_construction(
    snapshot: &ValidatedSnapshot,
    statement: &TaskHead,
    same_write: &[wire::TaskStamp],
) -> Result<(), Outcome<CommandAnswer>> {
    let disposed = |plan: &BoardTask| {
        plan.workflow.body.status.is_pending()
            && snapshot
                .facts
                .plan_disposition(&plan.statement.body.born)
                .is_some()
    };
    let constructed_under = statement
        .preparation
        .as_ref()
        .filter(|preparation| preparation.construction == statement.born)
        .map(|preparation| &preparation.parent);
    // A Plan born in this same write has recorded no disposition yet.
    for plan in constructed_under
        .into_iter()
        .filter(|plan| !same_write.contains(plan))
    {
        let plan = visible_task(snapshot, plan)?;
        if disposed(plan) {
            return Err(disposed_refusal(plan));
        }
    }
    Ok(())
}

pub(super) fn refuse_live_construction(
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
) -> Result<(), Outcome<CommandAnswer>> {
    if entry
        .statement()
        .preparation
        .as_ref()
        .is_some_and(|preparation| preparation.is_parked(entry.workflow()))
    {
        return Ok(());
    }
    refuse_disposed_construction(snapshot, entry.statement(), &[])
}

fn disposed_refusal(plan: &BoardTask) -> Outcome<CommandAnswer> {
    refusal(
        "task::plan-disposed",
        Some(plan.statement.body.handle.to_string()),
        "this Plan recorded that no work is warranted; construct or link accepted work \
         elsewhere, or let its review find the disposition wrong",
    )
}

pub(super) fn visible_task<'a>(
    snapshot: &'a ValidatedSnapshot,
    task: &wire::TaskStamp,
) -> Result<&'a BoardTask, Outcome<CommandAnswer>> {
    snapshot
        .answer
        .tasks
        .iter()
        .find(|heads| heads.statement.body.born == *task)
        .ok_or_else(|| {
            protocol_fault(
                "task::snapshot-incoherent",
                "validated board snapshot lost a task entry",
            )
        })
}

pub(super) fn require_expected(
    command: &wire::AdmittedCommand,
    witness: &Witness,
) -> Result<(), Outcome<CommandAnswer>> {
    if command
        .expected()
        .iter()
        .any(|expected| expected == witness)
    {
        return Ok(());
    }
    Err(refusal(
        "task::plan-witness-missing",
        Some(format!("{witness:?}")),
        "read the current plan task and its accepted child before closing the plan phase",
    ))
}
