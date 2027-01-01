use super::*;
use wire::Phase;

#[test]
fn a_planning_phase_of_ordinary_work_does_not_gate_new_drafts() {
    let (root, bus, epoch, seats) = fixture("ordinary-planning-creation", 1);
    let seat = &seats[0];
    let actor = Actor::Lane(seat.lane);
    authorize_lane_creation(&bus, epoch, seat);
    let parent = add_task_with_term(
        &bus,
        epoch,
        "ordinary construction context",
        "Plan and implement the first feature",
        "/board/test",
        Some("plan,todo"),
        &["The first feature meets its own contract"],
    );
    claim_task(&bus, epoch, seat, &actor, &parent);
    let observed = board(&bus, epoch, actor.clone());
    let parent_heads = at(&observed, &parent);
    let born = stamp("independent child from planning phase");
    let add = TaskAdd {
        origin: None,
        ..authored_add(
            "Ship the second feature independently",
            "/board/test",
            Some("todo"),
            &["The second feature meets its own contract"],
        )
    };
    let CommandAnswer::Task(created) = assert_committed(issue(
        &bus,
        epoch,
        actor.clone(),
        CommandKind::TaskAdd,
        vec![Witness::Absence { task: born.clone() }],
        &add,
    )) else {
        panic!("task add returns its independent output");
    };
    let snapshot = board(&bus, epoch, actor.clone());
    let child = at(&snapshot, &created.task);
    assert_eq!(child.workflow.body.phase, Phase::Todo);
    assert!(child.statement.body.preparation.is_none());

    let CommandAnswer::Task(explicit) = assert_committed(issue(
        &bus,
        epoch,
        actor,
        CommandKind::TaskAdd,
        vec![
            Witness::Absence {
                task: stamp("explicit ordinary parent"),
            },
            statement_witness(parent_heads),
            workflow_witness(parent_heads),
        ],
        &TaskAdd {
            preparation: Some(parent),
            ..add
        },
    )) else {
        panic!("creation returns a task");
    };
    let snapshot = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let child = at(&snapshot, &explicit.task);
    assert_eq!(child.workflow.body.phase, Phase::Todo);
    assert!(child.statement.body.preparation.is_none());
    assert!(child.statement.body.dependencies.is_empty());
    assert_eq!(
        child.statement.body.construction_parent,
        Some(parent_heads.born().clone())
    );
    clean(&root, bus);
}

#[test]
fn route_edits_keep_release_for_parked_and_filed_drafts() {
    let (root, bus, epoch, seats) = fixture("plan-route-removal", 2);
    let plan = add_task_with_term(
        &bus,
        epoch,
        "implicit plan release context",
        "Choose how to deliver the improvement",
        "/board/test",
        Some("plan,review"),
        &["The planning decision includes an executable contract"],
    );
    let parked = filing::candidate(
        &bus,
        epoch,
        &plan,
        "Implement the selected improvement",
        true,
        &["The selected improvement works"],
    );
    let route = TaskEdit {
        flow: Some("plan,todo,review".to_owned()),
        ..only(&plan)
    };
    let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_route_refused(&bus, epoch, &route);
    assert_committed(draft_filing::file(&bus, epoch, &parked));
    assert_route_refused(&bus, epoch, &route);
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&before, &plan).workflow, at(&after, &plan).workflow);
    assert_committed(done(&bus, epoch, &seats[0], &plan));
    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
    record_clean(
        &bus,
        epoch,
        &seats[1],
        &plan,
        "The selected work carries its own acceptance.",
    );
    let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&after, &parked).workflow.body.phase, Phase::Todo);
    clean(&root, bus);
}

fn assert_route_refused(bus: &Bus, epoch: CanonicalUuid, route: &TaskEdit) {
    let observed = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&observed, &route.task);
    let edit = issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskEdit,
        vec![
            statement_witness(heads),
            workflow_witness(heads),
            completion_witness(heads),
        ],
        route,
    );
    assert_eq!(refusal_reason(&edit), "task::preparation-release-required");
}

