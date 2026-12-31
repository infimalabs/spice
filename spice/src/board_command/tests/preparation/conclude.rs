//! Only the operator concludes an unheld open Design, done or collapsed.

use std::collections::BTreeSet;

use super::*;

pub(in crate::board_command::tests) fn done_conclusion() -> body::DesignConclusion {
    body::DesignConclusion::finish(
        body::DesignOutcome::Delivered,
        "Purpose delivered.".to_owned(),
    )
}

fn collapse(reason: &str) -> body::DesignConclusion {
    body::DesignConclusion::Collapsed {
        reason: reason.to_owned(),
    }
}

pub(in crate::board_command::tests) fn conclusion_witnesses(
    bus: &Bus,
    epoch: CanonicalUuid,
    task: &TaskHandle,
) -> Vec<Witness> {
    transition_witnesses(at(&board(bus, epoch, Actor::TEST_PRINCIPAL), task))
}

fn conclude_witnessed(
    bus: &Bus,
    epoch: CanonicalUuid,
    actor: Actor,
    task: &TaskHandle,
    conclusion: body::DesignConclusion,
    expected: Vec<Witness>,
) -> Outcome<CommandAnswer> {
    issue(
        bus,
        epoch,
        actor,
        CommandKind::TaskConclude,
        expected,
        &TaskConclude {
            task: task.clone(),
            conclusion,
        },
    )
}

/// Drive one conclusion against the heads the board shows right now.
pub(in crate::board_command::tests) fn conclude(
    bus: &Bus,
    epoch: CanonicalUuid,
    actor: Actor,
    task: &TaskHandle,
    conclusion: body::DesignConclusion,
) -> Outcome<CommandAnswer> {
    let expected = conclusion_witnesses(bus, epoch, task);
    conclude_witnessed(bus, epoch, actor, task, conclusion, expected)
}

fn workflow(bus: &Bus, epoch: CanonicalUuid, task: &TaskHandle) -> wire::WorkflowHead {
    at(&board(bus, epoch, Actor::TEST_PRINCIPAL), task)
        .workflow
        .body
        .clone()
}

/// Admit a conclusion as `actor` without dispatching it.
fn fixture_command_admission(
    epoch: CanonicalUuid,
    actor: Actor,
    expected: Vec<Witness>,
    task: &TaskHandle,
) -> Result<wire::AdmittedCommand, wire::CommandRejection> {
    Command {
        v: WireVersion::CURRENT,
        id: uuid(9_999),
        epoch,
        kind: CommandKind::TaskConclude,
        expected,
        body: serde_json::to_value(TaskConclude {
            task: task.clone(),
            conclusion: done_conclusion(),
        })
        .expect("conclusion encodes"),
    }
    .admit(
        &Accepted {
            wire: WireVersion::CURRENT,
            actor,
            epoch,
            release: "1.2.3".parse().expect("fixture release"),
        },
        &wire::principal::PrincipalRoles::default(),
    )
}

