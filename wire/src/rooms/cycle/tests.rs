use super::*;
use crate::body::{DesignConclusion, TaskCompletionTerminal, Verdict};
use crate::rooms::{
    DecisionBasis, DecisionOutcome, DecisionRef, ExecutionAuthorization, OutputDecision,
    OutputVerdict, PreparationDecision, RoomAuthorityStamp, RoomContributionKind, RoomSource,
    StatementItem, TaskPreparation,
};
use crate::{Actor, CanonicalUuid, Fact, Instant, SequenceCode, TaskStamp, WireVersion};

fn task(micros: i64) -> TaskStamp {
    TaskStamp::for_micros(micros).expect("fixture task")
}

fn lane(last: u8) -> CanonicalUuid {
    format!("00000000-0000-4000-8000-{last:012}")
        .parse()
        .expect("fixture lane")
}

fn authority(micros: i64) -> RoomAuthorityStamp {
    RoomAuthorityStamp::for_micros(1_760_000_000_000_000 + micros).expect("authority stamp")
}

fn instant() -> Instant {
    "2026-10-16T00:00:00.000Z".parse().expect("fixture instant")
}

fn any<F: crate::Body>(body: F) -> AnyFact {
    crate::decode(&crate::encode(&Fact::new(body)).expect("fixture encodes"))
        .expect("fixture decodes as a stored fact")
}

const DESIGN: i64 = 1;
const OTHER: i64 = 2;
const OUTPUT: i64 = 3;
const SECOND: i64 = 4;

fn design() -> TaskStamp {
    task(DESIGN)
}

#[test]
fn deferred_cycle_presentation_distinguishes_possession() {
    let design = TaskHandle::for_topic(
        &"/wire/rooms"
            .parse::<crate::Topic>()
            .expect("fixture topic"),
        &design(),
    );
    for cycle in [DesignCycle::GatheringInput, DesignCycle::ReadyForPass] {
        let unheld = DesignCyclePresentation::new(
            cycle,
            DesignCycleFacts::default(),
            &design,
            DesignAvailability::DeferredUnclaimed,
            &super::super::DesignCoverage::default(),
            &[],
            std::num::NonZeroU32::MIN,
        );
        assert_eq!(unheld.actor, DesignCycleActor::Lane);
        assert!(
            unheld
                .action
                .contains(&format!("`spice task wake {design} --claim`"))
        );
        assert!(!unheld.action.contains("task free"));

        let held = DesignCyclePresentation::new(
            cycle,
            DesignCycleFacts::default(),
            &design,
            DesignAvailability::DeferredClaimed,
            &super::super::DesignCoverage::default(),
            &[],
            std::num::NonZeroU32::MIN,
        );
        assert_eq!(held.actor, DesignCycleActor::Lane);
        assert!(held.action.contains(&format!("`spice task free {design}`")));
        assert!(!held.action.contains("--claim"));
    }
}

#[test]
fn undeferred_cycle_presentation_keeps_cycle_authority() {
    let design = TaskHandle::for_topic(
        &"/wire/rooms"
            .parse::<crate::Topic>()
            .expect("fixture topic"),
        &design(),
    );
    let facts = DesignCycleFacts::default();
    for cycle in DesignCycle::ALL {
        let unclaimed = DesignCyclePresentation::new(
            cycle,
            facts,
            &design,
            DesignAvailability::Unclaimed,
            &super::super::DesignCoverage::default(),
            &[],
            std::num::NonZeroU32::MIN,
        );
        assert_eq!(unclaimed.actor, cycle.next_actor());

        let claimed = DesignCyclePresentation::new(
            cycle,
            facts,
            &design,
            DesignAvailability::Claimed,
            &super::super::DesignCoverage::default(),
            &[],
            std::num::NonZeroU32::MIN,
        );
        if matches!(
            cycle,
            DesignCycle::GatheringInput | DesignCycle::ReadyForPass
        ) {
            assert_eq!(claimed.actor, DesignCycleActor::Lane);
            assert!(claimed.action.contains("spice task done"));
        } else {
            assert_eq!(claimed, unclaimed);
        }
    }
}