#[test]
fn only_explicit_operator_recovery_releases_a_stranded_legacy_draft() {
    let (root, bus, epoch, seats) = fixture("recover-legacy-draft", 1);
    let parent = add_task_with_term(
        &bus,
        epoch,
        "legacy ordinary contextual parent",
        "Plan and ship the legacy feature",
        "/board/test",
        Some("plan,todo"),
        &["The legacy feature meets its contract"],
    );
    let child = draft_filing::add_draft(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Legacy independent work",
        None,
        &["The independent work meets its contract"],
    );
    let lineage = retain_ordinary_preparation(&bus, &parent, &child);
    let attempted = recover(&bus, epoch, Actor::TEST_PRINCIPAL, &child);
    assert_eq!(refusal_reason(&attempted), "task::file-recovery-ineligible");
    for _ in 0..2 {
        assert_committed(done(&bus, epoch, &seats[0], &parent));
    }
    let ordinary = draft_filing::file(&bus, epoch, &child);
    assert_eq!(refusal_reason(&ordinary), "task::file-parent-not-open");
    let Outcome::Refusal(refusal) = ordinary else {
        unreachable!()
    };
    assert!(refusal.explanation().contains("--recover"));
    let before = fact_count(&bus);
    assert_eq!(
        refusal_reason(&recover(&bus, epoch, Actor::Lane(seats[0].lane), &child)),
        "task::file-recovery-authority",
    );
    assert_eq!(fact_count(&bus), before);
    assert_committed(recover(&bus, epoch, Actor::TEST_PRINCIPAL, &child));
    let observed = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let recovered = at(&observed, &child);
    assert_eq!(recovered.workflow.body.phase, Phase::Todo);
    assert_eq!(
        recovered.statement.body.preparation.as_ref(),
        Some(&lineage)
    );
    assert_eq!(recovered.statement.body.born, child.born().unwrap());
    assert!(at(&observed, &parent).workflow.body.concluded_positively());
    clean(&root, bus);
}

#[test]
fn operator_recovery_cannot_activate_a_parked_plan_alternative() {
    let (root, bus, epoch, seats) = fixture("recovery-keeps-plan-gate", 1);
    let plan = add_planning(
        &bus,
        epoch,
        "Scope the approved changes",
        wire::TaskIntent::Plan,
        Some("plan"),
    );
    let parked = filing::candidate(
        &bus,
        epoch,
        &plan,
        "Leave this alternative parked",
        true,
        &["The optional work has acceptance"],
    );
    filing::candidate(
        &bus,
        epoch,
        &plan,
        "Implement the chosen output",
        false,
        &["The chosen behavior works"],
    );
    assert_committed(done(&bus, epoch, &seats[0], &plan));
    assert_eq!(
        refusal_reason(&recover(&bus, epoch, Actor::TEST_PRINCIPAL, &parked)),
        "task::file-recovery-ineligible",
    );
    let observed = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&observed, &plan).workflow.body.concluded_positively());
    let child = at(&observed, &parked);
    assert!(
        child
            .statement
            .body
            .preparation
            .as_ref()
            .unwrap()
            .is_parked(&child.workflow.body)
    );
    clean(&root, bus);
}

fn recover(
    bus: &Bus,
    epoch: CanonicalUuid,
    actor: Actor,
    task: &TaskHandle,
) -> Outcome<CommandAnswer> {
    let observed = board(bus, epoch, actor.clone());
    let heads = at(&observed, task);
    issue(
        bus,
        epoch,
        actor,
        CommandKind::TaskFile,
        vec![
            statement_witness(heads),
            workflow_witness(heads),
            deferral_witness(heads),
        ],
        &TaskFile {
            task: task.clone(),
            topic: None,
            claim: false,
            recover: true,
        },
    )
}

fn retain_ordinary_preparation(
    bus: &Bus,
    parent: &TaskHandle,
    child: &TaskHandle,
) -> wire::TaskPreparation {
    let born = child.born().unwrap();
    let parent = parent.born().unwrap();
    let preparation = wire::TaskPreparation {
        parent: parent.clone(),
        controller: parent,
        construction: born.clone(),
        filing_required: false,
    };
    let snapshot = bus.task_snapshot().unwrap();
    let mut head = snapshot
        .task_heads(&born)
        .unwrap()
        .statement()
        .body()
        .clone();
    let mut write = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        task_origin(&born).unwrap(),
        current_instant().unwrap(),
        Producer::CommandDoor,
    );
    let fact = write
        .fact(
            wire::rooms::OutputControlled {
                output: born,
                preparation: preparation.clone(),
            },
            FactCause::Root,
        )
        .unwrap();
    head.preparation = Some(preparation.clone());
    write.task_head(fact, move |revision| TaskHead { revision, ..head });
    assert!(matches!(
        bus.commit(write).unwrap(),
        CommitOutcome::Committed(_)
    ));
    preparation
}
