//! Design pass cycle.
//!
//! An open Design alternates between passes and the steeping those passes
//! need. A pass stays open while a claim won in its design phase remains.
//! Its final `task done` submits the round; losing the last holder without
//! that completion abandons it. Releasing an intake claim ends no pass. Every
//! pass, the first included, is ready exactly while every charge the Design
//! has received steeps the current statement; readiness is never latched, so
//! a Design that drops under that threshold gathers input again. A completed
//! round awaits the operator's decision. While work the Design released is
//! still running, the Design waits on it whatever input arrives: accepted work
//! is worked whole before another pass opens, and the released work is the
//! Design's prerequisite set. Operator posts, decisions, settlements,
//! requests, notices, asks, leaves, and group membership never ready a pass
//! on their own; a lane may still claim a gathering Design by name.
//!
//! [`DesignCycles`] folds those authorities in journal order, one fact at a
//! time, so replay is bounded by the facts it reads and never rescans a room.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{
    DesignItems, DesignProposalRetired, ExecutionAuthorized, OutputControlled, PreparationDecided,
    RoomContributed,
};
use crate::body::{
    ClaimCarried, ClaimFreed, ClaimLapsed, ClaimRebound, ClaimWon, TaskAdded, TaskArrived,
    TaskClosed, TaskCompletionStatus, TaskConcluded, TaskDeleted, TaskDone, TaskReviewed,
    TaskRoundCompleted,
};
use crate::{
    Actor, AnyFact, CanonicalUuid, Envelope, FactKind, Phase, Seq, SequenceCode, TaskHandle,
    TaskStamp,
};

/// Current preparation guidance for a Design that has no questions of its own.
#[must_use]
pub fn design_candidate_guidance(
    supporting: Option<&TaskHandle>,
    blocking: Option<&TaskHandle>,
) -> String {
    if let Some(candidate) = blocking {
        return format!(
            "Filed candidate {candidate} needs substantive acceptance. Edit its terms or withdraw it before submitting the pass."
        );
    }
    supporting.map_or_else(
        || "File a direct Plan or nested Design with substantive acceptance before the first pass. After a completed pass, another pass may offer no work if its finishing lane posts why.".to_owned(),
        |child| format!(
            "Filed candidate {child} supplies acceptance. Submit the pass for its existing decision; filing alone does not release the child."
        ),
    )
}

/// What one open Design's pass cycle waits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesignCycle {
    /// The Design's charges do not steep the current statement.
    GatheringInput,
    /// The Design's charges steep the current statement; a lane may claim the
    /// Design for a research pass.
    ReadyForPass,
    /// A completed pass the operator has not decided.
    AwaitingDecision,
    /// Accepted work is still running; the Design waits on it as its
    /// prerequisites, whatever input arrives meanwhile.
    WaitingOnSelectedWork,
}

/// Who acts next on one Design's pass cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesignCycleActor {
    /// Contributing lanes or the operator supply input.
    Contributors,
    /// Lanes claim the Design and complete its pass with `task done`.
    Lane,
    /// The operator decides the completed pass.
    Operator,
    /// The work the Design released finishes.
    SelectedWork,
}

impl DesignCycleActor {
    /// Operator-facing name of who acts.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Contributors => "contributors",
            Self::Lane => "lane",
            Self::Operator => "operator",
            Self::SelectedWork => "selected work",
        }
    }
}

impl DesignCycle {
    /// Every state, in cycle order.
    pub const ALL: [Self; 4] = [
        Self::GatheringInput,
        Self::ReadyForPass,
        Self::AwaitingDecision,
        Self::WaitingOnSelectedWork,
    ];

