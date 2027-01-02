//! Which direct candidates supply acceptance to a Design without questions.

use std::collections::BTreeSet;

use wire::rooms::{DesignCycle::*, DesignPassEnd};

use super::super::{
    completion_target::set_target, draft_filing::file_as, room::design_standing::win_named,
};
use super::conclude::{conclude, done_conclusion};
use super::*;

fn open_unframed_design(bus: &Bus, epoch: CanonicalUuid, name: &str) -> TaskHandle {
    let born = stamp(name);
    let design = TaskHandle::for_topic(
        &"/board/test".parse::<wire::Topic>().expect("fixture topic"),
        &born,
    );
    assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskAdd,
        vec![Witness::Absence { task: born }],
        &TaskAdd {
            intent: Some(wire::TaskIntent::Design),
            draft: true,
            topic: Some("/board/test".parse().expect("fixture topic")),
            origin: Some(fixture_origin()),
            flow: Some("design".to_owned()),
            ..adding(name.to_owned(), "This work keeps the fixture honest.")
        },
    ));
    assert_committed(super::super::draft_filing::file(bus, epoch, &design));
    assert_eq!(
        at(&board(bus, epoch, Actor::TEST_PRINCIPAL), &design)
            .workflow
            .body
            .phase,
        wire::Phase::Design,
    );
    design
}

fn refused(outcome: Outcome<CommandAnswer>, reason: &str) {
    assert!(
        matches!(&outcome, Outcome::Refusal(refusal) if refusal.reason() == reason),
        "{outcome:?}"
    );
}

/// Refusing to submit leaves the open preparation under its holder.
fn assert_retains_preparation(bus: &Bus, epoch: CanonicalUuid, seat: &Seat, design: &TaskHandle) {
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&view, design);
    assert_eq!(heads.workflow.body.phase, wire::Phase::Design);
    assert!(heads.design_cycle.pass.is_none());
    assert!(
        heads
            .latest_claim()
            .map(|held| &held.claim)
            .is_some_and(|claim| {
                claim.body.disposition == ClaimDisposition::Active
                    && claim.body.actor == Actor::Lane(seat.lane)
            })
    );
}

#[test]
fn a_dependency_cannot_supply_a_designs_acceptance_in_either_direction() {
    for reverse in [false, true] {
        let (root, bus, epoch, seats) = fixture("design-dependency-acceptance", 1);
        let other = add_task_with_term(
            &bus,
            epoch,
            "LINKED-other",
            "Accepted work",
            "/board/test",
            Some("todo"),
            &["the independent behavior is verified"],
        );
        let design = open_unframed_design(&bus, epoch, "Unspecified Design");
        capture_for(&bus, epoch, &seats[0], &design);
        if reverse {
            connect_child(&bus, epoch, &other, &design);
        } else {
            connect_child(&bus, epoch, &design, &other);
        }
        refused(
            complete_share(&bus, epoch, &seats[0], &design),
            "task::term-missing",
        );
        assert_retains_preparation(&bus, epoch, &seats[0], &design);
        clean(&root, bus);
    }
}

fn save_candidate(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    design: &TaskHandle,
    intent: wire::TaskIntent,
) -> TaskHandle {
    authorize_lane_creation(bus, epoch, seat);
    let lane = Actor::Lane(seat.lane);
    let view = board(bus, epoch, lane.clone());
    let parent = at(&view, design);
    let title = "Prepare the selected route";
    let born = stamp(title);
    let CommandAnswer::Task(saved) = assert_committed(issue(
        bus,
        epoch,
        lane,
        CommandKind::TaskAdd,
        vec![
            Witness::Absence { task: born },
            statement_witness(parent),
            workflow_witness(parent),
        ],
        &TaskAdd {
            preparation: Some(design.clone()),
            intent: Some(intent),
            draft: true,
            topic: Some("/board/test".parse().unwrap()),
            term: vec!["The proposed route preserves the original evidence.".to_owned()],
            ..adding(title, "Prepare a durable route for this Design.")
        },
    )) else {
        panic!("creation returns the controlled Draft");
    };
    saved.task
}

fn cycle(view: &BoardAnswer, design: &TaskHandle) -> wire::rooms::DesignCycle {
    view.design_cycles[&design.born().unwrap()]
}

