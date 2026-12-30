use super::*;

#[test]
fn a_claim_recruits_distinct_lanes_and_each_offer_settles_independently() {
    let (root, bus, epoch, seats) = team_fixture("invite-exclusive", 3);
    let joining = joining(&root);
    prove_addresses(&bus, epoch, &seats);
    let task = claimed(&bus, epoch, &seats[0], "INVITE-single1");
    let first_address = address(&bus, epoch, &seats[1]);
    let named = |recipient| invite(&bus, (epoch, &joining), &seats[0], &task, Some(recipient));
    let unaddressed = || invite(&bus, (epoch, &joining), &seats[0], &task, None);
    let first = delivered(named(first_address));
    let first_key = invited_key(&first);
    assert_eq!(
        refusal_reason(&named(first_address)),
        "task::invite-outstanding"
    );
    let second = delivered(unaddressed());
    assert_eq!((first.lane, second.lane), (seats[1].lane, seats[2].lane));
    let second_key = invited_key(&second);
    assert_eq!(refusal_reason(&unaddressed()), "task::invite-none");
    let staffing = || {
        (
            target_of(&bus, epoch, &task),
            active_claims(&bus, epoch, &task),
        )
    };
    assert_eq!(staffing(), (1, 1));
    decline(&bus, second_key, second.lane, epoch);
    assert_eq!(staffing(), (1, 1));
    assert_eq!(
        refusal_reason(&named(first_address)),
        "task::invite-outstanding"
    );
    let replacement = delivered(unaddressed());
    let replacement_key = invited_key(&replacement);
    assert_eq!(replacement.lane, seats[2].lane);
    assert_ne!(replacement_key, second_key);
    assert_eq!(staffing(), (1, 1));
    for (seat, key, staffing_after) in [
        (&seats[1], first_key, (2, 2)),
        (&seats[2], replacement_key, (3, 3)),
    ] {
        assert_committed(invited_join(
            &bus,
            epoch,
            seat,
            &task,
            key,
            steering(&bus, key).directive,
        ));
        assert_eq!(staffing(), staffing_after);
    }
    clean(&root, bus);
}

#[test]
fn overlapping_retained_offers_to_the_same_lane_cannot_choose_a_winner() {
    let (root, bus, epoch, seats) = team_fixture("invite-overlap", 2);
    prove_addresses(&bus, epoch, &seats);
    let task = claimed(&bus, epoch, &seats[0], "INVITE-overlap1");
    let first = send_invitation(&bus, epoch, &seats[0], &seats[1], &task, "1kLGp2NTx");
    let second = send_invitation(&bus, epoch, &seats[0], &seats[1], &task, "1kLGp2NWx");
    for (key, directive) in [("1kLGp2NTx", first), ("1kLGp2NWx", second)] {
        assert_eq!(
            refusal_reason(&invited_join(&bus, epoch, &seats[1], &task, key, directive)),
            "task::invite-outstanding"
        );
    }
    assert_eq!(
        (
            target_of(&bus, epoch, &task),
            active_claims(&bus, epoch, &task)
        ),
        (1, 1)
    );
    decline(&bus, "1kLGp2NTx", seats[1].lane, epoch);
    assert_committed(invited_join(
        &bus,
        epoch,
        &seats[1],
        &task,
        "1kLGp2NWx",
        second,
    ));
    assert_eq!(
        (
            target_of(&bus, epoch, &task),
            active_claims(&bus, epoch, &task)
        ),
        (2, 2)
    );
    clean(&root, bus);
}

