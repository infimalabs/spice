use super::*;
use crate::board_command::tests::completion_target::set_target;
use crate::board_command::tests::join::invite::reseat;
use wire::rooms::{ProposalDecisionRoute, ProposalDuty};

fn seat_peer_during_last_resort_decision(
    bus: &Bus,
    epoch: CanonicalUuid,
    seats: &[Seat],
    design: &TaskHandle,
) {
    use crate::board_command::design_approval;
    let actor = Actor::Lane(seats[0].lane);
    let controller = design.born().unwrap();
    let (source, basis) = read_pass(bus, epoch, design);
    let body = PreparationDecide {
        decision: PreparationDecision {
            decision: DecisionRef {
                controller: controller.clone(),
                decision: wire::SequenceCode::new(1),
            },
            source,
            basis,
            outcome: DecisionOutcome::Returned {
                reason: "Research another outcome.".to_owned(),
            },
        },
        takeover: false,
    };
    let mut expected = transition_witnesses(at(&board(bus, epoch, actor.clone()), design));
    expected.push(Witness::Proposal {
        proposal: ProposalRef::Decision {
            decision: body.decision.decision.clone(),
        },
        head: None,
    });
    expected.push(Witness::Room {
        room: controller.clone(),
        head: body.decision.basis.room,
    });
    let command = fixture_command(
        epoch,
        actor.clone(),
        CommandKind::PreparationDecide,
        expected,
        &body,
    );
    let snapshot = bus.task_snapshot().unwrap();
    let admission = design_approval::admit(bus, &snapshot, &command, &body).unwrap();
    assert_eq!(admission.route, ProposalDecisionRoute::LastResort);
    let mut write = JournalWrite::new(
        actor.clone(),
        task_origin(&controller).unwrap(),
        fixture_instant("staged last-resort decision"),
        Producer::CommandDoor,
    );
    guard(&mut write, command.expected().to_vec());
    design_approval::guard_resolution(&mut write, &actor, &body, admission);
    write
        .fact(
            wire::rooms::PreparationDecided {
                decision: body.decision.clone(),
                route: Some(ProposalDecisionRoute::LastResort),
            },
            FactCause::Root,
        )
        .unwrap();
    write
        .command_result(
            request(&command, body),
            epoch,
            TextAnswer {
                text: "returned the Design pass".to_owned(),
            },
        )
        .unwrap();
    reseat(bus, epoch, |residency| {
        for row in residency.lanes.iter_mut().skip(1) {
            row.team = seats[0].team;
            row.occupant = None;
            row.session = None;
            row.capabilities.clear();
            row.disposition = "vacant".to_owned();
        }
    });
    assert_eq!(
        at(&board(bus, epoch, Actor::TEST_PRINCIPAL), design).design_decision_duty,
        Some(ProposalDuty::Takeover)
    );
    let count = fact_count(bus);
    assert!(
        matches!(bus.commit(write).unwrap(), CommitOutcome::Refused(refusal)
        if refusal.reason() == "preparation::decision-authority-moved")
    );
    assert_eq!(fact_count(bus), count);
}

fn return_pass(
    bus: &Bus,
    epoch: CanonicalUuid,
    design: &TaskHandle,
    actor: Actor,
    takeover: bool,
) -> Outcome<CommandAnswer> {
    decide_as(
        bus,
        epoch,
        (actor, takeover),
        design,
        1,
        read_pass(bus, epoch, design),
        DecisionOutcome::Returned {
            reason: "Investigate the alternative first.".to_owned(),
        },
    )
}

fn start_design(bus: &Bus, epoch: CanonicalUuid, author: &Seat, team: bool) -> TaskHandle {
    let actor = if team {
        Actor::Lane(author.lane)
    } else {
        Actor::TEST_PRINCIPAL
    };
    if team {
        authorize_lane_creation(bus, epoch, author);
    }
    let title = "Freeze the decision authority";
    let born = stamp(title);
    let topic = "/board/test".parse::<wire::Topic>().unwrap();
    assert_committed(issue(
        bus,
        epoch,
        actor,
        CommandKind::TaskAdd,
        vec![Witness::Absence { task: born.clone() }],
        &TaskAdd {
            intent: Some(wire::TaskIntent::Design),
            topic: Some(wire::TopicInput::Absolute(topic.clone())),
            term: vec![QUESTION.to_owned()],
            origin: Some(fixture_origin()),
            ..adding(title, "Preserve the approval role.")
        },
    ));
    let design = TaskHandle::for_topic(&topic, &born);
    capture_design(bus, epoch, author, &design);
    design
}

