//! A Design pass ends when its final participant records `task done`; the
//! operator then decides it from the controlled work, and any edit after
//! the decision's witnessed read refuses it as stale.

use super::contribution::{contribute, contributed, contribution_body};
use super::*;

use wire::rooms::{RoomContributionKind, StatementItem};

/// The refusal a pass earns while `questions` of its Design stay uncovered.
fn assert_uncovered(outcome: &Outcome<CommandAnswer>, questions: &str, item: &str) {
    let Outcome::Refusal(refusal) = outcome else {
        panic!("an uncovered question refuses the pass: {outcome:?}");
    };
    assert_eq!(refusal.reason(), "preparation::questions-uncovered");
    assert_eq!(
        refusal
            .diagnostic()
            .and_then(|diagnostic| diagnostic.observed()),
        Some(questions)
    );
    assert!(
        refusal.explanation().contains(item),
        "the refusal names the uncovered question: {}",
        refusal.explanation()
    );
}

fn assert_refused(outcome: &Outcome<CommandAnswer>, reason: &str) {
    assert!(
        matches!(outcome, Outcome::Refusal(refusal) if refusal.reason() == reason),
        "{reason}: {outcome:?}"
    );
}

/// A pass refuses to end while any current question lacks an item-specific
/// nonzero charge, moving neither claim nor flow. A charge of either sign
/// covers its question, and coverage follows the current statement.
#[test]
fn a_pass_ends_only_once_every_current_question_is_covered() {
    let (root, bus, epoch, seats) = fixture("preparation-question-coverage", 1);
    let lane = Actor::Lane(seats[0].lane);
    let design = add_controller(
        &bus,
        epoch,
        "Covered Design",
        wire::TaskIntent::Design,
        None,
    );
    wake_design(&bus, epoch, &design);
    add_plan_output(&bus, epoch, &design, "Covered output");
    capture_for(&bus, epoch, &seats[0], &design);
    let first = at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &design)
        .statement
        .body
        .term[0]
        .clone();

    let held = board(&bus, epoch, lane.clone());
    let uncovered = complete_share(&bus, epoch, &seats[0], &design);
    assert_uncovered(&uncovered, StatementItem::of(&first).handle(&[]), &first);
    let after = board(&bus, epoch, lane.clone());
    let (before, unmoved) = (at(&held, &design), at(&after, &design));
    assert_eq!(unmoved.claims, before.claims, "the claim stays active");
    assert_eq!(unmoved.workflow, before.workflow, "the flow stays put");
    assert!(unmoved.design_cycle.pass.is_none(), "no pass ends");

    // A negative charge covers its question: coverage is not agreement.
    contributed(contribute(
        &bus,
        epoch,
        root.as_ref(),
        lane.clone(),
        contribution_body(
            &design,
            RoomContributionKind::charge(-1),
            "Not needed.",
            Vec::new(),
        ),
    ));
    let added = "Who owns the follow-up?";
    assert_committed(super::super::edit::correct(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &TaskEdit {
            term: Some(vec![first, added.to_owned()]),
            ..only(&design)
        },
    ));
    refresh_held(&bus, epoch, &lane, &seats[0], &design);
    let partial = complete_share(&bus, epoch, &seats[0], &design);
    assert_uncovered(&partial, StatementItem::of(added).handle(&[]), added);

    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    let ended = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let ended = at(&ended, &design);
    assert!(ended.design_cycle.pass.is_some(), "the covered pass ends");
    assert!(
        ended.workflow.body.status.is_pending(),
        "the Design stays open"
    );
    assert!(ended.claims.iter().all(|claim| !claim.is_active()));
    clean(&root, bus);
}

/// `actor`'s nonzero `charge` on the fixture Design's one question.
fn charge(
    bus: &Bus,
    epoch: CanonicalUuid,
    root: &FixtureRoot,
    actor: Actor,
    design: &TaskHandle,
    charge: i8,
) {
    contributed(contribute(
        bus,
        epoch,
        root.as_ref(),
        actor,
        contribution_body(
            design,
            RoomContributionKind::charge(charge),
            "Investigated before ending the pass.",
            Vec::new(),
        ),
    ));
}

