//! Lane selectors written on the command line.
//!
//! Every occupant code a lane has shown, current or historical, names that
//! lane: the resident resolves it against one residency snapshot, so seated
//! and vacant lanes resolve alike and a historical code is as good as the
//! current one. Display names are never selectors. A canonical lane UUID still
//! passes through unchanged for tooling that holds one.

use wire::intent::{BoardRead, CommandAnswer};
use wire::{CanonicalUuid, OccupantAddress, Outcome, Refusal};

use crate::{command_client::Host, protocol_fault};

/// What one written selector names before the resident resolves it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Written {
    Code(OccupantAddress),
    Lane(CanonicalUuid),
}

fn parse(written: &str) -> Option<Written> {
    written
        .parse()
        .map(Written::Code)
        .or_else(|_| written.parse().map(Written::Lane))
        .ok()
}

/// The canonical lane `written` selects, or the refusal naming why none.
pub(crate) fn resolve(
    host: Host<'_>,
    written: &str,
    reason: &str,
) -> Result<CanonicalUuid, Outcome<CommandAnswer>> {
    let code = match parse(written) {
        Some(Written::Code(code)) => code,
        Some(Written::Lane(lane)) => return Ok(lane),
        None => {
            return Err(Outcome::Refusal(Refusal::bare(
                wire::RefusalDiagnostic::new(
                    reason.to_owned(),
                    Some("lane".to_owned()),
                    Some("an occupant code the lane has shown".to_owned()),
                    Some(written.to_owned()),
                )
                .with_detail("`spice lane list` shows each lane's current code"),
            )));
        }
    };
    let board = crate::board_command::current_board(host, BoardRead::Lane { code })?;
    board
        .selected
        .map(|selection| selection.lane)
        .ok_or_else(|| {
            protocol_fault(
                "lane::selection-missing",
                "the resident answered a lane selection read without its selection",
            )
        })
}
