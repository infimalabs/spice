use super::*;

pub(super) fn candidate(
    bus: &Bus,
    epoch: CanonicalUuid,
    plan: &TaskHandle,
    title: &str,
    draft: bool,
    term: &[&str],
) -> TaskHandle {
    let current = board(bus, epoch, Actor::TEST_PRINCIPAL);
    let parent = at(&current, plan);
    let CommandAnswer::Task(answer) = assert_committed(issue(
        bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskAdd,
        vec![
            Witness::Absence { task: stamp(title) },
            statement_witness(parent),
            workflow_witness(parent),
        ],
        &TaskAdd {
            origin: Some(fixture_origin()),
            preparation: Some(plan.clone()),
            topic: Some("/board/test".parse().unwrap()),
            draft,
            term: term.iter().map(|term| (*term).to_owned()).collect(),
            ..adding(title, "Offer one way to implement this Plan.")
        },
    )) else {
        panic!("creation returns the candidate Draft")
    };
    answer.task
}

#[test]
fn repeat_filing_reports_current_eligibility_without_a_second_submission() {
    let (root, bus, epoch, seats) = fixture("plan-file-repeat", 2);
    let plan = add_planning(
        &bus,
        epoch,
        "Plan a verified change",
        wire::TaskIntent::Plan,
        None,
    );
    let draft = candidate(
        &bus,
        epoch,
        &plan,
        "File a verified change",
        true,
        &["The change is verified"],
    );
    let holder = Actor::Lane(seats[0].lane);
    claim_task(&bus, epoch, &seats[0], &holder, &plan);
    let witnesses = |heads: &BoardTask| {
        vec![
            statement_witness(heads),
            workflow_witness(heads),
            deferral_witness(heads),
        ]
    };
    let filing = TaskFile {
        task: draft.clone(),
        topic: None,
        claim: false,
        recover: false,
    };
    let command =
        |actor, expected| fixture_command(epoch, actor, CommandKind::TaskFile, expected, &filing);
    let pending = board(&bus, epoch, holder.clone());
    let parked = witnesses(at(&pending, &draft));
    let first_command = command(holder.clone(), parked.clone());
    let first = dispatch(&bus, &first_command).expect("filing dispatches");
    assert_committed(first.clone());
    assert_eq!(
        bus.read(move |read| read.command_replay(&first_command))
            .unwrap(),
        Some(journal::CommandReplay::Exact(first))
    );

    let filed = board(&bus, epoch, holder.clone());
    let row = at(&filed, &draft);
    let heads = witnesses(row);
    assert!(row.workflow.body.is_submitted_draft());
    let count = fact_count(&bus);
    for (actor, witnesses, reason) in [
        (holder.clone(), heads.clone(), "task::already-filed"),
        (holder.clone(), parked, "task::witness-moved"),
        (
            Actor::Lane(seats[1].lane),
            heads.clone(),
            "task::file-authority",
        ),
    ] {
        let refused = dispatch(&bus, &command(actor, witnesses)).expect("filing dispatches");
        assert_eq!(refusal_reason(&refused), reason);
    }
    assert_eq!(fact_count(&bus), count);
    assert_eq!(
        at(&board(&bus, epoch, holder.clone()), &draft).workflow,
        row.workflow
    );

    assert_committed(issue(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        CommandKind::TaskDefer,
        vec![workflow_witness(row), deferral_witness(row)],
        &TaskDefer {
            task: draft.clone(),
            wait: instant_after(current_instant().unwrap(), 300).unwrap(),
        },
    ));
    let deferred = board(&bus, epoch, holder.clone());
    let mut stale_deferral = witnesses(at(&deferred, &draft));
    stale_deferral[2] = heads[2].clone();
    let refused = dispatch(&bus, &command(holder, stale_deferral)).expect("filing dispatches");
    assert_eq!(refusal_reason(&refused), "board::witness-moved");
    assert_committed(complete(&bus, epoch, &seats[0], &plan));
    clean(&root, bus);
}

