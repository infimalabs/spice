//! The one acceptance admission every successful completion shares.
//!
//! Phase advancement, completion, clean review, and the close of a Design
//! pass read substantive acceptance from the task or a qualifying immediate
//! construction child. Dependencies never confer acceptance. A Plan's
//! completion additionally requires executable output, never its own terms.

use super::*;

/// Whether any criterion says something.
pub(crate) fn substantive_term(term: &[String]) -> bool {
    term.iter().any(|criterion| !criterion.trim().is_empty())
}

/// A regular Design can prepare without questions; it cannot submit without
/// qualifying evidence from the pass it is actually offering.
pub(super) fn termless_design(intent: Option<wire::TaskIntent>, term: &[String]) -> bool {
    intent == Some(wire::TaskIntent::Design) && !substantive_term(term)
}

/// Where one task's acceptance contract stands.
pub(crate) enum Term<'a, T = BoardTask> {
    /// The task's own statement carries substantive acceptance.
    Own,
    /// One admitted direct child carries the task's acceptance.
    Child(&'a T),
    /// Neither the task nor a qualifying child carries acceptance.
    Missing,
}

pub(super) fn term<'a>(
    board: &'a BoardAnswer,
    statement: &wire::intent::BoardStatement,
) -> Term<'a> {
    project_term(
        &statement.term,
        &statement.born,
        statement.intent,
        board.tasks.iter(),
    )
}

/// Borrowed current authority shared by completion and claimant disclosure.
pub(crate) trait TermRow {
    fn term(&self) -> &[String];
    fn born(&self) -> &wire::TaskStamp;
    fn independent_parent(&self) -> Option<&wire::TaskStamp>;
    fn preparation(&self) -> Option<&wire::TaskPreparation>;
    fn intent(&self) -> Option<wire::TaskIntent>;
    fn workflow(&self) -> &wire::WorkflowHead;
    fn term_handle(&self) -> String;

    fn direct_parent(&self) -> Option<&wire::TaskStamp> {
        self.preparation()
            .filter(|preparation| &preparation.construction == self.born())
            .map(|preparation| &preparation.parent)
            .or_else(|| self.independent_parent())
    }

    fn lends(&self) -> bool {
        let workflow = self.workflow();
        workflow.status.is_pending()
            && substantive_term(self.term())
            && (workflow.is_activated()
                || self
                    .preparation()
                    .is_some_and(|preparation| !preparation.is_parked(workflow)))
    }
}

/// A filed candidate's role in the submitted offer. Retained candidates that
/// predate explicit filing can be omitted, but cannot lend empty acceptance.
#[derive(Clone, Copy)]
pub(super) enum CandidateAcceptance {
    Substantive,
    Incomplete,
    RetainedOffer,
    Omitted,
}

pub(super) fn candidate_acceptance(
    preparation: &wire::TaskPreparation,
    terms: &[String],
) -> CandidateAcceptance {
    if substantive_term(terms) {
        CandidateAcceptance::Substantive
    } else if preparation.filing_required {
        CandidateAcceptance::Incomplete
    } else if terms.is_empty() {
        CandidateAcceptance::Omitted
    } else {
        CandidateAcceptance::RetainedOffer
    }
}

/// How a pending direct Draft participates in its Design's offer preview.
pub(super) enum DesignDraft {
    Saved,
    InvalidKind,
    Filed(CandidateAcceptance),
}

pub(super) fn direct_design_draft(
    row: &impl TermRow,
) -> Option<(&wire::TaskPreparation, DesignDraft)> {
    let preparation = row.preparation()?;
    let workflow = row.workflow();
    if !workflow.is_draft() || !workflow.status.is_pending() {
        return None;
    }
    let admitted = wire::head::is_direct_design_output(
        &preparation.parent,
        Some(preparation),
        row.intent(),
        &workflow.flow,
    );
    let draft = if preparation.is_parked(workflow) {
        admitted.then_some(DesignDraft::Saved)?
    } else if admitted {
        DesignDraft::Filed(candidate_acceptance(preparation, row.term()))
    } else {
        DesignDraft::InvalidKind
    };
    Some((preparation, draft))
}

