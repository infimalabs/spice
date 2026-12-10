//! Authored `SYN` publication packets.
//!
//! ```text
//! selector = occupant[#task] | task | #task | #KEY
//! occupant = agent-code
//!
//! SYN selector+ [separator] body
//! ```
//!
//! The packet shares the structural rules of keyed controls: one token run,
//! one optional separator from the shared set, then the body. Quotation, code,
//! and rendered-source context decide whether a structurally valid header
//! speaks. It retires nothing; its body is the source hunk the packet owns.
//!
//! The run starts only at a first token that is a selector or is shaped like a
//! mistaken one, so a mistaken room or key is refused aloud rather than read as
//! prose. Each later token extends the run only when it spells a selector or
//! carries a room-shaped `#` qualifier; the first other token begins the body.
//!
//! An explicit audience is one [`OccupantAddress`]. A bare task handle records
//! only in that task's room. A pointer-only selector names an exact input first
//! when it is a bare key, and a task first when it is a task-shaped handle;
//! publication can then link the exact trailing key when no such task exists.
//!
//! A body begins after the run and its optional separator and runs to the next
//! placed SYN, ACK, FIN, NAK, or RST header or the end of the prose, with
//! surrounding whitespace trimmed. Spaces, line breaks, blank lines, and
//! packet-like text that places no header are body content. A header in a
//! Markdown list item or fenced block is quoted prose: it opens no packet and
//! bounds no body. Text before the first header belongs to no packet.

use std::ops::Range;

use wire::outbox::PacketGrammar;
use wire::{OccupantAddress, OccupantAddressError, TaskHandle, TaskHandleError};

use super::{separator_after, skip_emphasis, skip_header_space, token_delimited};
use crate::Key;

/// The word an authored publication packet leads with.
pub const MARKER: &str = "SYN";

/// Why a selector spelled as a steering key in occupant position publishes
/// nothing: that spelling belongs after `#`.
pub const KEY_RECIPIENT: &str = "syn::recipient-key";

/// The byte that opens a selector's task or input context.
const CONTEXT: u8 = b'#';

/// One placed packet: its header and what it publishes, or why it publishes
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Header bytes from the marker, including touching emphasis, through the
    /// selector run and any separator and emphasis closing it.
    pub header: Range<usize>,
    /// The publication the packet requests, refused whole on any defect.
    pub publication: Result<Publication, MessageRefusal>,
}

/// A well-formed packet: its routes and the body hunk it publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    /// Distinct routes in source order.
    pub routes: Vec<Route>,
    /// The nonempty trimmed body hunk, protocol headers excluded.
    pub body: Range<usize>,
}

impl Publication {
    /// Every explicitly addressed occupant, in source order.
    pub fn addresses(&self) -> impl Iterator<Item = OccupantAddress> + '_ {
        self.routes.iter().filter_map(|route| match route.audience {
            Some(Audience::Occupant(address)) => Some(address),
            Some(Audience::Input) | None => None,
        })
    }
}

/// Where one selector directs attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Audience {
    /// One exact occupant, by its address.
    Occupant(OccupantAddress),
    /// Exact input whose currently authorized counterpart receives a linked
    /// line.
    Input,
}

impl std::fmt::Display for Audience {
    /// Human-readable destination used by duplicate-route refusals.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Occupant(address) => address.fmt(formatter),
            Self::Input => formatter.write_str("the input counterpart"),
        }
    }
}

/// One selector: an occupant, an exact input, a room record, or an occupant in
/// a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// Explicit occupant or exact input counterpart; absent on a room-only
    /// `#TASK` record, which reaches nobody.
    pub audience: Option<Audience>,
    /// Task whose room context the route carries; absent on a direct route.
    pub context: Option<TaskHandle>,
    /// Exact input selector a linked route names, or the trailing input-key
    /// fallback for a pointer-only task handle.
    pub direction: Option<String>,
    /// Byte range of the whole selector.
    pub span: Range<usize>,
}

/// Why one placed packet publishes nothing.
///
/// Refusal covers the whole packet: no route is guessed, deduplicated, or
/// dropped, and no neighboring packet lends its body. The first defect in
/// source order decides: each selector, then the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageRefusal {
    /// A selector's explicit recipient is not an occupant address.
    Recipient {
        /// Byte range of the recipient.
        span: Range<usize>,
        /// Why the recipient is not an address.
        error: OccupantAddressError,
    },
    /// A selector's `#` qualifier does not spell a task handle.
    Context {
        /// Byte range of the qualifier after its `#`.
        span: Range<usize>,
        /// Why the qualifier is not a task handle.
        error: TaskHandleError,
    },
    /// An occupant selector names an input key, which is pointer-only.
    DirectionAudience {
        /// Byte range of the selector.
        span: Range<usize>,
    },
    /// An occupant selector is spelled as a steering key, which names an
    /// input only after `#`.
    KeyRecipient {
        /// Byte range of the key-shaped recipient.
        span: Range<usize>,
    },
    /// A destination is named more than once.
    Repeated {
        /// The repeated destination.
        audience: Audience,
        /// Byte range of its later naming.
        span: Range<usize>,
    },
    /// A room-only route names a task another room-only route already names.
    RepeatedContext {
        /// The later spelling of the repeated task.
        context: TaskHandle,
        /// Byte range of the later selector.
        span: Range<usize>,
    },
    /// Nothing but whitespace lies between the header and the next boundary.
    EmptyBody,
}