#[test]
fn parked_work_neither_earns_credit_nor_contradicts_no_work() {
    let (root, bus, epoch, seats) = fixture("plan-parked-no-work", 2);
    let plan = add_planning(
        &bus,
        epoch,
        "Assess whether work is needed",
        wire::TaskIntent::Plan,
        None,
    );
    let parked = candidate(
        &bus,
        epoch,
        &plan,
        "Optional adjustment",
        true,
        &["The adjustment is verified"],
    );
    let outcome = done(&bus, epoch, &seats[0], &plan);
    assert!(
        matches!(outcome, Outcome::Refusal(refusal) if refusal.reason() == "task::plan-output-missing")
    );
    assert_committed(dispose(
        &bus,
        epoch,
        &seats[0],
        &plan,
        body::PlanDisposition::NoWork {},
        None,
    ));
    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
    record_clean(
        &bus,
        epoch,
        &seats[1],
        &plan,
        "The covered need requires no execution.",
    );
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&current, &plan).workflow.body.concluded_positively());
    assert!(at(&current, &parked).workflow.body.is_draft());
    clean(&root, bus);
}

#[test]
fn adopted_work_earns_plan_credit_only_after_filing() {
    let (root, bus, epoch, seats) = fixture("plan-adopted-draft", 2);
    let plan = add_planning(
        &bus,
        epoch,
        "Plan the adjustment",
        wire::TaskIntent::Plan,
        None,
    );
    let saved = super::super::draft_filing::add_draft(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        "Adjustment",
        None,
        &["The adjustment is verified"],
    );
    assert_committed(super::super::preparation::adopt_output(
        &bus, epoch, &saved, &plan,
    ));
    assert!(matches!(
        done(&bus, epoch, &seats[0], &plan),
        Outcome::Refusal(refusal) if refusal.reason() == "task::plan-output-missing"
    ));
    assert_committed(super::super::draft_filing::file(&bus, epoch, &saved));
    assert_committed(complete(&bus, epoch, &seats[0], &plan));
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&current, &saved).workflow.body.is_draft());

    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
    record_clean(&bus, epoch, &seats[1], &plan, "Release the filed work.");
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&current, &saved).workflow.body.is_activated());
    clean(&root, bus);
}

#[test]
fn review_releases_filed_work_only_and_names_an_incomplete_candidate() {
    let (root, bus, epoch, seats) = fixture("plan-filed-work", 2);
    let plan = add_planning(
        &bus,
        epoch,
        "Plan a verified change",
        wire::TaskIntent::Plan,
        None,
    );
    let parked = candidate(
        &bus,
        epoch,
        &plan,
        "Other design direction",
        true,
        &["The direction is verified"],
    );
    let selected = candidate(
        &bus,
        epoch,
        &plan,
        "Chosen implementation",
        false,
        &["The output is verified"],
    );
    let incomplete = candidate(
        &bus,
        epoch,
        &plan,
        "Implementation without checks",
        true,
        &[],
    );
    let holder = Actor::Lane(seats[0].lane);
    claim_task(&bus, epoch, &seats[0], &holder, &plan);
    assert_committed(super::super::draft_filing::file_as(
        &bus,
        epoch,
        &incomplete,
        holder,
    ));
    let Outcome::Refusal(refusal) = complete(&bus, epoch, &seats[0], &plan) else {
        panic!("the incomplete sibling must be diagnosed even beside a valid candidate");
    };
    assert_eq!(refusal.reason(), "task::plan-candidate-incomplete");
    assert_eq!(
        refusal
            .diagnostic()
            .and_then(wire::RefusalDiagnostic::observed),
        Some(incomplete.as_str())
    );
    assert_committed(super::super::edit::correct(
        &bus,
        epoch,
        Actor::TEST_PRINCIPAL,
        &TaskEdit {
            term: Some(vec!["The failure path is verified".to_owned()]),
            ..only(&incomplete)
        },
    ));
    assert_committed(complete(&bus, epoch, &seats[0], &plan));
    claim_task(&bus, epoch, &seats[1], &Actor::Lane(seats[1].lane), &plan);
    record_clean(
        &bus,
        epoch,
        &seats[1],
        &plan,
        "Both filed candidates can execute.",
    );
    let current = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    assert!(at(&current, &selected).workflow.body.is_activated());
    assert!(at(&current, &incomplete).workflow.body.is_activated());
    let saved = &at(&current, &parked).workflow.body;
    assert!(saved.is_draft() && saved.status.is_pending());
    clean(&root, bus);
}
