//! The direct Plan/Design boundary; execution dependencies confer no control.

use super::*;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Design,
    Plan,
    Work,
}

impl Kind {
    fn of(intent: Option<wire::TaskIntent>, flow: &[wire::Phase]) -> Self {
        if intent.is_some_and(wire::TaskIntent::is_design) {
            Self::Design
        } else if wire::head::declares_plan(intent, flow) {
            Self::Plan
        } else {
            Self::Work
        }
    }

    fn admits(self, child: Self) -> bool {
        match self {
            Self::Design => matches!(child, Self::Design | Self::Plan),
            Self::Plan => child == Self::Work,
            Self::Work => child != Self::Design,
        }
    }
}

/// A planning phase alone does not confer responsibility for Draft release.
pub(in crate::board_command) fn has_release(
    intent: Option<wire::TaskIntent>,
    flow: &[wire::Phase],
) -> bool {
    Kind::of(intent, flow) != Kind::Work
}

pub(in crate::board_command) fn accepts_candidates(
    intent: Option<wire::TaskIntent>,
    workflow: &wire::WorkflowHead,
) -> bool {
    match Kind::of(intent, &workflow.flow) {
        Kind::Design => wire::intent::is_open_design(intent, workflow),
        Kind::Plan => workflow.status.is_pending(),
        Kind::Work => false,
    }
}

pub(in crate::board_command) fn admit_child(
    parent: &TaskStamp,
    parent_intent: Option<wire::TaskIntent>,
    parent_flow: &[wire::Phase],
    intent: Option<wire::TaskIntent>,
    flow: &[wire::Phase],
) -> Result<(), Outcome<CommandAnswer>> {
    admit(
        Kind::of(parent_intent, parent_flow),
        Kind::of(intent, flow),
        parent,
    )
}

fn admit(parent: Kind, child: Kind, stamp: &TaskStamp) -> Result<(), Outcome<CommandAnswer>> {
    if parent.admits(child) {
        return Ok(());
    }
    Err(refusal(
        "preparation::invalid-child",
        Some(stamp.to_string()),
        match parent {
            Kind::Design => {
                "place a Plan or another Design directly under this Design; put implementation under a Plan"
            }
            Kind::Plan | Kind::Work => {
                "prepare executable tasks here; place a Design at the top level or under another Design"
            }
        },
    ))
}

pub(in crate::board_command) fn admit_edit(
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    statement: &TaskHead,
    flow: &[wire::Phase],
) -> Result<(), Outcome<CommandAnswer>> {
    let kind = Kind::of(statement.intent, flow);
    if kind == Kind::of(entry.statement().intent, &entry.workflow().flow) {
        return Ok(());
    }
    if let Some(parent) = statement
        .preparation
        .as_ref()
        .map(|p| &p.parent)
        .or(statement.construction_parent.as_ref())
    {
        let parent_row = planning::visible_task(snapshot, parent)?;
        admit_child(
            parent,
            parent_row.statement.body.intent,
            &parent_row.workflow.body.flow,
            statement.intent,
            flow,
        )?;
    }
    for child in snapshot
        .entries
        .iter()
        .filter(|child| child.workflow().status.is_pending())
    {
        if child.statement().construction_parent.as_ref() == Some(entry.born()) {
            if kind == Kind::Design {
                return Err(refusal(
                    "preparation::invalid-child",
                    Some(child.handle().to_string()),
                    "an independent child cannot become a controlled Design output",
                ));
            }
            admit(
                kind,
                Kind::of(child.statement().intent, &child.workflow().flow),
                &statement.born,
            )?;
        }
        let Some(preparation) = child.statement().preparation.as_ref() else {
            continue;
        };
        if preparation.parent != *entry.born() {
            continue;
        }
        if kind == Kind::Work && child.is_draft() {
            return Err(refusal(
                "task::preparation-release-required",
                Some(child.handle().to_string()),
                "keep the parent's Plan or Design release route while it controls this Draft; settle the Draft before removing that route",
            ));
        }
        if preparation.construction == *child.born() {
            admit(
                kind,
                Kind::of(child.statement().intent, &child.workflow().flow),
                &statement.born,
            )?;
        }
    }
    Ok(())
}