    /// Operator-facing name of this state.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::GatheringInput => "gathering input",
            Self::ReadyForPass => "ready for research pass",
            Self::AwaitingDecision => "awaiting decision",
            Self::WaitingOnSelectedWork => "waiting on selected work",
        }
    }

    /// Stable kebab-case key, the state's serialized name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::GatheringInput => "gathering-input",
            Self::ReadyForPass => "ready-for-pass",
            Self::AwaitingDecision => "awaiting-decision",
            Self::WaitingOnSelectedWork => "waiting-on-selected-work",
        }
    }

    /// Who moves this Design forward.
    #[must_use]
    pub const fn next_actor(self) -> DesignCycleActor {
        match self {
            Self::GatheringInput => DesignCycleActor::Contributors,
            Self::ReadyForPass => DesignCycleActor::Lane,
            Self::AwaitingDecision => DesignCycleActor::Operator,
            Self::WaitingOnSelectedWork => DesignCycleActor::SelectedWork,
        }
    }

    /// The exact action that moves `design` forward, citing the pass or
    /// decision position `facts` holds.
    #[must_use]
    pub fn next_action(self, design: &TaskHandle, facts: DesignCycleFacts) -> String {
        match self {
            Self::ReadyForPass if facts.child_supported => format!(
                "a lane claims {design} with `spice task next` and submits the filed candidate \
                 with `spice task done --validation \"...\"`"
            ),
            Self::ReadyForPass if facts.fresh_settlement() => format!(
                "a lane claims {design} through `spice task next` to review the settled work \
                 and prepare the next research pass"
            ),
            Self::GatheringInput => format!(
                "steep it with `spice room contribute {design}` charges, or have a lane claim \
                 it now with `spice task capture {design}`"
            ),
            Self::ReadyForPass => format!(
                "a lane claims {design} through `spice task next` for a research pass, \
                 investigates every remaining question, then records `spice task done \
                 --validation \"...\"`"
            ),
            Self::AwaitingDecision => facts.pass.map_or_else(
                || format!("the operator decides the completed pass of {design}"),
                |pass| {
                    format!(
                        "the operator decides pass {} of {design} with `spice task decide \
                         DECISION_JSON`",
                        SequenceCode::new(pass.get())
                    )
                },
            ),
            Self::WaitingOnSelectedWork => facts.decision.map_or_else(
                || format!("finish the work {design} released"),
                |decision| {
                    format!(
                        "finish the work decision {} of {design} selected",
                        SequenceCode::new(decision.get())
                    )
                },
            ),
        }
    }
}

/// One open Design's pass cycle as every surface presents it: the state,
/// who acts, the exact action, how the latest pass ended, and the pass and
/// decision positions that action cites.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignCyclePresentation {
    /// What the cycle waits on.
    pub cycle: DesignCycle,
    /// Who acts next.
    pub actor: DesignCycleActor,
    /// The exact action that moves the Design forward.
    pub action: String,
    /// Current research obligation, separate from allocation readiness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research: Option<String>,
    /// How the latest pass ended its claim, once any pass has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pass: Option<DesignPassEnd>,
    /// The completed pass awaiting the operator's decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<SequenceCode>,
    /// The operator's latest decision of one of its passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<SequenceCode>,
}

/// Whether a lane may take, or already holds, one open Design's pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesignAvailability {
    /// Deferred without a holder; waking may atomically claim its pass.
    DeferredUnclaimed,
    /// Deferred while its holder checkpoints and frees its pass.
    DeferredClaimed,
    /// Undeferred and unclaimed.
    Unclaimed,
    /// A lane holds its current pass.
    Claimed,
}