#[test]
fn shared_design_guidance_asks_each_participant_for_done() {
    let design = TaskHandle::for_topic(
        &"/wire/rooms"
            .parse::<crate::Topic>()
            .expect("fixture topic"),
        &design(),
    );
    let questions = vec!["Which work is warranted?".to_owned()];
    for coverage in [
        super::super::DesignCoverage::default(),
        super::super::DesignCoverage {
            covered: vec![],
            missing: vec![StatementItem::of("Which work is warranted?")],
            contested: vec![],
        },
    ] {
        for cycle in [DesignCycle::GatheringInput, DesignCycle::ReadyForPass] {
            for availability in [DesignAvailability::Unclaimed, DesignAvailability::Claimed] {
                let presentation = DesignCyclePresentation::new(
                    cycle,
                    DesignCycleFacts::default(),
                    &design,
                    availability,
                    &coverage,
                    &questions,
                    std::num::NonZeroU32::new(2).expect("shared completion target"),
                );
                if availability == DesignAvailability::Claimed || cycle == DesignCycle::ReadyForPass
                {
                    assert_eq!(presentation.actor, DesignCycleActor::Lane);
                    assert!(presentation.action.contains("spice task done --validation"));
                } else {
                    assert_eq!(presentation.actor, DesignCycleActor::Contributors);
                }
            }
        }
    }
}

/// Lane `by`'s charge `value` on the Design's question item.
fn charged(by: u8, value: i8) -> AnyFact {
    charged_in(DESIGN, by, value)
}

/// Lane `by`'s charge `value` on the question item of `room`.
fn charged_in(room: i64, by: u8, value: i8) -> AnyFact {
    any(RoomContributed {
        room: task(room),
        publication: authority(1_000 + i64::from(by)),
        lane: lane(by),
        contribution: RoomContributionKind::charge(value),
        item: Some(StatementItem::of(QUESTION)),
        statement: Seq::new(1).expect("statement head"),
        text: "Substantive charge.".to_owned(),
        sources: Vec::new(),
    })
}

/// The Design's one current question item.
const QUESTION: &str = "Does the cycle steep?";

fn term() -> Vec<String> {
    vec![QUESTION.to_owned()]
}

/// The Design's `phase` round completed.
fn round_completed(phase: &str) -> AnyFact {
    any(TaskRoundCompleted {
        task: design(),
        phase: phase.parse().expect("fixture phase"),
        round: Seq::new(1).expect("round"),
        participants: Vec::new(),
        status: TaskCompletionStatus::Pending,
        next: None,
        disposition: None,
        proposal: None,
    })
}

fn arrived(claimed: u64) -> AnyFact {
    any(TaskArrived {
        design_outcome: None,
        task: design(),
        operation: None,
        claimed: Seq::new(claimed).expect("claim"),
        lane: lane(1),
        occupant: lane(3),
        phase: Phase::Design,
        round: Seq::new(1).expect("round"),
        validation: "Research finished".to_owned(),
        git: None,
        source: crate::body::SourceBoundary::Proven { heads: Vec::new() },
        disposition: None,
    })
}

fn decided(sequence: u64, outcome: DecisionOutcome) -> AnyFact {
    any(PreparationDecided {
        decision: PreparationDecision {
            decision: DecisionRef {
                controller: design(),
                decision: SequenceCode::new(sequence),
            },
            source: RoomSource::Journal {
                fact: SequenceCode::new(1),
            },
            basis: DecisionBasis {
                statement: Seq::new(1).expect("statement"),
                room: None,
                outputs: Vec::new(),
            },
            outcome,
        },
        route: None,
    })
}

fn returned() -> DecisionOutcome {
    DecisionOutcome::Returned {
        reason: "cover the failure path".to_owned(),
    }
}

fn resolved(verdicts: &[(i64, OutputVerdict)]) -> DecisionOutcome {
    DecisionOutcome::Resolved {
        outputs: verdicts
            .iter()
            .map(|&(output, verdict)| OutputDecision {
                output: task(output),
                verdict,
                comment: None,
            })
            .collect(),
        comment: None,
    }
}

