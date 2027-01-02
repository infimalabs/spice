use super::preparation::nesting;
use super::*;
use wire::head::declares_plan;

/// The one open phase a Design walks until the operator concludes it.
const DESIGN_PHASE: &str = "design";

/// The flow a creation that names none walks. A Design can open preparation
/// without questions; that does not admit a pass or release any output.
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
        let parent = task_heads(board, parent)?;
        if ordinary_parent(parent) && parent.workflow.body.status.is_pending() {
            return Ok(Some(parent));
        }
        return admit_parent(parent).map(Some);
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
    if !nesting::has_release(parent.statement.body.intent, &parent.workflow.body.flow) {
        return Ok(None);
    }
    admit_parent(parent).map(Some)
}

pub(super) fn ordinary_parent(parent: &BoardTask) -> bool {
    !nesting::has_release(parent.statement.body.intent, &parent.workflow.body.flow)
}

/// An unclaimed Draft can be prepared by the lane recorded at birth. Once
/// claimed, only the live claim (or operator authority) grants this access.
pub(super) fn owns_unclaimed_draft(parent: &BoardTask, actor: &Actor) -> bool {
    parent.workflow.body.is_draft()
        && !parent.claims.iter().any(|held| held.claim.body.is_active())
        && matches!(
            (&parent.statement.body.creation, actor),
            (body::TaskCreationContext::Transcript { boundary, .. }, Actor::Lane(lane))
                if boundary.lane == *lane
        )
}

/// Claimed construction uses the immediate parent unless it is an unheld
/// Draft Plan prepared directly under the actor's open Design.
pub(super) fn construction_claim_task<'a>(
    board: &'a BoardAnswer,
    parent: &'a BoardTask,
) -> &'a BoardTask {
    let statement = &parent.statement.body;
    let workflow = &parent.workflow.body;
    if !workflow.is_draft()
        || !workflow.status.is_pending()
        || !declares_plan(statement.intent, &workflow.flow)
        || parent.active_claims().next().is_some()
    {
        return parent;
    }
    let Some(preparation) = &statement.preparation else {
        return parent;
    };
    board
        .tasks
        .iter()
        .find(|design| {
            design.born() == &preparation.parent
                && wire::intent::is_open_design(design.statement.body.intent, &design.workflow.body)
                && design.held_by(&board.principal).is_some()
        })
        .unwrap_or(parent)
}

pub(super) fn construction_claim_witnesses(
    board: &BoardAnswer,
    task: &BoardTask,
    active: &board::Active<'_>,
) -> Option<[Witness; 3]> {
    let held = task.held_by(active.actor())?;
    Some([
        held.witness(task.born()),
        held.lease_witness(task.born())?,
        client::residency_witness(board, active.lane(), active.occupant()),
    ])
}

pub(super) fn construction_lineage_witnesses(plan: &BoardTask, design: &BoardTask) -> [Witness; 3] {
    [
        claim_witness(plan),
        statement_witness(design),
        workflow_witness(design),
    ]
}

#[derive(Default)]
pub(super) struct ConstructionAuthority {
    witnesses: Vec<Witness>,
    delegated_until: Option<Instant>,
}

impl ConstructionAuthority {
    pub(super) fn delegated(witnesses: Vec<Witness>, active: &board::Active<'_>) -> Self {
        Self {
            witnesses,
            delegated_until: Some(active.expiry()),
        }
    }

    pub(super) fn check(
        self,
        bus: &Bus,
        mut expected: Vec<Witness>,
    ) -> Result<(), Outcome<CommandAnswer>> {
        expected.extend(self.witnesses);
        check_witnesses(bus, expected)
    }

    pub(super) fn guard(self, write: &mut JournalWrite, expected: Vec<Witness>) {
        self.guard_with_clock(write, expected, jiff::Timestamp::now);
    }

    pub(super) fn guard_with_clock(
        self,
        write: &mut JournalWrite,
        mut expected: Vec<Witness>,
        now: impl FnOnce() -> jiff::Timestamp + Send + 'static,
    ) {
        expected.extend(self.witnesses);
        guard(write, expected);
        if let Some(expiry) = self.delegated_until {
            // The exact lease head can stay current after its authority expires.
            write.guard(JournalGuard::new(move |_| {
                if now() < expiry.get() {
                    Ok(())
                } else {
                    Err(GuardError::Refused(
                        journal::GuardRefusal::new("claim::expired")
                            .with_detail("the controlling Design lease expired before publication"),
                    ))
                }
            }));
        }
    }
}

impl From<Vec<Witness>> for ConstructionAuthority {
    fn from(witnesses: Vec<Witness>) -> Self {
        Self {
            witnesses,
            delegated_until: None,
        }
    }
}