fn design_candidate(row: &impl TermRow) -> Option<(&wire::TaskPreparation, CandidateAcceptance)> {
    let (preparation, DesignDraft::Filed(acceptance)) = direct_design_draft(row)? else {
        return None;
    };
    Some((preparation, acceptance))
}

#[derive(Clone, Copy)]
pub(crate) enum DesignChild<'a> {
    Supporting(&'a journal::TaskHeads),
    Blocking(&'a journal::TaskHeads),
}

/// Per-parent candidate evidence from one live-frontier walk.
#[derive(Default)]
pub(crate) struct DesignChildren<'a>(
    std::collections::BTreeMap<&'a wire::TaskStamp, DesignPreparation<'a>>,
);

#[derive(Default)]
struct DesignPreparation<'a> {
    acceptance: Option<DesignChild<'a>>,
    preview: research::OfferPreview<'a>,
}

impl<'a> DesignChildren<'a> {
    fn acceptance(&self, parent: &wire::TaskStamp) -> Option<DesignChild<'a>> {
        self.0.get(parent)?.acceptance
    }

    pub(super) fn preview(&self, parent: &wire::TaskStamp) -> Option<&research::OfferPreview<'a>> {
        self.0.get(parent).map(|preparation| &preparation.preview)
    }
}

impl<'a> DesignChild<'a> {
    fn from_heads(heads: &'a journal::TaskHeads) -> Option<(&'a wire::TaskStamp, Self)> {
        let (preparation, acceptance) = design_candidate(heads)?;
        let child = Self::for_filed(heads, preparation, acceptance)?;
        Some((&preparation.parent, child))
    }

    fn for_filed(
        heads: &'a journal::TaskHeads,
        preparation: &wire::TaskPreparation,
        acceptance: CandidateAcceptance,
    ) -> Option<Self> {
        match acceptance {
            CandidateAcceptance::Incomplete => Some(Self::Blocking(heads)),
            CandidateAcceptance::Substantive
                if preparation.construction == heads.statement().body().born =>
            {
                Some(Self::Supporting(heads))
            }
            _ => None,
        }
    }

    fn blocks(self) -> bool {
        matches!(self, Self::Blocking(_))
    }

    pub(super) fn handles(self) -> (Option<TaskHandle>, Option<TaskHandle>) {
        let handle = |heads: &journal::TaskHeads| {
            heads
                .statement()
                .body()
                .handle(heads.workflow().body().phase)
        };
        match self {
            Self::Supporting(heads) => (Some(handle(heads)), None),
            Self::Blocking(heads) => (None, Some(handle(heads))),
        }
    }
}

/// One Design's evidence from a scoped read of its construction children.
pub(crate) fn design_child_for<'a>(
    parent: &wire::TaskStamp,
    rows: impl Iterator<Item = &'a journal::TaskHeads>,
) -> Option<DesignChild<'a>> {
    let mut support = None;
    for (controller, child) in rows.filter_map(DesignChild::from_heads) {
        if controller == parent {
            if child.blocks() {
                return Some(child);
            }
            support.get_or_insert(child);
        }
    }
    support
}

/// Gather the bounded claim preview and first acceptance witness in stamp order.
pub(crate) fn design_children(snapshot: &bus::TaskSnapshot) -> DesignChildren<'_> {
    let mut children = DesignChildren::default();
    for heads in snapshot.allocation_frontier() {
        let Some((preparation, draft)) = direct_design_draft(heads) else {
            continue;
        };
        if matches!(draft, DesignDraft::InvalidKind)
            && !snapshot
                .task_heads(&preparation.parent)
                .is_some_and(|parent| {
                    wire::intent::is_open_design(
                        parent.statement().body().intent,
                        parent.workflow().body(),
                    )
                })
        {
            continue;
        }
        let parent = children.0.entry(&preparation.parent).or_default();
        let child = match draft {
            DesignDraft::Filed(acceptance) => {
                DesignChild::for_filed(heads, preparation, acceptance)
            }
            _ => None,
        };
        parent.preview.record(heads.statement().body(), draft);
        if let Some(child) = child
            && parent
                .acceptance
                .is_none_or(|current| child.blocks() && !current.blocks())
        {
            parent.acceptance = Some(child);
        }
    }
    children
}

