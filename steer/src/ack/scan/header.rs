//! The one header reader every packet marker shares.
//!
//! A header is its marker, header space, then a run of tokens. A token is a
//! word of ASCII letters, digits, `-` and `#` with any touching Markdown
//! emphasis, and it ends at whitespace, a separator, the `]` closing a
//! bracketed header (`[ACK KEY] applied`), or the end of the prose.
//! Header space or a comma lists the next token, and header space crosses at
//! most one line break. One optional separator closes the run.
//!
//! Each marker supplies only what a token must spell, and which assignments
//! refuse. A token its marker accepts that touches `=` is written as an
//! assignment: it ends the run, and its packet refuses rather than reading the
//! rest as prose. A marker may also refuse an assignment whose name it does
//! not spell, so a copied `NAME=VALUE` field never silently becomes body text.

use std::ops::Range;

use super::{is_separator, separator_after, skip_emphasis, skip_header_space};
use crate::Key;

/// What one marker accepts as a header token.
pub(super) trait Spelling {
    /// The range `word` contributes when it opens a header, if it may.
    fn first(&self, prose: &str, word: Range<usize>) -> Option<Range<usize>>;

    /// The range `word` contributes when it extends an open header, if it may.
    fn later(&self, prose: &str, word: Range<usize>) -> Option<Range<usize>>;

    /// Whether `NAME=VALUE`, whose name this marker does not spell, still
    /// refuses the packet. `value` is the word after `=`, if one is there;
    /// `opens` says whether the assignment stands where the header would open.
    fn assigned(&self, prose: &str, value: Option<Range<usize>>, opens: bool) -> bool;
}

/// One header's token run.
pub(super) struct Run {
    /// Each token as a half-open byte range in the complete prose.
    pub(super) tokens: Vec<(usize, usize)>,
    /// Header end: past the separator and its decoration, or past the last
    /// token.
    pub(super) end: usize,
    /// The separator closing the run, when one does.
    pub(super) separator: Option<char>,
    /// Whether the last token is written as an assignment.
    pub(super) assignment: bool,
}

/// The token run after one marker, if a token its marker spells opens it.
pub(super) fn read(prose: &str, marker_end: usize, spelling: &impl Spelling) -> Option<Run> {
    let marker_boundary = skip_emphasis(prose, marker_end);
    let mut cursor = skip_header_space(prose, marker_boundary);
    if cursor == marker_boundary {
        return None;
    }
    let mut tokens = Vec::new();
    let mut last = cursor;
    while let Some((word, assignment, after)) = word_at(prose, cursor) {
        let spelled = if tokens.is_empty() {
            spelling.first(prose, word.clone())
        } else {
            spelling.later(prose, word.clone())
        };
        let token = match spelled {
            Some(token) => token,
            None if assignment
                && spelling.assigned(
                    prose,
                    word_at(prose, after + 1).map(|(value, ..)| value),
                    tokens.is_empty(),
                ) =>
            {
                word
            }
            None => break,
        };
        tokens.push((token.start, token.end));
        if assignment {
            return Some(Run {
                tokens,
                end: after,
                separator: None,
                assignment: true,
            });
        }
        last = after;
        cursor = skip_header_space(prose, last);
        if prose.as_bytes().get(cursor) == Some(&b',') {
            cursor = skip_header_space(prose, cursor + 1);
        }
    }
    if tokens.is_empty() {
        return None;
    }
    let (end, separator) = separator_after(prose, last);
    Some(Run {
        tokens,
        end,
        separator,
        assignment: false,
    })
}

/// The word at `cursor` past touching emphasis, whether `=` touches it, and
/// the offset after its closing emphasis; `None` when no word ends there.
fn word_at(prose: &str, cursor: usize) -> Option<(Range<usize>, bool, usize)> {
    let start = skip_emphasis(prose, cursor);
    let end = start
        + prose.as_bytes()[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'#'))
            .count();
    if end == start {
        return None;
    }
    let after = skip_emphasis(prose, end);
    let assignment = match prose[after..].chars().next() {
        Some('=') => true,
        Some(character)
            if !character.is_whitespace() && !is_separator(character) && character != ']' =>
        {
            return None;
        }
        _ => false,
    };
    Some((start..end, assignment, after))
}

/// ACK, FIN, NAK and RST tokens each spell one steering key. Copied `#` marks
/// around it and a task stem before it (`DIAGNOS-KEY`) decorate the key.
pub(super) struct Keyed;

impl Spelling for Keyed {
    fn first(&self, prose: &str, word: Range<usize>) -> Option<Range<usize>> {
        key_in(prose, word)
    }

    fn later(&self, prose: &str, word: Range<usize>) -> Option<Range<usize>> {
        key_in(prose, word)
    }

    /// A keyed body needs no separator, so a `NAME=VALUE` after the keys is
    /// the body's own text.
    fn assigned(&self, _: &str, _: Option<Range<usize>>, _: bool) -> bool {
        false
    }
}

fn key_in(prose: &str, word: Range<usize>) -> Option<Range<usize>> {
    let written = &prose[word.clone()];
    let unmarked = written.trim_start_matches('#');
    let start = word.start + written.len() - unmarked.len();
    let end = start + unmarked.trim_end_matches('#').len();
    let stem = prose.as_bytes()[start..end]
        .iter()
        .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        .count();
    let start = if stem > 0 && prose.as_bytes().get(start + stem) == Some(&b'-') {
        start + stem + 1
    } else {
        start
    };
    Key::shaped(&prose[start..end]).then_some(start..end)
}
