use super::*;

#[test]
fn a_malformed_decision_refusal_shows_a_body_the_command_accepts() {
    assert!(
        decode_decision(DECISION_EXAMPLE).is_ok(),
        "the example refuses"
    );
    let Err(Outcome::Refusal(refusal)) = decode_decision("{}") else {
        panic!("an empty decision decoded");
    };
    let diagnostic = refusal.diagnostic().expect("a refusal diagnostic");
    assert_eq!(diagnostic.reason(), "preparation::argument-invalid");
    assert!(
        diagnostic
            .detail()
            .expect("a refusal detail")
            .contains(DECISION_EXAMPLE)
    );
}

#[test]
fn intake_teaches_the_same_exact_decision_for_peer_and_last_resort() {
    use wire::rooms::{ProposalDuty, RoomSource};
    let example = decode_decision(DECISION_EXAMPLE).unwrap();
    let task = TaskHandle::for_topic(
        &"/design/test".parse::<wire::Topic>().unwrap(),
        &example.decision.controller,
    );
    let pass = wire::Seq::new(1203).unwrap();
    let room = wire::Seq::new(1207);
    let proposal = wire::rooms::SubmittedPass {
        statement: example.basis.statement,
        outputs: example.basis.outputs,
        approval: None,
    };
    for (duty, expected) in [
        (ProposalDuty::Peer, "independent team peer"),
        (
            ProposalDuty::LastResort,
            "your own proposal as a last resort",
        ),
    ] {
        let Outcome::Reply(Reply {
            body: CommandAnswer::Text(answer),
            ..
        }) = decision_duty_reply(
            room.unwrap(),
            &task,
            pass,
            &proposal,
            room,
            example.decision.decision,
            duty,
        )
        else {
            panic!("admitted duty must produce task intake");
        };
        assert!(answer.text.contains(expected));
        let templates = answer
            .text
            .lines()
            .filter_map(|line| line.strip_prefix("spice task decide '")?.strip_suffix('\''))
            .collect::<Vec<_>>();
        let [return_template, resolve_template] = templates.as_slice() else {
            panic!("intake should teach both ways to decide");
        };
        for decision in [
            decode_decision(return_template).unwrap(),
            decode_decision(&resolve_template.replace("<accepted or rejected>", "accepted"))
                .unwrap(),
        ] {
            assert_eq!(
                decision.source,
                RoomSource::Journal {
                    fact: wire::SequenceCode::new(pass.get())
                }
            );
            assert_eq!(decision.decision, example.decision);
            assert_eq!(decision.basis.statement, proposal.statement);
            assert_eq!(decision.basis.room, room);
            assert_eq!(decision.basis.outputs, proposal.outputs);
        }
    }
}

#[test]
fn empty_team_intake_teaches_both_terminal_outcomes_for_its_exact_pass() {
    use wire::rooms::{DecisionOutcome, ProposalDuty, RoomSource};
    let example = decode_decision(DECISION_EXAMPLE).unwrap();
    let task = TaskHandle::for_topic(
        &"/design/test".parse::<wire::Topic>().unwrap(),
        &example.decision.controller,
    );
    let pass = wire::Seq::new(1203).unwrap();
    let room = wire::Seq::new(1207);
    let proposal = wire::rooms::SubmittedPass {
        statement: example.basis.statement,
        outputs: Vec::new(),
        approval: None,
    };
    let Outcome::Reply(Reply {
        body: CommandAnswer::Text(answer),
        ..
    }) = decision_duty_reply(
        pass,
        &task,
        pass,
        &proposal,
        room,
        example.decision.decision,
        ProposalDuty::LastResort,
    )
    else {
        panic!("admitted duty must produce task intake");
    };
    let mut delivered = false;
    let mut failed = false;
    for text in answer
        .text
        .lines()
        .filter_map(|line| line.strip_prefix("spice task decide '")?.strip_suffix('\''))
    {
        let decision = decode_decision(text).unwrap();
        assert_eq!(decision.decision, example.decision);
        assert_eq!(
            decision.source,
            RoomSource::Journal {
                fact: wire::SequenceCode::new(pass.get())
            }
        );
        assert_eq!(decision.basis.statement, proposal.statement);
        assert_eq!(decision.basis.room, room);
        assert!(decision.basis.outputs.is_empty());
        delivered |= matches!(decision.outcome, DecisionOutcome::Concluded { .. });
        failed |= matches!(decision.outcome, DecisionOutcome::Collapsed { .. });
    }
    assert!(delivered && failed);
}
