use super::*;
use crate::command_client::{self, SelectedCommand};
use wire::intent::{CommandAnswer, ReplayDiagnosticsAnswer};

pub(crate) fn read(contract: &Contract, ambient: &Ambient) -> Outcome<ReplayDiagnosticsAnswer> {
    let state = match state() {
        Ok(state) => state,
        Err(error) => return error.outcome(),
    };
    match command_client::execute(
        state.serve(),
        contract,
        SelectedCommand::ReplayDiagnosticsRead,
        ambient,
    ) {
        Outcome::Reply(Reply {
            position,
            body: CommandAnswer::ReplayDiagnostics(answer),
        }) => reply(position, *answer),
        Outcome::Reply(_) => Failure::protocol(
            "journal::replay-reply-shape",
            "the resident did not return a replay diagnostic",
        )
        .outcome(),
        failure => crate::typed_outcome(failure),
    }
}
