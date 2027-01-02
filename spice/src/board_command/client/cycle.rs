//! One open Design's pass cycle as every CLI surface presents it.
//!
//! The state is the resident's [`BoardAnswer::design_cycles`] judgment and
//! the text is [`wire::rooms::DesignCyclePresentation`], so task detail,
//! board rows, group reads, and command replies never derive readiness
//! themselves.

use super::*;

/// What a Design participant does before its share of the pass ends.
pub(super) fn design_holder_next(handle: &TaskHandle) -> String {
    format!(
        "next: investigate every remaining question and record item-specific, source-backed \
         findings before `spice task done --validation \"...\"` ends your share of this pass \
         of {handle}. A root pass follows its recorded approval route. An accepted nested Design's \
         final holder releases its filed Plans and Designs, or ends an empty pass with \
         `spice task done --finish delivered|failed --validation \"...\"`"
    )
}

/// `task`'s cycle when `board` judged it an open Design.
pub(super) fn design_cycle(
    board: &BoardAnswer,
    task: &BoardTask,
) -> Option<wire::rooms::DesignCyclePresentation> {
    let cycle = *board.design_cycles.get(&task.statement.body.born)?;
    let mut presentation = wire::rooms::DesignCyclePresentation::new(
        cycle,
        task.design_cycle,
        &task.statement.body.handle,
        task.design_availability(),
        task.design_coverage.as_ref()?,
        &task.statement.body.term,
        task.completion.body.target(&task.workflow.body.phase),
    );
    if presentation.research.is_some() && task.statement.body.is_termless_design() {
        presentation.research = task.design_research();
        if cycle == wire::rooms::DesignCycle::GatheringInput
            && task.workflow.body.deferral.is_none()
        {
            presentation.actor = wire::rooms::DesignCycleActor::Lane;
            presentation.action = if task.design_incomplete_candidate.is_some() {
                "an editor repairs or withdraws the incomplete filed candidate".to_owned()
            } else if task.design_cycle.has_completed_pass() {
                let handle = &task.statement.body.handle;
                if task.design_availability() == wire::rooms::DesignAvailability::Claimed {
                    "the holding lane files qualifying work or explains the empty offer in `spice task done --validation TEXT`"
                        .to_owned()
                } else {
                    format!(
                        "a lane claims {handle} with `spice task capture {handle}` to prepare more work or explain why the pass offers none"
                    )
                }
            } else if task.design_availability() == wire::rooms::DesignAvailability::Claimed {
                "the holding lane prepares and files a qualifying child".to_owned()
            } else {
                let handle = &task.statement.body.handle;
                format!(
                    "a lane takes preparation with `spice task capture {handle}` and files a qualifying child"
                )
            };
        }
    }
    if cycle == wire::rooms::DesignCycle::AwaitingDecision
        && let Some(duty) = task.design_decision_duty
        && let Some(pass) = presentation.pass
    {
        use wire::rooms::{DesignCycleActor, ProposalDuty};
        let is_team = task.design_proposal.as_ref().is_some_and(|proposal| {
            matches!(
                proposal.approval,
                Some(wire::rooms::ProposalApproval::Team { .. })
            )
        });
        if is_team {
            presentation.actor = DesignCycleActor::Lane;
        }
        let command = match duty {
            ProposalDuty::Owner | ProposalDuty::Peer | ProposalDuty::LastResort => {
                " Use `spice task decide DECISION_JSON`."
            }
            duty if duty.takeover() => " Use `spice task decide DECISION_JSON --takeover`.",
            _ => "",
        };
        let label = if duty.can_decide() && !duty.takeover() {
            "Proposal decision"
        } else {
            "Awaiting decision"
        };
        presentation.action = format!(
            "{label}, exact pass {pass}. {}{command}",
            duty.explanation()
        );
    }
    Some(presentation)
}
