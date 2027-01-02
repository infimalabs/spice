use super::*;

/// A resolution accepting every one of `outputs`.
fn accept_all(outputs: &[&TaskHandle]) -> DecisionOutcome {
    DecisionOutcome::Resolved {
        outputs: outputs
            .iter()
            .map(|output| OutputDecision {
                output: output.born().expect("output stamp"),
                verdict: OutputVerdict::Accepted,
                comment: None,
            })
            .collect(),
        comment: None,
    }
}

#[test]
fn selected_draft_prerequisites_advance_together_but_execution_stays_blocked() {
    let (root, bus, epoch, seats) = fixture("preparation-draft-graph", 2);
    let design = add_controller(&bus, epoch, "Graph Design", wire::TaskIntent::Design, None);
    capture_design(&bus, epoch, &seats[0], &design);
    let first = add_plan_output(&bus, epoch, &design, "First plan");
    let second = add_plan_output(&bus, epoch, &design, "Dependent plan");
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskDepends,
        dependency_witnesses(&current, &second, &[&first], None, false),
        &TaskDepends {
            task: second.clone(),
            after: vec![first.clone()],
            remove: false,
        },
    ));
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    let read = read_pass(&bus, epoch, &design);
    let mut correction = only(&first);
    correction.title = Some("Refined prerequisite".to_owned());
    assert_committed(super::super::edit::correct(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &correction,
    ));
    let refused = decide_read(
        &bus,
        epoch,
        &design,
        3,
        read,
        accept_all(&[&first, &second]),
    );
    assert!(
        matches!(&refused, Outcome::Refusal(refusal)
            if refusal.reason() == "preparation::pass-open"),
        "{refused:?}"
    );
    let pending = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&pending, &first).workflow.body.is_draft());
    assert!(at(&pending, &second).workflow.body.is_draft());
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&first, &second], 3));
    let released = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    for output in [&first, &second] {
        assert!(at(&released, output).workflow.body.is_activated());
    }
    assert_eq!(
        at(&released, &second).statement.body.dependencies,
        vec![first.born().expect("prerequisite stamp")]
    );
    assert!(open_gated(&bus, epoch).contains(&second.born().expect("dependent stamp")));
    let worker = Actor::Lane(seats[1].lane);
    claim_task(&bus, epoch, &seats[1], &worker, &first);
    add_output(&bus, epoch, &first, "First plan execution");
    assert_committed(review_clean(&bus, epoch, &seats[1], &first));
    assert!(!open_gated(&bus, epoch).contains(&second.born().expect("dependent stamp")));
    claim_task(&bus, epoch, &seats[1], &worker, &second);
    clean(&root, bus);
}

#[test]
fn changing_an_offered_flow_or_dependencies_refuses_a_stale_decision() {
    for change in ["flow", "dependencies"] {
        let (root, bus, epoch, seats) = fixture(change, 1);
        let design = add_controller(
            &bus,
            epoch,
            "Revision Design",
            wire::TaskIntent::Design,
            None,
        );
        capture_design(&bus, epoch, &seats[0], &design);
        let first = add_plan_output(&bus, epoch, &design, "Revised output");
        let second = add_plan_output(&bus, epoch, &design, "Other output");
        assert_committed(end_pass(&bus, epoch, &seats[0], &design));
        let read = read_pass(&bus, epoch, &design);
        let before = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        if change == "dependencies" {
            assert_committed(issue(
                &bus,
                epoch,
                Actor::TEST_PRINCIPAL,
                CommandKind::TaskDepends,
                dependency_witnesses(&before, &first, &[&second], None, false),
                &TaskDepends {
                    task: first.clone(),
                    after: vec![second.clone()],
                    remove: false,
                },
            ));
        } else {
            assert_committed(super::super::edit::correct(
                &bus,
                epoch,
                Actor::TEST_PRINCIPAL,
                &TaskEdit {
                    flow: Some("plan,review".to_owned()),
                    ..only(&first)
                },
            ));
        }
        let refused = decide_read(
            &bus,
            epoch,
            &design,
            3,
            read,
            accept_all(&[&first, &second]),
        );
        assert!(
            matches!(&refused, Outcome::Refusal(refusal)
            if refusal.reason() == "preparation::pass-open"),
            "{refused:?}"
        );
        let unchanged = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        assert!(at(&unchanged, &first).workflow.body.is_draft());
        assert!(at(&unchanged, &second).workflow.body.is_draft());
        assert_committed(end_pass(&bus, epoch, &seats[0], &design));
        assert_committed(select_outputs(&bus, epoch, &design, &[&first, &second], 3));
        assert!(
            at(&board(&bus, epoch, Actor::TEST_PRINCIPAL), &first)
                .workflow
                .body
                .is_activated()
        );
        clean(&root, bus);
    }
}

