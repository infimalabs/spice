use super::*;

/// The allocator's choice for `actor` from the current board.
fn selected(bus: &Bus, epoch: CanonicalUuid, actor: &Actor) -> Option<TaskHandle> {
    let view = board(bus, epoch, actor.clone());
    let entries = actor_entries(&view).expect("board projects to entries");
    let subscription = allocation_for(&view, actor);
    board::select(&entries, actor, &subscription, &view.environment())
        .map(|selection| selection.entry().handle().clone())
}

/// A Plan review finding's correction is ordinary allocated work: an idle
/// lane's allocation selects it while the Plan's controlled output stays
/// non-runnable, and a released claim returns it to allocation.
#[test]
fn a_plan_review_correction_is_allocated_and_returns_when_released() {
    let (root, bus, epoch, seats) = fixture("plan-correction-allocation", 4);
    let planner = Actor::Lane(seats[0].lane);
    let reviewer = Actor::Lane(seats[1].lane);
    let idle = Actor::Lane(seats[2].lane);
    let other = Actor::Lane(seats[3].lane);
    authorize_lane_creation(&bus, epoch, &seats[0]);
    authorize_lane_creation(&bus, epoch, &seats[1]);
    let plan = add_planning(
        &bus,
        epoch,
        "Plan corrected contracts",
        wire::TaskIntent::Plan,
        Some("plan,review"),
    );
    claim_task(&bus, epoch, &seats[0], &planner, &plan);
    let output = add_associated(
        &bus,
        epoch,
        planner,
        "Implement the planned contract",
        Some(&plan),
        None,
    );
    assert_committed(complete(&bus, epoch, &seats[0], &plan));
    claim_task(&bus, epoch, &seats[1], &reviewer, &plan);
    let view = board(&bus, epoch, reviewer.clone());
    let correction_born = stamp("Amend the planned contract");
    let correction = TaskHandle::for_topic(
        &"/board/test".parse::<wire::Topic>().expect("fixture topic"),
        &correction_born,
    );
    let mut expected = progress_witnesses(
        &view,
        at(&view, &plan),
        seats[1].lane,
        seats[1].occupant,
        true,
    )
    .expect("review witnesses");
    expected.push(Witness::Absence {
        task: correction_born.clone(),
    });
    assert_committed(issue(
        &bus,
        epoch,
        reviewer,
        CommandKind::TaskReview,
        expected,
        &TaskReview {
            task: plan.clone(),
            finding: "The planned contract misses a case".to_owned(),
            note: None,
            followup: Vec::new(),
            then: vec![wire::intent::ReviewFollowup {
                task: correction_born,
                add: TaskAdd {
                    topic: Some("/board/test".parse().expect("fixture topic")),
                    term: vec!["the missing case is planned".to_owned()],
                    ..adding(
                        "Amend the planned contract",
                        "This work keeps the fixture honest.",
                    )
                },
            }],
        },
    ));

    assert_eq!(selected(&bus, epoch, &idle), Some(correction.clone()));
    let view = board(&bus, epoch, idle.clone());
    let entries = actor_entries(&view).expect("board projects to entries");
    let parent = entries
        .iter()
        .find(|entry| entry.handle() == &plan)
        .expect("the reviewed Plan stays on the board");
    assert!(
        !board::eligible_entry(
            &board::resolved_tasks(&entries),
            parent,
            &idle,
            &view.environment()
        ),
        "the Plan review runs before its correction settles"
    );
    assert_eq!(
        at(&view, &output).workflow.body.phase,
        wire::Phase::Draft,
        "the Plan's controlled output stays non-runnable"
    );
    claim_task(&bus, epoch, &seats[2], &idle, &correction);
    assert_ne!(selected(&bus, epoch, &other), Some(correction.clone()));
    free_active(&bus, epoch, &idle, &seats[2], &correction);
    assert_eq!(selected(&bus, epoch, &other), Some(correction));
    clean(&root, bus);
}