fn authorized(sequence: u64, outputs: &[i64]) -> AnyFact {
    any(ExecutionAuthorized {
        authorization: ExecutionAuthorization {
            decision: DecisionRef {
                controller: design(),
                decision: SequenceCode::new(sequence),
            },
            selected_outputs: outputs.iter().copied().map(task).collect(),
            output_revisions: Vec::new(),
        },
    })
}

/// Lane 1 wins `subject` in `phase`.
fn won(subject: i64, phase: &str) -> AnyFact {
    won_by(subject, phase, 1)
}

fn won_by(subject: i64, phase: &str, holder: u8) -> AnyFact {
    any(ClaimWon {
        task: task(subject),
        actor: Actor::Lane(lane(holder)),
        lane: lane(holder),
        occupant: lane(holder + 2),
        epoch: lane(4),
        cell: crate::ClaimCell {
            topic: Some("/spice/rooms".parse().expect("fixture topic")),
            phase: phase.parse().expect("fixture phase"),
        },
        until: instant(),
        git: None,
        recovery: None,
        recovered_capture: None,
        source: crate::body::SourceBoundary::Proven { heads: Vec::new() },
    })
}

fn freed(subject: i64) -> AnyFact {
    any(ClaimFreed {
        task: task(subject),
        actor: Actor::Lane(lane(1)),
        parked: None,
    })
}

fn completed(subject: i64) -> AnyFact {
    done(subject, TaskCompletionStatus::Completed)
}

fn done(subject: i64, status: TaskCompletionStatus) -> AnyFact {
    any(TaskDone {
        task: task(subject),
        validation: "checked".to_owned(),
        disposition: None,
        terminal: Some(TaskCompletionTerminal {
            operation: lane(9),
            status,
            next: None,
        }),
        git: None,
        source: crate::body::SourceBoundary::Proven { heads: Vec::new() },
    })
}

fn reviewed(subject: i64, verdict: Verdict, status: TaskCompletionStatus) -> AnyFact {
    any(TaskReviewed {
        task: task(subject),
        reviewer: Actor::Lane(lane(2)),
        verdict,
        status,
        finding: (verdict == Verdict::Finding).then(|| "finding".to_owned()),
        note: None,
        followups: Vec::new(),
        round: None,
        git: None,
        source: crate::body::SourceBoundary::Proven { heads: Vec::new() },
    })
}

/// A fold driven in journal order, numbering facts from 1.
#[derive(Clone)]
struct Journal {
    cycles: DesignCycles,
    next: u64,
}

impl Journal {
    fn new() -> Self {
        Self {
            cycles: DesignCycles::default(),
            next: 1,
        }
    }

    fn fold(&mut self, fact: &AnyFact) -> &mut Self {
        self.fold_after(fact, None)
    }

    fn fold_after(&mut self, fact: &AnyFact, cause: Option<Seq>) -> &mut Self {
        let seq = Seq::new(self.next).expect("seq");
        self.next += 1;
        if DesignCycles::observes(fact) {
            self.cycles
                .observe(
                    &Envelope {
                        v: WireVersion::CURRENT,
                        seq,
                        at: instant(),
                        actor: Actor::Lane(lane(1)),
                        origin: format!("task:{}", design())
                            .parse()
                            .expect("fixture origin"),
                        cause,
                        fact: fact.clone(),
                    },
                    |_| Ok::<_, std::convert::Infallible>(false),
                )
                .expect("fixture does not steal");
        }
        self
    }

    fn facts(&self) -> DesignCycleFacts {
        self.cycles.facts(&design(), &term())
    }

    fn cycle(&self, working: bool) -> DesignCycle {
        self.facts().cycle(working)
    }

    fn submit(&mut self) -> &mut Self {
        let arrival = Seq::new(self.next);
        self.fold(&arrived(self.next - 1))
            .fold_after(&round_completed("design"), arrival)
    }

    /// One completed pass: a design-phase claim, its completed round,
    /// release, and a decision.
    fn passed(&mut self, outcome: DecisionOutcome) -> &mut Self {
        self.fold(&won(DESIGN, "design"))
            .submit()
            .fold(&freed(DESIGN))
            .fold(&decided(1, outcome))
    }
}

