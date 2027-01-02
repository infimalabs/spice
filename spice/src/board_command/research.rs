//! Current-question guidance, independent of allocation maturity and task AC.

use wire::rooms::{DesignCoverage, DesignItems};

use super::{ValidatedSnapshot, term};

mod offer;
pub(super) use offer::OfferPreview;

#[cfg(test)]
mod tests;

pub(crate) fn design_coverage(
    intent: Option<wire::TaskIntent>,
    workflow: &wire::WorkflowHead,
    questions: &[String],
    items: Option<&DesignItems>,
) -> Option<DesignCoverage> {
    if !wire::intent::is_open_design(intent, workflow) {
        return None;
    }
    let quiet = DesignItems::default();
    Some(items.unwrap_or(&quiet).coverage(questions))
}

pub(crate) fn design_research(
    statement: &wire::TaskHead,
    workflow: &wire::WorkflowHead,
    items: Option<&DesignItems>,
    child: Option<super::term::DesignChild<'_>>,
) -> Option<String> {
    if super::term::termless_design(statement.intent, &statement.term)
        && wire::intent::is_open_design(statement.intent, workflow)
    {
        let (supporting, blocking) = child
            .map(super::term::DesignChild::handles)
            .unwrap_or_default();
        return Some(wire::rooms::design_candidate_guidance(
            supporting.as_ref(),
            blocking.as_ref(),
        ));
    }
    design_coverage(statement.intent, workflow, &statement.term, items).map(|coverage| {
        let handle = statement.handle(workflow.phase);
        coverage.research_guidance(&statement.term, &handle)
    })
}

/// The holder's current offer, followed by any actual research questions.
pub(crate) fn design_claim_guidance(
    heads: &journal::TaskHeads,
    facts: &bus::TaskFacts,
    children: &term::DesignChildren<'_>,
) -> Option<String> {
    let statement = heads.statement().body();
    claim_guidance(
        statement,
        heads.workflow().body(),
        facts,
        children.preview(&statement.born),
    )
}

/// Named claims and refreshes already carry the live working graph.
pub(super) fn working_design_claim_guidance(
    snapshot: &ValidatedSnapshot,
    design: &board::Entry,
) -> Option<Box<str>> {
    let statement = design.statement();
    let workflow = design.workflow();
    if !wire::intent::is_open_design(statement.intent, workflow) {
        return None;
    }
    let mut offer = OfferPreview::default();
    for row in &snapshot.entries {
        if let Some(preparation) = term::pending_design_draft(row)
            && preparation.parent == statement.born
        {
            offer.record(row.statement(), term::filed_acceptance(row, preparation));
        }
    }
    claim_guidance(statement, workflow, &snapshot.facts, Some(&offer)).map(String::into_boxed_str)
}

fn claim_guidance(
    statement: &wire::TaskHead,
    workflow: &wire::WorkflowHead,
    facts: &bus::TaskFacts,
    offer: Option<&OfferPreview<'_>>,
) -> Option<String> {
    if !wire::intent::is_open_design(statement.intent, workflow) {
        return None;
    }
    let empty = OfferPreview::default();
    let mut guidance = offer
        .unwrap_or(&empty)
        .render(facts.last_settled_design_work(&statement.born));
    if !term::termless_design(statement.intent, &statement.term)
        && let Some(research) = design_research(
            statement,
            workflow,
            facts.design_items(&statement.born),
            None,
        )
    {
        guidance.push('\n');
        guidance.push_str(&research);
    }
    Some(guidance)
}