fn awaiting_design(bus: &Bus, epoch: CanonicalUuid, author: &Seat, team: bool) -> TaskHandle {
    let design = start_design(bus, epoch, author, team);
    add_plan_output(bus, epoch, &design, "Proposed plan");
    if team {
        add_plan_output(bus, epoch, &design, "Alternate plan");
    }
    assert_committed(end_pass(bus, epoch, author, &design));
    design
}

#[test]
fn the_operator_owner_keeps_approval_after_a_lane_submits() {
    let (root, bus, epoch, seats) = fixture("design-operator-approval", 1);
    let design = awaiting_design(&bus, epoch, &seats[0], false);
    let detail = |actor| {
        let Outcome::Reply(Reply {
            body: CommandAnswer::TaskDetail(answer),
            ..
        }) = issue(
            &bus,
            epoch,
            actor,
            CommandKind::TaskDetail,
            Vec::new(),
            &wire::intent::TaskDetail {
                task: design.born().unwrap(),
            },
        )
        else {
            panic!("a pending proposal can be read");
        };
        answer.task.design_decision_duty
    };
    assert_eq!(detail(Actor::TEST_PRINCIPAL), Some(ProposalDuty::Owner));
    assert_eq!(
        detail(Actor::Lane(seats[0].lane)),
        Some(ProposalDuty::AwaitingOwner)
    );
    let author = Actor::Lane(seats[0].lane);
    assert_eq!(
        refusal_reason(&return_pass(&bus, epoch, &design, author, false)),
        "preparation::decision-not-authorized"
    );
    assert_eq!(
        refusal_reason(&return_pass(
            &bus,
            epoch,
            &design,
            Actor::TEST_PRINCIPAL,
            true
        )),
        "preparation::decision-not-authorized"
    );
    assert_committed(return_pass(
        &bus,
        epoch,
        &design,
        Actor::TEST_PRINCIPAL,
        false,
    ));
    clean(&root, bus);
}