impl DesignCyclePresentation {
    /// Present `design` in `cycle` with the evidence `facts` carries. A
    /// deferred, unheld Design may be woken and claimed atomically; a deferred
    /// held Design remains its holder's responsibility until that lane frees
    /// the pass. `target` is the current round's completion target, not its
    /// remaining holder count.
    #[must_use]
    pub fn new(
        cycle: DesignCycle,
        facts: DesignCycleFacts,
        design: &TaskHandle,
        availability: DesignAvailability,
        coverage: &super::DesignCoverage,
        questions: &[String],
        target: std::num::NonZeroU32,
    ) -> Self {
        let code = |seq: Seq| SequenceCode::new(seq.get());
        let (actor, mut action) = match (cycle, availability) {
            (
                DesignCycle::GatheringInput | DesignCycle::ReadyForPass,
                DesignAvailability::DeferredUnclaimed,
            ) => (
                DesignCycleActor::Lane,
                format!(
                    "a lane wakes and atomically claims {design} with `spice task wake {design} \
                     --claim`"
                ),
            ),
            (
                DesignCycle::GatheringInput | DesignCycle::ReadyForPass,
                DesignAvailability::DeferredClaimed,
            ) => (
                DesignCycleActor::Lane,
                format!(
                    "the holding lane checkpoints its current work and runs `spice task free \
                     {design}`; its claim stays authoritative until then"
                ),
            ),
            (
                DesignCycle::ReadyForPass | DesignCycle::GatheringInput,
                DesignAvailability::Claimed,
            ) if target != std::num::NonZeroU32::MIN => (
                DesignCycleActor::Lane,
                format!(
                    "the holding participant records its completed share of {design} with \
                     `spice task done --validation \"...\"`, then runs `spice task next`"
                ),
            ),
            (DesignCycle::ReadyForPass, DesignAvailability::Unclaimed)
                if target != std::num::NonZeroU32::MIN =>
            {
                (
                    DesignCycleActor::Lane,
                    format!(
                        "a lane claims {design} through `spice task next` for a research pass, \
                         then records its completed share with \
                         `spice task done --validation \"...\"`"
                    ),
                )
            }
            (
                DesignCycle::ReadyForPass | DesignCycle::GatheringInput,
                DesignAvailability::Claimed,
            ) => (
                DesignCycleActor::Lane,
                format!(
                    "the holding lane ends this pass of {design} with `spice task done \
                     --validation \"...\"`, which releases its claim"
                ),
            ),
            _ => (cycle.next_actor(), cycle.next_action(design, facts)),
        };
        let research = matches!(
            cycle,
            DesignCycle::GatheringInput | DesignCycle::ReadyForPass
        )
        .then(|| coverage.research_guidance(questions, design));
        if !coverage.is_full()
            && matches!(
                cycle,
                DesignCycle::GatheringInput | DesignCycle::ReadyForPass
            )
            && availability == DesignAvailability::Claimed
            && target == std::num::NonZeroU32::MIN
        {
            action = format!(
                "the holding lane investigates the remaining questions and records source-backed \
                 findings before `spice task done` ends this pass of {design}"
            );
        }
        Self {
            cycle,
            actor,
            action,
            research,
            last_pass: facts.end,
            pass: facts.pass.map(code),
            decision: facts.decision.map(code),
        }
    }

    /// Plain-text lines naming the state, actor, latest pass, and cited
    /// authorities; callers print [`Self::action`] as their next step.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("cycle {}", self.cycle.label()),
            format!("cycle-actor {}", self.actor.label()),
        ];
        lines.extend(self.research.iter().cloned());
        lines.extend(
            self.last_pass
                .map(|end| format!("last-pass {}", end.label())),
        );
        lines.extend(self.pass.map(|code| format!("pass {code}")));
        lines.extend(self.decision.map(|code| format!("decision {code}")));
        lines
    }
}

/// How many open Designs stand in each pass-cycle state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignCycleCounts {
    /// Designs gathering input.
    pub gathering_input: usize,
    /// Designs ready for a research pass.
    pub ready_for_pass: usize,
    /// Designs awaiting the operator's decision.
    pub awaiting_decision: usize,
    /// Designs waiting on the work they selected.
    pub waiting_on_selected_work: usize,
}

impl DesignCycleCounts {
    /// Count one Design in `cycle`.
    pub fn observe(&mut self, cycle: DesignCycle) {
        *self.slot(cycle) += 1;
    }

    /// Designs counted in `cycle`.
    #[must_use]
    pub fn get(mut self, cycle: DesignCycle) -> usize {
        *self.slot(cycle)
    }

    fn slot(&mut self, cycle: DesignCycle) -> &mut usize {
        match cycle {
            DesignCycle::GatheringInput => &mut self.gathering_input,
            DesignCycle::ReadyForPass => &mut self.ready_for_pass,
            DesignCycle::AwaitingDecision => &mut self.awaiting_decision,
            DesignCycle::WaitingOnSelectedWork => &mut self.waiting_on_selected_work,
        }
    }
}

/// How the latest pass boundary ended its claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesignPassEnd {
    /// The pass's final participant completed its round.
    Completed,
    /// The claim was freed or lapsed before its round completed.
    Abandoned,
}

impl DesignPassEnd {
    /// Operator-facing name of how the pass ended.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Abandoned => "abandoned",
        }
    }
}

