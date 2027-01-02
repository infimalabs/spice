use super::*;

/// OOPS intake records prospective work under its Design regardless of destination.
/// Drive policy is checked when the controlled Draft is released, not when authored.
#[test]
fn reporting_intake_keeps_outputs_in_controlled_draft() {
    let (root, bus, epoch, seats) = fixture("oops-capability-intake", 1);
    let seat = &seats[0];
    authorize_lane_creation(&bus, epoch, seat);
    policy(&root, "[]");
    let actor = Actor::Lane(seat.lane);
    let design = stamp("oops-capability-design");
    for label in ["oops-capability-report", "oops-next-report"] {
        let before = board(&bus, epoch, actor.clone());
        let generation = before.oops_generation.as_ref();
        let mut expected = vec![
            Witness::Absence { task: stamp(label) },
            Witness::OopsGeneration {
                head: generation.map(|head| head.position),
                design: generation.and_then(|head| head.body.design.clone()),
            },
        ];
        if let Some(heads) = before
            .tasks
            .iter()
            .find(|heads| heads.statement.body.born == design)
        {
            expected.push(statement_witness(heads));
            expected.push(workflow_witness(heads));
        } else {
            expected.push(Witness::Absence {
                task: design.clone(),
            });
        }
        let cursor = bus.cursor().unwrap();
        let outcome = issue(
            &bus,
            epoch,
            actor.clone(),
            CommandKind::TaskOopsAdd,
            expected.clone(),
            &TaskOopsAdd {
                design: design.clone(),
                title: "Record friction under restrictive policy".into(),
                origin: Some(fixture_origin()),
                topic: Some("/board/manual".parse().unwrap()),
            },
        );
        assert_eq!(refusal_reason(&outcome), "task::topic-managed");
        assert_eq!(bus.cursor().unwrap(), cursor);
        let CommandAnswer::Task(answer) = assert_committed(issue(
            &bus,
            epoch,
            actor.clone(),
            CommandKind::TaskOopsAdd,
            expected,
            &TaskOopsAdd {
                design: design.clone(),
                title: "Record friction under restrictive policy".into(),
                origin: Some(fixture_origin()),
                topic: None,
            },
        )) else {
            panic!("OOPS returns a task receipt")
        };
        let after = board(&bus, epoch, actor.clone());
        assert_eq!(
            after.oops_generation.as_ref().unwrap().body.design,
            Some(design.clone())
        );
        let report = at(&after, &answer.task);
        assert_eq!(
            report.statement.body.topic.path,
            Some("/oops".parse().unwrap())
        );
        assert!(report.workflow.body.is_draft());
        assert!(!report.workflow.body.submitted);
        let preparation = report
            .statement
            .body
            .preparation
            .as_ref()
            .expect("controlled output");
        assert_eq!(preparation.parent, design);
        assert_eq!(preparation.controller, design);
        assert!(report.statement.body.dependencies.is_empty());
        assert!(report.claims.is_empty());
        assert!(answer.claim.is_none());
        assert!(answer.ownership.as_ref().unwrap().teams.is_empty());
        let design_heads = after
            .tasks
            .iter()
            .find(|heads| heads.statement.body.born == design)
            .unwrap();
        let design_topic = "/oops/design".parse().unwrap();
        assert_eq!(design_heads.statement.body.topic.path, Some(design_topic));
        assert!(design_heads.workflow.body.is_activated());
    }
    clean(&root, bus);
}

#[test]
fn manual_file_and_edit_cannot_change_a_saved_topic() {
    let (root, bus, epoch, seats) = fixture("oops-reserved-placement", 1);
    let seat = &seats[0];
    authorize_lane_creation(&bus, epoch, seat);
    policy(&root, "true");
    let actor = Actor::Lane(seat.lane);

    let mut draft_add = authored_add(
        "An ordinary saved Draft",
        "/board/test",
        Some("todo"),
        &["The Draft remains in its ordinary topic"],
    );
    draft_add.draft = true;
    let draft = issue_add(&bus, epoch, actor.clone(), "oops-reserved-draft", draft_add);
    let current = board(&bus, epoch, actor.clone());
    let heads = at(&current, &draft);
    let before = bus.cursor().unwrap();
    let filing = issue(
        &bus,
        epoch,
        actor.clone(),
        CommandKind::TaskFile,
        vec![
            statement_witness(heads),
            workflow_witness(heads),
            deferral_witness(heads),
        ],
        &TaskFile {
            task: draft.clone(),
            topic: Some("/oops/report".parse().unwrap()),
            claim: false,
            recover: false,
        },
    );
    assert!(
        matches!(
            filing,
            Outcome::Refusal(ref refusal)
                if refusal.reason() == "task::topic-managed"
        ),
        "{filing:?}"
    );
    assert_eq!(bus.cursor().unwrap(), before);

    let editing = issue(
        &bus,
        epoch,
        actor,
        CommandKind::TaskEdit,
        vec![statement_witness(heads)],
        &TaskEdit {
            topic: Some("/oops".parse().unwrap()),
            ..only(&draft)
        },
    );
    assert!(
        matches!(
            editing,
            Outcome::Refusal(ref refusal)
                if refusal.reason() == "task::topic-managed"
        ),
        "{editing:?}"
    );
    assert_eq!(bus.cursor().unwrap(), before);
    let unchanged = board(&bus, epoch, Actor::TEST_PRINCIPAL);
    let heads = at(&unchanged, &draft);
    let saved = "/board/test".parse().unwrap();
    assert_eq!(heads.statement.body.topic.path, Some(saved));
    assert!(heads.workflow.body.is_draft());
    clean(&root, bus);
}