#[test]
fn only_changed_candidate_deferral_retires_a_design_offer() {
    let (root, bus, epoch, seats) = fixture("preparation-deferral", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Deferral Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let candidate = add_plan_output(&bus, epoch, &design, "Deferrable Plan");
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    let until = Instant::indefinite();
    for (wait, changes) in [
        (None, false),
        (Some(until), true),
        (Some(until), false),
        (None, true),
    ] {
        let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        let design_before = at(&current, &design);
        assert!(design_before.design_cycle.pass.is_some());
        assert_eq!(
            design_before.design_decision_duty,
            Some(wire::rooms::ProposalDuty::Owner),
        );
        let task = at(&current, &candidate);
        let expected = vec![workflow_witness(task), deferral_witness(task)];
        let (kind, intent) = match wait {
            Some(wait) => (
                CommandKind::TaskDefer,
                serde_json::to_value(TaskDefer {
                    task: candidate.clone(),
                    wait,
                })
                .unwrap(),
            ),
            None => (
                CommandKind::TaskWake,
                serde_json::to_value(TaskWake {
                    task: candidate.clone(),
                    claim: false,
                })
                .unwrap(),
            ),
        };
        let outcome = issue(&bus, epoch, Actor::TEST_PRINCIPAL, kind, expected, &intent);
        let updated = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        let design_after = at(&updated, &design);
        if changes {
            assert_committed(outcome);
            assert_eq!(at(&updated, &candidate).workflow.body.deferral, wait);
            assert_eq!(design_after.design_cycle.pass, None);
            assert_eq!(design_after.design_decision_duty, None);
            if wait.is_some() {
                assert_committed(end_pass(&bus, epoch, &seats[0], &design));
            }
        } else {
            assert_eq!(refusal_reason(&outcome), "task::deferral-unchanged");
            assert_eq!(at(&updated, &candidate).workflow, task.workflow);
            assert_eq!(
                design_after.design_cycle.pass,
                design_before.design_cycle.pass
            );
            assert_eq!(
                design_after.design_decision_duty,
                design_before.design_decision_duty
            );
        }
    }
    clean(&root, bus);
}

#[test]
fn ambient_construction_keeps_incomplete_work_in_draft_without_association_dependencies() {
    let (root, bus, epoch, seats) = fixture("preparation-ambient-draft", 1);
    authorize_lane_creation(&bus, epoch, &seats[0]);
    let design = add_controller(
        &bus,
        epoch,
        "Ambient Design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    for kind in ["ambient", "explicit", "independent"] {
        let current = board(&bus, epoch, Actor::Lane(seats[0].lane));
        let parent = at(&current, &design);
        let born = stamp(kind);
        let independent = kind == "independent";
        let add = TaskAdd {
            preparation: (kind == "explicit").then(|| design.clone()),
            intent: (!independent).then_some(wire::TaskIntent::Plan),
            topic: independent.then(|| "/board/test".parse().expect("topic")),
            term: if independent {
                vec!["The independent work executes.".to_owned()]
            } else {
                Vec::new()
            },
            origin: independent.then(fixture_origin),
            draft: kind == "explicit",
            ..adding(
                kind.to_owned(),
                "Prospective construction must not execute early.",
            )
        };
        let mut expected = vec![
            Witness::Absence { task: born.clone() },
            residency(&current, &seats[0]),
        ];
        crate::board_command::client::append_preparation_witnesses(&current, &add, &mut expected)
            .expect("the public creation route witnesses its preparation");
        assert_committed(issue(
            &bus,
            epoch,
            Actor::Lane(seats[0].lane),
            CommandKind::TaskAdd,
            expected,
            &add,
        ));
        let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
        let output = current
            .tasks
            .iter()
            .find(|row| row.statement.body.born == born)
            .expect("created output remains reachable");
        assert!(output.statement.body.dependencies.is_empty());
        if independent {
            assert!(output.workflow.body.is_activated());
            assert!(output.statement.body.preparation.is_none());
        } else {
            assert!(output.workflow.body.is_draft());
            assert!(output.statement.body.topic.placed.is_none());
            assert_eq!(
                output
                    .statement
                    .body
                    .preparation
                    .as_ref()
                    .map(|preparation| &preparation.parent),
                Some(&parent.statement.body.born)
            );
        }
    }
    clean(&root, bus);
}

#[test]
fn only_the_current_design_holder_can_prepare_work_through_another_authors_draft_plan() {
    let (root, bus, epoch, seats) = fixture("construction-design-holder", 2);
    let [owner, other] = seats.as_slice() else {
        unreachable!("two seats requested");
    };
    let design = add_controller(&bus, epoch, "Exact Design", wire::TaskIntent::Design, None);
    let unrelated = add_controller(&bus, epoch, "Other Design", wire::TaskIntent::Design, None);
    let plan = add_plan_output(&bus, epoch, &design, "Another author's Draft Plan");
    for (seat, design) in [(owner, &design), (other, &unrelated)] {
        authorize_lane_creation(&bus, epoch, seat);
        capture_design(&bus, epoch, seat, design);
    }
    let owner_actor = Actor::Lane(owner.lane);
    let other_actor = Actor::Lane(other.lane);
    let add = |seat: &Seat, title: &str| {
        let actor = Actor::Lane(seat.lane);
        let current = board(&bus, epoch, actor.clone());
        let parent = at(&current, &plan);
        issue(
            &bus,
            epoch,
            actor,
            CommandKind::TaskAdd,
            vec![
                Witness::Absence { task: stamp(title) },
                statement_witness(parent),
                workflow_witness(parent),
                residency(&current, seat),
            ],
            &TaskAdd {
                preparation: Some(plan.clone()),
                origin: Some(fixture_origin()),
                draft: true,
                term: vec!["The work runs only after its Plan releases it.".to_owned()],
                ..adding(title, "Prepare an independently accepted change.")
            },
        )
    };
    let title = "Prepared implementation";
    assert_eq!(
        refusal_reason(&add(other, title)),
        "task::construction-authority"
    );
    let CommandAnswer::Task(created) = assert_committed(add(owner, title)) else {
        panic!("preparation did not return a Draft");
    };
    let work = created.task;
    let current = board(&bus, epoch, owner_actor.clone());
    let controller_claim = held_claim_witness(at(&current, &design));
    let edit = |actor: Actor, flow: &str| {
        let current = board(&bus, epoch, actor.clone());
        let row = at(&current, &work);
        issue(
            &bus,
            epoch,
            actor,
            CommandKind::TaskEdit,
            vec![
                statement_witness(row),
                workflow_witness(row),
                completion_witness(row),
                controller_claim.clone(),
            ],
            &TaskEdit {
                flow: Some(flow.to_owned()),
                ..only(&work)
            },
        )
    };
    let file = |actor| super::super::draft_filing::file_as(&bus, epoch, &work, actor);
    assert_eq!(
        refusal_reason(&edit(other_actor.clone(), "plan,todo,review")),
        "task::flow-authority"
    );
    assert_eq!(refusal_reason(&file(other_actor)), "task::file-authority");
    assert_committed(edit(owner_actor.clone(), "plan,todo,review"));
    assert_committed(file(owner_actor.clone()));

    free_active(&bus, epoch, &owner_actor, owner, &design);
    assert_eq!(
        refusal_reason(&add(owner, "Unclaimed implementation")),
        "task::construction-authority"
    );
    assert_eq!(
        refusal_reason(&edit(owner_actor.clone(), "todo,review")),
        "task::flow-authority"
    );
    assert_eq!(refusal_reason(&file(owner_actor)), "task::file-authority");
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let row = at(&current, &work);
    assert!(row.workflow.body.is_submitted_draft());
    assert_eq!(row.workflow.body.flow[1], wire::Phase::Plan);
    assert_eq!(
        row.statement.body.preparation.as_ref().unwrap().parent,
        plan.born().unwrap()
    );
    clean(&root, bus);
}

#[test]
fn delegated_draft_publication_refuses_expiry_without_a_head_change() {
    let (root, bus, epoch, seats) = fixture("delegated-draft-expiry", 1);
    let design = add_controller(&bus, epoch, "Lease Design", wire::TaskIntent::Design, None);
    let plan = add_plan_output(&bus, epoch, &design, "Controlled Draft Plan");
    let seat = &seats[0];
    capture_design(&bus, epoch, seat, &design);
    let actor = Actor::Lane(seat.lane);
    let snapshot = validated_snapshot(&bus, None, actor.clone()).unwrap();
    let plan = at(&snapshot.answer, &plan);
    let held = at(&snapshot.answer, &design).held_by(&actor).unwrap();
    let expiry = held.lease.as_ref().unwrap().body.expiry.get();
    let title = "Draft child";
    let expected = vec![
        Witness::Absence { task: stamp(title) },
        statement_witness(plan),
        workflow_witness(plan),
        residency(&snapshot.answer, seat),
    ];
    let command = fixture_command(
        epoch,
        actor.clone(),
        CommandKind::TaskAdd,
        expected.clone(),
        &TaskAdd {
            preparation: Some(plan.statement.body.handle.clone()),
            draft: true,
            ..adding(title, "Propose work under this Plan.")
        },
    );
    let cursor = bus.cursor().unwrap();
    for offset in [0, 1, -1] {
        let authority = construction_authority(&snapshot, &command, plan, || {
            panic!("the current Design claim admits construction")
        })
        .unwrap();
        let publish_at = expiry
            .checked_add(jiff::SignedDuration::from_secs(offset))
            .unwrap();
        let mut write = JournalWrite::new(
            actor.clone(),
            task_origin(plan.born()).unwrap(),
            fixture_instant("delegated Draft staged"),
            Producer::CommandDoor,
        );
        authority.guard_with_clock(&mut write, expected.clone(), move || publish_at);
        write
            .fact(
                body::TaskWoken {
                    task: plan.born().clone(),
                },
                FactCause::Root,
            )
            .unwrap();
        let result = bus.commit(write).unwrap();
        if offset < 0 {
            assert!(matches!(result, CommitOutcome::Committed(_)), "{result:?}");
        } else {
            assert!(
                matches!(&result, CommitOutcome::Refused(refusal) if refusal.reason() == "claim::expired"),
                "at expiry + {offset}s: {result:?}"
            );
            assert_eq!(bus.cursor().unwrap(), cursor);
        }
    }
    clean(&root, bus);
}
