//! Operator settlement: withdrawal, closure, and Design conclusion.

use super::*;

/// Map the operator settlement leaves to their typed commands.
pub(super) fn client_settle(
    repository: Host<'_>,
    contract: &Contract,
    matches: &ArgMatches,
) -> Outcome<CommandAnswer> {
    if contract.path == ["task", "close"] {
        client_close(repository, contract, matches)
    } else if contract.path == ["task", "finish"] {
        client_finish(repository, contract, matches)
    } else {
        client_delete(repository, contract, matches)
    }
}

fn client_close(
    repository: Host<'_>,
    contract: &Contract,
    matches: &ArgMatches,
) -> Outcome<CommandAnswer> {
    mutate_task_from_board(repository, contract, matches, |_board, task, heads| {
        Ok((
            CommandKind::TaskClose,
            vec![
                statement_witness(heads),
                workflow_witness(heads),
                claim_witness(heads),
            ],
            serde_json::to_value(TaskClose {
                task,
                validation: matches
                    .get_one::<String>("validation")
                    .cloned()
                    .unwrap_or_default(),
                force_claimed: matches.get_flag("force-claimed"),
            })
            .expect("typed intent encodes"),
        ))
    })
}

fn client_delete(
    repository: Host<'_>,
    contract: &Contract,
    matches: &ArgMatches,
) -> Outcome<CommandAnswer> {
    mutate_task_from_board(repository, contract, matches, |_board, task, heads| {
        // Law::DELETE names the claim head, and claim_witness spells the
        // absence of a claim as `head: None`. That is the point: an unclaimed
        // task witnesses that it was unclaimed, so a claim landing between this
        // board read and the door turns the withdrawal into a refusal instead
        // of silently taking the new holder's work.
        Ok((
            CommandKind::TaskDelete,
            vec![
                statement_witness(heads),
                workflow_witness(heads),
                claim_witness(heads),
            ],
            serde_json::to_value(TaskDelete {
                task,
                reason: matches
                    .get_one::<String>("REASON")
                    .cloned()
                    .unwrap_or_default(),
                force_claimed: matches.get_flag("force-claimed"),
            })
            .expect("typed intent encodes"),
        ))
    })
}

/// Finish a Design with an explicit outcome and an optional note.
fn client_finish(
    repository: Host<'_>,
    contract: &Contract,
    matches: &ArgMatches,
) -> Outcome<CommandAnswer> {
    let outcome = match matches.get_one::<String>("outcome").map(String::as_str) {
        Some("delivered") => body::DesignOutcome::Delivered,
        Some("failed") => body::DesignOutcome::Failed,
        _ => {
            return refusal(
                "task::finish-outcome",
                None,
                "use --outcome delivered or failed",
            );
        }
    };
    let note = matches
        .get_one::<String>("note")
        .cloned()
        .unwrap_or_default();
    let conclusion = body::DesignConclusion::finish(outcome, note);
    mutate_task_from_board(repository, contract, matches, |_board, task, heads| {
        if wire::intent::is_open_design(heads.statement.body.intent, &heads.workflow.body)
            && heads.nested_acceptance.is_some()
        {
            return Err(crate::board_command::mutation::nested_finish_refusal(&task));
        }
        // Law::CLOSE witnesses the claim head, so a claim landing between
        // this read and the door refuses the conclusion.
        Ok((
            CommandKind::TaskConclude,
            vec![
                statement_witness(heads),
                workflow_witness(heads),
                claim_witness(heads),
            ],
            serde_json::to_value(TaskConclude { task, conclusion }).expect("typed intent encodes"),
        ))
    })
}