#[test]
fn a_filed_plan_or_nested_design_supports_a_pass_but_filing_never_releases_it() {
    for intent in [wire::TaskIntent::Plan, wire::TaskIntent::Design] {
        let (root, bus, epoch, seats) = fixture("design-filed-acceptance", 1);
        let seat = &seats[0];
        let lane = Actor::Lane(seat.lane);
        let design = open_unframed_design(&bus, epoch, "Prepare before submitting");
        capture_for(&bus, epoch, seat, &design);
        let child = save_candidate(&bus, epoch, seat, &design, intent);
        let subtree = (intent == wire::TaskIntent::Plan)
            .then(|| add_output(&bus, epoch, &child, "Prepare the implementation"));
        let saved = board(&bus, epoch, lane.clone());
        assert_eq!(cycle(&saved, &design), GatheringInput);
        post_observation(
            &bus,
            epoch,
            Actor::Lane(seat.lane),
            &design,
            "The discussion alone is not an initial candidate.",
        );
        refused(
            complete_share(&bus, epoch, seat, &design),
            "task::term-missing",
        );

        assert_committed(file_as(&bus, epoch, &child, lane.clone()));
        let filed = board(&bus, epoch, lane);
        let evidence = at(&filed, &child);
        assert_eq!(cycle(&filed, &design), ReadyForPass);
        let row = at(&filed, &design);
        assert_eq!(row.design_acceptance_child.as_ref(), Some(&child));
        assert!(!row.design_cycle.steeped);
        assert!(evidence.workflow.body.is_draft());

        assert_committed(complete_share(&bus, epoch, seat, &design));
        let ended = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert_eq!(cycle(&ended, &design), AwaitingDecision);
        assert!(at(&ended, &child).workflow.body.is_draft());
        let proposal = at(&ended, &design).design_proposal.as_ref().unwrap();
        assert_eq!(proposal.outputs, [output_revision(evidence)]);

        assert_committed(select_outputs(&bus, epoch, &design, &[&child], 1));
        let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert_eq!(cycle(&released, &design), WaitingOnSelectedWork);
        assert!(at(&released, &child).workflow.body.is_activated());
        if let Some(subtree) = subtree {
            assert!(at(&released, &subtree).workflow.body.is_draft());
            assert!(
                at(&released, &child)
                    .workflow
                    .body
                    .flow
                    .contains(&wire::Phase::Review)
            );
            close_selected_plan(&bus, epoch, at(&released, &child));
            let ready = board(&bus, epoch, Actor::TEST_PRINCIPAL);
            assert_eq!(cycle(&ready, &design), ReadyForPass);
            assert!(matches!(
                next_board(&bus, epoch, Actor::Lane(seat.lane)).next,
                Some(NextWorkState::Candidate { task })
                    if task.statement.body.born == design.born().unwrap()
            ));
            let claimed = capture_for(&bus, epoch, seat, &design).statement.unwrap();
            let prior = TaskHandle::for_topic(None, &child.born().unwrap());
            let guidance = claimed.design_research.unwrap();
            assert!(guidance.starts_with("Design offer: none;"), "{guidance}");
            assert!(
                guidance.contains(&format!("last settled: {prior}")),
                "{guidance}"
            );
            super::super::refresh::free_active(&bus, epoch, &Actor::Lane(seat.lane), seat, &design);
            assert_eq!(
                cycle(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &design),
                ReadyForPass
            );
        }
        clean(&root, bus);
    }
}