#[test]
fn the_operator_alone_concludes_an_unheld_open_design() {
    let (root, bus, epoch, seats) = fixture("design-conclude-done", 1);
    let lane = Actor::Lane(seats[0].lane);
    let design = add_controller(
        &bus,
        epoch,
        "Concluded design",
        wire::TaskIntent::Design,
        None,
    );
    let by_lane = fixture_command_admission(
        epoch,
        lane.clone(),
        conclusion_witnesses(&bus, epoch, &design),
        &design,
    );
    assert!(
        matches!(&by_lane, Err(wire::CommandRejection::Refusal(refusal)) if refusal.reason() == "command::authority"),
        "a lane principal never concludes a Design: {by_lane:?}"
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let held = conclude(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &design,
        done_conclusion(),
    );
    assert_eq!(refusal_reason(&held), "task::conclude-claimed");
    let Outcome::Refusal(refusal) = &held else {
        unreachable!()
    };
    assert_eq!(
        refusal
            .diagnostic()
            .and_then(wire::RefusalDiagnostic::observed),
        Some(lane.to_string().as_str()),
        "the refusal names the holder who must free it"
    );
    assert!(workflow(&bus, epoch, &design).status.is_pending());

    // A conclusion witnessed while the Design was held refuses once the holder
    // frees it, rather than concluding over heads it did not read.
    let stale = conclusion_witnesses(&bus, epoch, &design);
    free_active(&bus, epoch, &lane, &seats[0], &design);
    let raced = conclude_witnessed(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &design,
        done_conclusion(),
        stale,
    );
    assert!(matches!(raced, Outcome::Refusal(_)), "{raced:?}");
    assert!(workflow(&bus, epoch, &design).status.is_pending());

    capture_for(&bus, epoch, &seats[0], &design);
    post_observation(
        &bus,
        epoch,
        lane,
        &design,
        "The purpose was already delivered.",
    );
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));

    let finish = body::DesignConclusion::finish(
        body::DesignOutcome::Delivered,
        "The existing implementation meets the requirements.".to_owned(),
    );

    let answer = assert_committed(conclude(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &design,
        finish.clone(),
    ));
    let CommandAnswer::Task(answer) = answer else {
        panic!("conclusion did not return a task answer: {answer:?}");
    };
    assert_eq!(answer.status, "done");
    let concluded = workflow(&bus, epoch, &design);
    assert!(concluded.status.is_completed());
    assert!(concluded.status.completion().is_some());
    assert!(
        concluded.concluded_positively(),
        "done concludes positively"
    );
    assert_finish_detail(&bus, &design, finish);
    for again in [done_conclusion(), collapse("premise failed")] {
        let repeated = conclude(&bus, epoch, Actor::TEST_PRINCIPAL, &design, again);
        assert_eq!(refusal_reason(&repeated), "task::settled");
    }
    assert_eq!(workflow(&bus, epoch, &design), concluded);
    clean(&root, bus);
}

#[test]
fn conclusion_remains_design_only_while_ordinary_close_can_settle_a_design() {
    let (root, bus, epoch, _seats) = fixture("design-conclude-purpose", 1);
    let design = add_controller(&bus, epoch, "Closed design", wire::TaskIntent::Design, None);
    let plan = add_plan(&bus, epoch, "Concluded plan");
    let ordinary = add(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Concluded ordinary",
        "Concluded ordinary",
        None,
    );
    for task in [&plan, &ordinary] {
        let refused = conclude(&bus, epoch, Actor::TEST_PRINCIPAL, task, done_conclusion());
        assert_eq!(refusal_reason(&refused), "task::conclude-not-design");
    }
    let visible = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&visible, &design);
    let closed = issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskClose,
        transition_witnesses(heads),
        &TaskClose {
            task: design.clone(),
            validation: "closed".to_owned(),
            force_claimed: true,
        },
    );
    assert_committed(closed);
    assert!(workflow(&bus, epoch, &design).status.is_completed());
    clean(&root, bus);
}