/// Project readiness from child acceptance without recording or borrowing a
/// room charge. Asked questions always go through the existing maturity rule.
pub(super) fn design_readiness<'a>(
    facts: &bus::TaskFacts,
    heads: &journal::TaskHeads,
    children: &DesignChildren<'a>,
) -> (wire::rooms::DesignCycleFacts, Option<DesignChild<'a>>) {
    let statement = heads.statement().body();
    let mut design = facts.design(statement);
    let child = if termless_design(statement.intent, &statement.term)
        && wire::intent::is_open_design(statement.intent, heads.workflow().body())
    {
        design.steeped = false;
        children.acceptance(&statement.born)
    } else {
        None
    };
    design.child_supported = matches!(child, Some(DesignChild::Supporting(_)));
    (design, child)
}

impl TermRow for BoardTask {
    fn term(&self) -> &[String] {
        &self.statement.body.term
    }
    fn born(&self) -> &wire::TaskStamp {
        &self.statement.body.born
    }
    fn independent_parent(&self) -> Option<&wire::TaskStamp> {
        self.statement.body.construction_parent.as_ref()
    }
    fn preparation(&self) -> Option<&wire::TaskPreparation> {
        self.statement.body.preparation.as_ref()
    }
    fn intent(&self) -> Option<wire::TaskIntent> {
        self.statement.body.intent
    }
    fn workflow(&self) -> &wire::WorkflowHead {
        &self.workflow.body
    }
    fn term_handle(&self) -> String {
        self.statement.body.handle.to_string()
    }
}

impl TermRow for Entry {
    fn term(&self) -> &[String] {
        &self.statement().term
    }
    fn born(&self) -> &wire::TaskStamp {
        self.born()
    }
    fn independent_parent(&self) -> Option<&wire::TaskStamp> {
        self.statement().construction_parent.as_ref()
    }
    fn preparation(&self) -> Option<&wire::TaskPreparation> {
        self.statement().preparation.as_ref()
    }
    fn intent(&self) -> Option<wire::TaskIntent> {
        self.statement().intent
    }
    fn workflow(&self) -> &wire::WorkflowHead {
        self.workflow()
    }
    fn term_handle(&self) -> String {
        self.handle().to_string()
    }
}

impl TermRow for journal::TaskHeads {
    fn term(&self) -> &[String] {
        &self.statement().body().term
    }
    fn born(&self) -> &wire::TaskStamp {
        &self.statement().body().born
    }
    fn independent_parent(&self) -> Option<&wire::TaskStamp> {
        self.statement().body().construction_parent.as_ref()
    }
    fn preparation(&self) -> Option<&wire::TaskPreparation> {
        self.statement().body().preparation.as_ref()
    }
    fn intent(&self) -> Option<wire::TaskIntent> {
        self.statement().body().intent
    }
    fn workflow(&self) -> &wire::WorkflowHead {
        self.workflow().body()
    }
    fn term_handle(&self) -> String {
        self.statement()
            .body()
            .handle(self.workflow().body().phase)
            .to_string()
    }
}