#[test]
fn a_design_claim_previews_the_current_offer_without_submitting_it() {
    let (root, bus, epoch, seats) = fixture("design-offer-preview", 1);
    let seat = &seats[0];
    let lane = Actor::Lane(seat.lane);
    let design = add_controller(
        &bus,
        epoch,
        "Preview the available options",
        wire::TaskIntent::Design,
        None,
    );
    let claim = capture_for(&bus, epoch, seat, &design).statement.unwrap();
    let guidance = claim.design_research.unwrap();
    assert!(guidance.starts_with("Design offer: none.") && guidance.contains(QUESTION));

    let filed = [
        "Use the journal cover",
        "Use the resident cover",
        "Use the release cover",
    ]
    .map(|title| add_plan_output(&bus, epoch, &design, title));
    let saved = save_candidate(&bus, epoch, seat, &design, wire::TaskIntent::Plan);
    let child_task = add_output(&bus, epoch, &filed[0], "Implement the journal cover");
    let repair = add_plan_output(&bus, epoch, &design, "Incomplete proposal");
    revise_terms(&bus, epoch, &repair, &[]);
    let before = board(&bus, epoch, lane.clone());
    let current_handle = |task: &TaskHandle| at(&before, task).statement.body.handle.as_str();
    free_active(&bus, epoch, &lane, seat, &design);

    let claim = capture_for(&bus, epoch, seat, &design).statement.unwrap();
    let guidance = claim.design_research.unwrap();
    let preview = guidance.lines().next().unwrap();
    let (eligible, others) = preview.split_once("; saved: ").unwrap();
    assert!(
        eligible.starts_with("Design offer blocked; eligible: "),
        "{preview}"
    );
    assert!(eligible.contains("+1 more"), "{preview}");
    let (saved_drafts, blocked) = others.split_once("; needs repair: ").unwrap();
    assert!(
        saved_drafts.contains(current_handle(&saved)) && blocked.contains(current_handle(&repair)),
        "{preview}"
    );
    assert!(
        filed
            .iter()
            .filter(|draft| eligible.contains(current_handle(draft)))
            .count()
            == 2,
        "{preview}"
    );
    for excluded in [&saved, &repair, &child_task] {
        assert!(!eligible.contains(current_handle(excluded)), "{preview}");
    }
    assert_eq!(
        held_research(&bus, epoch, &lane, &design),
        guidance.as_ref()
    );
    cover_questions(&bus, epoch, seat, &design);
    refused(
        complete_share(&bus, epoch, seat, &design),
        "preparation::candidate-incomplete",
    );

    revise_terms(
        &bus,
        epoch,
        &repair,
        &["The revised output has a testable acceptance."],
    );
    assert_committed(complete_share(&bus, epoch, seat, &design));
    let submitted = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let proposal = at(&submitted, &design).design_proposal.as_ref().unwrap();
    let offered = proposal
        .outputs
        .iter()
        .map(|output| output.task.clone())
        .collect::<BTreeSet<_>>();
    let expected = filed
        .iter()
        .chain([&repair])
        .map(|handle| handle.born().unwrap())
        .collect();
    assert_eq!(offered, expected);
    clean(&root, bus);
}

#[test]
fn a_completed_termless_pass_allows_delivery_after_selected_work_settles() {
    for route in ["empty pass", "recaptured pass", "direct finish"] {
        let (root, bus, epoch, seats) = fixture("design-delivered-without-new-output", 2);
        let [first, last] = &seats[..] else {
            panic!("two participants")
        };
        let actor = Actor::Lane(last.lane);
        let design = open_unframed_design(&bus, epoch, "Complete the selected remedy");
        capture_for(&bus, epoch, first, &design);
        let plan = save_candidate(&bus, epoch, first, &design, wire::TaskIntent::Plan);
        add_output(&bus, epoch, &plan, "Deliver the selected remedy");
        assert_committed(file_as(&bus, epoch, &plan, Actor::Lane(first.lane)));
        assert_committed(complete_share(&bus, epoch, first, &design));
        assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));

        let selected = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert_eq!(cycle(&selected, &design), WaitingOnSelectedWork);
        refused(
            win_named(&bus, epoch, first, &design, "capture"),
            "claim::design-held",
        );
        close_selected_plan(&bus, epoch, at(&selected, &plan));
        assert_committed(set_target(
            &bus,
            epoch,
            &Actor::TEST_PRINCIPAL,
            &design,
            ("design", 2),
        ));

        capture_for(&bus, epoch, first, &design);
        let (kind, expected, body) = crate::board_command::direct_join_request(
            &board(&bus, epoch, actor.clone()),
            design.clone(),
        )
        .unwrap();
        assert_committed(issue(&bus, epoch, actor.clone(), kind, expected, &body));
        let first_note = "My share of the remedy is delivered.";
        assert_committed(complete_share_with_validation(
            &bus, epoch, first, &design, first_note,
        ));
        refused(
            conclude(
                &bus,
                epoch,
                Actor::TEST_PRINCIPAL,
                &design,
                done_conclusion(),
            ),
            "task::conclude-claimed",
        );
        if route != "empty pass" {
            free_active(&bus, epoch, &actor, last, &design);
            let after_release = board(&bus, epoch, Actor::TEST_PRINCIPAL);
            let row = at(&after_release, &design);
            assert_eq!(row.design_cycle.end, Some(DesignPassEnd::Abandoned));
            assert!(
                row.design_proposal.is_none(),
                "release does not submit a proposal"
            );
            if route == "recaptured pass" {
                capture_for(&bus, epoch, last, &design);
            }
        }
        if route != "direct finish" {
            let last_note = format!("{plan} delivered the remedy. No further work is needed.");
            let room = room_head(&bus, &design);
            assert_committed(complete_share_with_validation(
                &bus, epoch, last, &design, &last_note,
            ));
            assert_eq!(room_head(&bus, &design), room);
            let submitted = board(&bus, epoch, Actor::TEST_PRINCIPAL);
            assert_eq!(cycle(&submitted, &design), AwaitingDecision);
            assert!(
                at(&submitted, &design)
                    .design_proposal
                    .as_ref()
                    .unwrap()
                    .outputs
                    .is_empty()
            );
            assert_empty_proposal_validation(&bus, epoch, &design, &last_note, first_note);
            assert_committed(decide(
                &bus,
                epoch,
                &design,
                2,
                DecisionOutcome::finish(done_conclusion()),
            ));
        } else {
            assert_committed(conclude(
                &bus,
                epoch,
                Actor::TEST_PRINCIPAL,
                &design,
                done_conclusion(),
            ));
        }
        let completed = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(
            at(&completed, &design).workflow.body.concluded_positively(),
            "{route}"
        );
        clean(&root, bus);
    }
}