/// Compact cycle evidence one Design carries into allocation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignCycleFacts {
    /// Every charge the Design has received steeps the current statement.
    #[serde(default)]
    pub steeped: bool,
    /// A termless Design has a substantive direct candidate in its offer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub child_supported: bool,
    /// Latest pass boundary: a completed round or a claim release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Seq>,
    /// How the latest claim release ended its pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<DesignPassEnd>,
    /// Latest validated pass completion, retained after decision, retirement, or release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_completed: Option<Seq>,
    /// Latest terminal event for work this Design released, even when other
    /// released work is still pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<Seq>,
    /// Position of the completed pass still awaiting the operator's
    /// decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<Seq>,
    /// The horizon that pass opened from: the latest boundary before its
    /// round completed, after which its finishing lane's room post counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<Seq>,
    /// Position of the operator's latest decision of one of its passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Seq>,
}

impl DesignCycleFacts {
    /// Whether this projection carries only default cycle facts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether a validated pass has already satisfied initial preparation.
    #[must_use]
    pub const fn has_completed_pass(self) -> bool {
        self.last_completed.is_some()
            || self.decision.is_some()
            || matches!(self.end, Some(DesignPassEnd::Completed))
    }

    fn fresh_settlement(self) -> bool {
        self.settled > self.horizon.max(self.decision)
    }