/// Withdraw an offered output, as `spice task delete` does.
fn withdraw(bus: &Bus, epoch: CanonicalUuid, output: &TaskHandle) {
    let visible = board(bus, epoch, Actor::TEST_PRINCIPAL);
    assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskDelete,
        transition_witnesses(at(&visible, output)),
        &TaskDelete {
            task: output.clone(),
            reason: "The pass's term nets refuse it.".to_owned(),
            force_claimed: false,
        },
    ));
}

/// The refusal names its regime's deciding net and each output it refuses.
fn assert_regime_refused(
    outcome: &Outcome<CommandAnswer>,
    reason: &str,
    net: &str,
    outputs: &[&TaskHandle],
) {
    let Outcome::Refusal(refusal) = outcome else {
        panic!("{reason}: {outcome:?}");
    };
    assert_eq!(refusal.reason(), reason);
    assert!(refusal.explanation().contains(net), "{refusal:?}");
    let observed = refusal
        .diagnostic()
        .and_then(|diagnostic| diagnostic.observed())
        .unwrap_or_default();
    for output in outputs {
        let born = output.born().expect("output stamp").to_string();
        assert!(observed.contains(&born), "{observed} names {born}");
    }
}

/// When every term nets positive the lanes' charges say work should exist,
/// but that is pressure, not a gate: an empty pass refuses until the
/// finishing lane posts what delivered the purpose, naming each remedy,
/// while an offered output ends the pass without a post.
#[test]
fn a_positive_pass_ends_with_an_offered_output_or_a_stated_purpose() {
    let (root, bus, epoch, seats) = fixture("preparation-positive-pass", 1);
    let lane = Actor::Lane(seats[0].lane);
    let design = add_controller(
        &bus,
        epoch,
        "Positive Design",
        wire::TaskIntent::Design,
        None,
    );
    wake_design(&bus, epoch, &design);
    capture_for(&bus, epoch, &seats[0], &design);
    charge(&bus, epoch, &root, lane.clone(), &design, 1);

    let held = board(&bus, epoch, lane.clone());
    let empty = complete_share(&bus, epoch, &seats[0], &design);
    assert_regime_refused(&empty, "preparation::pass-empty", "1+/0- net +1", &[]);
    let Outcome::Refusal(refusal) = &empty else {
        unreachable!("asserted refused");
    };
    for remedy in ["spice task add", "spice room post", "spice room contribute"] {
        assert!(refusal.explanation().contains(remedy), "{refusal:?}");
    }
    let after = board(&bus, epoch, lane.clone());
    let (before, unmoved) = (at(&held, &design), at(&after, &design));
    assert_eq!(unmoved.claims, before.claims, "the claim stays active");
    assert!(unmoved.design_cycle.pass.is_none(), "no pass ends");

    let earlier = "Earlier lane post.";
    let stated = "Purpose delivered: the research findings answer every term.";
    post_observation(&bus, epoch, lane.clone(), &design, earlier);
    post_observation(&bus, epoch, lane.clone(), &design, stated);
    post_observation(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &design,
        "The operator's newer note.",
    );
    assert_committed(complete_share(&bus, epoch, &seats[0], &design));
    let ended = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(
        at(&ended, &design).design_cycle.pass.is_some(),
        "the stated pass ends"
    );
    let Outcome::Reply(Reply {
        body: CommandAnswer::TaskDetail(detail),
        ..
    }) = issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskDetail,
        Vec::new(),
        &wire::intent::TaskDetail {
            task: design.born().expect("design stamp"),
        },
    )
    else {
        panic!("the Design's detail reads");
    };
    let word = detail
        .pass
        .expect("the pending pass carries its final word");
    assert_eq!(word.finish.author, lane, "the finishing lane spoke last");
    assert_eq!(
        word.latest.as_ref().map(|post| post.text.as_str()),
        Some(stated),
        "only the finishing lane's latest post since the pass opened is inline"
    );

    let offering = add_controller(
        &bus,
        epoch,
        "Offering Design",
        wire::TaskIntent::Design,
        None,
    );
    wake_design(&bus, epoch, &offering);
    capture_for(&bus, epoch, &seats[0], &offering);
    charge(&bus, epoch, &root, lane, &offering, 1);
    add_output(&bus, epoch, &offering, "Positive output");
    assert_committed(complete_share(&bus, epoch, &seats[0], &offering));
    clean(&root, bus);
}