#[test]
fn team_approval_reaches_a_new_peer_without_a_claim_and_excludes_its_author() {
    let (root, bus, epoch, seats) = fixture("design-peer-approval", 3);
    let design = awaiting_design(&bus, epoch, &seats[0], true);
    let author = Actor::Lane(seats[0].lane);
    let peer = Actor::Lane(seats[2].lane);
    let before = at(&board(&bus, epoch, author.clone()), &design)
        .completion
        .clone();
    assert!(matches!(
        next_board(&bus, epoch, author.clone()).next,
        Some(NextWorkState::DesignDecision {
            duty: ProposalDuty::LastResort,
            ..
        })
    ));
    assert_eq!(
        at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &design).design_decision_duty,
        Some(ProposalDuty::TakeoverWithoutPeer)
    );
    assert_eq!(
        refusal_reason(&return_pass(&bus, epoch, &design, peer.clone(), false)),
        "preparation::decision-not-authorized"
    );
    seat_peer_during_last_resort_decision(&bus, epoch, &seats, &design);
    crate::resident::assert_design_decision_wake(
        &bus.task_snapshot().unwrap(),
        seats[1].lane,
        Some(seats[2].lane),
    );
    let count = fact_count(&bus);
    assert_eq!(
        refusal_reason(&return_pass(&bus, epoch, &design, author, false)),
        "preparation::decision-not-authorized"
    );
    assert_eq!(fact_count(&bus), count);
    reseat(&bus, epoch, |residency| {
        let row = &mut residency.lanes[2];
        row.occupant = Some(seats[2].occupant);
        row.disposition = "occupied".to_owned();
    });
    let count = fact_count(&bus);
    let Some(NextWorkState::DesignDecision {
        task,
        pass,
        proposal,
        room,
        decision: decision_code,
        duty: ProposalDuty::Peer,
        ..
    }) = next_board(&bus, epoch, peer.clone()).next
    else {
        panic!("independent peer receives the duty")
    };
    assert_eq!(task, design);
    assert_eq!(fact_count(&bus), count, "intake did not append any fact");
    reseat(&bus, epoch, |residency| {
        residency.lanes[2].team = seats[2].team
    });
    assert_eq!(
        refusal_reason(&return_pass(&bus, epoch, &design, peer.clone(), false)),
        "preparation::decision-not-authorized"
    );
    reseat(&bus, epoch, |residency| {
        residency.lanes[2].team = seats[0].team;
        residency.lanes[0].occupant = Some(seats[2].occupant);
        residency.lanes[2].occupant = Some(seats[0].occupant);
    });
    assert_eq!(
        refusal_reason(&return_pass(
            &bus,
            epoch,
            &design,
            Actor::Lane(seats[0].lane),
            false
        )),
        "preparation::decision-not-authorized",
        "reseating a contributing lane does not make it independent",
    );
    let (accepted, rejected) = resolve_peer_outputs(
        &bus,
        epoch,
        peer.clone(),
        &design,
        decision_code.get(),
        (pass, proposal, room),
    );
    let view = board(&bus, epoch, peer.clone());
    let design_row = at(&view, &design);
    assert_eq!(design_row.completion, before);
    assert!(design_row.active_claims().next().is_none());
    assert_eq!(design_row.workflow.body.phase, wire::Phase::Design);
    let accepted_row = view
        .tasks
        .iter()
        .find(|task| task.statement.body.born == accepted)
        .expect("accepted Plan is visible");
    assert!(accepted_row.workflow.body.is_activated());
    assert!(view.tasks.iter().any(
        |task| task.statement.body.born == rejected && !task.workflow.body.status.is_pending()
    ));
    let facts = bus.task_snapshot().unwrap();
    let decision = facts
        .facts()
        .after(Some(pass))
        .find_map(|row| row.fact.read::<wire::rooms::PreparationDecided>())
        .unwrap();
    assert_eq!(decision.route, Some(ProposalDecisionRoute::Peer));
    assert_eq!(
        refusal_reason(&return_pass(&bus, epoch, &design, peer, false)),
        "preparation::pass-open"
    );
    close_selected_plan(&bus, epoch, accepted_row);
    assert_eq!(
        open_design_cycle(&bus, epoch, &design.born().unwrap()),
        Some(wire::rooms::DesignCycle::ReadyForPass)
    );
    clean(&root, bus);
}

fn resolve_peer_outputs(
    bus: &Bus,
    epoch: CanonicalUuid,
    peer: Actor,
    design: &TaskHandle,
    code: u64,
    (pass, proposal, room): (Seq, wire::rooms::SubmittedPass, Option<Seq>),
) -> (wire::TaskStamp, wire::TaskStamp) {
    let source = (
        RoomSource::Journal {
            fact: wire::SequenceCode::new(pass.get()),
        },
        DecisionBasis {
            statement: proposal.statement,
            room,
            outputs: proposal.outputs,
        },
    );
    let outputs = source
        .1
        .outputs
        .iter()
        .zip([OutputVerdict::Accepted, OutputVerdict::Rejected])
        .map(|(revision, verdict)| OutputDecision {
            output: revision.task.clone(),
            verdict,
            comment: None,
        })
        .collect::<Vec<_>>();
    let accepted = outputs[0].output.clone();
    let rejected = outputs[1].output.clone();
    assert_committed(decide_as(
        bus,
        epoch,
        (peer, false),
        design,
        code,
        source,
        DecisionOutcome::Resolved {
            outputs,
            comment: None,
        },
    ));
    (accepted, rejected)
}

