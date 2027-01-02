use super::*;

#[test]
fn a_design_cannot_prepare_executable_work_directly() {
    let (root, bus, epoch, seats) = fixture("preparation-design-ordinary-output", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Ordinary design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let parent = at(&current, &design);
    let attempted = stamp("INVALID-child");
    let count = fact_count(&bus);
    assert_eq!(
        refusal_reason(&issue(
            &bus,
            epoch,
            Actor::TEST_PRINCIPAL,
            CommandKind::TaskAdd,
            vec![
                Witness::Absence { task: attempted },
                statement_witness(parent),
                workflow_witness(parent),
            ],
            &TaskAdd {
                preparation: Some(design),
                origin: Some(fixture_origin()),
                topic: Some("/board/test".parse().unwrap()),
                term: vec!["The deliverable is verified".into()],
                ..adding(
                    "Invalid direct work",
                    "Executable work belongs under a Plan.",
                )
            },
        )),
        "preparation::invalid-child",
    );
    assert_eq!(fact_count(&bus), count);
    clean(&root, bus);
}

#[test]
fn a_retained_offer_of_execution_or_descendants_can_return_but_cannot_resolve() {
    for direct in [true, false] {
        let (root, bus, epoch, seats) = fixture("retained-design-offer", 1);
        let design = add_controller(&bus, epoch, "Status design", wire::TaskIntent::Design, None);
        let output = crate::board_command::tests::draft_filing::add_draft(
            &bus,
            epoch,
            Actor::TEST_PRINCIPAL,
            "Status output",
            (!direct).then_some(wire::TaskIntent::Plan),
            &[QUESTION],
        );
        let parent = if direct {
            design.clone()
        } else {
            add_plan_output(&bus, epoch, &design, "Direct plan")
        };
        retain_output(&bus, &design, &parent, &output);
        retain_completed_pass(&bus, epoch, &seats[0], &design);
        assert_eq!(
            refusal_reason(&select_outputs(&bus, epoch, &design, &[&output], 1)),
            "preparation::offer-needs-return",
        );
        // Rejecting just the old output must not silently narrow the offer.
        assert_eq!(
            refusal_reason(&select_outputs(&bus, epoch, &design, &[], 1)),
            "preparation::offer-needs-return",
        );
        assert_eq!(
            refusal_reason(&conclude(
                &bus,
                epoch,
                Actor::TEST_PRINCIPAL,
                &design,
                body::DesignConclusion::finish(
                    body::DesignOutcome::Delivered,
                    "The purpose was delivered.".to_owned(),
                ),
            )),
            "preparation::finish-offer-pending",
        );
        let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&before, &design).design_cycle.pass.is_some());
        assert_committed(decide(
            &bus,
            epoch,
            &design,
            1,
            DecisionOutcome::Returned {
                reason: "Move the work under a direct Plan.".to_owned(),
            },
        ));
        let after = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&after, &design).design_cycle.pass.is_none());
        assert_eq!(at(&after, &output).workflow, at(&before, &output).workflow);
        assert_eq!(at(&after, &output).workflow.body.phase, wire::Phase::Draft);
        let seat = &seats[0];
        let lane = Actor::Lane(seat.lane);
        let current = capture_for(&bus, epoch, seat, &design)
            .statement
            .unwrap()
            .design_research
            .unwrap();
        let preview = current.lines().next().unwrap();
        let output_handle = &at(&after, &output).statement.body.handle;
        let Some(NextWorkState::Active { task }) = next_board(&bus, epoch, lane.clone()).next
        else {
            panic!("the lane holds the Design");
        };
        assert_eq!(task.design_research.as_deref(), Some(current.as_ref()));
        if direct {
            let (_, repair) = preview.split_once("; needs repair: ").expect(preview);
            assert!(preview.starts_with("Design offer blocked; eligible: none;"));
            assert!(repair.contains(output_handle.as_str()), "{preview}");
            assert_eq!(
                refusal_reason(&end_pass(&bus, epoch, seat, &design)),
                "preparation::invalid-child"
            );
            super::pass::withdraw(&bus, epoch, &output);
            let Some(NextWorkState::Active { task }) = next_board(&bus, epoch, lane.clone()).next
            else {
                panic!("the same lane still holds the Design");
            };
            let guidance = task.design_research.unwrap();
            assert_eq!(guidance.lines().next().unwrap(), "Design offer: none.");
            post_observation(&bus, epoch, lane, &design, "No new output is needed.");
        } else {
            let parent_handle = &at(&after, &parent).statement.body.handle;
            assert!(preview.contains(parent_handle.as_str()), "{preview}");
            assert!(!preview.contains(output_handle.as_str()), "{preview}");
            assert!(!preview.contains("blocked"), "{preview}");
        }
        assert_committed(end_pass(&bus, epoch, seat, &design));
        clean(&root, bus);
    }
}