/// When every term nets negative no work should exist: the pass refuses while
/// any output is offered, then still needs the finishing lane's own post that
/// the premise failed; another actor's post does not stand in for it.
#[test]
fn a_negative_pass_withdraws_its_outputs_and_posts_the_failed_premise() {
    let (root, bus, epoch, seats) = fixture("preparation-negative-pass", 1);
    let lane = Actor::Lane(seats[0].lane);
    let design = add_controller(
        &bus,
        epoch,
        "Negative Design",
        wire::TaskIntent::Design,
        None,
    );
    wake_design(&bus, epoch, &design);
    capture_for(&bus, epoch, &seats[0], &design);
    charge(&bus, epoch, &root, lane.clone(), &design, -1);
    let plan = add_plan_output(&bus, epoch, &design, "Negative plan");

    let offered = complete_share(&bus, epoch, &seats[0], &design);
    assert_regime_refused(
        &offered,
        "preparation::pass-negative-offered",
        "0+/1- net -1",
        &[&plan],
    );

    withdraw(&bus, epoch, &plan);
    post_observation(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &design,
        "The operator's note.",
    );
    let unstated = complete_share(&bus, epoch, &seats[0], &design);
    assert_regime_refused(&unstated, "preparation::pass-empty", "0+/1- net -1", &[]);

    post_observation(
        &bus,
        epoch,
        lane,
        &design,
        "Premise failed: the need is already met elsewhere.",
    );
    assert_committed(complete_share(&bus, epoch, &seats[0], &design));
    let ended = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(
        at(&ended, &design).design_cycle.pass.is_some(),
        "the stated pass ends"
    );
    clean(&root, bus);
}

/// While a term nets zero the evidence is unsettled: an empty pass keeps the
/// room-post rule, and every offered output must be a Plan or a Design.
#[test]
fn a_contested_pass_offers_only_plans_or_designs() {
    let (root, bus, epoch, seats) = fixture("preparation-contested-pass", 2);
    let lane = Actor::Lane(seats[0].lane);
    let design = add_controller(
        &bus,
        epoch,
        "Contested Design",
        wire::TaskIntent::Design,
        None,
    );
    wake_design(&bus, epoch, &design);
    capture_for(&bus, epoch, &seats[0], &design);
    charge(&bus, epoch, &root, lane, &design, 1);
    charge(&bus, epoch, &root, Actor::Lane(seats[1].lane), &design, -1);

    let empty = complete_share(&bus, epoch, &seats[0], &design);
    assert_regime_refused(&empty, "preparation::pass-empty", "1+/1- net +0", &[]);

    let work = add_output(&bus, epoch, &design, "Contested work");
    add_plan_output(&bus, epoch, &design, "Contested plan");
    let ordinary = complete_share(&bus, epoch, &seats[0], &design);
    assert_regime_refused(
        &ordinary,
        "preparation::pass-contested-work",
        "1+/1- net +0",
        &[&work],
    );

    withdraw(&bus, epoch, &work);
    assert_committed(complete_share(&bus, epoch, &seats[0], &design));
    let ended = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let ended = at(&ended, &design);
    assert!(ended.design_cycle.pass.is_some(), "the staged pass ends");
    clean(&root, bus);
}

