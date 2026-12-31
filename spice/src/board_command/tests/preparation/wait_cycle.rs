use super::super::dependencies::{dependency_removal_witnesses, todo_task};
use super::*;

#[test]
fn root_selection_refuses_a_direct_wait_cycle_without_deciding() {
    let (root, bus, epoch, seats) = fixture("selection-wait-cycle", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Selecting Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let blocked = add_plan_output(&bus, epoch, &design, "Cyclic Plan");
    let independent = add_plan_output(&bus, epoch, &design, "Independent Plan");
    let rejected = add_plan_output(&bus, epoch, &design, "Unwanted Plan");
    connect_child(&bus, epoch, &blocked, &design);
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));

    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        select_outputs(&bus, epoch, &design, &[&blocked, &independent], 1),
        &[&design, &blocked],
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    for task in [&design, &blocked, &independent, &rejected] {
        assert_eq!(at(&before, task), at(&after, task));
    }
    assert_committed(select_outputs(&bus, epoch, &design, &[&independent], 1));
    let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&released, &independent).workflow.body.is_activated());
    assert!(at(&released, &blocked).workflow.body.status.is_completed());
    clean(&root, bus);
}

#[test]
fn nested_final_arrival_preserves_its_holder_when_release_would_wait_on_the_outer_design() {
    let (root, bus, epoch, seats) = fixture("nested-wait-cycle", 1);
    let outer = add_controller(&bus, epoch, "Outer Design", wire::TaskIntent::Design, None);
    capture_design(&bus, epoch, &seats[0], &outer);
    let inner = add_prepared(
        &bus,
        epoch,
        &outer,
        "Inner Design",
        Some(wire::TaskIntent::Design),
        Some("design"),
    );
    assert_committed(end_pass(&bus, epoch, &seats[0], &outer));
    assert_committed(select_outputs(&bus, epoch, &outer, &[&inner], 1));
    capture_design(&bus, epoch, &seats[0], &inner);
    let plan = add_plan_output(&bus, epoch, &inner, "Local Plan");
    let bridge = todo_task(&bus, epoch, "WAIT-bridge01", "Independent phase");
    connect_child(&bus, epoch, &bridge, &outer);
    connect_child(&bus, epoch, &plan, &bridge);
    cover_questions(&bus, epoch, &seats[0], &inner);

    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        complete_share(&bus, epoch, &seats[0], &inner),
        &[&inner, &plan, &bridge, &outer],
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    for task in [&inner, &plan] {
        assert_eq!(at(&before, task), at(&after, task));
    }
    assert_committed(remove_dependency(&bus, epoch, &bridge, &outer, &after));
    assert_committed(complete_share(&bus, epoch, &seats[0], &inner));
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&after, &plan).workflow.body.is_activated());
    assert!(open_gated(&bus, epoch).contains(&plan.born().unwrap()));
    clean(&root, bus);
}

#[test]
fn clean_plan_review_checks_the_graph_after_the_plan_settles() {
    let (root, bus, epoch, seats) = fixture("plan-review-wait-cycle", 2);
    let design = add_controller(&bus, epoch, "Plan owner", wire::TaskIntent::Design, None);
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_prepared(
        &bus,
        epoch,
        &design,
        "Reviewed Plan",
        Some(wire::TaskIntent::Plan),
        Some("plan,review"),
    );
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));
    claim_task(&bus, epoch, &seats[0], &Actor::Lane(seats[0].lane), &plan);
    let work = add_prepared(&bus, epoch, &plan, "Execution", None, Some("todo"));
    let bridge = todo_task(&bus, epoch, "WAIT-bridge02", "Intermediate prerequisite");
    connect_child(&bus, epoch, &work, &plan);
    connect_child(&bus, epoch, &work, &bridge);
    connect_child(&bus, epoch, &bridge, &design);
    assert_committed(complete_share(&bus, epoch, &seats[0], &plan));
    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);

    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        review_clean(&bus, epoch, &seats[1], &plan),
        &[&design, &work, &bridge],
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    for task in [&plan, &work] {
        assert_eq!(at(&before, task), at(&after, task));
    }
    // The dependency on the Plan itself is satisfied in the release write.
    assert_committed(remove_dependency(&bus, epoch, &bridge, &design, &after));
    assert_committed(review_clean(&bus, epoch, &seats[1], &plan));
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&after, &plan).workflow.body.status.is_completed());
    assert!(at(&after, &work).workflow.body.is_activated());
    assert!(open_gated(&bus, epoch).contains(&work.born().unwrap()));
    clean(&root, bus);
}

