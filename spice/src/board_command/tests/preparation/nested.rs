use super::*;

#[test]
fn accepted_nested_design_releases_only_its_filed_plan_and_settles_locally() {
    for outcome in [body::DesignOutcome::Delivered, body::DesignOutcome::Failed] {
        let (root, bus, epoch, seats) = fixture("nested-design-local-decision", 3);
        let parent = add_controller(&bus, epoch, "Parent Design", wire::TaskIntent::Design, None);
        capture_design(&bus, epoch, &seats[0], &parent);
        let child = add_prepared(
            &bus,
            epoch,
            &parent,
            "Child Design",
            Some(wire::TaskIntent::Design),
            Some("design"),
        );
        assert_committed(end_pass(&bus, epoch, &seats[0], &parent));
        let (_, proposal) = read_pass(&bus, epoch, &parent);
        assert_eq!(
            proposal
                .outputs
                .iter()
                .map(|output| &output.task)
                .collect::<Vec<_>>(),
            vec![&child.born().unwrap()]
        );
        assert_committed(select_outputs(&bus, epoch, &parent, &[&child], 1));
        let parent_stamp = parent.born().unwrap();
        let child_stamp = child.born().unwrap();
        assert!(open_workflow_waiting(&bus, epoch).contains(&parent_stamp));

        capture_design(&bus, epoch, &seats[0], &child);
        let plan = add_prepared(
            &bus,
            epoch,
            &child,
            "Local Plan",
            Some(wire::TaskIntent::Plan),
            Some("plan,review"),
        );
        let pinned = output_revision(at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &plan));
        for target in [2, 1] {
            assert_committed(crate::board_command::tests::completion_target::set_target(
                &bus,
                epoch,
                &Actor::TEST_PRINCIPAL,
                &child,
                ("design", target),
            ));
        }
        let holder = Actor::Lane(seats[0].lane);
        if outcome == body::DesignOutcome::Delivered {
            free_active(&bus, epoch, &holder, &seats[0], &child);
        } else {
            lapse_claim(&bus, epoch, &seats[0], &child);
        }
        let interrupted = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&interrupted, &plan).workflow.body.is_draft());
        assert!(at(&interrupted, &child).design_cycle.pass.is_none());
        assert_committed(end_pass(&bus, epoch, &seats[1], &child));
        let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&released, &plan).workflow.body.is_activated());
        assert!(at(&released, &child).design_cycle.pass.is_none());
        let waits = open_workflow_waiting(&bus, epoch);
        assert!(waits.contains(&parent_stamp) && waits.contains(&child_stamp));
        let plan_stamp = plan.born().unwrap();
        let authorization = bus
            .read(move |read| read.authorization_head(&plan_stamp))
            .unwrap()
            .unwrap();
        assert_eq!(authorization.body().decision.controller, child_stamp);
        assert_eq!(authorization.body().output_revisions, vec![pinned]);

        claim_task(&bus, epoch, &seats[0], &holder, &plan);
        let work = add_prepared(&bus, epoch, &plan, "Local execution", None, Some("todo"));
        assert_committed(complete_share(&bus, epoch, &seats[0], &plan));
        claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
        assert_committed(review_clean(&bus, epoch, &seats[1], &plan));
        let waits = open_workflow_waiting(&bus, epoch);
        assert!(waits.contains(&parent_stamp) && waits.contains(&child_stamp));
        claim_and_complete_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &work);
        let settled_work = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&settled_work, &work).workflow.body.status.is_completed());
        let waiting = wire::rooms::DesignCycle::WaitingOnSelectedWork;
        assert_eq!(
            settled_work.design_cycles.get(&parent_stamp),
            Some(&waiting)
        );
        assert_ne!(settled_work.design_cycles.get(&child_stamp), Some(&waiting));

        finish_nested(&bus, epoch, &seats[2], &child, outcome);
        let settled = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert_ne!(settled.design_cycles.get(&parent_stamp), Some(&waiting));
        clean(&root, bus);
    }
}