/// Each participant's `task done` records its share; only the final arrival
/// completes the round, which leaves the Design awaiting the operator. No
/// decision lands before the pass ends.
#[test]
fn a_shared_pass_ends_when_its_final_participant_records_done() {
    let (root, bus, epoch, seats) = fixture("preparation-shared-pass", 3);
    let design = add_controller(&bus, epoch, "Shared Design", wire::TaskIntent::Design, None);
    wake_design(&bus, epoch, &design);
    add_plan_output(&bus, epoch, &design, "Shared output");
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskTarget,
        vec![workflow_witness(at(&current, &design))],
        &serde_json::json!({ "task": design, "phase": "design", "target": 2 }),
    ));
    capture_for(&bus, epoch, &seats[0], &design);
    capture_for(&bus, epoch, &seats[1], &design);

    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    let waiting = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&waiting, &design).completion.body.arrivals.len(), 1);
    assert!(at(&waiting, &design).design_cycle.pass.is_none());
    assert_refused(
        &decide(
            &bus,
            epoch,
            &design,
            1,
            DecisionOutcome::Returned {
                reason: "too early".to_owned(),
            },
        ),
        "preparation::pass-open",
    );

    charge(&bus, epoch, &root, Actor::Lane(seats[1].lane), &design, 1);
    charge(&bus, epoch, &root, Actor::Lane(seats[2].lane), &design, -1);
    assert_committed(complete_share(&bus, epoch, &seats[1], &design));
    let ended = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let born = design.born().expect("design stamp");
    assert_eq!(
        ended.design_cycles.get(&born),
        Some(&wire::rooms::DesignCycle::AwaitingDecision)
    );
    let ended = at(&ended, &design);
    assert!(ended.design_cycle.pass.is_some());
    assert!(ended.completion.body.arrivals.is_empty());
    assert!(ended.claims.iter().all(|claim| !claim.is_active()));
    let facts = bus
        .transact(|journal| {
            bus::JournalTransaction::settled(journal.fact_snapshot().expect("journal snapshot"))
        })
        .expect("round facts read");
    let completed = facts
        .facts()
        .iter()
        .rev()
        .find(|fact| fact.fact.kind() == wire::FactKind::TaskRoundCompleted)
        .expect("the final arrival completes the shared round");
    assert_eq!(
        completed.fact.body()["participants"]
            .as_array()
            .expect("round participants")
            .len(),
        2
    );

    assert_committed(decide(
        &bus,
        epoch,
        &design,
        1,
        DecisionOutcome::Returned {
            reason: "investigate the retry contract".to_owned(),
        },
    ));
    let returned = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(
        at(&returned, &design).design_cycle.pass.is_none(),
        "the decision settles the pass"
    );
    assert_eq!(
        returned.design_cycles.get(&born),
        Some(&wire::rooms::DesignCycle::ReadyForPass),
        "opposing charges recorded during the pass still steep the returned Design"
    );
    assert!(
        matches!(
            next_board(&bus, epoch, Actor::Lane(seats[2].lane)).next,
            Some(NextWorkState::Candidate { task }) if task.statement.body.born == born
        ),
        "allocation offers the returned Design's next pass"
    );
    let row = at(&returned, &design);
    let research = row.design_research().expect("Design research");
    let question = &row.statement.body.term[0];
    assert!(research.contains("Contested questions:") && research.contains(question));
    clean(&root, bus);
}