pub(super) fn construction_authority(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    parent: &BoardTask,
    denied: impl Fn() -> Outcome<CommandAnswer>,
) -> Result<ConstructionAuthority, Outcome<CommandAnswer>> {
    if command.holds(wire::principal::PrincipalRole::Operator) {
        return Ok(ConstructionAuthority::default());
    }
    if owns_unclaimed_draft(parent, command.actor()) {
        return Ok(vec![claim_witness(parent)].into());
    }
    let authority = construction_claim_task(&snapshot.answer, parent);
    let entry = snapshot
        .entries
        .iter()
        .find(|entry| entry.born() == authority.born())
        .ok_or_else(&denied)?;
    let active =
        board::Active::admit(entry, command.actor(), current_instant()?).map_err(|_| denied())?;
    if active.epoch() != command.epoch() {
        return Err(denied());
    }
    let claim =
        construction_claim_witnesses(&snapshot.answer, authority, &active).ok_or_else(denied)?;
    if authority.born() == parent.born() {
        return Ok(Vec::from(claim).into());
    }
    let witnesses = claim
        .into_iter()
        .chain(construction_lineage_witnesses(parent, authority))
        .collect();
    Ok(ConstructionAuthority::delegated(witnesses, &active))
}

fn admit_parent(parent: &BoardTask) -> Result<&BoardTask, Outcome<CommandAnswer>> {
    if nesting::accepts_candidates(parent.statement.body.intent, &parent.workflow.body) {
        return Ok(parent);
    }
    Err(refusal(
        "task::preparation-refused",
        Some(parent.statement.body.handle.to_string()),
        "choose a pending Plan or open Design, or omit --preparation to create independent work",
    ))
}

/// Bind a created statement to its planning parent.
pub(super) fn admit_preparation(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    add: &TaskAdd,
    statement: &mut TaskHead,
    workflow: &mut WorkflowHead,
) -> Result<ConstructionAuthority, Outcome<CommandAnswer>> {
    if command.kind() != CommandKind::TaskAdd {
        return Ok(ConstructionAuthority::default());
    }
    if let Some(parent) = preparation_parent(&snapshot.answer, add)? {
        if add.preparation.is_none() {
            require_expected(command, &claim_witness(parent))?;
        }
        nesting::admit_child(
            &parent.statement.body.born,
            parent.statement.body.intent,
            &parent.workflow.body.flow,
            statement.intent,
            &workflow.flow,
        )?;
        let ordinary = ordinary_parent(parent);
        let authority = if ordinary || parent.workflow.body.is_draft() {
            construction_authority(snapshot, command, parent, || {
                refusal(
                    "task::construction-authority",
                    Some(parent.statement.body.handle.to_string()),
                    "hold the parent or its controlling Design, prepare your own saved Draft, or act as operator",
                )
            })?
        } else {
            ConstructionAuthority::default()
        };
        if ordinary {
            require_expected(command, &statement_witness(parent))?;
            require_expected(command, &workflow_witness(parent))?;
            statement.construction_parent = Some(parent.born().clone());
            return Ok(authority);
        }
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
        return Ok(authority);
    }
    Ok(ConstructionAuthority::default())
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
    admit_parent(parent)?;
    statement.preparation = Some(wire::TaskPreparation {
        filing_required: false,
        parent: parent.statement.body.born.clone(),
        controller: preparation_controller(parent, |ancestor| {
            snapshot.answer.tasks.iter().any(|task| {
                &task.statement.body.born == ancestor
                    && task
                        .statement
                        .body
                        .intent
                        .is_some_and(wire::TaskIntent::is_design)
            })
        }),
        construction: statement.born.clone(),
    });
    Ok(())
}

/// New execution belongs to its Plan's immediate Design, even when the Plan
/// was recorded with an older outer controller.
pub(super) fn preparation_controller(
    parent: &impl TermRow,
    is_design: impl FnOnce(&TaskStamp) -> bool,
) -> TaskStamp {
    if parent.intent().is_some_and(wire::TaskIntent::is_design) {
        return parent.born().clone();
    }
    let Some(preparation) = parent.preparation() else {
        return parent.born().clone();
    };
    if preparation.parent != preparation.controller && is_design(&preparation.parent) {
        return preparation.parent.clone();
    }
    preparation.controller.clone()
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
    rows: impl Iterator<Item = &'a T>,
) -> Vec<&'a T> {
    rows.filter(|row| is_plan_output(born, *row)).collect()
}

pub(super) fn is_plan_output(born: &wire::TaskStamp, row: &impl TermRow) -> bool {
    row.preparation().is_some_and(|preparation| {
        (preparation.parent == *born || preparation.construction == *born)
            && !preparation.is_parked(row.workflow())
    }) && constructs(row.intent(), row.term(), row.workflow())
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
