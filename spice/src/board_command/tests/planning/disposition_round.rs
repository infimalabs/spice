use super::*;
use std::num::NonZeroU32;
use wire::Phase;

#[test]
fn constructive_plan_arrival_keeps_the_declared_flow_and_releases_its_drafts() {
    let (root, bus, epoch, seats) = fixture("mixed-plan-round", 3);
    let (plan, outputs) = arrive_mixed(
        &bus,
        epoch,
        &seats,
        "plan,todo,review",
        3,
        [
            body::PlanDisposition::NoWork {},
            body::PlanDisposition::Duplicate {
                cover: body::DispositionCover::Commit("a".repeat(40)),
            },
        ],
    );
    let view = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&view, &plan).workflow.body.phase, Phase::Todo);
    assert_committed(done(&bus, epoch, &seats[0], &plan));
    review_and_assert_release(&bus, epoch, &seats[1], &plan, &outputs);
    clean(&root, bus);
}

#[test]
fn a_retained_mixed_barrier_cannot_block_review_releasing_its_original_drafts() {
    let (root, bus, epoch, seats) = fixture("retained-mixed-plan-round", 2);
    let (plan, outputs) = arrive_mixed(
        &bus,
        epoch,
        &seats,
        "plan,review",
        3,
        [body::PlanDisposition::NoWork {}],
    );
    append_legacy_barrier(&bus, epoch, &plan);
    review_and_assert_release(&bus, epoch, &seats[1], &plan, &outputs);
    clean(&root, bus);
}

fn arrive_mixed(
    bus: &Bus,
    epoch: CanonicalUuid,
    seats: &[Seat],
    flow: &str,
    target: u32,
    dispositions: impl IntoIterator<Item = body::PlanDisposition>,
) -> (TaskHandle, [TaskHandle; 2]) {
    let plan = add_planning(
        bus,
        epoch,
        "Plan the work",
        wire::TaskIntent::Plan,
        Some(flow),
    );
    assert_committed(completion_target::set_target(
        bus,
        epoch,
        &Actor::TEST_PRINCIPAL,
        &plan,
        ("plan", target),
    ));
    for seat in seats {
        claim_task(bus, epoch, seat, &Actor::Lane(seat.lane), &plan);
    }
    let (constructive, prior) = seats.split_last().expect("a constructive participant");
    for (seat, disposition) in prior.iter().zip(dispositions) {
        assert_committed(dispose(bus, epoch, seat, &plan, disposition, None));
    }
    let prerequisite = add_associated(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Fix the source",
        Some(&plan),
        None,
    );
    let dependent = add_associated(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Check the integration",
        Some(&plan),
        None,
    );
    connect_child(bus, epoch, &dependent, &prerequisite);
    assert_committed(complete(bus, epoch, constructive, &plan));
    (plan, [prerequisite, dependent])
}

fn review_and_assert_release(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    plan: &TaskHandle,
    [prerequisite, dependent]: &[TaskHandle; 2],
) {
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    assert_eq!(at(&view, plan).workflow.body.phase, Phase::Review);
    for child in [prerequisite, dependent] {
        assert_eq!(at(&view, child).workflow.body.phase, Phase::Draft);
    }
    claim_task(bus, epoch, seat, &Actor::Lane(seat.lane), plan);
    record_clean(bus, epoch, seat, plan, "The linked work resolves the need.");
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&view, plan).workflow.body.concluded_positively());
    for child in [prerequisite, dependent] {
        let heads = at(&view, child);
        assert_eq!(heads.workflow.body.phase, Phase::Todo);
        assert!(heads.workflow.body.status.is_pending());
    }
    assert_eq!(
        at(&view, dependent).statement.body.dependencies,
        vec![prerequisite.born().expect("prerequisite identity")],
    );
}

/// Simulate the old writer lowering the target and copying the first arrival's
/// disposition to the barrier. Both arrivals above came through the real door.
fn append_legacy_barrier(bus: &Bus, epoch: CanonicalUuid, plan: &TaskHandle) {
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&view, plan);
    let task = heads.statement.body.born.clone();
    let mut completion = heads.completion.body.clone();
    let round = completion.round;
    let target = NonZeroU32::new(2).expect("two participants");
    let snapshot = bus.task_snapshot().expect("planning facts readable");
    let participants = completion
        .arrivals
        .iter()
        .map(|arrival| {
            let fact = snapshot.facts().at(arrival.fact).expect("retained arrival");
            let arrived = fact
                .fact
                .read::<body::TaskArrived>()
                .expect("planning arrival");
            body::RoundParticipant {
                actor: arrival.actor.clone(),
                claimed: arrived.claimed,
                lane: arrived.lane,
                occupant: arrived.occupant,
                validation: arrived.validation,
                git: arrived.git,
                source: arrived.source,
            }
        })
        .collect();
    completion.ask(Phase::Plan, target);
    let mut write = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        task_origin(&task).expect("task origin"),
        current_instant().expect("fixture time"),
        Producer::CommandDoor,
    );
    let targeted = write
        .fact(
            body::CompletionTargeted {
                task: task.clone(),
                phase: Phase::Plan,
                target,
            },
            FactCause::Root,
        )
        .expect("legacy target");
    write.completion_head(task.clone(), targeted, move |_| completion);
    let barrier = write
        .fact(
            body::TaskRoundCompleted {
                task: task.clone(),
                phase: Phase::Plan,
                round,
                participants,
                status: body::TaskCompletionStatus::Pending,
                next: None,
                disposition: Some(body::PlanDisposition::NoWork {}),
                proposal: None,
            },
            FactCause::Pending(targeted),
        )
        .expect("legacy barrier");
    let phased = write
        .fact(
            body::TaskPhased {
                task: task.clone(),
                phase: Phase::Review,
            },
            FactCause::Pending(barrier),
        )
        .expect("legacy phase advance");
    let mut workflow = heads.workflow.body.clone();
    workflow.phase = Phase::Review;
    write.workflow_head(task, phased, move |_| workflow);
    assert!(matches!(
        bus.commit(write).expect("legacy barrier commits"),
        CommitOutcome::Committed(_)
    ));
}
