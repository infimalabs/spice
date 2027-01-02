use super::*;
use crate::command_client::{self, Host};
use spice::repository::ResolveError;
use wire::intent::{BoardProjectionAnswer, BoardProjectionRead, CommandAnswer};

pub(crate) fn read(contract: &Contract, ambient: &Ambient) -> Outcome<BoardProjectionAnswer> {
    let working = match std::env::current_dir() {
        Ok(working) => working,
        Err(error) => {
            return crate::environment_fault(
                "journal::working-directory-unavailable",
                error.to_string(),
            );
        }
    };
    let repository = match Repository::discover(&working) {
        Ok(repository) => repository,
        Err(error) => return crate::environment_fault(ResolveError::REASON, error.to_string()),
    };
    match command_client::execute_typed(
        Host::new(&repository, ambient),
        contract,
        wire::CommandKind::BoardProjectionRead,
        Vec::new(),
        &BoardProjectionRead {},
    ) {
        Outcome::Reply(Reply {
            position,
            body: CommandAnswer::BoardProjection(answer),
        }) => reply(position, *answer),
        Outcome::Reply(_) => Failure::protocol(
            "journal::board-projection-reply-shape",
            "the resident did not return a Board projection diagnostic",
        )
        .outcome(),
        failure => crate::typed_outcome(failure),
    }
}