impl MessageRefusal {
    /// Stable refusal name.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Recipient { .. } => "syn::recipient-malformed",
            Self::Context { .. } => "syn::context-malformed",
            Self::DirectionAudience { .. } => "syn::input-audience",
            Self::KeyRecipient { .. } => KEY_RECIPIENT,
            Self::Repeated { .. } => "syn::recipient-repeated",
            Self::RepeatedContext { .. } => "syn::context-repeated",
            Self::EmptyBody => "syn::body-empty",
        }
    }
}

pub(super) struct Header {
    /// Each selector as a half-open byte range.
    pub(super) tokens: Vec<(usize, usize)>,
    /// Header end: past the separator and its closing emphasis, or past the
    /// last selector.
    pub(super) end: usize,
}

/// The selector run after one SYN marker, if the marker opens an attempt.
///
/// A selector is an ASCII-alphanumeric-or-hyphen run, optionally followed by
/// `#` and another such run; selectors are separated by header space or a
/// comma. The first selector opens an attempt anywhere authored prose can
/// place a packet when it spells a route (an address, a task handle, a
/// steering key, or a task or input context) or is shaped like a mistaken
/// room (a hyphen, or a `#` qualifier with a letter or hyphen), so that
/// mistake is refused rather than ignored. A later selector extends the run
/// when it spells a route, a key written where an occupant belongs included,
/// or carries a room-shaped `#` qualifier; anything else begins the body. A
/// marker whose first token is neither is ordinary prose.
pub(super) fn header_after(
    prose: &str,
    marker_end: usize,
    grammar: PacketGrammar,
) -> Option<Header> {
    let marker_boundary = skip_emphasis(prose, marker_end);
    let cursor = skip_header_space(prose, marker_boundary);
    if cursor == marker_boundary {
        return None;
    }
    let first = selector_at(prose, cursor, grammar).filter(|&(start, end)| {
        let (lead, context) = split(prose, start, end);
        spells(prose, lead.clone(), context.clone())
            || prose[lead].contains('-')
            || context.is_some_and(|context| room_shaped(&prose[context]))
    })?;
    let mut tokens = vec![first];
    let mut last = skip_emphasis(prose, first.1);
    loop {
        let mut next = skip_header_space(prose, last);
        if prose.as_bytes().get(next) == Some(&b',') {
            next = skip_header_space(prose, next + 1);
        }
        let Some(token) = selector_at(prose, next, grammar).filter(|&(start, end)| {
            let (lead, context) = split(prose, start, end);
            context
                .clone()
                .is_some_and(|context| room_shaped(&prose[context]))
                || spells(prose, lead, context)
        }) else {
            break;
        };
        tokens.push(token);
        last = skip_emphasis(prose, token.1);
    }
    Some(Header {
        end: separator_after(prose, last).0,
        tokens,
    })
}

/// One selector-shaped token at `cursor`, past touching emphasis.
fn selector_at(prose: &str, cursor: usize, grammar: PacketGrammar) -> Option<(usize, usize)> {
    let bytes = prose.as_bytes();
    let run = |from: usize| {
        from + bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'-')
            .count()
    };
    let start = skip_emphasis(prose, cursor);
    let mut end = run(start);
    if bytes.get(end) == Some(&CONTEXT) {
        end = run(end + 1);
    }
    (end > start
        && (grammar == PacketGrammar::Original
            || token_delimited(prose, skip_emphasis(prose, end))))
    .then_some((start, end))
}

/// Whether a selector's lead and qualifier spell a route.
fn spells(prose: &str, lead: Range<usize>, context: Option<Range<usize>>) -> bool {
    let lead = &prose[lead];
    lead.parse::<OccupantAddress>().is_ok()
        || lead.parse::<TaskHandle>().is_ok()
        || Key::shaped(lead)
        || context.is_some_and(|context| {
            let context = &prose[context];
            context.parse::<TaskHandle>().is_ok() || Key::shaped(context)
        })
}

/// Whether a `#` qualifier is shaped like a room, however misspelled.
fn room_shaped(context: &str) -> bool {
    context
        .bytes()
        .any(|byte| byte.is_ascii_alphabetic() || byte == b'-')
}

/// One selector's lead range and, when qualified, its context range.
fn split(prose: &str, start: usize, end: usize) -> (Range<usize>, Option<Range<usize>>) {
    match prose[start..end].find(char::from(CONTEXT)) {
        Some(at) => (start..start + at, Some(start + at + 1..end)),
        None => (start..end, None),
    }
}