#[test]
fn failed_finish_tombstones_unselected_tree_without_retracting_selected_output() {
    let (root, bus, epoch, seats) = fixture("design-conclude-collapse", 2);
    let design = add_controller(
        &bus,
        epoch,
        "Collapsed design",
        wire::TaskIntent::Design,
        None,
    );
    capture_design(&bus, epoch, &seats[0], &design);
    let output = add_plan_output(&bus, epoch, &design, "Selected collapsed output");
    let spare = add_plan_output(&bus, epoch, &design, "Rejected collapsed Plan");
    let descendant = add_output(&bus, epoch, &spare, "Rejected Plan output");
    assert_committed(end_pass(&bus, epoch, &seats[0], &design));
    assert_committed(select_outputs(&bus, epoch, &design, &[&output], 1));
    let undecided = add_plan_output(&bus, epoch, &design, "Undecided collapsed Plan");
    let undecided_descendant = add_output(&bus, epoch, &undecided, "Undecided Plan output");
    let output_stamp = output.born().expect("output stamp");
    assert!(!open_blocked(&bus, epoch).contains(&output_stamp));
    for closed in [&spare, &descendant] {
        assert!(
            workflow(&bus, epoch, closed).status.is_completed(),
            "the veto settles the rejected Plan with its pending subtree"
        );
    }

    for blank in ["", "  \n"] {
        let refused = conclude(&bus, epoch, Actor::TEST_PRINCIPAL, &design, collapse(blank));
        assert_eq!(refusal_reason(&refused), "task::finish-note-empty");
    }
    let answer = assert_committed(conclude(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &design,
        collapse("the premise did not hold"),
    ));
    let CommandAnswer::Task(answer) = answer else {
        panic!("collapse did not return a task answer: {answer:?}");
    };
    assert_eq!(answer.status, "collapsed");
    assert_eq!(
        answer
            .closed
            .iter()
            .map(|task| task.born().expect("closed stamp"))
            .collect::<BTreeSet<_>>(),
        [&undecided, &undecided_descendant]
            .iter()
            .map(|task| task.born().expect("output stamp"))
            .collect(),
        "the answer names every pending task still gated by the controller"
    );
    let collapsed = workflow(&bus, epoch, &design);
    assert!(collapsed.status.is_completed());
    assert!(
        !collapsed.concluded_positively(),
        "collapse concludes negatively"
    );
    assert!(
        workflow(&bus, epoch, &output).status.is_pending(),
        "an authorized output remains live"
    );
    assert!(!open_blocked(&bus, epoch).contains(&output_stamp));
    for closed in [&undecided, &undecided_descendant] {
        assert!(
            workflow(&bus, epoch, closed).status.is_deleted(),
            "every unselected branch member has a tombstone"
        );
    }
    let closed_stamps = [&undecided, &undecided_descendant]
        .map(|task| task.born().expect("closed task stamp"))
        .into_iter()
        .collect::<BTreeSet<_>>();
    let validations = bus
        .transact(|journal| {
            bus::JournalTransaction::settled(journal.fact_snapshot().expect("journal snapshot"))
        })
        .expect("closure facts read")
        .facts()
        .iter()
        .filter_map(|fact| fact.fact.read::<body::TaskDeleted>())
        .filter(|deleted| closed_stamps.contains(&deleted.task))
        .map(|deleted| deleted.reason)
        .collect::<Vec<_>>();
    assert_eq!(
        validations,
        vec![format!("Controller {design} was collapsed: the premise did not hold"); 2]
    );
    assert_finish_detail(&bus, &design, collapse("the premise did not hold"));
    clean(&root, bus);
}

#[test]
fn an_outputless_pass_accepts_either_outcome_and_note_through_both_routes() {
    for by_decision in [false, true] {
        for outcome in [body::DesignOutcome::Delivered, body::DesignOutcome::Failed] {
            let (root, bus, epoch, seats) = fixture("design-finish-pass", 1);
            let design = add_controller(
                &bus,
                epoch,
                "Finish from a pass",
                wire::TaskIntent::Design,
                None,
            );
            capture_for(&bus, epoch, &seats[0], &design);
            post_observation(
                &bus,
                epoch,
                Actor::Lane(seats[0].lane),
                &design,
                "The existing behavior was sufficient; nothing is offered.",
            );
            assert_committed(end_pass(&bus, epoch, &seats[0], &design));
            let submit = |finish: body::DesignConclusion| {
                if by_decision {
                    decide(&bus, epoch, &design, 1, DecisionOutcome::finish(finish))
                } else {
                    conclude(&bus, epoch, Actor::TEST_PRINCIPAL, &design, finish)
                }
            };
            let facts = fact_count(&bus);
            assert_eq!(
                refusal_reason(&submit(body::DesignConclusion::Done { note: None })),
                "task::finish-note-empty",
            );
            let blank = body::DesignConclusion::finish(outcome, " \t".to_owned());
            if by_decision {
                assert_blank_decision_refused(&bus, epoch, &design, blank);
            } else {
                assert_eq!(refusal_reason(&submit(blank)), "task::finish-note-empty");
            }
            assert_eq!(fact_count(&bus), facts);
            let finish =
                body::DesignConclusion::finish(outcome, "Reviewed the evidence.".to_owned());
            assert_committed(submit(finish.clone()));
            assert_eq!(
                workflow(&bus, epoch, &design).concluded_positively(),
                outcome == body::DesignOutcome::Delivered
            );
            assert_finish_detail(&bus, &design, finish);
            clean(&root, bus);
        }
    }
}

