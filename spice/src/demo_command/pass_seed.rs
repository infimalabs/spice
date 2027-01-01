use super::*;

const DESIGN_STAMP: &str = "dM27Rjglh";
const DESIGN_TITLE: &str = "Choose status output delivery";
const FIRST_OUTPUT_STAMP: &str = "dM27bwP5r";
const FIRST_OUTPUT_TITLE: &str = "Add newline-delimited JSON status";
const SECOND_OUTPUT_STAMP: &str = "dM27m76S0";
const SECOND_OUTPUT_TITLE: &str = "Document status output compatibility";

pub(super) fn seed(journal: &mut journal::Journal) -> DemoResult<()> {
    let design: wire::TaskStamp = DESIGN_STAMP
        .parse()
        .expect("demo pass Design stamp is valid");
    let statement = seed_board_task(
        journal,
        DemoBoardTask {
            born: design.clone(),
            title: DESIGN_TITLE,
            topic: DEMO_TOPIC,
            term: &[],
            preparation: None,
            intent: Some(wire::TaskIntent::Design),
            dependencies: Vec::new(),
            flow: &["design"],
            at: "2026-07-11T05:13:00.000000Z",
        },
    )?;
    let first: wire::TaskStamp = FIRST_OUTPUT_STAMP
        .parse()
        .expect("demo first output stamp is valid");
    let first = seed_output(
        journal,
        &design,
        &first,
        FIRST_OUTPUT_TITLE,
        &[
            "Each status record is one complete JSON object.",
            "Human-readable status output remains unchanged.",
        ],
        (Some(wire::TaskIntent::Plan), &["plan", "review"]),
        "2026-07-11T05:14:00.000000Z",
    )?;
    let second: wire::TaskStamp = SECOND_OUTPUT_STAMP
        .parse()
        .expect("demo second output stamp is valid");
    let second = seed_output(
        journal,
        &design,
        &second,
        SECOND_OUTPUT_TITLE,
        &[
            "Compatibility guarantees name every stable field.",
            "Examples cover successful and failed lane records.",
        ],
        (Some(wire::TaskIntent::Plan), &["plan", "review"]),
        "2026-07-11T05:15:00.000000Z",
    )?;

    final_word(journal, &design, "2026-07-11T05:15:30.000000Z")?;
    complete_pass(
        journal,
        &design,
        statement,
        vec![first, second],
        "2026-07-11T05:16:00.000000Z",
    )?;
    seed_retained_offer(journal)
}

/// One undecided offer from before Designs required direct planning outputs.
fn seed_retained_offer(journal: &mut journal::Journal) -> DemoResult<()> {
    let birth = |at| {
        wire::TaskStamp::for_micros(instant(at).get().as_microsecond())
            .expect("retained offer stamp")
    };
    let at = "2026-07-11T05:17:00.000000Z";
    let design = birth(at);
    let statement = seed_board_task(
        journal,
        DemoBoardTask {
            born: design.clone(),
            title: "Revisit an earlier status output offer",
            topic: DEMO_TOPIC,
            term: &[],
            preparation: None,
            intent: Some(wire::TaskIntent::Design),
            dependencies: Vec::new(),
            flow: &["design"],
            at,
        },
    )?;
    let at = "2026-07-11T05:18:00.000000Z";
    let output = seed_output(
        journal,
        &design,
        &birth(at),
        "Implement the status output directly",
        &["Each status record is one complete JSON object."],
        (None, &["todo", "review"]),
        at,
    )?;
    complete_pass(
        journal,
        &design,
        statement,
        vec![output],
        "2026-07-11T05:19:00.000000Z",
    )?;
    Ok(())
}

/// The demo lane's room post before it ends the Design pass.
fn final_word(
    journal: &mut journal::Journal,
    design: &wire::TaskStamp,
    at: &str,
) -> DemoResult<()> {
    let at = instant(at);
    let mut write = JournalWrite::new(
        Actor::Lane(uuid(DEMO_LANE)),
        format!("task:{design}")
            .parse()
            .expect("demo Design origin is valid"),
        at,
        Producer::CommandDoor,
    );
    write
        .fact(
            wire::rooms::RoomPublished {
                room: design.clone(),
                publication: wire::rooms::RoomAuthorityStamp::for_micros(at.get().as_microsecond())
                    .expect("the final word instant names a publication"),
                content: wire::rooms::RoomPublicationContent::Authored {
                    text: "Both outputs together deliver the purpose: scripts get one JSON object \
                           per line, and the compatibility note keeps the text format stable."
                        .to_owned(),
                },
            },
            FactCause::Root,
        )
        .map_err(build_failure)?;
    journal.apply(write).map_err(commit_failure)?;
    Ok(())
}