#[test]
fn competing_publications_recheck_recipient_exclusivity_inside_the_writer() {
    let (root, bus, epoch, seats) = team_fixture("invite-competing", 3);
    prove_addresses(&bus, epoch, &seats);
    let task = claimed(&bus, epoch, &seats[0], "INVITE-compete1");
    let snapshot = crate::board_command::read_guard::validated_working_snapshot_for_tasks(
        &bus,
        None,
        Actor::Lane(seats[0].lane),
        &[task.born().unwrap()],
    )
    .unwrap();
    let entry = snapshot
        .entries
        .iter()
        .find(|entry| entry.handle() == &task)
        .unwrap();
    let claim = entry
        .claim_of(&Actor::Lane(seats[0].lane))
        .unwrap()
        .claimed();
    let authority =
        crate::board_command::read_guard::AskingOffer::new(&snapshot, entry, seats[0].lane, claim);
    let at = fixture_instant("competing offers");
    let prepare = |recipient: &Seat| {
        authority.admit(&bus, recipient.lane, None, at).unwrap();
        let origin = format!("task:{}", entry.born())
            .parse::<wire::Origin>()
            .unwrap();
        let mut write = JournalWrite::new(
            Actor::Lane(seats[0].lane),
            origin.clone(),
            at,
            Producer::CommandDoor,
        );
        authority.guard(&mut write, recipient.lane, None, at);
        crate::resident::append_task_invitation(
            &bus,
            origin,
            &mut write,
            crate::resident::TaskInvitation {
                task: entry.born(),
                phase: &entry.workflow().phase,
                generation: entry.workflow().generation,
                inviter: seats[0].lane,
                inviter_address: address(&bus, epoch, &seats[0]),
                inviter_claim: claim,
                recipient: recipient.lane,
                recipient_occupant: recipient.occupant,
                residency: snapshot.answer.residency.position,
                epoch,
                text: "Join the held task".to_owned(),
            },
            at,
        )
        .unwrap();
        write
    };
    let first = prepare(&seats[1]);
    let duplicate = prepare(&seats[1]);
    let distinct = prepare(&seats[2]);
    assert!(matches!(
        bus.commit(first).unwrap(),
        CommitOutcome::Committed(_)
    ));
    match bus.commit(duplicate).unwrap() {
        CommitOutcome::Refused(refused) => assert_eq!(refused.reason(), "task::invite-outstanding"),
        other => panic!("a competing offer must refuse before publication: {other:?}"),
    }
    assert!(matches!(
        bus.commit(distinct).unwrap(),
        CommitOutcome::Committed(_)
    ));
    assert_eq!(
        detail_invitations(&bus, &task)
            .iter()
            .map(|offer| offer.recipient)
            .collect::<Vec<_>>(),
        vec![seats[1].lane, seats[2].lane]
    );
    clean(&root, bus);
}

#[test]
fn each_asking_claim_can_have_its_own_offer() {
    let (root, bus, epoch, seats) = team_fixture("invite-independent", 4);
    let joining = joining(&root);
    prove_addresses(&bus, epoch, &seats);
    let task = claimed(&bus, epoch, &seats[0], "INVITE-independent1");
    let key = "1kLGp2NVx";
    let directive = send_invitation(&bus, epoch, &seats[0], &seats[1], &task, key);
    assert_committed(invited_join(&bus, epoch, &seats[1], &task, key, directive));
    let first = delivered(invite(
        &bus,
        (epoch, &joining),
        &seats[0],
        &task,
        Some(address(&bus, epoch, &seats[2])),
    ));
    let second = delivered(invite(
        &bus,
        (epoch, &joining),
        &seats[1],
        &task,
        Some(address(&bus, epoch, &seats[3])),
    ));
    assert_eq!((first.lane, second.lane), (seats[2].lane, seats[3].lane));
    for (answer, recipient) in [(&first, &seats[2]), (&second, &seats[3])] {
        let key = invited_key(answer);
        assert_committed(invited_join(
            &bus,
            epoch,
            recipient,
            &task,
            key,
            steering(&bus, key).directive,
        ));
    }
    assert_eq!(
        (
            target_of(&bus, epoch, &task),
            active_claims(&bus, epoch, &task)
        ),
        (4, 4)
    );
    clean(&root, bus);
}
