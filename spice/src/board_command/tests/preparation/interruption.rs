//! Staffing changes cannot submit a Design; recovered researchers still validate.

use super::*;
use crate::board_command::tests::completion_target::set_target;

#[test]
fn a_surviving_researcher_keeps_their_empty_pass_rationale_after_authorized_retargeting() {
    for departure in ["arrive", "free", "lapse"] {
        let (root, bus, epoch, seats) = fixture("shared-design-evidence", 2);
        let design = add_controller(&bus, epoch, "Shared Design", wire::TaskIntent::Design, None);
        capture_design(&bus, epoch, &seats[0], &design);
        let researcher = Actor::Lane(seats[1].lane);
        let joining = board(&bus, epoch, researcher.clone());
        let (kind, expected, body) =
            crate::board_command::direct_join_request(&joining, design.clone())
                .expect("second researcher can join");
        assert_committed(issue(
            &bus,
            epoch,
            researcher.clone(),
            kind,
            expected,
            &body,
        ));
        cover_questions(&bus, epoch, &seats[1], &design);
        post_observation(
            &bus,
            epoch,
            researcher.clone(),
            &design,
            "Existing work delivers the purpose; nothing else is needed.",
        );
        match departure {
            "arrive" => {
                assert_committed(complete_share(&bus, epoch, &seats[0], &design));
            }
            "free" => {
                free_active(&bus, epoch, &Actor::Lane(seats[0].lane), &seats[0], &design);
            }
            _ => lapse_claim(&bus, epoch, &seats[0], &design),
        }
        let board_before = board(&bus, epoch, researcher.clone());
        let held = at(&board_before, &design);
        assert!(held.held_by(&researcher).is_some());
        assert_eq!(held.design_cycle.horizon, None, "{departure}");
        assert_eq!(held.completion.body.target(&wire::Phase::Design).get(), 2);
        if departure != "arrive" {
            assert_committed(set_target(
                &bus,
                epoch,
                &Actor::TEST_PRINCIPAL,
                &design,
                ("design", 1),
            ));
            let retargeted = board(&bus, epoch, Actor::TEST_PRINCIPAL);
            assert!(at(&retargeted, &design).design_cycle.pass.is_none());
        }
        assert_committed(complete_share(&bus, epoch, &seats[1], &design));
        let submitted = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        let pass = &at(&submitted, &design).design_cycle;
        assert!(
            pass.pass.is_some(),
            "{departure} permits a final submission"
        );
        assert_eq!(pass.opened, None, "{departure} did not move its opening");
        clean(&root, bus);
    }
}

#[test]
fn replay_distinguishes_filling_a_design_seat_from_a_full_steal() {
    use super::super::room::design_standing::win_named;

    for full in [false, true] {
        let (root, bus, epoch, seats) = fixture("design-steal-boundary", 3);
        let design = add_controller(&bus, epoch, "Staged Design", wire::TaskIntent::Design, None);
        assert_committed(set_target(
            &bus,
            epoch,
            &Actor::TEST_PRINCIPAL,
            &design,
            ("design", 2),
        ));
        capture_design(&bus, epoch, &seats[0], &design);
        assert_committed(win_named(&bus, epoch, &seats[1], &design, "steal"));
        if full {
            assert_committed(win_named(&bus, epoch, &seats[2], &design, "steal"));
        }
        bus.shutdown().expect("fixture bus stops");
        let journal =
            journal::Journal::open(root.join("authority.sqlite3")).expect("fixture opens again");
        let bus = Bus::start(journal).expect("fixture replays retained claims");
        let departing = &seats[if full { 2 } else { 1 }];
        lapse_claim(&bus, epoch, departing, &design);
        let held = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert_eq!(at(&held, &design).design_cycle.horizon, None);
        free_active(&bus, epoch, &Actor::Lane(seats[0].lane), &seats[0], &design);
        assert_conclusion_refused(&bus, epoch, &design, "last holder left after a steal");
        clean(&root, bus);
    }
}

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
        if matches!(event, "free" | "lapse") {
            assert_eq!(pass.completion.body.round, round);
            assert_eq!(pass.completion.body.arrivals.len(), 1);
            assert_eq!(pass.completion.body.target(&wire::Phase::Design).get(), 2);
        } else {
            assert_ne!(pass.completion.body.round, round);
            assert!(pass.completion.body.arrivals.is_empty());
        }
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
