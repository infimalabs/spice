use super::*;
use wire::body::{
    RoundParticipant, SourceBoundary, TaskArrived, TaskCompletionStatus, TaskRoundCompleted,
};
use wire::principal::{PrincipalAdmitted, PrincipalHead, PrincipalProfile, PrincipalRole};
use wire::rooms::{ProposalApproval, SubmittedPass};

fn retained(pinned: bool, moved: bool) -> (Journal, TaskStamp, Seq, Seq) {
    let mut journal = Journal::in_memory().unwrap();
    let principal = Actor::TEST_PRINCIPAL.principal().unwrap();
    let roles = BTreeSet::from([PrincipalRole::Operator]);
    let mut admission = write_as(Actor::Spice);
    let born = admission
        .fact(
            PrincipalAdmitted {
                principal,
                profile: PrincipalProfile::default(),
                roles: roles.clone(),
                capability: None,
            },
            FactCause::Root,
        )
        .unwrap();
    admission.principal_head(born, move |born| PrincipalHead {
        principal,
        born,
        profile: PrincipalProfile::default(),
        roles,
        capability: None,
    });
    journal.apply(admission).unwrap();
    let task = design_task(&mut journal, 90);
    let statement = cursor(&journal).unwrap();
    let lane = uuid("018f82d4-6f59-7d06-92e3-bce913116321");
    let occupant = uuid("018f82d4-6f59-7d06-92e3-bce913116322");
    let actor = Actor::Lane(lane);
    let mut write = write_as(actor.clone());
    let source = SourceBoundary::Proven { heads: Vec::new() };
    let validation = "Researched the proposed work.".to_owned();
    let arrived = write
        .fact(
            TaskArrived {
                task: task.clone(),
                phase: wire::Phase::Design,
                round: statement,
                claimed: statement,
                lane,
                occupant,
                validation: validation.clone(),
                source: source.clone(),
                operation: None,
                design_outcome: None,
                git: None,
                disposition: None,
            },
            FactCause::Root,
        )
        .unwrap();
    write
        .fact(
            TaskRoundCompleted {
                task: task.clone(),
                phase: wire::Phase::Design,
                round: statement,
                participants: vec![RoundParticipant {
                    claimed: statement,
                    actor,
                    lane,
                    occupant,
                    validation,
                    git: None,
                    source,
                }],
                status: TaskCompletionStatus::Pending,
                next: None,
                disposition: None,
                proposal: pinned.then_some(SubmittedPass {
                    statement,
                    outputs: Vec::new(),
                    approval: None,
                }),
            },
            FactCause::Pending(arrived),
        )
        .unwrap();
    let pass = journal.apply(write).unwrap().last();
    if moved {
        edit_topic(&mut journal, &task, "/reviewed");
    }
    journal
        .connection
        .execute_batch(
            "DROP TABLE normalized_design_proposals;
         DROP TABLE pending_design_pins;
         DROP TABLE pending_design_passes;
         DROP TABLE recovered_proposal_retirements;
         DROP TABLE task_image_publications;
         UPDATE journal_schema SET version = 4 WHERE singleton = 1;
         PRAGMA user_version = 4;",
        )
        .unwrap();
    (journal, task, pass, statement)
}

#[test]
fn exact_old_proposal_keeps_its_pass_and_operator_approval() {
    for moved in [false, true] {
        let (mut journal, task, pass, statement) = retained(true, moved);
        let through = cursor(&journal);
        crate::migrate::admit(&mut journal.connection).unwrap();
        let proposal = journal
            .read(|read| read.normalized_design_proposal(pass))
            .unwrap()
            .unwrap();
        assert_eq!(
            proposal,
            SubmittedPass {
                statement,
                outputs: Vec::new(),
                approval: Some(ProposalApproval::Operator {
                    principal: Actor::TEST_PRINCIPAL.principal().unwrap(),
                }),
            }
        );
        let (pending, retired) = journal
            .read(|read| {
                Ok((
                    read.pending_design_pass(&task)?,
                    read.recovered_proposal_retirement(pass)?,
                ))
            })
            .unwrap();
        assert_eq!(pending, (!moved).then_some(pass));
        assert_eq!(retired, through.filter(|_| moved));
        assert_eq!(cursor(&journal), through);
    }
}

#[test]
fn unpinned_old_offer_refuses_without_moving_the_schema_or_tape() {
    let (mut journal, _, pass, _) = retained(false, false);
    let error = crate::migrate::admit(&mut journal.connection).unwrap_err();
    assert!(error.to_string().contains("Spice 0.7"));
    let version = journal
        .connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .unwrap();
    assert_eq!(version, 4);
    let present: bool = journal.connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'normalized_design_proposals')",
        [], |row| row.get(0),
    ).unwrap();
    assert!(!present);
    assert_eq!(cursor(&journal), Some(pass));
}