#[test]
fn a_team_root_records_only_explicit_last_resort_or_operator_recovery() {
    for (takeover, route) in [
        (false, ProposalDecisionRoute::LastResort),
        (true, ProposalDecisionRoute::OperatorTakeover),
    ] {
        let (root, bus, epoch, seats) = fixture("design-recovery-route", 1);
        let design = awaiting_design(&bus, epoch, &seats[0], true);
        let before = next_board(&bus, epoch, Actor::Lane(seats[0].lane));
        let Some(NextWorkState::DesignDecision { pass, .. }) = before.next else {
            panic!("the author gets the last-resort duty at intake");
        };
        let count = fact_count(&bus);
        assert_eq!(
            refusal_reason(&decide_as(
                &bus,
                epoch,
                (Actor::Lane(seats[0].lane), false),
                &design,
                1,
                read_pass(&bus, epoch, &design),
                DecisionOutcome::Concluded { note: None },
            )),
            "preparation::finish-offer-pending"
        );
        assert_eq!(
            refusal_reason(&return_pass(
                &bus,
                epoch,
                &design,
                Actor::TEST_PRINCIPAL,
                false
            )),
            "preparation::decision-not-authorized"
        );
        assert_eq!(fact_count(&bus), count);
        let actor = if takeover {
            Actor::TEST_PRINCIPAL
        } else {
            Actor::Lane(seats[0].lane)
        };
        assert_committed(return_pass(&bus, epoch, &design, actor, takeover));
        let snapshot = bus.task_snapshot().unwrap();
        let decision = snapshot
            .facts()
            .after(Some(pass))
            .find_map(|row| row.fact.read::<wire::rooms::PreparationDecided>())
            .unwrap();
        assert_eq!(decision.route, Some(route));
        clean(&root, bus);
    }
}

fn submit_empty_team_pass(
    bus: &Bus,
    epoch: CanonicalUuid,
    seats: &[Seat],
    participants: &[Seat],
) -> TaskHandle {
    let vacate = |row: &mut wire::LaneResidency| {
        row.occupant = None;
        row.session = None;
        row.capabilities.clear();
        row.disposition = "vacant".to_owned();
    };
    reseat(bus, epoch, |residency| {
        for row in &mut residency.lanes {
            row.team = seats[0].team;
        }
        for row in &mut residency.lanes[participants.len()..] {
            vacate(row);
        }
    });
    let design = start_design(bus, epoch, &seats[0], true);
    assert_committed(set_target(
        bus,
        epoch,
        &Actor::TEST_PRINCIPAL,
        &design,
        ("design", u32::try_from(participants.len()).unwrap()),
    ));
    for seat in &participants[1..] {
        capture_for(bus, epoch, seat, &design);
    }
    for seat in participants {
        assert_committed(end_pass(bus, epoch, seat, &design));
    }
    let submitter = Actor::Lane(participants.last().unwrap().lane);
    let immediate = next_board(bus, epoch, submitter).next;
    if participants.len() < seats.len() {
        assert!(!matches!(
            immediate,
            Some(NextWorkState::DesignDecision { .. })
        ));
    } else {
        assert!(matches!(
            immediate,
            Some(NextWorkState::DesignDecision { task, duty: ProposalDuty::LastResort, .. })
                if task == design
        ));
        assert!(design_approval::wake::vacant_deciders(&bus.task_snapshot().unwrap()).is_empty());
        reseat(bus, epoch, |residency| {
            for row in &mut residency.lanes {
                vacate(row);
            }
        });
    }
    design
}

