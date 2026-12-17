use super::*;

#[test]
fn capture_recovery_follows_the_outgoing_claim_not_the_newest_claim() {
    let (root, bus, epoch, seats) = fixture("parallel-capture", 4);
    let task = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "JOIN-capture1",
        "Recover each participant's capture independently",
        Some("todo"),
    );
    assert_committed(set_target(
        &bus,
        epoch,
        &Actor::TEST_PRINCIPAL,
        &task,
        ("todo", 3),
    ));
    let oldest = Actor::Lane(seats[0].lane);
    claim_task(&bus, epoch, &seats[0], &oldest, &task);
    assert_committed(direct_join(&bus, epoch, &seats[1], &task));
    let source = root.join("oldest-source");
    lapse_claim_with_capture(
        &bus,
        epoch,
        &seats[0],
        &task,
        Err(body::TaskCaptureFailure {
            worktree: Some(source.to_string_lossy().into_owned()),
            reason: "source could not be copied".to_owned(),
        }),
    );
    let snapshot = validated_snapshot(&bus, None, Actor::Spice).expect("board reads after lapse");
    let row = at(&snapshot.answer, &task);
    let [old] = row.capture_failures.as_slice() else {
        panic!("one failed capture survives the newer active claim");
    };
    assert_eq!(old.lane, seats[0].lane);
    assert!(row.held_by(&Actor::Lane(seats[1].lane)).is_some());
    let unrelated = root.join("different-worktree");
    assert!(holder_work::guard_destination(&snapshot, old.lane, &unrelated).is_err());
    assert!(holder_work::guard_destination(&snapshot, seats[2].lane, &source).is_err());
    assert!(holder_work::guard_destination(&snapshot, seats[2].lane, &unrelated).is_ok());

    record_claim(&bus, epoch, &seats[2], row, None);
    let after_new_win = board(&bus, epoch, oldest.clone());
    let row = at(&after_new_win, &task);
    assert_eq!(row.capture_failures.as_slice(), std::slice::from_ref(old));
    assert!(
        row.claims
            .iter()
            .all(|claim| claim.claim.body.claimed != old.claimed)
    );

    lapse_claim_with_capture(
        &bus,
        epoch,
        &seats[1],
        &task,
        Err(body::TaskCaptureFailure {
            worktree: None,
            reason: "this participant's worktree was unavailable".to_owned(),
        }),
    );
    let before_retry = validated_snapshot(&bus, None, oldest).expect("board reads both failures");
    let row = at(&before_retry.answer, &task);
    assert_eq!(row.capture_failures.len(), 2);
    let entry = before_retry
        .entries
        .iter()
        .find(|entry| entry.born() == &row.statement.body.born)
        .expect("task is still pending");
    assert!(matches!(holder_work::select_retry(&before_retry, entry),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::handoff-ambiguous"
    ));
    let destination = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "JOIN-recovery",
        "Recover one interrupted task's work",
        Some("todo"),
    );
    lapse_claim_carrying(&bus, epoch, &seats[2], &task, None);
    settle_capture_source(&bus, epoch, &task);
    let ready = validated_snapshot(&bus, None, Actor::Spice).expect("read after settlement");
    let destination_row = at(&ready.answer, &destination);
    assert!(!at(&ready.answer, &task).workflow.body.status.is_pending());
    let entry = ready
        .entries
        .iter()
        .find(|entry| entry.born() == &destination_row.statement.body.born)
        .expect("destination is ready");
    let (original, capture) =
        holder_work::explicit_capture(&ready, entry, old.lapse).expect("choose the old source");
    assert_eq!(
        original,
        &task.born().expect("original task has a birth stamp")
    );
    assert!(matches!(capture, holder_work::ExactCapture::Failed(capture) if capture == old));
    assert!(matches!(
        holder_work::explicit_capture(&ready, entry, old.claimed),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::handoff-not-retained"
    ));

    record_claim(&bus, epoch, &seats[3], destination_row, Some(old.lapse));
    let after = validated_snapshot(&bus, None, Actor::Spice).expect("board reads after retry");
    assert!(matches!(
        holder_work::explicit_capture(&after, entry, old.lapse),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::handoff-not-retained"
    ));
    let row = at(&after.answer, &task);
    let [remaining] = row.capture_failures.as_slice() else {
        panic!("only the other claim's failure remains");
    };
    assert_eq!(remaining.lane, seats[1].lane);
    assert!(holder_work::guard_destination(&after, seats[1].lane, &unrelated).is_err());
    assert!(holder_work::guard_destination(&after, seats[0].lane, &source).is_ok());
    clean(&root, bus);
}

fn settle_capture_source(bus: &Bus, epoch: CanonicalUuid, task: &TaskHandle) {
    let visible = board(bus, epoch, Actor::TEST_PRINCIPAL);
    assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskClose,
        transition_witnesses(at(&visible, task)),
        &TaskClose {
            task: task.clone(),
            validation: "settled without the interrupted work".to_owned(),
            force_claimed: false,
        },
    ));
}