/// A submitted revision cannot be accepted after an edit even if the
/// operator reads it again. Return reopens research and admits fresh pins.
#[test]
fn a_decision_refuses_once_its_witnessed_heads_move() {
    let (root, bus, epoch, seats) = fixture("preparation-stale-decision", 1);
    let design = add_controller(&bus, epoch, "Pinned Design", wire::TaskIntent::Design, None);
    wake_design(&bus, epoch, &design);
    let output = add_plan_output(&bus, epoch, &design, "Pinned output");
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    let accept = || DecisionOutcome::Resolved {
        outputs: vec![OutputDecision {
            output: output.born().expect("output stamp"),
            verdict: OutputVerdict::Accepted,
            comment: None,
        }],
        comment: None,
    };

    let read = read_pass(&bus, epoch, &design);
    assert_committed(super::super::edit::correct(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &TaskEdit {
            flow: Some("plan,todo,review".to_owned()),
            ..only(&output)
        },
    ));
    assert_refused(
        &decide_read(&bus, epoch, &design, 1, read, accept()),
        "preparation::output-revised",
    );

    let read = read_pass(&bus, epoch, &design);
    assert_refused(
        &decide_read(&bus, epoch, &design, 1, read.clone(), accept()),
        "preparation::output-revised",
    );
    contributed(contribute(
        &bus,
        epoch,
        root.as_ref(),
        Actor::Lane(seats[0].lane),
        contribution_body(
            &design,
            RoomContributionKind::charge(1),
            "Late.",
            Vec::new(),
        ),
    ));
    assert_refused(
        &decide_read(&bus, epoch, &design, 1, read, accept()),
        "preparation::room-moved",
    );

    let read = read_pass(&bus, epoch, &design);
    assert_committed(super::super::edit::correct(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &TaskEdit {
            description: Some("the question, restated".to_owned()),
            ..only(&design)
        },
    ));
    assert_refused(
        &decide_read(&bus, epoch, &design, 1, read, accept()),
        "preparation::statement-moved",
    );

    assert_committed(decide(
        &bus,
        epoch,
        &design,
        1,
        DecisionOutcome::Returned {
            reason: "Research the revised scope before selection".to_owned(),
        },
    ));
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&output], 2));
    let decided = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&decided, &output).workflow.body.phase, wire::Phase::Plan);
    assert_eq!(
        at(&decided, &output).workflow.body.flow[2],
        wire::Phase::Todo
    );
    clean(&root, bus);
}

#[test]
fn filing_after_submit_does_not_admit_the_saved_candidate_until_the_next_pass() {
    let (root, bus, epoch, seats) = fixture("preparation-parked-candidate", 2);
    let design = add_controller(&bus, epoch, "Parent Design", wire::TaskIntent::Design, None);
    wake_design(&bus, epoch, &design);
    let offered = add_plan_output(&bus, epoch, &design, "Filed Plan");
    let title = "Parked Plan";
    let born = stamp(title);
    let view = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let parent = at(&view, &design);
    let CommandAnswer::Task(saved) = assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskAdd,
        vec![
            Witness::Absence { task: born.clone() },
            statement_witness(parent),
            workflow_witness(parent),
        ],
        &TaskAdd {
            preparation: Some(design.clone()),
            intent: Some(wire::TaskIntent::Plan),
            draft: true,
            topic: Some("/board/test".parse().unwrap()),
            term: vec!["This Plan is independently useful.".to_owned()],
            ..adding(title, "Keep the alternative available for future research.")
        },
    )) else {
        panic!("creation returns the Draft")
    };
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    let first = read_pass(&bus, epoch, &design);
    assert_eq!(first.1.outputs[0].task, offered.born().unwrap());
    assert_eq!(first.1.outputs.len(), 1);
    assert_refused(
        &super::super::draft_filing::file_as(&bus, epoch, &saved.task, Actor::Lane(seats[1].lane)),
        "task::file-authority",
    );
    assert_committed(super::super::draft_filing::file(&bus, epoch, &saved.task));
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let filed = at(&current, &saved.task);
    assert_eq!(filed.workflow.body.phase, wire::Phase::Draft);
    let expected = output_revision(filed);
    assert_eq!(allocated(&bus, epoch, &Actor::Lane(seats[1].lane)), None);
    assert_eq!(read_pass(&bus, epoch, &design), first);
    assert_committed(decide(
        &bus,
        epoch,
        &design,
        1,
        DecisionOutcome::Returned {
            reason: "Compare the newly filed alternative.".to_owned(),
        },
    ));
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert!(
        read_pass(&bus, epoch, &design)
            .1
            .outputs
            .contains(&expected)
    );
    clean(&root, bus);
}
