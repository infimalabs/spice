use super::*;

fn done_command(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    task: &TaskHandle,
) -> (wire::AdmittedCommand, TaskDone) {
    let lane = Actor::Lane(seat.lane);
    let held = board(bus, epoch, lane.clone());
    let done = TaskDone {
        task: task.clone(),
        validation: "the remote answered".to_owned(),
        disposition: None,
        operation: Some(completion_operation()),
    };
    let expected = progress_witnesses(&held, at(&held, task), seat.lane, seat.occupant, false)
        .expect("completion witnesses");
    let command = fixture_command(epoch, lane, CommandKind::TaskDone, expected, &done);
    (command, done)
}

fn published() -> CompletionGit {
    CompletionGit {
        parked: None,
        published: Some(body::GitBoundary {
            head: "lane-head".to_owned(),
            integrated: "integrated-head".to_owned(),
            upstream: None,
            upstream_head: None,
            local_commits: 1,
        }),
    }
}

fn phase(bus: &Bus, epoch: CanonicalUuid, task: &TaskHandle) -> String {
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    at(&view, task).workflow.body.phase.to_string()
}

/// A resident completion first defers its remote Git step and records
/// nothing. Another lane's command commits meanwhile without invalidating the
/// step. A failed step answers its own refusal and records nothing; a
/// successful one completes the phase.
#[test]
fn a_completion_records_only_after_its_remote_step_succeeds() {
    let (root, bus, epoch, seats) = fixture("remote-step", 2);
    let task = add_task_with_term(
        &bus,
        epoch,
        "REMOTE-1kRemote1",
        "Complete after the remote answers",
        "/board/test",
        Some("todo,review"),
        &["the remote answered"],
    );
    let other = add_task_with_term(
        &bus,
        epoch,
        "REMOTE-1kRemote2",
        "Claim while a peer waits on its remote",
        "/board/test",
        Some("todo,review"),
        &["the peer was answered"],
    );
    claim_task(&bus, epoch, &seats[0], &Actor::Lane(seats[0].lane), &task);
    let (command, done) = done_command(&bus, epoch, &seats[0], &task);
    let repository = Repository::discover(&root).expect("fixture repository resolves");
    let remote = RemoteSteps::default();
    let resident = Some(host(&repository).with_remote(&remote));

    let before = bus.cursor().expect("cursor reads");
    let deferred = task_done(&bus, &command, &done, resident);
    let step = remote
        .take_deferred()
        .unwrap_or_else(|| panic!("the completion defers its remote step: {deferred:?}"));
    assert_eq!(bus.cursor().expect("cursor reads"), before);

    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &other);
    let after_peer = bus.cursor().expect("cursor reads");
    assert_ne!(
        after_peer, before,
        "the peer's claim commits while the step waits"
    );

    let failure = refusal("git::publish-rejected", None, "integrate and retry");
    remote.offer(Finished::completion_of(&step, Err(failure.clone())));
    let refused = task_done(&bus, &command, &done, resident);
    assert!(
        matches!(
            (&refused, &failure),
            (Outcome::Refusal(answered), Outcome::Refusal(raised))
                if answered.reason() == raised.reason()
        ),
        "a failed step answers its own refusal: {refused:?}"
    );
    assert!(remote.take_deferred().is_none());
    assert!(remote.take_unconsumed().is_none());
    assert_eq!(bus.cursor().expect("cursor reads"), after_peer);
    assert_eq!(phase(&bus, epoch, &task), "todo");

    remote.offer(Finished::completion_of(&step, Ok(published())));
    assert_committed(task_done(&bus, &command, &done, resident));
    assert!(remote.take_unconsumed().is_none());
    assert_eq!(phase(&bus, epoch, &task), "review");
    clean(&root, bus);
}

fn holder(bus: &Bus, epoch: CanonicalUuid, task: &TaskHandle) -> Option<Actor> {
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    at(&view, task)
        .latest_claim()
        .map(|held| &held.claim.body)
        .filter(|claim| claim.disposition == ClaimDisposition::Active)
        .map(|claim| claim.actor.clone())
}

/// A resident's explicit claim first defers its remote Git preparation and
/// records nothing. Another lane's command commits meanwhile. A finished step
/// that is not this claim's own is left unconsumed while the claim waits on a
/// fresh step; its own preparation records the claim.
#[test]
fn a_claim_records_only_with_its_own_remote_preparation() {
    let (root, bus, epoch, seats) = fixture("remote-claim", 2);
    let task = add_task_with_term(
        &bus,
        epoch,
        "REMOTE-1kRemote3",
        "Claim after the remote answers",
        "/board/test",
        Some("todo,review"),
        &["the remote answered"],
    );
    let other = add_task_with_term(
        &bus,
        epoch,
        "REMOTE-1kRemote4",
        "Claim while a peer's claim waits on its remote",
        "/board/test",
        Some("todo,review"),
        &["the peer was answered"],
    );
    let lane = Actor::Lane(seats[0].lane);
    let available = board(&bus, epoch, lane.clone());
    let command = fixture_command(
        epoch,
        lane.clone(),
        CommandKind::ClaimWin,
        claim_expected(&available, &task, &seats[0]),
        &next_rule(),
    );
    let repository = Repository::discover(&root).expect("fixture repository resolves");
    let remote = RemoteSteps::default();
    let resident = Some(host(&repository).with_remote(&remote));
    let claim = || {
        dispatch_with_repository(
            &bus,
            &command,
            resident,
            &board::NextConfig::default(),
            None,
        )
        .expect("board command owns claims")
    };

    let before = bus.cursor().expect("cursor reads");
    let deferred = claim();
    let step = remote
        .take_deferred()
        .unwrap_or_else(|| panic!("the claim defers its remote preparation: {deferred:?}"));
    assert_eq!(bus.cursor().expect("cursor reads"), before);

    // The allocator ranks `task` first for every lane, so the peer names its
    // own task.
    let peer = Actor::Lane(seats[1].lane);
    let visible = board(&bus, epoch, peer.clone());
    let heads = at(&visible, &other);
    let capture: Name = "capture".parse().expect("claim rule");
    assert_committed(issue(
        &bus,
        epoch,
        peer,
        CommandKind::ClaimWin,
        vec![
            statement_witness(heads),
            workflow_witness(heads),
            claim_witness(heads),
            Witness::Eligibility {
                rule: capture.clone(),
            },
            residency(&visible, &seats[1]),
        ],
        &ClaimWin {
            rule: capture,
            recovery: None,
        },
    ));
    let after_peer = bus.cursor().expect("cursor reads");
    assert_ne!(
        after_peer, before,
        "the peer's claim commits while the step waits"
    );

    remote.offer(Step::substitute(|| {}).run());
    let stale = claim();
    assert!(
        remote.take_deferred().is_some(),
        "a claim given another step's result waits on its own: {stale:?}"
    );
    assert!(remote.take_unconsumed().is_some());
    assert_eq!(bus.cursor().expect("cursor reads"), after_peer);
    assert_eq!(holder(&bus, epoch, &task), None);

    let prepared = spice::task_git::ClaimPreparation::observed(body::GitBoundary {
        head: "lane-head".to_owned(),
        integrated: "integrated-head".to_owned(),
        upstream: None,
        upstream_head: None,
        local_commits: 0,
    });
    remote.offer(Finished::claim_of(&step, Ok(prepared)));
    assert_committed(claim());
    assert!(remote.take_unconsumed().is_none());
    assert_eq!(holder(&bus, epoch, &task), Some(lane));
    clean(&root, bus);
}