#[test]
fn an_empty_team_pass_wakes_and_finishes_under_its_frozen_route() {
    for (route, duty, delivered) in [
        (ProposalDecisionRoute::Peer, ProposalDuty::Peer, true),
        (
            ProposalDecisionRoute::LastResort,
            ProposalDuty::LastResort,
            false,
        ),
    ] {
        let (root, bus, epoch, seats) = fixture("team-finish-empty-proposal", 3);
        let peer = duty == ProposalDuty::Peer;
        let selected = &seats[2];
        let participants = if peer { &seats[..2] } else { &seats[..] };
        let design = submit_empty_team_pass(&bus, epoch, &seats, participants);
        let proposal = read_pass(&bus, epoch, &design);
        let outcome = if delivered {
            DecisionOutcome::Concluded { note: None }
        } else {
            DecisionOutcome::Collapsed {
                reason: "The premise did not hold.".to_owned(),
            }
        };
        let finish = |actor, code| {
            decide_as(
                &bus,
                epoch,
                (actor, false),
                &design,
                code,
                proposal.clone(),
                outcome.clone(),
            )
        };
        let count = fact_count(&bus);
        assert_eq!(
            refusal_reason(&finish(Actor::TEST_PRINCIPAL, 1)),
            "preparation::decision-not-authorized"
        );
        assert_eq!(
            refusal_reason(&decide_as(
                &bus,
                epoch,
                (Actor::TEST_PRINCIPAL, true),
                &design,
                1,
                proposal.clone(),
                outcome.clone(),
            )),
            "preparation::finish-offer-pending"
        );
        assert_eq!(fact_count(&bus), count);
        crate::resident::assert_design_decision_wake(
            &bus.task_snapshot().unwrap(),
            selected.lane,
            None,
        );
        if peer {
            let count = fact_count(&bus);
            for seat in participants {
                assert_eq!(
                    refusal_reason(&finish(Actor::Lane(seat.lane), 1)),
                    "preparation::decision-not-authorized"
                );
            }
            assert_eq!(fact_count(&bus), count);
        }
        reseat(&bus, epoch, |residency| {
            let row = &mut residency.lanes[2];
            row.occupant = Some(selected.occupant);
            row.disposition = "occupied".to_owned();
        });
        let actor = Actor::Lane(selected.lane);
        let count = fact_count(&bus);
        let Some(NextWorkState::DesignDecision {
            task,
            pass,
            duty: actual,
            proposal: offered,
            room,
            decision,
        }) = next_board(&bus, epoch, actor.clone()).next
        else {
            panic!("the selected lane receives the exact decision without a claim");
        };
        assert_eq!(task, design);
        assert_eq!(actual, duty);
        assert_eq!(offered.statement, proposal.1.statement);
        assert_eq!(offered.outputs, proposal.1.outputs);
        assert_eq!(room, proposal.1.room);
        assert_eq!(fact_count(&bus), count);
        assert_committed(finish(actor.clone(), decision.get()));
        let board = board(&bus, epoch, actor.clone());
        let settled = &at(&board, &design).workflow.body;
        assert!(settled.status.is_completed());
        assert_eq!(settled.concluded_positively(), delivered);
        let snapshot = bus.task_snapshot().unwrap();
        let decided = snapshot
            .facts()
            .after(Some(pass))
            .find(|row| {
                row.actor == actor
                    && row
                        .fact
                        .read::<wire::rooms::PreparationDecided>()
                        .is_some_and(|decision| {
                            decision.route == Some(route) && decision.decision.outcome == outcome
                        })
            })
            .expect("the team actor recorded the decision");
        assert!(snapshot.facts().after(Some(decided.seq)).any(|row| {
            row.cause == Some(decided.seq)
                && row
                    .fact
                    .read::<body::TaskConcluded>()
                    .is_some_and(|conclusion| conclusion.task == design.born().unwrap())
        }));
        clean(&root, bus);
    }
}

#[test]
fn a_design_wake_tells_only_its_seated_occupant_about_the_pending_pass() {
    use design_approval::wake::DesignDecisionWake;

    for participant_count in [2, 3] {
        let (root, bus, epoch, seats) = fixture("design-decision-first-turn", 3);
        let selected = &seats[2];
        let lane = selected.lane;
        let design = submit_empty_team_pass(&bus, epoch, &seats, &seats[..participant_count]);
        let wake = DesignDecisionWake::select(&bus.task_snapshot().unwrap(), lane)
            .expect("a peer or last-resort lane wakes for this pass");
        let read_notice = |occupant| {
            let wake = wake.clone();
            bus.read(move |read| wake.notice(read, lane, occupant))
                .unwrap()
        };
        assert!(read_notice(selected.occupant).is_none(), "not seated yet");
        reseat(&bus, epoch, |residency| {
            let row = &mut residency.lanes[2];
            row.occupant = Some(selected.occupant);
            row.disposition = "occupied".to_owned();
        });
        let actor = Actor::Lane(lane);
        let Some(NextWorkState::DesignDecision { pass, .. }) =
            next_board(&bus, epoch, actor.clone()).next
        else {
            panic!("intake must offer this exact decision");
        };
        let notice = read_notice(selected.occupant).expect("the pass is still open");
        let displayed_pass = wire::SequenceCode::new(pass.get());
        assert!(notice.contains(&format!("`{design}`")), "{notice}");
        assert!(notice.contains(&format!("`{displayed_pass}`")), "{notice}");
        assert!(notice.contains("`spice task next`"), "{notice}");
        assert!(read_notice(seats[0].occupant).is_none(), "another occupant");

        assert_committed(return_pass(&bus, epoch, &design, actor, false));
        assert!(read_notice(selected.occupant).is_none(), "the pass moved");
        clean(&root, bus);
    }
}