#[test]
fn adopted_execution_keeps_the_immediate_design_waiting() {
    let (root, bus, epoch, seats) = fixture("nested-design-retained-plan-adoption", 2);
    let (parent, child, plan) = released_retained_plan(&bus, epoch, &seats[0]);

    let work = super::super::draft_filing::add_draft(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Adopted execution",
        None,
        &["The planned change is verified."],
    );
    assert_committed(adopt_output(&bus, epoch, &work, &plan));
    assert_committed(super::super::draft_filing::file(&bus, epoch, &work));
    let holder = Actor::Lane(seats[0].lane);
    claim_task(&bus, epoch, &seats[0], &holder, &plan);
    assert_committed(complete_share(&bus, epoch, &seats[0], &plan));
    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
    assert_committed(review_clean(&bus, epoch, &seats[1], &plan));
    let child_stamp = child.born().unwrap();
    let waiting = wire::rooms::DesignCycle::WaitingOnSelectedWork;
    let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&released, &plan).workflow.body.status.is_completed());
    assert_eq!(released.design_cycles.get(&child_stamp), Some(&waiting));

    claim_and_complete_task(&bus, epoch, &seats[0], &holder, &work);
    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &work);
    assert_committed(review_clean(&bus, epoch, &seats[1], &work));
    let settled = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&settled, &work).workflow.body.status.is_completed());
    assert_ne!(settled.design_cycles.get(&child_stamp), Some(&waiting));
    assert_eq!(
        settled.design_cycles.get(&parent.born().unwrap()),
        Some(&waiting)
    );
    clean(&root, bus);
}

#[test]
fn retained_execution_waits_at_its_immediate_design_across_restart() {
    use super::super::room::design_standing::win_named;

    for active_before_restart in [false, true] {
        let (root, bus, epoch, seats) = fixture("retained-execution-wait", 2);
        let (outer, inner, plan) = released_retained_plan(&bus, epoch, &seats[0]);
        let worker = Actor::Lane(seats[0].lane);
        claim_task(&bus, epoch, &seats[0], &worker, &plan);
        let work = super::super::draft_filing::add_draft(
            &bus,
            epoch,
            Actor::TEST_PRINCIPAL,
            "Retained execution",
            None,
            &["The planned change is verified."],
        );
        retain_outer_controller(&bus, &work, &plan, &outer);
        assert_committed(complete_share(&bus, epoch, &seats[0], &plan));
        let review = |bus: &Bus| {
            claim_task(bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
            assert_committed(review_clean(bus, epoch, &seats[1], &plan));
        };
        if active_before_restart {
            review(&bus);
        }
        bus.shutdown().expect("fixture writer stops");
        let journal =
            journal::Journal::open(root.join("authority.sqlite3")).expect("fixture opens again");
        let bus = Bus::start(journal).expect("fixture replays retained preparation");
        if !active_before_restart {
            review(&bus);
        }
        let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&released, &work).workflow.body.is_activated());
        assert!(at(&released, &plan).workflow.body.status.is_completed());
        assert_eq!(
            at(&released, &work)
                .statement
                .body
                .preparation
                .as_ref()
                .unwrap()
                .controller,
            outer.born().unwrap(),
            "release and replay do not rewrite retained lineage"
        );
        let waiting = wire::rooms::DesignCycle::WaitingOnSelectedWork;
        let inner_stamp = inner.born().unwrap();
        let outer_stamp = outer.born().unwrap();
        assert_eq!(released.design_cycles.get(&inner_stamp), Some(&waiting));
        assert_eq!(
            refusal_reason(&win_named(&bus, epoch, &seats[1], &inner, "capture")),
            "claim::design-held"
        );

        claim_task(&bus, epoch, &seats[0], &worker, &work);
        assert_retained_allocator_waits(&bus, epoch, &seats[1]);
        assert_committed(complete_share(&bus, epoch, &seats[0], &work));
        claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &work);
        assert_committed(review_clean(&bus, epoch, &seats[1], &work));
        let settled = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert_ne!(settled.design_cycles.get(&inner_stamp), Some(&waiting));
        assert_eq!(settled.design_cycles.get(&outer_stamp), Some(&waiting));
        assert_committed(win_named(&bus, epoch, &seats[1], &inner, "capture"));
        clean(&root, bus);
    }
}