/// The first `posts` charges of an uncontested steep with two lanes.
fn steeping(journal: &mut Journal, posts: usize) {
    for (by, value) in [(1, -1), (2, -1), (1, -2)].into_iter().take(posts) {
        journal.fold(&charged(by, value));
    }
}

#[test]
fn first_pass_needs_steeped_maturity() {
    let mut journal = Journal::new();
    steeping(&mut journal, 2);
    assert_eq!(journal.cycle(false), DesignCycle::GatheringInput);
    journal.fold(&charged(1, -2));
    assert_eq!(journal.cycle(false), DesignCycle::ReadyForPass);
    assert_eq!(
        journal.cycles.facts(&design(), &[]).cycle(false),
        DesignCycle::GatheringInput,
        "steeping is judged against the current statement's items"
    );
}

/// `subject` is born with `intent`, prepared under the Design when `report`.
fn added(subject: i64, intent: Option<crate::TaskIntent>, report: bool) -> AnyFact {
    any(crate::body::TaskAdded {
        task: task(subject),
        title: "Fixture".to_owned(),
        pitch: "Fixture pitch.".to_owned(),
        description: None,
        term: Vec::new(),
        requirements: crate::EnvironmentRequirements::default(),
        topic: "/oops/design".parse().expect("fixture topic"),
        submitted: false,
        priority: None,
        taste: None,
        depends: Vec::new(),
        intent,
        construction_parent: None,
        preparation: report.then(|| TaskPreparation {
            filing_required: false,
            parent: design(),
            controller: design(),
            construction: task(subject),
        }),
        flow: vec![crate::Phase::Draft, crate::Phase::Plan],
        phase: crate::Phase::Plan,
        revision: 1,
        creation: crate::body::TaskCreationContext::Unavailable {
            reason: crate::body::TaskCreationUnavailable::SpiceActor,
        },
    })
}

#[test]
fn a_prepared_report_is_never_input_for_an_oops_or_ordinary_design() {
    for intent in [
        crate::TaskIntent::OpportunisticDesign,
        crate::TaskIntent::Design,
    ] {
        let mut journal = Journal::new();
        journal
            .fold(&added(DESIGN, Some(intent), false))
            .fold(&added(OUTPUT, Some(crate::TaskIntent::Plan), true));
        assert_eq!(
            journal.cycle(false),
            DesignCycle::GatheringInput,
            "{intent:?}: a report alone never readies the first pass"
        );
        journal.passed(DecisionOutcome::Concluded { note: None });
        journal.fold(&added(SECOND, Some(crate::TaskIntent::Plan), true));
        assert_eq!(
            journal.cycle(false),
            DesignCycle::GatheringInput,
            "{intent:?}: a report after a pass never readies the next"
        );
    }
}

/// Charges persist across pass boundaries: a decided Design whose charges
/// still steep its current statement is ready for the next pass, and charges
/// recorded before a pass count toward steeping after it.
#[test]
fn charges_carry_across_pass_boundaries() {
    for outcome in [
        returned(),
        DecisionOutcome::Concluded { note: None },
        resolved(&[(OUTPUT, OutputVerdict::Rejected)]),
    ] {
        let mut steeped = Journal::new();
        steeping(&mut steeped, 3);
        steeped.passed(outcome.clone());
        assert_eq!(
            steeped.cycle(false),
            DesignCycle::ReadyForPass,
            "{outcome:?}: a decided pass keeps the charges that steeped it"
        );
        assert_eq!(
            steeped.cycle(true),
            DesignCycle::WaitingOnSelectedWork,
            "{outcome:?}: running released work still holds the Design"
        );

        let mut partial = Journal::new();
        steeping(&mut partial, 2);
        partial.passed(outcome.clone());
        assert_eq!(partial.cycle(false), DesignCycle::GatheringInput);
        partial
            .fold(&charged_in(OTHER, 1, -2))
            .fold(&charged_in(OTHER, 2, -1));
        assert_eq!(
            partial.cycle(false),
            DesignCycle::GatheringInput,
            "{outcome:?}: another room's charges never steep this Design"
        );
        partial.fold(&charged(1, -2));
        assert_eq!(
            partial.cycle(false),
            DesignCycle::ReadyForPass,
            "{outcome:?}: one later charge completes maturity begun before the pass"
        );
    }
}