#[test]
fn parked_work_from_an_older_lapse_waits_for_its_exact_replay() {
    let (root, bus, epoch, seats) = fixture("parallel-parked", 3);
    let task = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "JOIN-parked01",
        "Replay the outgoing participant's snapshot",
        Some("todo"),
    );
    assert_committed(set_target(
        &bus,
        epoch,
        &Actor::TEST_PRINCIPAL,
        &task,
        ("todo", 2),
    ));
    let oldest = Actor::Lane(seats[0].lane);
    claim_task(&bus, epoch, &seats[0], &oldest, &task);
    assert_committed(direct_join(&bus, epoch, &seats[1], &task));
    let parked = body::TaskParkedCommits {
        baseline: "1".repeat(40),
        head: "2".repeat(40),
        commits: vec!["2".repeat(40)],
        snapshot: Some("3".repeat(40)),
    };
    lapse_claim_carrying(&bus, epoch, &seats[0], &task, Some(parked.clone()));
    let view = validated_snapshot(&bus, None, Actor::Spice).expect("board reads parked work");
    let row = at(&view.answer, &task);
    assert!(row.held_by(&Actor::Lane(seats[1].lane)).is_some());
    let entry = view
        .entries
        .iter()
        .find(|entry| entry.born() == &row.statement.body.born)
        .unwrap();
    let (lapse, selected) = holder_work::parked_for_claim(&view, entry)
        .unwrap()
        .unwrap();
    assert_eq!(selected, parked);
    assert_eq!(row.parked_commits.as_ref(), Some(&parked));
    let lapse = lapse.expect("restoration requires an exact receipt");

    let mut other = parked;
    other.snapshot = Some("4".repeat(40));
    lapse_claim_carrying(&bus, epoch, &seats[1], &task, Some(other.clone()));
    let view = validated_snapshot(&bus, None, Actor::Spice).expect("board reads both captures");
    let row = at(&view.answer, &task);
    let entry = view
        .entries
        .iter()
        .find(|entry| entry.born() == &row.statement.body.born)
        .unwrap();
    assert!(matches!(holder_work::parked_for_claim(&view, entry),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::handoff-ambiguous"
    ));
    let destination = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "JOIN-parked02",
        "Recover a selected parked snapshot",
        Some("todo"),
    );
    settle_capture_source(&bus, epoch, &task);
    let ready = validated_snapshot(&bus, None, Actor::Spice).expect("read after settlement");
    let visible = at(&ready.answer, &task);
    let [first, second] = visible.parked_handoffs.as_slice() else {
        panic!("both parked snapshots are independently visible");
    };
    assert_eq!((first.lapse, first.source.lane), (lapse, seats[0].lane));
    assert_eq!(second.source.lane, seats[1].lane);
    let destination_row = at(&ready.answer, &destination);
    let entry = ready
        .entries
        .iter()
        .find(|entry| entry.born() == &destination_row.statement.body.born)
        .expect("destination is ready");
    let (source, chosen) = holder_work::explicit_capture(&ready, entry, first.lapse)
        .expect("choose the original parked snapshot after settlement");
    assert_eq!(source, &visible.statement.body.born);
    assert!(matches!(chosen, holder_work::ExactCapture::Parked(snapshot) if snapshot == &selected));
    record_claim(&bus, epoch, &seats[2], destination_row, Some(first.lapse));
    let after = validated_snapshot(&bus, None, Actor::Spice).expect("read after recovery");
    assert!(
        matches!(holder_work::explicit_capture(&after, entry, first.lapse),
            Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::handoff-not-retained"
        )
    );
    assert_eq!(at(&after.answer, &task).parked_handoffs, [*second]);
    assert!(
        matches!(holder_work::explicit_capture(&after, entry, second.lapse),
            Ok((_, holder_work::ExactCapture::Parked(snapshot))) if snapshot == &other
        )
    );
    clean(&root, bus);
}

fn record_claim(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    row: &BoardTask,
    recovered_capture: Option<Seq>,
) {
    let actor = Actor::Lane(seat.lane);
    let task = &row.statement.body.born;
    let (at, expiry, maximum) = automatic_lifecycle::claim_deadlines().expect("claim lease fits");
    let origin = task_origin(task).expect("task has an origin");
    let mut write = JournalWrite::new(actor.clone(), origin, at, Producer::CommandDoor);
    board::allocate::mint(
        &mut write,
        board::allocate::Mint {
            task,
            actor: &actor,
            workflow: &row.workflow.body,
            topic: row.statement.body.topic.path.as_ref(),
            lane: seat.lane,
            occupant: seat.occupant,
            epoch,
            at,
            expiry,
            maximum,
            git: None,
            recovery: None,
            recovered_capture,
            source: body::SourceBoundary::Proven { heads: Vec::new() },
            cause: None,
        },
    )
    .expect("captured work opens a claim");
    assert!(matches!(
        bus.commit(write).expect("retry reaches journal"),
        CommitOutcome::Committed(_)
    ));
}
