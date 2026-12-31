//! A Plan a Design selected alone releases what it prepared, by its own
//! positive review; settling that Plan negatively settles that work.

use super::*;

struct SelectedPlan {
    root: FixtureRoot,
    bus: Bus,
    epoch: CanonicalUuid,
    design: TaskHandle,
    plan: TaskHandle,
    task: TaskHandle,
}

/// A Design that selected `plan` over a vetoed sibling the decision closed,
/// and one unheld pending task `plan` prepared before its review.
fn selected_plan_with_task(name: &str) -> SelectedPlan {
    let (root, bus, epoch, seats) = fixture(name, 2);
    let design = add_controller(
        &bus,
        epoch,
        "Selecting design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_plan_output(&bus, epoch, &design, "Selected plan");
    let sibling = add_plan_output(&bus, epoch, &design, "Sibling plan");
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    authorize_test_output(&bus, epoch, &design, &plan, &sibling);
    let planner = Actor::Lane(seats[0].lane);
    claim_task(&bus, epoch, &seats[0], &planner, &plan);
    let task = add_output(&bus, epoch, &plan, "Selected plan task");
    free_active(&bus, epoch, &planner, &seats[0], &plan);
    SelectedPlan {
        root,
        bus,
        epoch,
        design,
        plan,
        task,
    }
}

#[test]
fn closing_a_selected_plan_settles_its_unreviewed_work_and_collapse_leaves_it_to_that_plan() {
    let SelectedPlan {
        root,
        bus,
        epoch,
        design,
        plan,
        task,
    } = selected_plan_with_task("preparation-selected-plan-close");
    let task_stamp = task.born().expect("task stamp");
    assert!(
        at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &task)
            .workflow
            .body
            .is_draft()
    );

    let CommandAnswer::Task(collapsed) = assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskConclude,
        conclusion_witnesses(&bus, epoch, &design),
        &TaskConclude {
            task: design.clone(),
            conclusion: body::DesignConclusion::Collapsed {
                reason: "the rest did not hold".to_owned(),
            },
        },
    )) else {
        panic!("collapse did not answer with task state");
    };
    assert!(
        collapsed.closed.is_empty(),
        "the veto already closed the sibling; collapse leaves the selected Plan's work to that Plan"
    );
    assert!(
        at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &task)
            .workflow
            .body
            .is_draft()
    );

    assert_eq!(
        at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &plan)
            .controlled
            .iter()
            .map(|task| task.born().expect("controlled stamp"))
            .collect::<Vec<_>>(),
        vec![task_stamp.clone()],
        "the close confirmation previews the work the Plan alone releases"
    );
    let CommandAnswer::Task(closed) = assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskClose,
        conclusion_witnesses(&bus, epoch, &plan),
        &TaskClose {
            task: plan.clone(),
            validation: "the plan was rejected".to_owned(),
            force_claimed: false,
        },
    )) else {
        panic!("close did not answer with task state");
    };
    assert_eq!(
        closed
            .closed
            .iter()
            .map(|task| task.born().expect("closed stamp"))
            .collect::<Vec<_>>(),
        vec![task_stamp.clone()]
    );
    let settled = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&settled, &task).workflow.body.status.is_completed());
    assert!(!open_blocked(&bus, epoch).contains(&task_stamp));
    let validation = bus
        .transact(|journal| {
            bus::JournalTransaction::settled(journal.fact_snapshot().expect("journal snapshot"))
        })
        .expect("closure facts read")
        .facts()
        .iter()
        .filter_map(|fact| fact.fact.read::<body::TaskClosed>())
        .find(|closed| closed.task == task_stamp)
        .map(|closed| closed.validation);
    assert_eq!(
        validation,
        Some(format!(
            "Controller {plan} was closed: the plan was rejected"
        ))
    );
    clean(&root, bus);
}