fn assert_blank_decision_refused(
    bus: &Bus,
    epoch: CanonicalUuid,
    design: &TaskHandle,
    blank: body::DesignConclusion,
) {
    let (source, basis) = read_pass(bus, epoch, design);
    let request = PreparationDecide {
        decision: PreparationDecision {
            decision: DecisionRef {
                controller: design.born().unwrap(),
                decision: wire::SequenceCode::new(1),
            },
            source,
            basis,
            outcome: DecisionOutcome::finish(blank),
        },
    };
    let mut expected = conclusion_witnesses(bus, epoch, design);
    expected.push(Witness::Proposal {
        proposal: ProposalRef::Decision {
            decision: request.decision.decision.clone(),
        },
        head: None,
    });
    expected.push(Witness::Room {
        room: request.decision.decision.controller.clone(),
        head: request.decision.basis.room,
    });
    assert!(matches!(
        admit_command(
            epoch,
            Actor::TEST_PRINCIPAL,
            CommandKind::PreparationDecide,
            expected,
            &request,
        ),
        Err(wire::CommandRejection::Fault(fault)) if fault.reason == "command::body-undecodable"
    ));
}

#[test]
fn a_historical_delivered_conclusion_without_a_note_reads_as_settled() {
    let (root, bus, epoch, _) = fixture("design-retained-note", 1);
    let design = add_controller(
        &bus,
        epoch,
        "Retained Design",
        wire::TaskIntent::Design,
        None,
    );
    let task = design.born().unwrap();
    let mut settled = workflow(&bus, epoch, &design);
    let now = current_instant().unwrap();
    settled.status = wire::WorkflowStatus::Settled {
        at: now,
        conclusion: wire::WorkflowConclusion::Positive {
            review: wire::WorkflowCompletionReview::Unassigned,
        },
    };
    let conclusion = body::DesignConclusion::Done { note: None };
    let mut write = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        task_origin(&task).unwrap(),
        now,
        Producer::CommandDoor,
    );
    let fact = write
        .fact(
            body::TaskConcluded {
                task: task.clone(),
                conclusion: conclusion.clone(),
            },
            FactCause::Root,
        )
        .unwrap();
    write.workflow_head(task, fact, move |_| settled);
    assert!(matches!(
        bus.commit(write).unwrap(),
        CommitOutcome::Committed(_)
    ));
    assert!(workflow(&bus, epoch, &design).concluded_positively());
    assert_finish_detail(&bus, &design, conclusion);
    clean(&root, bus);
}

fn assert_finish_detail(bus: &Bus, design: &TaskHandle, conclusion: body::DesignConclusion) {
    let detail = wire::intent::TaskDetail {
        task: design.born().expect("Design handle has a stamp"),
    };
    let Outcome::Reply(reply) =
        crate::board_command::read_task_detail(bus, None, &detail, Actor::TEST_PRINCIPAL)
    else {
        panic!("Design detail did not reply");
    };
    let CommandAnswer::TaskDetail(answer) = reply.body else {
        panic!("expected Design detail");
    };
    assert_eq!(
        answer.finish.expect("finish is readable").step,
        wire::intent::TaskStep::Concluded { conclusion },
    );
}
