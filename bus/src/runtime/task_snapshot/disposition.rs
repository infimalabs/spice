//! The effective no-construction disposition from a Plan's closed plan phase.

use std::sync::Arc;

use journal::crossing::body::{PlanDisposition, TaskArrived};
use journal::crossing::{Phase, Seq, TaskStamp};

use super::{Indexes, TaskFacts};

impl Indexes {
    pub(super) fn observe_plan_arrival(&mut self, arrival: &TaskArrived) {
        if arrival.phase == Phase::Plan
            && arrival.disposition.is_none()
            && self.constructive_plan_rounds.get(&arrival.task) != Some(&arrival.round)
        {
            Arc::make_mut(&mut self.constructive_plan_rounds)
                .insert(arrival.task.clone(), arrival.round);
        }
    }

    pub(super) fn observe_round_disposition(
        &mut self,
        task: &TaskStamp,
        phase: Phase,
        round: Seq,
        disposition: Option<PlanDisposition>,
    ) {
        // Older barriers copied one participant's disposition even when another
        // completed with construction. The arrivals, not that copy, decide.
        // A later review can repeat the old copy but cannot establish it.
        if phase == Phase::Plan {
            let constructed = self.constructive_plan_rounds.get(task) == Some(&round);
            self.forget_round_construction(task);
            if !constructed {
                self.observe_disposition(task, disposition);
            }
        }
    }

    pub(super) fn forget_round_construction(&mut self, task: &TaskStamp) {
        if self.constructive_plan_rounds.contains_key(task) {
            Arc::make_mut(&mut self.constructive_plan_rounds).remove(task);
        }
    }

    /// Record `task`'s disposition. Later completions without one leave it in
    /// place, and admission refuses a second, different one.
    pub(super) fn observe_disposition(
        &mut self,
        task: &TaskStamp,
        disposition: Option<PlanDisposition>,
    ) {
        if let Some(disposition) = disposition {
            Arc::make_mut(&mut self.plan_dispositions).insert(task.clone(), disposition);
        }
    }
}

impl TaskFacts {
    /// The effective no-construction disposition `task` recorded, through settlement.
    #[must_use]
    pub fn plan_disposition(&self, task: &TaskStamp) -> Option<&PlanDisposition> {
        self.indexes.plan_dispositions.get(task)
    }
}