/// Readiness is never latched: an unclaimed ready Design gathers input again
/// once its charges stop steeping the current statement.
#[test]
fn a_ready_design_gathers_again_when_its_maturity_drops() {
    let mut journal = Journal::new();
    journal.passed(DecisionOutcome::Concluded { note: None });
    steeping(&mut journal, 3);
    assert_eq!(journal.cycle(false), DesignCycle::ReadyForPass);
    let added_question = [QUESTION.to_owned(), "Who owns the result?".to_owned()];
    assert_eq!(
        journal
            .cycles
            .facts(&design(), &added_question)
            .cycle(false),
        DesignCycle::GatheringInput,
        "an added question leaves too few items charged"
    );
    let reworded = ["Who should own the result now?".to_owned()];
    assert_eq!(
        journal.cycles.facts(&design(), &reworded).cycle(false),
        DesignCycle::GatheringInput,
        "a rewritten question starts unheard"
    );
}

#[test]
fn a_completed_design_round_awaits_the_operator_decision() {
    let mut journal = Journal::new();
    steeping(&mut journal, 3);
    journal.fold(&won(DESIGN, "design"));
    journal.submit();
    journal.fold(&freed(DESIGN));
    steeping(&mut journal, 3);
    assert_eq!(journal.cycle(false), DesignCycle::AwaitingDecision);
    let facts = journal.facts();
    assert_eq!(facts.end, Some(DesignPassEnd::Completed));
    assert_eq!(
        facts.pass,
        Seq::new(6),
        "the owed action cites the completed round"
    );

    journal.fold(&decided(1, returned()));
    assert_eq!(
        journal.cycle(false),
        DesignCycle::ReadyForPass,
        "steeping recorded while the pass awaited its decision readies the next"
    );

    let mut other_phase = Journal::new();
    steeping(&mut other_phase, 3);
    other_phase.fold(&round_completed("plan"));
    assert_eq!(
        other_phase.cycle(false),
        DesignCycle::ReadyForPass,
        "only a design-phase round ends a pass"
    );
}

#[test]
fn staffing_completions_in_retained_history_do_not_offer_new_decisions() {
    for cause in [
        freed(DESIGN),
        any(ClaimLapsed {
            task: design(),
            occupant: lane(3),
            expiry: instant(),
            parked: None,
            capture_failure: None,
            capture_source: None,
        }),
        any(crate::body::CompletionTargeted {
            task: design(),
            phase: Phase::Design,
            target: std::num::NonZeroU32::MIN,
        }),
    ] {
        let mut journal = Journal::new();
        steeping(&mut journal, 3);
        journal.fold(&won(DESIGN, "design")).fold(&arrived(4));
        let staffing = Seq::new(journal.next);
        journal
            .fold(&cause)
            .fold_after(&round_completed("design"), staffing);
        assert_eq!(journal.facts().pass, None, "{:?}", cause.kind());
        assert_eq!(journal.cycle(false), DesignCycle::ReadyForPass);

        journal.fold(&decided(1, resolved(&[(OUTPUT, OutputVerdict::Accepted)])));
        journal.fold(&authorized(1, &[OUTPUT]));
        assert!(journal.facts().decision.is_some());
        journal.fold(&completed(OUTPUT));
        assert_eq!(journal.facts().settled, Seq::new(journal.next - 1));
    }
}