/// End `design`'s pass in round `round` at `at`, leaving it awaiting the
/// operator's decision, and return the completion's position.
fn complete_pass(
    journal: &mut journal::Journal,
    design: &wire::TaskStamp,
    round: wire::Seq,
    outputs: Vec<wire::rooms::OutputRevision>,
    at: &str,
) -> DemoResult<wire::Seq> {
    let lane = uuid(DEMO_LANE);
    let occupant = uuid(DEMO_OCCUPANT);
    let phase = wire::Phase::Design;
    let validation = "Charged every term, offered the outputs, and posted why they deliver.";
    let source = body::SourceBoundary::Proven { heads: Vec::new() };
    let actor = Actor::Lane(lane);
    let mut completed = JournalWrite::new(
        actor.clone(),
        format!("task:{design}")
            .parse()
            .expect("demo Design origin is valid"),
        instant(at),
        Producer::CommandDoor,
    );
    let arrived = completed
        .fact(
            body::TaskArrived {
                design_outcome: None,
                task: design.clone(),
                operation: None,
                claimed: round,
                lane,
                occupant,
                phase,
                round,
                validation: validation.to_owned(),
                git: None,
                source: source.clone(),
                disposition: None,
            },
            FactCause::Root,
        )
        .map_err(build_failure)?;
    completed
        .fact(
            body::TaskRoundCompleted {
                task: design.clone(),
                phase,
                round,
                participants: vec![body::RoundParticipant {
                    claimed: round,
                    actor,
                    lane,
                    occupant,
                    validation: validation.to_owned(),
                    git: None,
                    source,
                }],
                status: body::TaskCompletionStatus::Pending,
                next: None,
                disposition: None,
                proposal: Some(wire::rooms::SubmittedPass {
                    statement: round,
                    outputs,
                    approval: Some(wire::rooms::ProposalApproval::Operator {
                        principal: uuid(DEMO_PRINCIPAL),
                    }),
                }),
            },
            FactCause::Pending(arrived),
        )
        .map_err(build_failure)?;
    Ok(journal.apply(completed).map_err(commit_failure)?.last())
}

fn seed_output(
    journal: &mut journal::Journal,
    design: &wire::TaskStamp,
    output: &wire::TaskStamp,
    title: &str,
    term: &[&str],
    (intent, flow): (Option<wire::TaskIntent>, &[&str]),
    at: &str,
) -> DemoResult<wire::rooms::OutputRevision> {
    let position = seed_board_task(
        journal,
        DemoBoardTask {
            born: output.clone(),
            title,
            topic: DEMO_TOPIC,
            term,
            preparation: Some(wire::TaskPreparation {
                filing_required: false,
                parent: design.clone(),
                controller: design.clone(),
                construction: output.clone(),
            }),
            intent,
            dependencies: Vec::new(),
            flow,
            at,
        },
    )?;
    Ok(output_revision(output, position))
}

fn output_revision(output: &wire::TaskStamp, position: wire::Seq) -> wire::rooms::OutputRevision {
    wire::rooms::OutputRevision {
        task: output.clone(),
        statement: position,
        workflow: position,
        dependencies: Vec::new(),
    }
}

pub(super) fn seed_settled_design_pass(
    journal: &mut journal::Journal,
    design: &wire::TaskStamp,
    statement: wire::Seq,
    output: &wire::TaskStamp,
    revision: wire::Seq,
) -> DemoResult<()> {
    let decision_ref = wire::rooms::DecisionRef {
        controller: design.clone(),
        decision: wire::SequenceCode::new(1),
    };
    let revisions = vec![output_revision(output, revision)];
    let pass = complete_pass(
        journal,
        design,
        statement,
        revisions.clone(),
        "2026-07-11T05:10:30.000000Z",
    )?;
    let decision = wire::rooms::PreparationDecision {
        decision: decision_ref.clone(),
        source: wire::rooms::RoomSource::Journal {
            fact: wire::SequenceCode::new(pass.get()),
        },
        basis: wire::rooms::DecisionBasis {
            statement,
            room: None,
            outputs: revisions.clone(),
        },
        outcome: wire::rooms::DecisionOutcome::Resolved {
            outputs: vec![wire::rooms::OutputDecision {
                output: output.clone(),
                verdict: wire::rooms::OutputVerdict::Accepted,
                comment: Some("Keep the output small and machine-readable.".to_owned()),
            }],
            comment: Some("Accepted for the deterministic history proof.".to_owned()),
        },
    };
    let mut decided = JournalWrite::new(
        Actor::Principal(uuid(DEMO_PRINCIPAL)),
        format!("task:{design}")
            .parse()
            .expect("demo Design origin is valid"),
        instant("2026-07-11T05:10:40.000000Z"),
        Producer::CommandDoor,
    );
    let decision_fact = decided
        .fact(
            wire::rooms::PreparationDecided {
                decision,
                route: None,
            },
            FactCause::Root,
        )
        .map_err(build_failure)?;
    let authorization = wire::rooms::ExecutionAuthorization {
        decision: decision_ref,
        selected_outputs: vec![output.clone()],
        output_revisions: revisions,
    };
    activate_demo_output(&mut decided, authorization, output, decision_fact)?;
    journal.apply(decided).map_err(commit_failure)?;
    Ok(())
}

fn activate_demo_output(
    decided: &mut JournalWrite,
    authorization: wire::rooms::ExecutionAuthorization,
    output: &wire::TaskStamp,
    decision_fact: journal::PendingFact,
) -> DemoResult<()> {
    let authorized = decided
        .fact(
            wire::rooms::ExecutionAuthorized { authorization },
            FactCause::Pending(decision_fact),
        )
        .map_err(build_failure)?;
    let advanced = decided
        .fact(
            body::TaskPhased {
                task: output.clone(),
                phase: wire::Phase::Todo,
            },
            FactCause::Pending(authorized),
        )
        .map_err(build_failure)?;
    decided.workflow_head(output.clone(), advanced, move |_| WorkflowHead {
        flow: vec![wire::Phase::Draft, wire::Phase::Todo],
        phase: wire::Phase::Todo,
        status: wire::WorkflowStatus::pending(),
        deferral: None,
        submitted: false,
        generation: 0,
    });
    Ok(())
}