#[test]
fn a_selected_plan_holder_can_revise_a_parked_execution_route() {
    let (root, bus, epoch, seats) = fixture("selected-plan-draft-route", 2);
    let design = add_controller(
        &bus,
        epoch,
        "Selecting Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let plan = add_prepared(
        &bus,
        epoch,
        &design,
        "Selected Plan",
        Some(wire::TaskIntent::Plan),
        Some("plan,review"),
    );
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&plan], 1));

    let planner = Actor::Lane(seats[0].lane);
    let reviewer = Actor::Lane(seats[1].lane);
    claim_task(&bus, epoch, &seats[0], &planner, &plan);
    let work = add_parked_execution(&bus, epoch, &plan);
    let design_stamp = design.born().unwrap();
    assert!(open_workflow_waiting(&bus, epoch).contains(&design_stamp));

    let current = board(&bus, epoch, planner.clone());
    let heads = at(&current, &work);
    let target = vec![
        statement_witness(heads),
        workflow_witness(heads),
        completion_witness(heads),
    ];
    let edit = |actor, expected| {
        issue(
            &bus,
            epoch,
            actor,
            CommandKind::TaskEdit,
            expected,
            &TaskEdit {
                flow: Some("todo,review".to_owned()),
                ..only(&work)
            },
        )
    };
    let authority = |view: &BoardAnswer| {
        let plan = at(view, &plan);
        plan.held_by(&planner)
            .expect("Plan holder has a claim")
            .witness(&plan.statement.body.born)
    };
    assert_eq!(
        refusal_reason(&edit(reviewer.clone(), target.clone())),
        "task::flow-authority"
    );
    free_active(&bus, epoch, &planner, &seats[0], &plan);
    claim_task(&bus, epoch, &seats[0], &planner, &plan);
    let with_claim = |claim| target.iter().cloned().chain([claim]).collect();
    assert_eq!(
        refusal_reason(&edit(planner.clone(), target.clone())),
        "task::flow-authority-witness"
    );
    assert_eq!(
        refusal_reason(&edit(planner.clone(), with_claim(authority(&current)))),
        "task::flow-authority-witness"
    );
    let claim = authority(&board(&bus, epoch, planner.clone()));
    assert_committed(edit(planner.clone(), with_claim(claim)));

    let edited = board(&bus, epoch, planner.clone());
    let draft = at(&edited, &work);
    assert_eq!(
        draft.workflow.body.flow,
        [wire::Phase::Draft, wire::Phase::Todo, wire::Phase::Review]
    );
    assert!(
        draft
            .statement
            .body
            .preparation
            .as_ref()
            .unwrap()
            .is_parked(&draft.workflow.body)
    );
    assert_committed(super::super::draft_filing::file_as(
        &bus, epoch, &work, planner,
    ));
    assert_committed(complete_share(&bus, epoch, &seats[0], &plan));
    claim_task(&bus, epoch, &seats[1], &reviewer, &plan);
    assert_committed(review_clean(&bus, epoch, &seats[1], &plan));

    let released = board(&bus, epoch, reviewer);
    assert!(at(&released, &plan).workflow.body.status.is_completed());
    assert!(at(&released, &work).workflow.body.is_activated());
    assert!(open_workflow_waiting(&bus, epoch).contains(&design_stamp));
    clean(&root, bus);
}

fn add_parked_execution(bus: &Bus, epoch: CanonicalUuid, plan: &TaskHandle) -> TaskHandle {
    let current = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let parent = at(&current, plan);
    let name = "Parked execution";
    let CommandAnswer::Task(created) = assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskAdd,
        vec![
            Witness::Absence { task: stamp(name) },
            statement_witness(parent),
            workflow_witness(parent),
        ],
        &TaskAdd {
            preparation: Some(plan.clone()),
            origin: Some(fixture_origin()),
            topic: Some("/board/test".parse().unwrap()),
            term: vec!["The change is independently verified.".to_owned()],
            flow: Some("todo".to_owned()),
            draft: true,
            ..adding(name, "Prepare the selected Plan's execution.")
        },
    )) else {
        panic!("creation must return the Draft")
    };
    created.task
}
