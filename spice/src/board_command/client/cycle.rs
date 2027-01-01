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
        let instruction = match duty {
            ProposalDuty::Owner => "decide as the recorded owner with `spice task decide`",
            ProposalDuty::Peer => "decide as an independent team peer with `spice task decide`",
            ProposalDuty::LastResort => "decide as last resort with `spice task decide`",
            ProposalDuty::Takeover if !is_team => {
                "explicitly recover with `spice task decide --takeover`"
            }
            ProposalDuty::Takeover | ProposalDuty::AwaitingPeer => {
                "await a team decision at task intake"
            }
            ProposalDuty::AwaitingOwner => "await the recorded owner’s decision",
            ProposalDuty::NeedsOperator => {
                "no eligible teammate can decide; explicit operator recovery is available"
            }
        };
        presentation.action = format!("pass {pass}: {instruction}");
    }
    Some(presentation)
}
