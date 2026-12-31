use super::*;

struct AmendedCorrectionFixture {
    root: FixtureRoot,
    bus: Bus,
    epoch: CanonicalUuid,
    seats: Vec<Seat>,
    plan: TaskHandle,
    accepted: TaskHandle,
    acceptance_free: TaskHandle,
    unrelated: TaskHandle,
    correction: TaskHandle,
}

fn amended_correction_fixture() -> AmendedCorrectionFixture {
    let (root, bus, epoch, seats) = fixture("planning-amended-correction", 2);
    let finder = Actor::Lane(seats[0].lane);
    authorize_lane_creation(&bus, epoch, &seats[0]);
    let plan = add_planning(
        &bus,
        epoch,
        "Plan an amendable contract",
        wire::TaskIntent::Plan,
        Some("plan,review"),
    );
    claim_task(&bus, epoch, &seats[0], &finder, &plan);
    let accepted = add_associated(
        &bus,
        epoch,
        finder.clone(),
        "Amendable child contract",
        Some(&plan),
        None,
    );
    let acceptance_free = super::filing::candidate(
        &bus,
        epoch,
        &plan,
        "Park an option without executable acceptance",
        true,
        &[],
    );
    let unrelated = add_task_with_term(
        &bus,
        epoch,
        "UNRELATED-cover",
        "Unrelated accepted work",
        "/board/test",
        Some("todo"),
        &["The unrelated work is accepted"],
    );
    assert_committed(complete(&bus, epoch, &seats[0], &plan));

    claim_task(&bus, epoch, &seats[0], &finder, &plan);
    let view = board(&bus, epoch, finder.clone());
    let correction_born = stamp("Amend the child contract");
    let correction = TaskHandle::for_topic(
        &"/board/test".parse::<wire::Topic>().expect("fixture topic"),
        &correction_born,
    );
    let mut expected = progress_witnesses(
        &view,
        at(&view, &plan),
        seats[0].lane,
        seats[0].occupant,
        true,
    )
    .expect("finding review witnesses");
    expected.push(Witness::Absence {
        task: correction_born.clone(),
    });
    assert_committed(issue(
        &bus,
        epoch,
        finder.clone(),
        CommandKind::TaskReview,
        expected,
        &TaskReview {
            task: plan.clone(),
            finding: "The existing child contract needs an amendment".to_owned(),
            note: None,
            followup: Vec::new(),
            then: vec![wire::intent::ReviewFollowup {
                task: correction_born,
                add: TaskAdd {
                    topic: Some("/board/test".parse().expect("fixture topic")),
                    term: vec!["The child amendment answers the finding".to_owned()],
                    ..adding(
                        "Amend the child contract",
                        "This work keeps the fixture honest.",
                    )
                },
            }],
        },
    ));
    claim_task(&bus, epoch, &seats[0], &finder, &correction);
    AmendedCorrectionFixture {
        root,
        bus,
        epoch,
        seats,
        plan,
        accepted,
        acceptance_free,
        unrelated,
        correction,
    }
}

fn assert_amended_correction_refusals(fixture: &AmendedCorrectionFixture) {
    let view = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&view, &fixture.correction);
    let contract = completion_contract(
        &heads.statement.body.term,
        &heads.statement.body.born,
        &heads.statement.body.dependencies,
        heads.statement.body.intent,
        view.tasks.iter(),
    );
    assert!(contract.contains("--disposition covered --cover HANDLE"));
    assert!(!contract.contains("no-work/duplicate"));

    let missing = complete(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[0],
        &fixture.correction,
    );
    let Outcome::Refusal(refusal) = missing else {
        panic!("a correction without output or amended cover must refuse: {missing:?}");
    };
    assert_eq!(refusal.reason(), "task::plan-output-missing");
    let detail = refusal
        .diagnostic()
        .and_then(wire::RefusalDiagnostic::detail)
        .expect("correction completion remedy");
    assert!(detail.contains("--disposition covered --cover HANDLE"));
    assert!(!detail.contains("no-work|duplicate"));

    let no_work = dispose(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[0],
        &fixture.correction,
        wire::body::PlanDisposition::NoWork {},
        None,
    );
    assert!(
        matches!(&no_work, Outcome::Refusal(refusal)
            if refusal.reason() == "task::correction-disposition-refused"),
        "{no_work:?}",
    );
    for (cover, reason) in [
        (&fixture.unrelated, "task::correction-cover-unrelated"),
        (
            &fixture.acceptance_free,
            "task::correction-cover-acceptance-missing",
        ),
        (&fixture.accepted, "task::correction-cover-stale"),
    ] {
        let refused = dispose(
            &fixture.bus,
            fixture.epoch,
            &fixture.seats[0],
            &fixture.correction,
            wire::body::PlanDisposition::Covered {
                cover: wire::body::DispositionCover::Task(cover.born().expect("cover identity")),
            },
            Some(cover),
        );
        assert!(
            matches!(&refused, Outcome::Refusal(refusal) if refusal.reason() == reason),
            "{cover}: {refused:?}",
        );
        let unchanged = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
        let correction = at(&unchanged, &fixture.correction);
        assert_eq!(correction.workflow.body.phase.as_str(), "plan");
        assert!(correction.workflow.body.status.is_pending());
    }
}

