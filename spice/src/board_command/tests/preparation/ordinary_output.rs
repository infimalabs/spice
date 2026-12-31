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
