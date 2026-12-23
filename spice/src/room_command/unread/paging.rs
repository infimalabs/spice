use std::ops::Range;

use clap::ArgMatches;
use serde::Deserialize;
use spice::rooms::{CatchUpBudget, MAX_CATCH_UP_BYTES, MAX_CATCH_UP_ITEMS};
use wire::rooms::RoomAuthorityStamp;
use wire::{CanonicalUuid, Outcome, Refusal, Seq, SpiceCommand, TaskStamp};

use super::{Failure, Item, store};

const DELIVERY: &str = "room-delivery lane=";

/// A read position names the last shown publication, not a delivery receipt.
#[derive(Debug)]
pub(crate) struct Paging {
    after: Option<(TaskStamp, RoomAuthorityStamp)>,
    limit: Option<usize>,
    max_bytes: Option<usize>,
    pub(super) budget: CatchUpBudget,
}

impl Paging {
    pub(crate) fn parse(matches: &ArgMatches, lane: CanonicalUuid) -> Result<Self, Refusal> {
        let request = crate::read_page::request(matches, "room")?;
        let after = matches.get_one::<String>("after");
        let bound = after.map(|cursor| parse_cursor(cursor, lane)).transpose()?;
        let budget = CatchUpBudget::new(
            request.rows.unwrap_or(MAX_CATCH_UP_ITEMS),
            request.bytes.unwrap_or(MAX_CATCH_UP_BYTES),
        )
        .map_err(|error| {
            crate::read_page::refusal(
                "room",
                "bound-exceeded",
                Some(error.to_string()),
                "pass positive bounds within the lane room inbox limits",
            )
        })?;
        Ok(Self {
            after: bound,
            limit: request.rows,
            max_bytes: request.bytes,
            budget,
        })
    }

    pub(super) fn resolve(&self, read: &journal::JournalRead<'_>) -> Result<Option<Seq>, Failure> {
        let Some((room, publication)) = &self.after else {
            return Ok(None);
        };
        read.room_publication_seq(room, publication)
            .map_err(store)?
            .map(Some)
            .ok_or_else(|| Failure::Refusal(cursor_invalid(&format!("{room}.{publication}"))))
    }

    pub(super) fn next(&self, lane: CanonicalUuid, item: &Item) -> SpiceCommand {
        let cursor = format!("{lane}.{}.{}", item.anchor, item.publication.publication);
        let mut words = vec!["inbox".to_owned(), "--after".to_owned(), cursor];
        for (flag, value) in [("--limit", self.limit), ("--max-bytes", self.max_bytes)] {
            if let Some(value) = value {
                words.extend([flag.to_owned(), value.to_string()]);
            }
        }
        SpiceCommand::new("room", words).expect("a room inbox continuation is a Spice command")
    }
}

fn parse_cursor(
    cursor: &str,
    lane: CanonicalUuid,
) -> Result<(TaskStamp, RoomAuthorityStamp), Refusal> {
    let parsed = || {
        let (owner, rest) = cursor.split_once('.')?;
        if owner.parse::<CanonicalUuid>().ok()? != lane {
            return None;
        }
        let (room, publication) = rest.split_once('.')?;
        Some((room.parse().ok()?, publication.parse().ok()?))
    };
    parsed().ok_or_else(|| cursor_invalid(cursor))
}

fn cursor_invalid(cursor: &str) -> Refusal {
    crate::read_page::refusal(
        "room",
        "cursor-invalid",
        Some(cursor.to_owned()),
        "use the continuation returned by this lane's room inbox, or start again without --after",
    )
}

/// The represented page may advance delivery only once everything through
/// `after` has landed. A caller-supplied read position never counts as delivery.
pub(crate) struct Delivery {
    pub(crate) through: Seq,
    pub(crate) after: Option<Seq>,
    pub(crate) bytes: Range<usize>,
}

pub(super) fn closing(lane: CanonicalUuid, through: Seq, after: Option<Seq>) -> String {
    match after {
        Some(after) => format!(
            "{DELIVERY}{lane} after={} through={}",
            after.get(),
            through.get()
        ),
        None => format!("{DELIVERY}{lane} through={}", through.get()),
    }
}

/// Match the page's delivery line, either in text (possibly line numbered)
/// or as the delivery field of a complete JSON reply. Quoted bodies are inert.
pub(crate) fn delivery(text: &str, lane: CanonicalUuid) -> Option<Delivery> {
    let opening = format!("{DELIVERY}{lane} ");
    text.lines()
        .rev()
        .filter(|line| line.contains(&opening))
        .find_map(|line| receipt(text, delivery_line(line)?, &opening))
}

fn delivery_line(line: &str) -> Option<&str> {
    #[derive(Deserialize)]
    struct Body<'a> {
        #[serde(borrow)]
        delivery: Option<&'a str>,
    }

    if line.starts_with('{') {
        let Outcome::Reply(reply) = serde_json::from_str::<Outcome<Body<'_>>>(line).ok()? else {
            return None;
        };
        return reply.body.delivery;
    }
    // The host's read tool may prefix the line with a decimal line number.
    let prefix = line.bytes().take_while(u8::is_ascii_digit).count();
    if prefix == 0 {
        Some(line)
    } else {
        line[prefix..].strip_prefix(':')
    }
}

fn receipt(text: &str, line: &str, opening: &str) -> Option<Delivery> {
    let positions = line.strip_prefix(opening)?;
    let (after, through) = if let Some(bounds) = positions.strip_prefix("after=") {
        let (after, through) = bounds.split_once(" through=")?;
        (Some(position(after)?), position(through)?)
    } else {
        (None, position(positions.strip_prefix("through=")?)?)
    };
    if after.is_some_and(|after| after >= through) {
        return None;
    }
    let start = line.as_ptr().addr() - text.as_ptr().addr();
    Some(Delivery {
        through,
        after,
        bytes: start..start + line.len(),
    })
}

fn position(text: &str) -> Option<Seq> {
    text.parse().ok().and_then(Seq::new)
}