#[test]
fn decisions_wait_on_released_work_until_it_settles() {
    let mut accepted = Journal::new();
    accepted.passed(resolved(&[
        (OUTPUT, OutputVerdict::Accepted),
        (SECOND, OutputVerdict::Accepted),
    ]));
    accepted.fold(&authorized(1, &[OUTPUT, SECOND]));
    assert_eq!(accepted.cycle(true), DesignCycle::WaitingOnSelectedWork);
    accepted.fold(&completed(OUTPUT));
    assert_eq!(accepted.cycle(true), DesignCycle::WaitingOnSelectedWork);
    assert_eq!(
        accepted.facts().settled,
        Seq::new(7),
        "a partial settlement is recorded while the rest still runs"
    );
    accepted.fold(&completed(SECOND));
    assert_eq!(accepted.facts().settled, Seq::new(8));
    for questions in [Vec::new(), term()] {
        assert_eq!(
            accepted.cycles.facts(&design(), &questions).cycle(false),
            DesignCycle::ReadyForPass,
            "settlement opens research with or without a question"
        );
    }

    // A returned or abandoned pass cannot reuse this settlement.
    let mut completed_pass = accepted.clone();
    completed_pass.fold(&won(DESIGN, "design")).submit();
    assert_eq!(completed_pass.cycle(false), DesignCycle::AwaitingDecision);
    completed_pass.fold(&decided(2, returned()));
    assert_eq!(completed_pass.cycle(false), DesignCycle::GatheringInput);
    accepted.fold(&won(DESIGN, "design")).fold(&freed(DESIGN));
    assert_eq!(accepted.cycle(false), DesignCycle::GatheringInput);

    for (positive, total) in [(1, 2), (6, 8)] {
        let mut steeped_while_running = Journal::new();
        steeped_while_running.passed(resolved(&[(OUTPUT, OutputVerdict::Accepted)]));
        steeped_while_running.fold(&authorized(1, &[OUTPUT]));
        for lane in 1..=total {
            steeped_while_running.fold(&charged(lane, if lane <= positive { 1 } else { -1 }));
        }
        assert_eq!(
            steeped_while_running.cycle(true),
            DesignCycle::WaitingOnSelectedWork,
            "steeping recorded while released work runs does not reopen a pass"
        );
        steeped_while_running.fold(&done(OUTPUT, TaskCompletionStatus::Pending));
        assert_eq!(steeped_while_running.facts().settled, None);
        steeped_while_running.fold(&reviewed(
            OUTPUT,
            Verdict::Clean,
            TaskCompletionStatus::Completed,
        ));
        assert!(steeped_while_running.facts().settled.is_some());
        assert_eq!(
            steeped_while_running.cycle(false),
            DesignCycle::ReadyForPass,
            "opposing charges still ready the next pass after selected work clears review"
        );
    }
}

/// Work whose flow ends in review completes through its clean review: the
/// phase `task::done` before it is pending. Only a review that positively
/// settled the workflow counts; a finding or a clean phase advance leaves
/// the released work unsettled.
#[test]
fn a_clean_final_review_settles_released_work() {
    let settle = |verdict, status| {
        let mut journal = Journal::new();
        journal.passed(resolved(&[(OUTPUT, OutputVerdict::Accepted)]));
        journal.fold(&authorized(1, &[OUTPUT]));
        journal.fold(&done(OUTPUT, TaskCompletionStatus::Pending));
        journal.fold(&reviewed(OUTPUT, verdict, status));
        journal.facts().settled
    };
    assert_eq!(
        settle(Verdict::Clean, TaskCompletionStatus::Completed),
        Seq::new(8)
    );
    for (name, verdict, status) in [
        ("finding", Verdict::Finding, TaskCompletionStatus::Pending),
        (
            "clean advance",
            Verdict::Clean,
            TaskCompletionStatus::Pending,
        ),
    ] {
        assert_eq!(settle(verdict, status), None, "{name}");
    }
}

#[test]
fn replay_keeps_a_staffed_pass_open_through_an_arrival_and_release() {
    let mut journal = Journal::new();
    journal.fold(&won(DESIGN, "design"));
    journal.fold(&won_by(DESIGN, "design", 2));
    journal.fold(&arrived(1));
    journal.fold_after(&freed(DESIGN), Seq::new(3));
    assert_eq!(journal.facts().horizon, None);
    assert_eq!(journal.facts().end, None);

    journal.fold(&any(ClaimCarried {
        task: design(),
        lane: lane(2),
        occupant: lane(5),
        ancestor: lane(4),
        epoch: lane(6),
        source: crate::body::SourceBoundary::Proven { heads: Vec::new() },
    }));
    assert_eq!(journal.facts().horizon, None);
    journal.fold(&any(ClaimLapsed {
        task: design(),
        occupant: lane(5),
        expiry: instant(),
        parked: None,
        capture_failure: None,
        capture_source: None,
    }));
    assert_eq!(journal.facts().horizon, Seq::new(6));
    assert_eq!(journal.facts().end, Some(DesignPassEnd::Abandoned));
    assert_eq!(journal.facts().pass, None);
}