#[test]
fn allocator_resumes_a_partially_arrived_termless_round_after_replay() {
    let (root, bus, epoch, seats) = fixture("design-resume-final-seat", 3);
    let [first, departing, replacement] = &seats[..] else {
        panic!("three lanes");
    };
    let operator = Actor::TEST_PRINCIPAL;
    let design = open_unframed_design(&bus, epoch, "Finish the selected remedy");
    capture_for(&bus, epoch, first, &design);
    let plan = save_candidate(&bus, epoch, first, &design, wire::TaskIntent::Plan);
    add_output(&bus, epoch, &plan, "Deliver the selected remedy");
    assert_committed(file_as(&bus, epoch, &plan, Actor::Lane(first.lane)));
    assert_committed(complete_share(&bus, epoch, first, &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));
    let selected = board(&bus, epoch, operator.clone());
    close_selected_plan(&bus, epoch, at(&selected, &plan));
    assert_committed(set_target(&bus, epoch, &operator, &design, ("design", 3)));

    capture_for(&bus, epoch, first, &design);
    let actor = Actor::Lane(departing.lane);
    let (kind, expected, body) = crate::board_command::direct_join_request(
        &board(&bus, epoch, actor.clone()),
        design.clone(),
    )
    .unwrap();
    assert_committed(issue(&bus, epoch, actor.clone(), kind, expected, &body));
    assert_committed(complete_share(&bus, epoch, first, &design));
    assert_committed(set_target(&bus, epoch, &operator, &design, ("design", 2)));
    let staffed = board(&bus, epoch, operator.clone());
    let partial = &at(&staffed, &design).completion.body;
    assert_eq!(partial.arrivals.len(), 1);
    assert_eq!(partial.arrivals[0].actor, Actor::Lane(first.lane));
    free_active(&bus, epoch, &actor, departing, &design);

    bus.shutdown().expect("fixture bus stops");
    let journal = journal::Journal::open(root.join("authority.sqlite3")).unwrap();
    let bus = Bus::start(journal).expect("fixture replays the partial round");
    let unheld = board(&bus, epoch, operator.clone());
    let row = at(&unheld, &design);
    assert_eq!(row.design_cycle.end, Some(DesignPassEnd::Abandoned));
    assert!(row.design_proposal.is_none());
    assert_eq!(&row.completion.body, partial);
    let stamp = design.born().unwrap();
    assert!(!matches!(
        next_board(&bus, epoch, Actor::Lane(first.lane)).next,
        Some(NextWorkState::Candidate { task }) if task.statement.body.born == stamp
    ));
    let successor = Actor::Lane(replacement.lane);
    assert!(matches!(
        next_board(&bus, epoch, successor.clone()).next,
        Some(NextWorkState::Candidate { task }) if task.statement.body.born == stamp
    ));
    hold(&bus, epoch, replacement, &successor, &design);
    let held = board(&bus, epoch, operator.clone());
    assert_eq!(&at(&held, &design).completion.body, partial);
    assert_committed(complete_share_with_validation(
        &bus,
        epoch,
        replacement,
        &design,
        "The selected plan delivered the purpose; no new work is needed.",
    ));
    let submitted = board(&bus, epoch, operator);
    let row = at(&submitted, &design);
    assert_eq!(cycle(&submitted, &design), AwaitingDecision);
    assert!(row.design_proposal.as_ref().unwrap().outputs.is_empty());
    assert_eq!(row.completion.body.target(&wire::Phase::Design).get(), 2);
    clean(&root, bus);
}