#[test]
fn an_edit_cannot_race_release_or_add_a_return_path_through_an_intermediate_task() {
    let (root, bus, epoch, seats) = fixture("dependency-edit-wait-cycle", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Selecting Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_plan_output(&bus, epoch, &design, "Dependent Plan");
    let bridge = todo_task(&bus, epoch, "WAIT-bridge03", "Editable prerequisite");
    connect_child(&bus, epoch, &plan, &bridge);
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));

    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let edit = TaskDepends {
        task: bridge.clone(),
        after: vec![design.clone()],
        remove: false,
    };
    let witnesses = |view| dependency_witnesses(view, &bridge, &[&design], None, false);
    let command = fixture_command(
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskDepends,
        witnesses(&before),
        &edit,
    );
    let raced = task_depends_with(&bus, &command, &edit, None, || {
        assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));
    });
    assert_eq!(refusal_reason(&raced), "board::witness-moved");
    let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        issue(
            &bus,
            epoch,
            Actor::TEST_PRINCIPAL,
            CommandKind::TaskDepends,
            witnesses(&released),
            &edit,
        ),
        &[&design, &plan, &bridge],
    );
    assert_eq!(
        at(&before, &bridge),
        at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &bridge)
    );
    let independent = todo_task(&bus, epoch, "WAIT-allow003", "Independent prerequisite");
    connect_child(&bus, epoch, &bridge, &independent);
    assert!(open_gated(&bus, epoch).contains(&bridge.born().unwrap()));
    clean(&root, bus);
}

#[test]
fn a_review_correction_link_cannot_recreate_a_wait_cycle() {
    let (root, bus, epoch, seats) = fixture("correction-wait-cycle", 2);
    let design = add_controller(
        &bus,
        epoch,
        "Selecting Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_plan_output(&bus, epoch, &design, "Dependent Plan");
    let bridge = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "WAIT-bridge04",
        "Reviewed prerequisite",
        Some("todo,review"),
    );
    connect_child(&bus, epoch, &plan, &bridge);
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));
    claim_task(&bus, epoch, &seats[0], &Actor::Lane(seats[0].lane), &bridge);
    assert_committed(complete_share(&bus, epoch, &seats[0], &bridge));
    let reviewer = Actor::Lane(seats[1].lane);
    claim_task(&bus, epoch, &seats[1], &reviewer, &bridge);

    let before = board(&bus, epoch, reviewer.clone());
    assert_cycle(
        issue(
            &bus,
            epoch,
            reviewer.clone(),
            CommandKind::TaskReview,
            dependency_witnesses(&before, &bridge, &[&design], Some(&seats[1]), true),
            &TaskReview {
                followup: vec![design.clone()],
                ..verdict(&bridge, "The correction must be tracked")
            },
        ),
        &[&design, &plan, &bridge],
    );
    assert_eq!(
        at(&before, &bridge),
        at(&board(&bus, epoch, reviewer), &bridge)
    );
    assert_committed(review_clean(&bus, epoch, &seats[1], &bridge));
    clean(&root, bus);
}

fn assert_cycle(outcome: Outcome<CommandAnswer>, path: &[&TaskHandle]) {
    let Outcome::Refusal(refusal) = outcome else {
        panic!("cycle must refuse: {outcome:?}");
    };
    assert_eq!(refusal.reason(), "preparation::wait-cycle", "{refusal:?}");
    let detail = refusal.diagnostic().unwrap().observed().unwrap();
    for task in path {
        assert!(
            detail.contains(&task.born().unwrap().to_string()),
            "{detail} must name {task}"
        );
    }
}

fn remove_dependency(
    bus: &Bus,
    epoch: CanonicalUuid,
    task: &TaskHandle,
    after: &TaskHandle,
    board: &BoardAnswer,
) -> Outcome<CommandAnswer> {
    issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskDepends,
        dependency_removal_witnesses(board, task, &[after], None, false),
        &TaskDepends {
            task: task.clone(),
            after: vec![after.clone()],
            remove: true,
        },
    )
}

