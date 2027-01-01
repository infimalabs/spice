use super::*;

#[test]
fn filing_requires_the_current_child_contract_before_advancing_or_submitting() {
    for intent in [None, Some(wire::TaskIntent::Plan)] {
        let actor = Actor::TEST_PRINCIPAL;
        let (root, bus, epoch, _) = fixture("draft-filing-child-witness", 1);
        let parent = add_draft(&bus, epoch, actor.clone(), "Empty parent", intent, &[]);
        let child = construct(
            &bus,
            epoch,
            &parent,
            "Substantive direct child",
            true,
            &["The child verifies the behavior"],
        );
        let CommandAnswer::Task(filed) = assert_committed(file(&bus, epoch, &child)) else {
            panic!("filing the child returns a task");
        };
        let read = || {
            let Outcome::Reply(Reply {
                body: CommandAnswer::TaskDetail(answer),
                ..
            }) = read_task_detail(
                &bus,
                None,
                &wire::intent::TaskDetail {
                    task: parent.born().expect("fixture task stamp"),
                },
                actor.clone(),
            )
            else {
                panic!("the parent detail should be available");
            };
            let basis = answer
                .filing_acceptance
                .expect("filed child lends acceptance");
            assert_eq!(basis.child, filed.task);
            (answer.task, basis.expected)
        };
        let submit = |expected| {
            issue(
                &bus,
                epoch,
                actor.clone(),
                CommandKind::TaskFile,
                expected,
                &TaskFile {
                    task: parent.clone(),
                    topic: None,
                    claim: false,
                    recover: false,
                },
            )
        };
        let (draft, current) = read();
        let parent_only = file_witnesses(&draft);
        let mut statement_only = parent_only.clone();
        statement_only.push(current[0].clone());
        let mut stale = parent_only.clone();
        stale.extend(current.clone());
        let refused = |expected| {
            let facts = fact_count(&bus);
            assert_eq!(
                refusal_reason(&submit(expected)),
                "task::term-witness-missing"
            );
            assert_eq!(fact_count(&bus), facts);
            assert_eq!(read().0.workflow, draft.workflow);
        };
        refused(parent_only.clone());
        refused(statement_only);

        let current_board = board(&bus, epoch, actor.clone());
        let child = at(&current_board, &filed.task);
        assert_committed(issue(
            &bus,
            epoch,
            actor.clone(),
            CommandKind::TaskEdit,
            vec![statement_witness(child)],
            &TaskEdit {
                term: Some(vec![
                    "A revised verification covers the behavior".to_owned(),
                ]),
                ..only(&filed.task)
            },
        ));
        refused(stale);

        let (_, revised) = read();
        assert_ne!(revised[0], current[0]);
        let mut stale = parent_only.clone();
        stale.extend(revised.clone());
        assert_committed(issue(
            &bus,
            epoch,
            actor.clone(),
            CommandKind::TaskDefer,
            vec![workflow_witness(child), deferral_witness(child)],
            &TaskDefer {
                task: filed.task.clone(),
                wait: instant_after(current_instant().unwrap(), 300).unwrap(),
            },
        ));
        refused(stale);

        let (_, fresh) = read();
        assert_ne!(fresh[1], revised[1]);
        let mut expected = parent_only;
        expected.extend(fresh);
        assert_committed(submit(expected));
        assert!(
            at(&board(&bus, epoch, actor), &parent)
                .workflow
                .body
                .is_activated()
        );
        clean(&root, bus);
    }
}
