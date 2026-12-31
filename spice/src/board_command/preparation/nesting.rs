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
        } else if board::control::declares_plan(intent, flow) {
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
    if let Some(preparation) = &statement.preparation {
        let parent = planning::visible_task(snapshot, &preparation.parent)?;
        admit_child(
            &preparation.parent,
            parent.statement.body.intent,
            &parent.workflow.body.flow,
            statement.intent,
            flow,
        )?;
    }
    for child in snapshot.entries.iter().filter(|child| {
        child.workflow().status.is_pending()
            && child
                .statement()
                .preparation
                .as_ref()
                .is_some_and(|preparation| {
                    preparation.parent == *entry.born() && preparation.construction == *child.born()
                })
    }) {
        admit(
            kind,
            Kind::of(child.statement().intent, &child.workflow().flow),
            &statement.born,
        )?;
    }
    Ok(())
}