/// Retain a containment edge from before submission enforced direct planning.
fn retain_output(bus: &Bus, design: &TaskHandle, parent: &TaskHandle, output: &TaskHandle) {
    let born = output.born().unwrap();
    let snapshot = bus.task_snapshot().unwrap();
    let mut head = snapshot
        .tasks()
        .iter()
        .map(|heads| heads.statement().body())
        .find(|head| head.born == born)
        .unwrap()
        .clone();
    let preparation = wire::TaskPreparation {
        parent: parent.born().unwrap(),
        controller: design.born().unwrap(),
        construction: born.clone(),
        filing_required: false,
    };
    let mut write = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        task_origin(&born).unwrap(),
        current_instant().unwrap(),
        Producer::CommandDoor,
    );
    let fact = write
        .fact(
            wire::rooms::OutputControlled {
                output: born,
                preparation: preparation.clone(),
            },
            FactCause::Root,
        )
        .unwrap();
    head.preparation = Some(preparation);
    write.task_head(fact, move |revision| TaskHead { revision, ..head });
    assert!(matches!(
        bus.commit(write).unwrap(),
        CommitOutcome::Committed(_)
    ));
}

pub(super) fn retain_completed_pass(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    design: &TaskHandle,
) {
    let current = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&current, design);
    let task = heads.statement.body.born.clone();
    let round = heads.completion.body.round;
    let phase = wire::Phase::Design;
    let proposal = Some(wire::rooms::SubmittedPass {
        statement: heads.statement.position,
        outputs: offered(&current, &task),
        approval: Some(wire::rooms::ProposalApproval::Operator {
            principal: wire::principal::actor_principal(&Actor::TEST_PRINCIPAL).unwrap(),
        }),
    });
    let actor = Actor::Lane(seat.lane);
    let mut write = JournalWrite::new(
        actor.clone(),
        task_origin(&task).unwrap(),
        current_instant().unwrap(),
        Producer::CommandDoor,
    );
    let source = body::SourceBoundary::Proven { heads: Vec::new() };
    let validation = "Finished the retained research pass.".to_owned();
    let arrived = write
        .fact(
            body::TaskArrived {
                task: task.clone(),
                phase,
                round,
                claimed: round,
                occupant: seat.occupant,
                lane: seat.lane,
                validation: validation.clone(),
                source: source.clone(),
                git: None,
                operation: None,
                disposition: None,
                design_outcome: None,
            },
            FactCause::Root,
        )
        .unwrap();
    write
        .fact(
            body::TaskRoundCompleted {
                task,
                phase,
                round,
                participants: vec![body::RoundParticipant {
                    claimed: round,
                    actor,
                    lane: seat.lane,
                    occupant: seat.occupant,
                    validation,
                    source,
                    git: None,
                }],
                status: body::TaskCompletionStatus::Pending,
                next: None,
                disposition: None,
                proposal,
            },
            FactCause::Pending(arrived),
        )
        .unwrap();
    assert!(matches!(
        bus.commit(write).unwrap(),
        CommitOutcome::Committed(_)
    ));
}