#[test]
fn abandonment_moves_the_horizon_and_settlement_drops_the_fold() {
    let mut journal = Journal::new();
    steeping(&mut journal, 3);
    journal.fold(&won(DESIGN, "design")).fold(&freed(DESIGN));
    let facts = journal.facts();
    assert_eq!(facts.end, Some(DesignPassEnd::Abandoned));
    assert_eq!(facts.horizon, Seq::new(5));
    assert_eq!(
        journal.cycle(false),
        DesignCycle::ReadyForPass,
        "an abandoned pass leaves its charges steeping the Design"
    );
    journal.fold(&won(DESIGN, "design"));
    journal.fold(&any(ClaimLapsed {
        task: design(),
        occupant: lane(3),
        expiry: instant(),
        parked: None,
        capture_failure: None,
        capture_source: None,
    }));
    assert_eq!(journal.facts().end, Some(DesignPassEnd::Abandoned));

    journal.fold(&any(TaskConcluded {
        task: design(),
        conclusion: DesignConclusion::Done { note: None },
    }));
    assert_eq!(journal.facts(), DesignCycleFacts::default());
    assert!(journal.cycles.designs.is_empty());
}

#[test]
fn a_retired_offer_and_later_abandonment_do_not_erase_a_validated_pass() {
    let mut journal = Journal::new();
    journal.fold(&won(DESIGN, "design")).submit();
    let pass = journal.facts().pass.unwrap();
    journal
        .cycles
        .retire_proposal(&design(), pass, Seq::new(journal.next).unwrap());
    journal.next += 1;
    journal.fold(&won(DESIGN, "design")).fold(&freed(DESIGN));
    let facts = journal.facts();
    assert_eq!(facts.end, Some(DesignPassEnd::Abandoned));
    assert!(facts.pass.is_none() && facts.decision.is_none());
    assert!(facts.has_completed_pass());
}

/// An intake claim, released directly or after the phase advance into
/// design, ends no pass: the first pass still waits on maturity measured from
/// creation. A claim carried into design does open one.
#[test]
fn only_a_claim_won_in_the_design_phase_ends_a_pass() {
    for intake in ["plan", "review"] {
        for advanced_first in [false, true] {
            let mut journal = Journal::new();
            steeping(&mut journal, 2);
            journal.fold(&won(DESIGN, intake));
            if advanced_first {
                journal.fold(&done(DESIGN, TaskCompletionStatus::Pending));
            }
            journal.fold(&freed(DESIGN));
            let facts = journal.facts();
            assert_eq!(
                (facts.horizon, facts.end, journal.cycle(false)),
                (None, None, DesignCycle::GatheringInput),
                "{intake} claim released, advanced first: {advanced_first}"
            );
            journal.fold(&charged(1, -2));
            assert_eq!(
                journal.cycle(false),
                DesignCycle::ReadyForPass,
                "charges before the intake claim still count toward the first pass"
            );
        }
    }

    let mut carried = Journal::new();
    carried
        .fold(&won(DESIGN, "plan"))
        .fold(&done(DESIGN, TaskCompletionStatus::Pending))
        .fold(&won(DESIGN, "design"))
        .fold(&freed(DESIGN));
    assert_eq!(carried.facts().end, Some(DesignPassEnd::Abandoned));
    assert_eq!(carried.facts().horizon, Seq::new(4));
}

#[test]
fn plan_constructed_work_settles_into_its_controlling_design() {
    let mut journal = Journal::new();
    journal.passed(DecisionOutcome::Concluded { note: None });
    journal.fold(&any(OutputControlled {
        output: task(OUTPUT),
        preparation: TaskPreparation {
            filing_required: false,
            parent: task(OTHER),
            controller: design(),
            construction: task(OUTPUT),
        },
    }));
    journal.fold(&any(TaskClosed {
        task: task(OUTPUT),
        validation: "done elsewhere".to_owned(),
        phase: "todo".parse().expect("phase"),
        claimed: None,
    }));
    assert_eq!(journal.facts().settled, Seq::new(7));
}