fn assert_empty_proposal_validation(
    bus: &Bus,
    epoch: CanonicalUuid,
    design: &TaskHandle,
    final_note: &str,
    earlier_note: &str,
) {
    let Outcome::Reply(Reply {
        body: CommandAnswer::Board(answer),
        ..
    }) = issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::BoardRead,
        Vec::new(),
        &BoardRead::Tasks {
            tasks: vec![design.born().unwrap()],
            dependencies: true,
            claims: false,
            history: true,
        },
    )
    else {
        panic!("the reviewer can read the pending proposal");
    };
    let task = at(&answer, design);
    let text = task_show_bounded(
        &answer,
        task,
        &[],
        TaskShowHistory::of(&answer, task, None),
        None,
        TaskShowLocal::default(),
        &TaskShowOptions {
            full: true,
            context: false,
            history: false,
            limit: None,
            max_bytes: None,
            max_text: None,
            after: None,
        },
    )
    .unwrap()
    .text;
    let pass = wire::SequenceCode::new(task.design_cycle.pass.unwrap().get());
    assert!(text.contains(&format!("proposal pass {pass} ")), "{text}");
    assert!(
        text.contains(&format!("finishing validation:\n  {final_note}")),
        "{text}"
    );
    assert!(!text.contains(earlier_note), "{text}");
}

fn revise_terms(bus: &Bus, epoch: CanonicalUuid, task: &TaskHandle, terms: &[&str]) {
    assert_committed(super::super::edit::correct(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &TaskEdit {
            term: Some(terms.iter().map(ToString::to_string).collect()),
            ..only(task)
        },
    ));
}

fn submit(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    design: &TaskHandle,
    expected: Vec<Witness>,
) -> Outcome<CommandAnswer> {
    issue(
        bus,
        epoch,
        Actor::Lane(seat.lane),
        CommandKind::TaskDone,
        expected,
        &TaskDone {
            operation: Some(completion_operation()),
            ..finished(design, "Verified the proposed route.")
        },
    )
}

fn held_research(bus: &Bus, epoch: CanonicalUuid, lane: &Actor, design: &TaskHandle) -> String {
    let snapshot = bus.task_snapshot().expect("task snapshot reads");
    let notices = claim_contracts(&snapshot, &design_children(&snapshot));
    let notice = notices
        .iter()
        .find(|notice| &notice.task == design)
        .and_then(|notice| notice.design_research.as_deref())
        .expect("the acknowledged holder has current research guidance");
    let Some(NextWorkState::Active { task }) = next_board(bus, epoch, lane.clone()).next else {
        panic!("task next retains the held Design");
    };
    assert_eq!(task.design_research.as_deref(), Some(notice));
    notice.to_owned()
}

fn repair_sibling(
    bus: &Bus,
    epoch: CanonicalUuid,
    lane: &Actor,
    design: &TaskHandle,
) -> TaskHandle {
    let sibling = add_plan_output(bus, epoch, design, "Independent proposed route");
    revise_terms(bus, epoch, &sibling, &[]);
    let blocked = board(bus, epoch, lane.clone());
    let handle = &at(&blocked, &sibling).statement.body.handle;
    assert!(held_research(bus, epoch, lane, design).contains(handle.as_str()));

    revise_terms(
        bus,
        epoch,
        &sibling,
        &["The alternate route remains available."],
    );
    let repaired = board(bus, epoch, lane.clone());
    let selected = at(&repaired, design)
        .design_acceptance_child
        .as_ref()
        .unwrap();
    assert!(held_research(bus, epoch, lane, design).contains(selected.as_str()));
    sibling
}