    /// An outstanding decision or pending released work holds the Design.
    /// When all released work settles, its last settlement opens research
    /// without another steep, until a later pass boundary consumes it.
    #[must_use]
    pub fn cycle(self, working: bool) -> DesignCycle {
        if self.pass.is_some() {
            DesignCycle::AwaitingDecision
        } else if working {
            DesignCycle::WaitingOnSelectedWork
        } else if self.steeped || self.child_supported || self.fresh_settlement() {
            DesignCycle::ReadyForPass
        } else {
            DesignCycle::GatheringInput
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PassHolder {
    claim: Seq,
    actor: Actor,
    lane: CanonicalUuid,
    occupant: CanonicalUuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PassArrival {
    fact: Seq,
    round: Seq,
    opened: Option<Seq>,
}

/// One Design's fold state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DesignCycleFold {
    /// Each charged question item's series; steeping is judged against the
    /// current statement when the facts are read.
    items: DesignItems,
    holders: Vec<PassHolder>,
    arrival: Option<PassArrival>,
    proposal: Option<super::SubmittedPass>,
    facts: DesignCycleFacts,
    last_settled_work: Option<TaskStamp>,
}

impl DesignCycleFold {
    fn boundary(&mut self, seq: Seq) {
        self.facts.horizon = Some(self.facts.horizon.map_or(seq, |horizon| horizon.max(seq)));
    }

    fn contributed(&mut self, contribution: &RoomContributed) {
        self.items.observe(contribution);
    }

    /// Whether every charge the Design has received steeps `term`.
    fn steeped(&self, term: &[String]) -> bool {
        self.items.steeped(term)
    }

    fn arrived(&mut self, seq: Seq, arrived: &TaskArrived) {
        self.arrival = Some(PassArrival {
            fact: seq,
            round: arrived.round,
            opened: self.facts.horizon,
        });
        self.release(seq, |holder| holder.claim == arrived.claimed);
    }

    fn completed(&mut self, row: &Envelope<AnyFact>, completed: &TaskRoundCompleted) {
        if self.facts.pass.is_some() {
            return;
        }
        let Some(arrival) = self
            .arrival
            .filter(|arrival| row.cause == Some(arrival.fact) && completed.round == arrival.round)
        else {
            return;
        };
        self.facts.opened = arrival.opened;
        self.facts.pass = Some(row.seq);
        self.facts.last_completed = Some(row.seq);
        self.proposal.clone_from(&completed.proposal);
        self.boundary(row.seq);
        self.facts.end = Some(DesignPassEnd::Completed);
    }

    fn decided(&mut self, seq: Seq) {
        self.facts.pass = None;
        self.facts.opened = None;
        self.proposal = None;
        self.facts.decision = Some(seq);
    }

    fn release(&mut self, seq: Seq, matches: impl Fn(&PassHolder) -> bool) {
        if let Some(index) = self.holders.iter().position(matches) {
            self.holders.remove(index);
            if self.holders.is_empty() {
                self.boundary(seq);
                self.facts.end = Some(DesignPassEnd::Abandoned);
            }
        }
    }

    fn transfer(&mut self, lane: CanonicalUuid, ancestor: CanonicalUuid, occupant: CanonicalUuid) {
        if let Some(holder) = self
            .holders
            .iter_mut()
            .find(|holder| holder.lane == lane && holder.occupant == ancestor)
        {
            holder.occupant = occupant;
        }
    }
}

/// Pass-cycle evidence for every Design, folded from journal facts in order.
///
/// Losing the last Design-phase holder ends a pass without a submission;
/// intake claims do not open passes. A settled task's fold is dropped.
/// Released work maps each authorized
/// output or Plan-constructed task to its controlling Design so its settlement
/// reaches that Design.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignCycles {
    designs: HashMap<TaskStamp, DesignCycleFold>,
    released_work: HashMap<TaskStamp, TaskStamp>,
    constructed_work: HashMap<TaskStamp, TaskStamp>,
    drafts: HashSet<TaskStamp>,
}

impl DesignCycles {
    /// Whether `kind` can change any Design's cycle evidence.
    #[must_use]
    pub const fn concerns(kind: FactKind) -> bool {
        matches!(
            kind,
            FactKind::RoomContributed
                | FactKind::TaskArrived
                | FactKind::TaskRoundCompleted
                | FactKind::PreparationDecided
                | FactKind::DesignProposalRetired
                | FactKind::ExecutionAuthorized
                | FactKind::TaskAdded
                | FactKind::OutputControlled
                | FactKind::TaskPhased
                | FactKind::ClaimWon
                | FactKind::ClaimCarried
                | FactKind::ClaimRebound
                | FactKind::ClaimFreed
                | FactKind::ClaimLapsed
                | FactKind::TaskDone
                | FactKind::TaskReviewed
                | FactKind::TaskClosed
                | FactKind::TaskDeleted
                | FactKind::TaskConcluded
        )
    }

    /// Whether this retained body can change the pass fold. Ordinary task
    /// arrivals do not write Design evidence.
    #[must_use]
    pub fn observes(fact: &AnyFact) -> bool {
        Self::concerns(fact.kind())
            && fact
                .as_body::<TaskArrived>()
                .is_none_or(|arrived| arrived.phase == Phase::Design)
    }

    /// Current evidence for `design` whose current statement items are
    /// `term`; empty when nothing has touched it.
    #[must_use]
    pub fn facts(&self, design: &TaskStamp, term: &[String]) -> DesignCycleFacts {
        self.designs
            .get(design)
            .map(|fold| DesignCycleFacts {
                steeped: fold.steeped(term),
                ..fold.facts
            })
            .unwrap_or_default()
    }

    /// Last terminal task this Design released, whether directly or via a Plan.
    #[must_use]
    pub fn last_settled_work(&self, design: &TaskStamp) -> Option<&TaskStamp> {
        self.designs.get(design)?.last_settled_work.as_ref()
    }

    /// Exact candidates on the current undecided pass, when recorded.
    #[must_use]
    pub fn proposal(&self, design: &TaskStamp) -> Option<&super::SubmittedPass> {
        self.designs.get(design)?.proposal.as_ref()
    }

    /// Retire an exact pass without recording a decision or clearing research.
    pub fn retire_proposal(&mut self, design: &TaskStamp, pass: Seq, at: Seq) {
        if let Some(fold) = self.designs.get_mut(design)
            && fold.facts.pass == Some(pass)
        {
            fold.facts.pass = None;
            fold.facts.opened = None;
            fold.proposal = None;
            fold.boundary(at);
        }
    }

    /// Attach a journal-normalized offer to its exact historical pass.
    pub fn normalize_proposal(
        &mut self,
        design: &TaskStamp,
        pass: Seq,
        proposal: super::SubmittedPass,
    ) {
        if let Some(fold) = self.designs.get_mut(design)
            && fold.facts.pass == Some(pass)
        {
            fold.proposal = Some(proposal);
        }
    }

    /// Each charged question item's series for `design`, if anything touched
    /// it.
    #[must_use]
    pub fn items(&self, design: &TaskStamp) -> Option<&DesignItems> {
        self.designs.get(design).map(|fold| &fold.items)
    }

    /// Every Design whose cycle evidence `fact` may change and that the fact
    /// does not already name as its task subject or a mutated task.
    ///
    /// Settled released work reaches its controller through the settled
    /// task's own preparation, so a caller refreshing cached Designs also
    /// refreshes each changed task's controller.
    #[must_use]
    pub fn subjects(fact: &AnyFact) -> Vec<TaskStamp> {
        Self::borrowed_subjects(fact).into_iter().cloned().collect()
    }

    fn borrowed_subjects(fact: &AnyFact) -> Vec<&TaskStamp> {
        if let Some(contribution) = fact.as_body::<RoomContributed>() {
            vec![&contribution.room]
        } else if let Some(decided) = fact.as_body::<PreparationDecided>() {
            vec![&decided.decision.decision.controller]
        } else if let Some(added) = fact.as_body::<TaskAdded>() {
            added
                .preparation
                .iter()
                .map(|preparation| &preparation.controller)
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Fold one journal fact. On a win alongside another Design holder,
    /// consult the retained receipt to distinguish a join from a full steal.
    ///
    /// # Errors
    ///
    /// Propagates failure to read the retained receipt.
    pub fn observe<E>(
        &mut self,
        row: &Envelope<AnyFact>,
        stole: impl FnOnce(&Actor) -> Result<bool, E>,
    ) -> Result<(), E> {
        let fact = &row.fact;
        match fact.kind() {
            FactKind::RoomContributed => {
                if let Some(contribution) = fact.as_body::<RoomContributed>() {
                    self.design(&contribution.room).contributed(contribution);
                }
            }
            FactKind::TaskArrived
            | FactKind::TaskRoundCompleted
            | FactKind::PreparationDecided
            | FactKind::DesignProposalRetired
            | FactKind::ExecutionAuthorized => self.observe_pass(row),
            FactKind::TaskAdded | FactKind::OutputControlled | FactKind::TaskPhased => {
                self.observe_control(fact)
            }
            FactKind::ClaimWon => {
                if let Some(won) = fact.as_body::<ClaimWon>()
                    && won.cell.phase == Phase::Design
                {
                    self.win(row, won, stole)?;
                }
            }
            FactKind::ClaimFreed
            | FactKind::ClaimLapsed
            | FactKind::ClaimCarried
            | FactKind::ClaimRebound => self.observe_claim(row),
            FactKind::TaskDone
            | FactKind::TaskReviewed
            | FactKind::TaskClosed
            | FactKind::TaskDeleted
            | FactKind::TaskConcluded => self.observe_task(row),
            _ => {}
        }
        Ok(())
    }

    fn design(&mut self, design: &TaskStamp) -> &mut DesignCycleFold {
        self.designs.entry(design.clone()).or_default()
    }

    fn observe_pass(&mut self, row: &Envelope<AnyFact>) {
        let fact = &row.fact;
        if let Some(arrived) = fact.as_body::<TaskArrived>() {
            if arrived.phase == Phase::Design {
                self.design(&arrived.task).arrived(row.seq, arrived);
            }
        } else if let Some(completed) = fact.as_body::<TaskRoundCompleted>() {
            // Retained releases and target edits could complete the round
            // without a final arrival. They never create an undecided pass.
            if completed.phase == Phase::Design
                && let Some(fold) = self.designs.get_mut(&completed.task)
            {
                fold.completed(row, completed);
            }
        } else if let Some(decided) = fact.as_body::<PreparationDecided>() {
            self.design(&decided.decision.decision.controller)
                .decided(row.seq);
        } else if let Some(retired) = fact.as_body::<DesignProposalRetired>() {
            self.retire_proposal(&retired.design, retired.pass, row.seq);
        } else if let Some(authorized) = fact.as_body::<ExecutionAuthorized>() {
            let controller = &authorized.authorization.decision.controller;
            for output in &authorized.authorization.selected_outputs {
                if !self.drafts.contains(output) {
                    self.released_work
                        .insert(output.clone(), controller.clone());
                }
            }
        }
    }

    /// Retain construction lineage immediately; only phase-zero advancement
    /// makes Plan-constructed work part of the controller's released set.
    fn observe_control(&mut self, fact: &AnyFact) {
        if let Some(phased) = fact.as_body::<crate::body::TaskPhased>() {
            self.drafts.remove(&phased.task);
            if phased.phase.as_str() != "draft"
                && let Some(controller) = self.constructed_work.remove(&phased.task)
            {
                self.released_work.insert(phased.task.clone(), controller);
            }
            return;
        }
        let preparation = if let Some(added) = fact.as_body::<TaskAdded>() {
            if added.phase == crate::Phase::Draft {
                self.drafts.insert(added.task.clone());
            }
            added
                .preparation
                .as_ref()
                .map(|preparation| (&added.task, preparation))
        } else {
            fact.as_body::<OutputControlled>()
                .map(|controlled| (&controlled.output, &controlled.preparation))
        };
        if let Some((task, preparation)) = preparation {
            if self.drafts.contains(task) {
                self.constructed_work
                    .insert(task.clone(), preparation.controller.clone());
            } else if preparation.parent != preparation.controller {
                self.released_work
                    .insert(task.clone(), preparation.controller.clone());
            }
        }
    }

    fn win<E>(
        &mut self,
        row: &Envelope<AnyFact>,
        won: &ClaimWon,
        stole: impl FnOnce(&Actor) -> Result<bool, E>,
    ) -> Result<(), E> {
        let holders = &mut self.design(&won.task).holders;
        if let Some(index) = holders.iter().position(|holder| holder.actor == won.actor) {
            holders.remove(index);
        } else if !holders.is_empty() && row.cause.is_none() && stole(&won.actor)? {
            let _ = holders.pop();
        }
        holders.push(PassHolder {
            claim: row.seq,
            actor: won.actor.clone(),
            lane: won.lane,
            occupant: won.occupant,
        });
        Ok(())
    }

    fn observe_claim(&mut self, row: &Envelope<AnyFact>) {
        let fact = &row.fact;
        if let Some(freed) = fact.as_body::<ClaimFreed>()
            && let Some(fold) = self.designs.get_mut(&freed.task)
        {
            fold.release(row.seq, |holder| holder.actor == freed.actor);
        } else if let Some(lapsed) = fact.as_body::<ClaimLapsed>()
            && let Some(fold) = self.designs.get_mut(&lapsed.task)
        {
            fold.release(row.seq, |holder| holder.occupant == lapsed.occupant);
        } else if let Some(carried) = fact.as_body::<ClaimCarried>()
            && let Some(fold) = self.designs.get_mut(&carried.task)
        {
            fold.transfer(carried.lane, carried.ancestor, carried.occupant);
        } else if let Some(rebound) = fact.as_body::<ClaimRebound>()
            && let Some(fold) = self.designs.get_mut(&rebound.task)
        {
            fold.transfer(rebound.lane, rebound.ancestor, rebound.occupant);
        }
    }

    /// A phase advance or a finding leaves released work pending.
    fn observe_task(&mut self, row: &Envelope<AnyFact>) {
        let fact = &row.fact;
        let settled = if let Some(done) = fact.as_body::<TaskDone>() {
            if !done
                .terminal
                .as_ref()
                .is_some_and(|terminal| terminal.status == TaskCompletionStatus::Completed)
            {
                return;
            }
            &done.task
        } else if let Some(reviewed) = fact.as_body::<TaskReviewed>() {
            if reviewed.status != TaskCompletionStatus::Completed {
                return;
            }
            &reviewed.task
        } else if let Some(closed) = fact.as_body::<TaskClosed>() {
            &closed.task
        } else if let Some(deleted) = fact.as_body::<TaskDeleted>() {
            &deleted.task
        } else if let Some(concluded) = fact.as_body::<TaskConcluded>() {
            &concluded.task
        } else {
            return;
        };
        self.designs.remove(settled);
        self.drafts.remove(settled);
        self.constructed_work.remove(settled);
        if let Some(controller) = self.released_work.remove(settled)
            && let Some(design) = self.designs.get_mut(&controller)
        {
            design.facts.settled = Some(row.seq);
            design.last_settled_work = Some(settled.clone());
        }
    }
}

#[cfg(test)]
mod tests;
