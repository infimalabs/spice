//! Staffing changes cannot submit a Design; recovered researchers still validate.

use super::*;
use crate::board_command::tests::completion_target::set_target;

#[test]
fn only_a_validated_arrival_submits_after_design_staffing_interruptions() {
    for event in ["free", "lapse", "retarget", "retarget while held", "defer"] {
        let (root, bus, epoch, seats) = fixture("design-interrupted-pass", 3);
        let design = add_controller(
            &bus,
            epoch,
            "Interrupted Design",
            wire::TaskIntent::Design,
            None,
        );
        let output = add_plan_output(&bus, epoch, &design, "Interruptible output");
        let retarget = |target| {
            assert_committed(set_target(
                &bus,
                epoch,
                &Actor::TEST_PRINCIPAL,
                &design,
                ("design", target),
            ));
        };
        if event.starts_with("retarget") || event == "defer" {
            retarget(2);
        }
        capture_design(&bus, epoch, &seats[0], &design);
        let holder = Actor::Lane(seats[1].lane);
        let joining = board(&bus, epoch, holder.clone());
        let (kind, expected, body) =
            crate::board_command::direct_join_request(&joining, design.clone())
                .expect("second researcher can join the pass");
        assert_committed(issue(&bus, epoch, holder.clone(), kind, expected, &body));
        post_observation(
            &bus,
            epoch,
            holder.clone(),
            &design,
            "Candidate scope under investigation.",
        );
        let room = room_head(&bus, &design);
        assert_committed(complete_share(&bus, epoch, &seats[0], &design));
        let waiting = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        let round = at(&waiting, &design).completion.body.round;
        assert_eq!(at(&waiting, &design).completion.body.arrivals.len(), 1);

        if event == "retarget while held" {
            retarget(1);
            let held = board(&bus, epoch, holder.clone());
            assert_eq!(at(&held, &design).completion.body.round, round);
            assert_eq!(at(&held, &design).completion.body.arrivals.len(), 1);
        }
        match event {
            "lapse" => lapse_claim(&bus, epoch, &seats[1], &design),
            "defer" => {
                retarget(1);
                defer_holder(&bus, epoch, &design, &seats[1]);
                wake_design(&bus, epoch, &design);
            }
            _ => free_active(&bus, epoch, &holder, &seats[1], &design),
        }
        if event == "retarget" {
            let still_open = board(&bus, epoch, Actor::TEST_PRINCIPAL);
            assert_eq!(at(&still_open, &design).completion.body.round, round);
            retarget(1);
        }

        assert_conclusion_refused(&bus, epoch, &design, event);

        let resumed = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        let pass = at(&resumed, &design);
        assert!(
            pass.design_cycle.pass.is_none(),
            "{event} never offers a decision"
        );
        assert!(pass.workflow.body.status.is_pending());
        assert_ne!(
            pass.completion.body.round, round,
            "{event} leaves a free seat"
        );
        assert!(pass.completion.body.arrivals.is_empty());
        let draft = &at(&resumed, &output).workflow.body;
        assert!(draft.is_draft() && draft.status.is_pending());
        assert_eq!(room_head(&bus, &design), room);
        assert_eq!(
            refusal_reason(&decide(
                &bus,
                epoch,
                &design,
                1,
                DecisionOutcome::Concluded { note: None }
            )),
            "preparation::pass-open"
        );
        capture_for(&bus, epoch, &seats[2], &design);
        assert_eq!(
            refusal_reason(&complete_share(&bus, epoch, &seats[2], &design)),
            "preparation::questions-uncovered"
        );
        assert_committed(end_pass(&bus, epoch, &seats[2], &design));
        let submitted = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&submitted, &design).design_cycle.pass.is_some());
        assert_committed(select_outputs(&bus, epoch, &design, &[&output], 1));
        let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&released, &output).workflow.body.is_activated());
        clean(&root, bus);
    }
}

fn assert_conclusion_refused(bus: &Bus, epoch: CanonicalUuid, design: &TaskHandle, event: &str) {
    for conclusion in [
        done_conclusion(),
        body::DesignConclusion::Collapsed {
            reason: "the premise failed".to_owned(),
        },
    ] {
        assert_eq!(
            refusal_reason(&conclude(
                bus,
                epoch,
                Actor::TEST_PRINCIPAL,
                design,
                conclusion,
            )),
            "task::conclude-pass-interrupted",
            "{event} cannot authorize direct conclusion"
        );
    }
}

fn defer_holder(bus: &Bus, epoch: CanonicalUuid, design: &TaskHandle, seat: &Seat) {
    let actor = Actor::Lane(seat.lane);
    let visible = board(bus, epoch, actor.clone());
    let row = at(&visible, design);
    let held = row.held_by(&actor).expect("holder sees its own claim");
    let born = &row.statement.body.born;
    let expected = vec![
        workflow_witness(row),
        deferral_witness(row),
        held.witness(born),
        held.lease_witness(born).expect("holder sees its own lease"),
        residency(&visible, seat),
    ];
    let command = fixture_command(
        epoch,
        actor,
        CommandKind::TaskDefer,
        expected,
        &TaskDefer {
            task: design.clone(),
            wait: Instant::indefinite(),
        },
    );
    let wire::intent::Intent::TaskDefer(request) = command.body() else {
        panic!("fixture command carries a deferral");
    };
    assert_committed(
        crate::board_command::task_defer(bus, &command, request, None, &steer::Config::default()).0,
    );
}