#[test]
fn readiness_and_completion_follow_the_current_child_and_questions() {
    use wire::rooms::DesignCycle::*;
    let (root, bus, epoch, seats) = fixture("design-moved-acceptance", 1);
    let seat = &seats[0];
    let lane = Actor::Lane(seat.lane);
    let design = open_unframed_design(&bus, epoch, "Keep the proposed evidence current");
    capture_for(&bus, epoch, seat, &design);
    let preparing = held_research(&bus, epoch, &lane, &design);
    let generation = at(&board(&bus, epoch, lane.clone()), &design)
        .workflow
        .body
        .generation;
    let child = add_plan_output(&bus, epoch, &design, "Explicit proposed route");
    let read = board(&bus, epoch, lane.clone());
    let mut expected =
        progress_witnesses(&read, at(&read, &design), seat.lane, seat.occupant, false).unwrap();
    let child_row = at(&read, &child);
    let supported = held_research(&bus, epoch, &lane, &design);
    assert_ne!(supported, preparing);
    assert!(supported.contains(child_row.statement.body.handle.as_str()));
    let workflow = workflow_witness(child_row);
    expected.retain(|witness| witness != &workflow);
    refused(
        submit(&bus, epoch, seat, &design, expected.clone()),
        "preparation::witness-missing",
    );
    expected.push(workflow);

    let sibling = repair_sibling(&bus, epoch, &lane, &design);

    revise_terms(&bus, epoch, &child, &[]);
    let blocked = board(&bus, epoch, lane.clone());
    assert_eq!(cycle(&blocked, &design), GatheringInput);
    let blocked_design = at(&blocked, &design);
    let blocked_handle = &at(&blocked, &child).statement.body.handle;
    assert_eq!(
        blocked_design.design_incomplete_candidate.as_ref(),
        Some(blocked_handle)
    );
    let blocked_research = held_research(&bus, epoch, &lane, &design);
    assert!(blocked_research.contains(blocked_handle.as_str()));
    assert_ne!(blocked_research, supported);
    assert_eq!(blocked_design.workflow.body.generation, generation);
    assert!(
        blocked_design
            .design_research()
            .unwrap()
            .contains(blocked_handle.as_str())
    );
    refused(
        complete_share(&bus, epoch, seat, &design),
        "preparation::candidate-incomplete",
    );
    assert_retains_preparation(&bus, epoch, seat, &design);

    revise_terms(
        &bus,
        epoch,
        &child,
        &["The current route keeps the evidence intact."],
    );
    assert_eq!(
        cycle(&board(&bus, epoch, lane.clone()), &design),
        ReadyForPass
    );
    assert!(!matches!(
        submit(&bus, epoch, seat, &design, expected),
        Outcome::Reply(_)
    ));
    assert_retains_preparation(&bus, epoch, seat, &design);

    revise_terms(&bus, epoch, &child, &[]);
    super::pass::withdraw(&bus, epoch, &child);
    let remaining = board(&bus, epoch, lane.clone());
    assert_eq!(cycle(&remaining, &design), ReadyForPass);
    assert_eq!(
        at(&remaining, &design).design_acceptance_child.as_ref(),
        Some(&at(&remaining, &sibling).statement.body.handle)
    );
    assert!(at(&remaining, &sibling).workflow.body.is_draft());
    let restored = held_research(&bus, epoch, &lane, &design);
    assert!(restored.contains(at(&remaining, &sibling).statement.body.handle.as_str()));
    assert_eq!(at(&remaining, &design).workflow.body.generation, generation);

    revise_terms(
        &bus,
        epoch,
        &design,
        &["Does the selected route preserve the evidence?"],
    );
    refresh_held(&bus, epoch, &lane, seat, &design);
    let questioned = board(&bus, epoch, lane);
    assert_eq!(cycle(&questioned, &design), GatheringInput);
    assert!(at(&questioned, &design).design_acceptance_child.is_none());
    refused(
        complete_share(&bus, epoch, seat, &design),
        "preparation::questions-uncovered",
    );
    assert_committed(end_pass(&bus, epoch, seat, &design));
    assert_eq!(
        cycle(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &design),
        AwaitingDecision
    );
    clean(&root, bus);
}
