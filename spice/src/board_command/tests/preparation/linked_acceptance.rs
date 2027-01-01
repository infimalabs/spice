//! Ordinary prerequisites and dependents do not supply a Design's acceptance.

use super::*;

/// A Design without its own terms starts submitted in Draft.
fn add_unaccepted_design(bus: &Bus, epoch: CanonicalUuid, name: &str) -> TaskHandle {
    let born = stamp(name);
    let design = TaskHandle::for_topic(
        &"/board/test".parse::<wire::Topic>().expect("fixture topic"),
        &born,
    );
    assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskAdd,
        vec![Witness::Absence { task: born }],
        &TaskAdd {
            intent: Some(wire::TaskIntent::Design),
            topic: Some("/board/test".parse().expect("fixture topic")),
            origin: Some(fixture_origin()),
            flow: Some("design".to_owned()),
            ..adding(name.to_owned(), "This work keeps the fixture honest.")
        },
    ));
    wake_design(bus, epoch, &design);
    design
}

/// Complete `task`'s held phase from `seat`: a draft's holder advances it,
/// an activated single phase settles.
fn done(bus: &Bus, epoch: CanonicalUuid, seat: &Seat, task: &TaskHandle) -> Outcome<CommandAnswer> {
    let held = board(bus, epoch, Actor::Lane(seat.lane));
    issue(
        bus,
        epoch,
        Actor::Lane(seat.lane),
        CommandKind::TaskDone,
        progress_witnesses(&held, at(&held, task), seat.lane, seat.occupant, false)
            .expect("held work has progress witnesses"),
        &TaskDone {
            design_outcome: None,
            operation: Some(completion_operation()),
            ..finished(task, "the accepted behavior is verified")
        },
    )
}

/// The draft advance refused for want of acceptance leaves the Design in
/// draft under its holder's live claim.
fn assert_stays_in_draft(bus: &Bus, epoch: CanonicalUuid, seat: &Seat, design: &TaskHandle) {
    let refused = done(bus, epoch, seat, design);
    assert!(
        matches!(&refused, Outcome::Refusal(refusal) if refusal.reason() == "task::term-missing"),
        "{refused:?}"
    );
    let view = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&view, design);
    assert!(heads.workflow.body.is_draft());
    assert!(heads.design_cycle.pass.is_none());
    assert!(
        heads
            .latest_claim()
            .map(|held| &held.claim)
            .is_some_and(|claim| {
                claim.body.disposition == ClaimDisposition::Active
                    && claim.body.actor == Actor::Lane(seat.lane)
            })
    );
}

#[test]
fn a_dependency_cannot_supply_a_designs_acceptance_in_either_direction() {
    for reverse in [false, true] {
        let (root, bus, epoch, seats) = fixture("design-dependency-acceptance", 1);
        let other = add_task_with_term(
            &bus,
            epoch,
            "LINKED-other",
            "Accepted work",
            "/board/test",
            Some("todo"),
            &["the independent behavior is verified"],
        );
        let design = add_unaccepted_design(&bus, epoch, "Unspecified Design");
        capture_for(&bus, epoch, &seats[0], &design);
        if reverse {
            connect_child(&bus, epoch, &other, &design);
        } else {
            connect_child(&bus, epoch, &design, &other);
        }
        assert_stays_in_draft(&bus, epoch, &seats[0], &design);
        clean(&root, bus);
    }
}