/// Judge one placed header against the boundary its body runs to.
pub(super) fn judge(prose: &str, start: usize, header: Header, boundary: usize) -> Message {
    Message {
        header: start..header.end,
        publication: publication(prose, &header, boundary),
    }
}

fn publication(
    prose: &str,
    header: &Header,
    boundary: usize,
) -> Result<Publication, MessageRefusal> {
    let routes = routes(prose, &header.tokens)?;
    let hunk = &prose[header.end..boundary.max(header.end)];
    let leading = hunk.len() - hunk.trim_start().len();
    let body = hunk.trim();
    if body.is_empty() {
        return Err(MessageRefusal::EmptyBody);
    }
    let start = header.end + leading;
    Ok(Publication {
        routes,
        body: start..start + body.len(),
    })
}

/// Judge every SYN selector in source order, refusing the first defect.
fn routes(prose: &str, tokens: &[(usize, usize)]) -> Result<Vec<Route>, MessageRefusal> {
    let mut routes: Vec<Route> = Vec::with_capacity(tokens.len());
    for &(start, end) in tokens {
        let route = route(prose, start, end)?;
        if let Some(audience) = route.audience
            && routes.iter().any(|known| known.audience == Some(audience))
        {
            let span = match audience {
                Audience::Occupant(_) => split(prose, start, end).0,
                Audience::Input => route.span.clone(),
            };
            return Err(MessageRefusal::Repeated { audience, span });
        }
        if route.audience.is_none()
            && let Some(context) = &route.context
            && routes
                .iter()
                .any(|known| known.audience.is_none() && same_task(known.context.as_ref(), context))
        {
            return Err(MessageRefusal::RepeatedContext {
                context: context.clone(),
                span: route.span,
            });
        }
        routes.push(route);
    }
    Ok(routes)
}

/// Judge one selector: its occupant, exact input, or task context.
fn route(prose: &str, start: usize, end: usize) -> Result<Route, MessageRefusal> {
    let (recipient_span, qualifier) = split(prose, start, end);
    let written = &prose[recipient_span.clone()];
    if qualifier.is_none()
        && let Ok(context) = written.parse::<TaskHandle>()
    {
        return Ok(Route {
            audience: None,
            context: Some(context),
            direction: None,
            span: start..end,
        });
    }
    if qualifier.is_none() && written.contains('-') {
        let error = written
            .parse::<TaskHandle>()
            .expect_err("an admitted bare task handle already returned");
        return Err(MessageRefusal::Context {
            span: recipient_span,
            error,
        });
    }
    let recipient = match written {
        "" => None,
        written => Some(Audience::Occupant(written.parse().map_err(|error| {
            if Key::shaped(written) {
                MessageRefusal::KeyRecipient {
                    span: recipient_span,
                }
            } else {
                MessageRefusal::Recipient {
                    span: recipient_span,
                    error,
                }
            }
        })?)),
    };
    let direction = qualifier
        .as_ref()
        .filter(|span| !prose[(*span).clone()].contains('-'))
        .filter(|span| prose[(*span).clone()].parse::<Key>().is_ok())
        .map(|span| prose[span.clone()].to_owned());
    if direction.is_some() && recipient.is_some() {
        return Err(MessageRefusal::DirectionAudience { span: start..end });
    }
    let context = match direction {
        Some(_) => None,
        None => qualifier
            .clone()
            .map(|span| task_context(prose, span))
            .transpose()?,
    };
    let direction = direction.or_else(|| {
        let stamp = (recipient.is_none() && context.is_some())
            .then(|| context.as_ref()?.born().ok().map(|born| born.to_string()))
            .flatten()?;
        Key::shaped(&stamp).then_some(stamp)
    });
    Ok(Route {
        audience: recipient
            .or((context.is_none() && direction.is_some()).then_some(Audience::Input)),
        context,
        direction,
        span: start..end,
    })
}

fn task_context(prose: &str, span: Range<usize>) -> Result<TaskHandle, MessageRefusal> {
    prose[span.clone()]
        .parse::<TaskHandle>()
        .map_err(|error| MessageRefusal::Context { span, error })
}

/// Whether two spellings name one task: a renamed handle keeps its birth stamp.
fn same_task(known: Option<&TaskHandle>, context: &TaskHandle) -> bool {
    known.is_some_and(|known| known.born().ok() == context.born().ok())
}

/// Where a body preceding the header at `start` ends.
///
/// Presentation framing that alone precedes a placed header on its line belongs
/// to that header, so the earlier body ends at the line start.
pub(super) fn boundary_before(prose: &str, floor: usize, start: usize) -> usize {
    let line_start = prose[..start]
        .rfind('\n')
        .map_or(0, |newline| newline + 1)
        .max(floor);
    let framed = prose[line_start..start].chars().all(|character| {
        character.is_ascii_digit()
            || matches!(
                character,
                ' ' | '\t' | '-' | '+' | '*' | '[' | '.' | ')' | '\u{2013}' | '\u{2014}'
            )
    });
    if framed { line_start } else { start }
}