#[test]
fn a_parked_draft_cannot_hold_work_its_design_waits_for() {
    let (root, bus, epoch, seats) = fixture("parked-wait-cycle", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Waiting Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_plan_output(&bus, epoch, &design, "Released Plan");
    let parked = add_parked_plan(&bus, epoch, &design);
    let bridge = todo_task(&bus, epoch, "WAIT-bridge05", "Intermediate prerequisite");
    connect_child(&bus, epoch, &bridge, &parked);
    connect_child(&bus, epoch, &plan, &bridge);
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));

    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        select_outputs(&bus, epoch, &design, &[&plan], 1),
        &[&design, &plan, &bridge, &parked],
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    for task in [&design, &plan, &parked] {
        assert_eq!(at(&before, task), at(&after, task));
    }
    assert_committed(remove_dependency(&bus, epoch, &bridge, &parked, &after));
    assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));

    let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        issue(
            &bus,
            epoch,
            Actor::TEST_PRINCIPAL,
            CommandKind::TaskDepends,
            dependency_witnesses(&released, &plan, &[&parked], None, false),
            &TaskDepends {
                task: plan.clone(),
                after: vec![parked.clone()],
                remove: false,
            },
        ),
        &[&design, &plan, &parked],
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&released, &plan), at(&after, &plan));
    assert_eq!(at(&released, &parked), at(&after, &parked));
    let independent = todo_task(&bus, epoch, "WAIT-allow005", "Independent prerequisite");
    connect_child(&bus, epoch, &plan, &independent);
    clean(&root, bus);
}

fn add_parked_plan(bus: &Bus, epoch: CanonicalUuid, design: &TaskHandle) -> TaskHandle {
    let title = "Parked alternative";
    let before = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let parent = at(&before, design);
    let CommandAnswer::Task(saved) = assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskAdd,
        vec![
            Witness::Absence { task: stamp(title) },
            statement_witness(parent),
            workflow_witness(parent),
        ],
        &TaskAdd {
            preparation: Some(design.clone()),
            intent: Some(wire::TaskIntent::Plan),
            draft: true,
            topic: Some("/board/test".parse().unwrap()),
            term: vec![QUESTION.to_owned()],
            ..adding(title, "Keep the alternative for later consideration.")
        },
    )) else {
        panic!("creation returns a Draft");
    };
    saved.task
}

#[test]
fn adoption_refuses_a_draft_its_receiving_plan_already_waits_for() {
    let (root, bus, epoch, seats) = fixture("adoption-wait-cycle", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Waiting Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_plan_output(&bus, epoch, &design, "Released Plan");
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));
    let draft = super::super::draft_filing::add_draft(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Independent Draft",
        None,
        &["Verify the result."],
    );
    connect_child(&bus, epoch, &plan, &draft);
    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(adopt_output(&bus, epoch, &draft, &plan), &[&draft, &plan]);
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&before, &draft), at(&after, &draft));
    assert_committed(remove_dependency(&bus, epoch, &plan, &draft, &after));

    let bridge = todo_task(&bus, epoch, "WAIT-bridge06", "Intermediate prerequisite");
    connect_child(&bus, epoch, &plan, &bridge);
    connect_child(&bus, epoch, &bridge, &draft);
    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_cycle(
        adopt_output(&bus, epoch, &draft, &plan),
        &[&draft, &plan, &bridge],
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&before, &draft), at(&after, &draft));
    assert_committed(remove_dependency(&bus, epoch, &bridge, &draft, &after));

    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let mut witnesses = transition_witnesses(at(&current, &draft));
    witnesses.extend(transition_witnesses(at(&current, &plan)));
    let adoption = OutputAdopt {
        output: draft.clone(),
        preparation: plan.clone(),
    };
    let command = fixture_command(
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::OutputAdopt,
        witnesses,
        &adoption,
    );
    let raced =
        crate::board_command::preparation::adopt_output_with(&bus, &command, &adoption, || {
            connect_child(&bus, epoch, &bridge, &draft);
        });
    assert_eq!(refusal_reason(&raced), "board::witness-moved");
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&current, &draft), at(&after, &draft));
    assert_committed(remove_dependency(&bus, epoch, &bridge, &draft, &after));

    assert_committed(adopt_output(&bus, epoch, &draft, &plan));
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let adopted = at(&after, &draft);
    assert!(adopted.workflow.body.is_draft());
    assert_eq!(
        adopted.statement.body.preparation.as_ref().unwrap().parent,
        plan.born().unwrap()
    );
    clean(&root, bus);
}
