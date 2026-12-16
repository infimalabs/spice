//! Journal order preserves the bytes; OMP parent links select the conversation.

use std::collections::HashMap;
use std::io::{self, BufRead, Read as _};

use serde::{Deserialize, Deserializer};

use super::check_cancelled;

const SCAN_BYTES: u64 = 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(rename = "type")]
    kind: RecordKind,
    id: Box<str>,
    #[serde(deserialize_with = "Option::deserialize")]
    parent_id: Option<Box<str>>,
    #[serde(default, deserialize_with = "explicit_leaf")]
    active_leaf_id: Option<Option<Box<str>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RecordKind {
    ResetBoundary,
    #[serde(other)]
    Entry,
}

fn explicit_leaf<'de, D: Deserializer<'de>>(
    value: D,
) -> Result<Option<Option<Box<str>>>, D::Error> {
    Option::deserialize(value).map(Some)
}

#[derive(Default)]
struct Journal {
    entries: HashMap<Box<str>, usize>,
    parents: Vec<Option<Box<str>>>,
    last_self_selected: Option<usize>,
    last: Leaf,
}

#[derive(Default)]
enum Leaf {
    #[default]
    Cleared,
    Entry(usize),
    Earlier(Box<str>),
}

impl Journal {
    fn push(&mut self, line: &[u8]) -> io::Result<()> {
        let record: Record = serde_json::from_slice(line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let index = self.parents.len();
        self.last = match record.active_leaf_id {
            Some(None) => Leaf::Cleared,
            Some(Some(id)) if id != record.id => Leaf::Earlier(id),
            _ => {
                self.last_self_selected = Some(index);
                Leaf::Entry(index)
            }
        };
        if self.entries.insert(record.id, index).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "duplicate OMP journal entry",
            ));
        }
        // /clear leaves the previous journal intact but starts a new conversation.
        self.parents.push(match record.kind {
            RecordKind::ResetBoundary => None,
            RecordKind::Entry => record.parent_id,
        });
        Ok(())
    }

    // OMP's resolveSessionLeafId: off-branch records pin the leaf selected at
    // their append time. A missing pin after a rewrite uses the last self-selection.
    fn leaf(&self) -> Option<usize> {
        match &self.last {
            Leaf::Cleared => None,
            Leaf::Entry(index) => Some(*index),
            Leaf::Earlier(id) => self.entries.get(id).copied().or(self.last_self_selected),
        }
    }

    fn descends_from(
        &self,
        retained: Option<usize>,
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<bool> {
        let mut current = self.leaf();
        let mut found = retained.is_none();
        // Reaching a root proves the active chain. A missing parent or a cycle
        // cannot prove the same conversation even if it encounters the retained ID.
        for _ in 0..=self.parents.len() {
            check_cancelled(cancelled)?;
            let Some(index) = current else {
                return Ok(found);
            };
            found |= Some(index) == retained;
            current = match &self.parents[index] {
                Some(parent) => {
                    let Some(&next) = self.entries.get(parent) else {
                        return Ok(false);
                    };
                    Some(next)
                }
                None => None,
            };
        }
        Ok(false)
    }
}

pub(super) fn extends(
    prefix: &mut impl BufRead,
    full: &mut impl BufRead,
    cancelled: &impl Fn() -> bool,
) -> io::Result<bool> {
    let mut line = Vec::new();
    let mut journal = Journal::default();
    while read_record(prefix, &mut line, cancelled)? {
        if !consume_identical(full, &line, cancelled)? {
            return Ok(false);
        }
        journal.push(&line)?;
    }
    let retained = journal.leaf();
    if !journal.descends_from(None, cancelled)? {
        return Ok(false);
    }
    while read_record(full, &mut line, cancelled)? {
        journal.push(&line)?;
    }
    journal.descends_from(retained, cancelled)
}

fn read_record(
    file: &mut impl BufRead,
    line: &mut Vec<u8>,
    cancelled: &impl Fn() -> bool,
) -> io::Result<bool> {
    line.clear();
    loop {
        check_cancelled(cancelled)?;
        if file.take(SCAN_BYTES).read_until(b'\n', line)? == 0 {
            return if line.is_empty() {
                Ok(false)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incomplete OMP journal entry",
                ))
            };
        }
        if line.ends_with(b"\n") {
            return Ok(true);
        }
    }
}

fn consume_identical(
    full: &mut impl BufRead,
    mut expected: &[u8],
    cancelled: &impl Fn() -> bool,
) -> io::Result<bool> {
    while !expected.is_empty() {
        check_cancelled(cancelled)?;
        let actual = full.fill_buf()?;
        let count = actual.len().min(expected.len());
        if count == 0 || actual[..count] != expected[..count] {
            return Ok(false);
        }
        full.consume(count);
        expected = &expected[count..];
    }
    Ok(true)
}