pub(super) fn project_term<'a, T: TermRow + 'a>(
    own: &[String],
    born: &wire::TaskStamp,
    intent: Option<wire::TaskIntent>,
    mut rows: impl Iterator<Item = &'a T>,
) -> Term<'a, T> {
    if substantive_term(own) {
        return Term::Own;
    }
    rows.find(|row| {
        if intent == Some(wire::TaskIntent::Plan) {
            planning::is_plan_output(born, *row)
        } else if intent == Some(wire::TaskIntent::Design) {
            design_candidate(*row).is_some_and(|(preparation, acceptance)| {
                preparation.parent == *born
                    && preparation.construction == *row.born()
                    && matches!(acceptance, CandidateAcceptance::Substantive)
            })
        } else if intent == Some(wire::TaskIntent::OpportunisticDesign) {
            row.independent_parent().is_none() && row.direct_parent() == Some(born) && row.lends()
        } else {
            row.direct_parent() == Some(born) && row.lends()
        }
    })
    .map_or(Term::Missing, Term::Child)
}

/// Current completion contract, independent of taste, possession and flow.
///
/// A task whose intent is Plan completes through linked executable work, so
/// its contract names that work rather than any acceptance.
pub(crate) fn completion_contract<'a, T: TermRow + 'a>(
    own: &[String],
    born: &wire::TaskStamp,
    intent: Option<wire::TaskIntent>,
    rows: impl Iterator<Item = &'a T> + Clone,
) -> String {
    if intent == Some(wire::TaskIntent::Plan) {
        let amended_correction = rows
            .clone()
            .find(|row| row.born() == born)
            .and_then(|row| {
                planning::amended_plan_correction_parent(born, intent, row.preparation())
            })
            .is_some();
        let outputs = planning::plan_outputs(born, rows.clone());
        if outputs.is_empty() {
            if amended_correction {
                if let Some(child) = planning::pending_child(born, rows) {
                    return format!(
                        "Completion contract: live child {} blocks an amended-parent cover. \
                         Complete that child through its own contract, unlink it, or delete it; \
                         ordinary child work may instead gain substantive acceptance so the \
                         correction completes through it.",
                        child.term_handle()
                    );
                }
                return "Completion contract: no constructed output. This Plan correction \
                    completes through child work constructed under it, or through `--disposition \
                    covered --cover HANDLE` after an acceptance-bearing child of its parent Plan \
                    is amended. No allocation hold or phase change."
                    .to_owned();
            }
            return "Completion contract: no constructed output. A Plan completes through acceptance-bearing child work, not its own AC. Create work under the Plan or record a no-work/duplicate/covered/deferred disposition. No allocation hold or phase change.".to_owned();
        }
        return format!(
            "Completion contract: linked output ({}).",
            outputs
                .iter()
                .map(|row| row.term_handle())
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    match project_term(own, born, intent, rows) {
        Term::Own => "Completion contract: own AC.".to_owned(),
        Term::Child(child) if termless_design(intent, own) => format!(
            "Completion contract: filed Design candidate {} supplies acceptance. Only the pass's decision can release it.",
            child.term_handle(),
        ),
        Term::Child(child) => format!("Completion contract: child AC ({}).", child.term_handle()),
        Term::Missing if termless_design(intent, own) => {
            "Completion contract: preparation may proceed. The first pass needs a filed direct Plan or nested Design with substantive acceptance. A later pass may record why no output is needed."
                .to_owned()
        }
        Term::Missing => "Completion contract: unspecified. Work may continue; successful completion needs own AC, a qualifying direct child carrying AC, or an applicable no-work/duplicate/covered/deferred disposition. No allocation hold or phase change.".to_owned(),
    }
}

/// One claim's current completion and research guidance for its exact occupant.
pub(crate) struct ClaimContract {
    pub(crate) lane: wire::CanonicalUuid,
    pub(crate) occupant: wire::CanonicalUuid,
    pub(crate) task: TaskHandle,
    pub(crate) claim: u64,
    pub(crate) contract: String,
    pub(crate) design_research: Option<String>,
}

/// The current completion and research guidance of every active claim whose
/// holder has acknowledged its task's current generation.
///
/// A child being filed, settling, or changing its terms moves such a contract
/// without moving the borrower's generation. A resident-minted claim hears
/// the initial value through its one assignment notice, then this projection
/// carries later changes just as it does for a hand-taken claim. A claim
/// trailing its generation instead hears the current value through its
/// generation notice. Only filed pending work lends acceptance and only
/// pending work carries an active claim, so the projection reads the live
/// frontier alone.
pub(crate) fn claim_contracts(
    snapshot: &bus::TaskSnapshot,
    design_children: &DesignChildren<'_>,
) -> Vec<ClaimContract> {
    let held = snapshot
        .allocation_frontier()
        .flat_map(|heads| {
            heads.claims().iter().filter_map(move |held| {
                let claim = held.claim().body();
                (claim.disposition == ClaimDisposition::Active
                    && claim.acknowledged >= heads.workflow().body().generation)
                    .then_some((heads, claim))
            })
        })
        .collect::<Vec<_>>();
    if held.is_empty() {
        return Vec::new();
    }
    let rows = snapshot.allocation_frontier().collect::<Vec<_>>();
    held.into_iter()
        .map(|(heads, claim)| {
            let statement = heads.statement().body();
            ClaimContract {
                lane: claim.lane,
                occupant: claim.occupant,
                task: statement.handle(heads.workflow().body().phase),
                claim: claim.claimed.get(),
                design_research: research::design_claim_guidance(
                    heads,
                    snapshot.facts(),
                    design_children,
                ),
                contract: if statement.intent == Some(wire::TaskIntent::Plan) {
                    // A Plan's output may already have concluded, which the
                    // live frontier no longer holds.
                    completion_contract(
                        &statement.term,
                        &statement.born,
                        statement.intent,
                        snapshot.tasks().iter(),
                    )
                } else {
                    completion_contract(
                        &statement.term,
                        &statement.born,
                        statement.intent,
                        rows.iter().copied(),
                    )
                },
            }
        })
        .collect()
}

/// Witness the exact child supplying acceptance; the task's own statement is
/// already witnessed by the caller.
pub(super) fn term_witnesses(board: &BoardAnswer, task: &BoardTask, expected: &mut Vec<Witness>) {
    if let Term::Child(child) = term(board, &task.statement.body) {
        expected.push(statement_witness(child));
        expected.push(workflow_witness(child));
    }
}

/// Refuse a child contract the caller did not read at these exact heads.
pub(super) fn require_child_witnesses(
    command: &wire::AdmittedCommand,
    task: &TaskHandle,
    child: &BoardTask,
) -> Result<(), Outcome<CommandAnswer>> {
    let expected = command.expected();
    if expected.contains(&statement_witness(child)) && expected.contains(&workflow_witness(child)) {
        return Ok(());
    }
    Err(refusal(
        "task::term-witness-missing",
        Some(task.to_string()),
        "read the current task and the child carrying its acceptance, then retry",
    ))
}

/// Admit a successful completion of `task` only on an acceptance contract:
/// its own statement, or a qualifying direct child whose statement and
/// workflow the command witnessed.
/// A refusal moves no flow, phase, or claim.
pub(super) fn require_term(
    snapshot: &ValidatedSnapshot,
    command: &wire::AdmittedCommand,
    task: &wire::TaskStamp,
) -> Result<(), Outcome<CommandAnswer>> {
    let row = visible_task(snapshot, task)?;
    let handle = &row.statement.body.handle;
    match term(&snapshot.answer, &row.statement.body) {
        Term::Own => Ok(()),
        Term::Child(child) => require_child_witnesses(command, handle, child),
        Term::Missing => Err(refusal(
            "task::term-missing",
            Some(handle.to_string()),
            format!(
                "a task completes only on an acceptance contract: add one with `spice task \
                 modify {handle} --term TEXT`, or file a direct child with substantive acceptance; \
                 a Plan whose need warrants no work records why with \
                 `spice task done --disposition no-work|duplicate|covered|deferred [--cover \
                 HANDLE|COMMIT]`"
            ),
        )),
    }
}