fn assert_retained_allocator_waits(bus: &Bus, epoch: CanonicalUuid, seat: &Seat) {
    let allocated = next_board(bus, epoch, Actor::Lane(seat.lane));
    let Some(NextWorkState::Dry { board: counts, .. }) = allocated.next else {
        panic!(
            "only the execution is runnable and it is held: {:?}",
            allocated.next
        );
    };
    assert_eq!(counts.designs.waiting_on_selected_work, 2);
}

fn released_retained_plan(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
) -> (TaskHandle, TaskHandle, TaskHandle) {
    let parent = add_controller(bus, epoch, "Outer Design", wire::TaskIntent::Design, None);
    capture_design(bus, epoch, seat, &parent);
    let child = add_prepared(
        bus,
        epoch,
        &parent,
        "Inner Design",
        Some(wire::TaskIntent::Design),
        Some("design"),
    );
    assert_committed(end_pass(bus, epoch, seat, &parent));
    assert_committed(select_outputs(bus, epoch, &parent, &[&child], 1));
    let plan = super::super::draft_filing::add_draft(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Retained Plan",
        Some(wire::TaskIntent::Plan),
        &["The execution matches the researched plan."],
    );
    retain_outer_controller(bus, &plan, &child, &parent);
    wake_design(bus, epoch, &child);
    assert_committed(end_pass(bus, epoch, seat, &child));
    (parent, child, plan)
}

/// Seed the construction lineage written before direct Design boundaries.
fn retain_outer_controller(
    bus: &Bus,
    output: &TaskHandle,
    parent: &TaskHandle,
    outer: &TaskHandle,
) {
    let snapshot = bus.task_snapshot().unwrap();
    let mut statement = snapshot
        .task_heads(&output.born().unwrap())
        .unwrap()
        .statement()
        .body()
        .clone();
    let preparation = wire::TaskPreparation {
        filing_required: false,
        parent: parent.born().unwrap(),
        controller: outer.born().unwrap(),
        construction: statement.born.clone(),
    };
    let mut write = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        task_origin(&statement.born).unwrap(),
        current_instant().unwrap(),
        Producer::CommandDoor,
    );
    let controlled = write
        .fact(
            wire::rooms::OutputControlled {
                output: statement.born.clone(),
                preparation: preparation.clone(),
            },
            FactCause::Root,
        )
        .unwrap();
    statement.preparation = Some(preparation);
    write.task_head(controlled, move |revision| TaskHead {
        revision,
        ..statement
    });
    assert!(matches!(
        bus.commit(write).unwrap(),
        CommitOutcome::Committed(_)
    ));
}

fn finish_nested(
    bus: &Bus,
    epoch: CanonicalUuid,
    seat: &Seat,
    child: &TaskHandle,
    outcome: body::DesignOutcome,
) {
    wake_design(bus, epoch, child);
    capture_for(bus, epoch, seat, child);
    cover_questions(bus, epoch, seat, child);
    let actor = Actor::Lane(seat.lane);
    let note = "The final research pass recorded the outcome.";
    post_observation(bus, epoch, actor.clone(), child, note);
    assert_eq!(
        refusal_reason(&complete_share(bus, epoch, seat, child)),
        "preparation::local-outcome-required"
    );
    let held = board(bus, epoch, actor.clone());
    assert_committed(issue(
        bus,
        epoch,
        actor.clone(),
        CommandKind::TaskDone,
        progress_witnesses(&held, at(&held, child), seat.lane, seat.occupant, false).unwrap(),
        &TaskDone {
            design_outcome: Some(outcome),
            operation: Some(completion_operation()),
            ..finished(child, note)
        },
    ));
    let settled = board(bus, epoch, actor);
    let workflow = &at(&settled, child).workflow.body;
    assert!(workflow.status.is_completed());
    assert_eq!(
        workflow.concluded_positively(),
        outcome == body::DesignOutcome::Delivered
    );
    let facts = bus
        .transact(|journal| bus::JournalTransaction::settled(journal.fact_snapshot().unwrap()))
        .unwrap();
    let child = child.born().unwrap();
    let finish = facts
        .facts()
        .iter()
        .find_map(|row| {
            row.fact
                .read::<body::TaskConcluded>()
                .filter(|finish| finish.task == child)
        })
        .expect("nested finish retains its explicit note");
    assert_eq!(finish.conclusion.note(), Some(note));
}
