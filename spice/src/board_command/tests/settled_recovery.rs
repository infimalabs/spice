use super::*;

#[test]
fn settled_recovery_requires_its_task_worktree_and_a_new_seat() {
    let (root, bus, epoch, seats) = fixture("settled-recovery", 1);
    let lane = Actor::Lane(seats[0].lane);
    let target = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "RECOVER-settled",
        "Recover an adoption after settlement",
        Some("todo,review"),
    );
    let other = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "RECOVER-other",
        "Leave unrelated adoption untouched",
        Some("todo"),
    );
    let available = board(&bus, epoch, lane.clone());
    let sealed = recovery_preflight(&available, &target)
        .expect("capture preflight")
        .seal(GitBoundary {
            head: "synchronized-head".to_owned(),
            integrated: "synchronized-head".to_owned(),
            upstream: None,
            upstream_head: None,
            local_commits: 0,
        });
    let mut prior_seat = sealed.clone();
    prior_seat.occupant = uuid(100_001);
    assert!(matches!(
        settled_recovery_authority(&available, &target, &prior_seat, &root),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::recovery-target-live"
    ));

    assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskClose,
        transition_witnesses(at(&available, &target)),
        &TaskClose {
            task: target.clone(),
            validation: "The operator settled the work".to_owned(),
            force_claimed: false,
        },
    ));
    let settled = board(&bus, epoch, lane.clone());
    for (task, seal, path, expected) in [
        (
            &target,
            &sealed,
            root.as_ref(),
            "git::recovery-seat-unchanged",
        ),
        (
            &other,
            &prior_seat,
            root.as_ref(),
            "git::recovery-target-mismatch",
        ),
        (
            &target,
            &prior_seat,
            Path::new("unrelated-worktree"),
            "git::recovery-actor-moved",
        ),
    ] {
        let result = settled_recovery_authority(&settled, task, seal, path);
        assert!(matches!(result, Err(Outcome::Refusal(refusal)) if refusal.reason() == expected));
    }
    let principal = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(matches!(
        settled_recovery_authority(&principal, &target, &prior_seat, &root),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::recovery-actor-moved"
    ));
    let observed = settled_recovery_authority(&settled, &target, &prior_seat, &root)
        .expect("the same lane's new occupant can retain the settled adoption");
    assert_eq!(observed.statement.body.born, sealed.task);
    let mut prior_epoch = sealed;
    prior_epoch.epoch = uuid(100_002);
    assert_eq!(
        settled_recovery_authority(&settled, &target, &prior_epoch, &root)
            .expect("a new epoch also strands the adoption")
            .statement
            .body
            .handle,
        target
    );

    claim_task(&bus, epoch, &seats[0], &lane, &other);
    let held = board(&bus, epoch, lane);
    assert!(matches!(
        settled_recovery_authority(&held, &target, &prior_seat, &root),
        Err(Outcome::Refusal(refusal)) if refusal.reason() == "git::recovery-target-live"
    ));
    clean(&root, bus);
}