#[test]
fn a_live_acceptance_free_child_is_the_only_completion_remedy() {
    let fixture = amended_correction_fixture();
    let finder = Actor::Lane(fixture.seats[0].lane);
    let born = stamp("Unfinished correction child");
    let topic = "/board/test".parse::<wire::Topic>().expect("fixture topic");
    let blocker = TaskHandle::for_topic(&topic, &born);
    let add = TaskAdd {
        preparation: Some(fixture.correction.clone()),
        topic: Some(topic.into()),
        ..adding(
            "Unfinished correction child",
            "This candidate lacks acceptance.",
        )
    };
    let current = board(&fixture.bus, fixture.epoch, finder.clone());
    let mut expected = vec![Witness::Absence { task: born }];
    append_preparation_witnesses(&current, &add, &mut expected).expect("preparation witnesses");
    assert_committed(issue(
        &fixture.bus,
        fixture.epoch,
        finder,
        CommandKind::TaskAdd,
        expected,
        &add,
    ));
    let before = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
    let correction_before = at(&before, &fixture.correction).clone();
    let blocker_before = at(&before, &blocker).clone();
    let blocker_handle = blocker_before.statement.body.handle.to_string();
    let contract = completion_contract(
        &correction_before.statement.body.term,
        &correction_before.statement.body.born,
        &correction_before.statement.body.dependencies,
        correction_before.statement.body.intent,
        before.tasks.iter(),
    );
    assert!(contract.contains(&blocker_handle), "{contract}");
    assert!(!contract.contains("--disposition covered"), "{contract}");

    let missing = complete(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[0],
        &fixture.correction,
    );
    let Outcome::Refusal(refusal) = missing else {
        panic!("the live child must block completion: {missing:?}");
    };
    assert_eq!(refusal.reason(), "task::plan-candidate-incomplete");
    assert_eq!(
        refusal
            .diagnostic()
            .and_then(wire::RefusalDiagnostic::observed),
        Some(blocker_handle.as_str()),
    );

    let covered = dispose(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[0],
        &fixture.correction,
        wire::body::PlanDisposition::Covered {
            cover: wire::body::DispositionCover::Task(
                fixture.accepted.born().expect("accepted child identity"),
            ),
        },
        Some(&fixture.accepted),
    );
    assert!(
        matches!(&covered, Outcome::Refusal(refusal)
            if refusal.reason() == "task::disposition-beside-output"),
        "{covered:?}",
    );
    let unchanged = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(
        at(&unchanged, &fixture.correction).workflow,
        correction_before.workflow
    );
    assert_eq!(at(&unchanged, &blocker).workflow, blocker_before.workflow);
    clean(&fixture.root, fixture.bus);
}

#[test]
fn an_amended_parent_child_settles_its_review_created_plan_correction() {
    let fixture = amended_correction_fixture();
    assert_amended_correction_refusals(&fixture);
    assert_committed(super::super::edit::correct(
        &fixture.bus,
        fixture.epoch,
        Actor::TEST_PRINCIPAL,
        &TaskEdit {
            description: Some("The reviewed boundary is now explicit.".to_owned()),
            ..only(&fixture.accepted)
        },
    ));
    let amended = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
    let amended_child = at(&amended, &fixture.accepted).clone();
    let parent_before = at(&amended, &fixture.plan).clone();
    let task_count = amended.tasks.len();
    assert_committed(dispose(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[0],
        &fixture.correction,
        wire::body::PlanDisposition::Covered {
            cover: wire::body::DispositionCover::Task(
                fixture.accepted.born().expect("accepted child identity"),
            ),
        },
        Some(&fixture.accepted),
    ));
    let settled = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
    assert!(
        at(&settled, &fixture.correction)
            .workflow
            .body
            .status
            .is_completed()
    );
    assert_eq!(
        settled.tasks.len(),
        task_count,
        "no filler output was constructed"
    );
    assert_eq!(
        at(&settled, &fixture.accepted).statement.body,
        amended_child.statement.body
    );
    assert_eq!(
        at(&settled, &fixture.accepted).workflow,
        amended_child.workflow
    );
    assert_eq!(
        at(&settled, &fixture.plan).statement.body,
        parent_before.statement.body,
        "settlement preserves the parent dependency authority",
    );

    let reviewer = Actor::Lane(fixture.seats[1].lane);
    claim_task(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[1],
        &reviewer,
        &fixture.plan,
    );
    record_clean(
        &fixture.bus,
        fixture.epoch,
        &fixture.seats[1],
        &fixture.plan,
        "the amended child answers the finding",
    );
    let reviewed = board(&fixture.bus, fixture.epoch, Actor::TEST_PRINCIPAL);
    assert!(
        at(&reviewed, &fixture.plan)
            .workflow
            .body
            .status
            .is_completed()
    );
    clean(&fixture.root, fixture.bus);
}
