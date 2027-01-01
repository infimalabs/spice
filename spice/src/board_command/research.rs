//! Current-question guidance, independent of allocation maturity and task AC.

use wire::rooms::{DesignCoverage, DesignItems};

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
