//! OMP gives a write-conflict continuation a new session ID. Only a unique
//! chain carrying the complete retained transcript can change the launch pin.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;
use wire::CanonicalUuid;

const HEADER_BYTES: u64 = 16 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Opening {
    Title,
    Session(Header),
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Header {
    version: u8,
    id: CanonicalUuid,
    cwd: PathBuf,
    continuation_of: Option<CanonicalUuid>,
}

struct Transcript {
    path: PathBuf,
    stamp: String,
    id: CanonicalUuid,
}

impl Transcript {
    fn from_entry(entry: fs::DirEntry) -> io::Result<Option<Self>> {
        let name = entry.file_name();
        let Some((stamp, id)) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".jsonl"))
            .and_then(|name| name.rsplit_once('_'))
            .and_then(|(stamp, id)| Some((stamp, id.parse().ok()?)))
        else {
            return Ok(None);
        };
        Ok(entry.file_type()?.is_file().then(|| Self {
            path: entry.path(),
            stamp: stamp.to_owned(),
            id,
        }))
    }

    fn open(&self) -> io::Result<(Option<Header>, BufReader<File>)> {
        let mut file = BufReader::new(File::open(&self.path)?);
        let mut line = Vec::new();
        let first = opening(&mut file, &mut line)?;
        let header = match first {
            Some(Opening::Title) => opening(&mut file, &mut line)?,
            other => other,
        };
        Ok((
            match header {
                Some(Opening::Session(header)) => Some(header),
                _ => None,
            },
            file,
        ))
    }
}

fn opening(file: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<Opening>> {
    line.clear();
    file.take(HEADER_BYTES).read_until(b'\n', line)?;
    Ok(line
        .ends_with(b"\n")
        .then(|| serde_json::from_slice(line).ok())
        .flatten())
}

pub(super) fn select(
    directory: &Path,
    worktree: &Path,
    original: CanonicalUuid,
    cancelled: impl Fn() -> bool,
) -> io::Result<Option<CanonicalUuid>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        check_cancelled(&cancelled)?;
        if let Some(file) = Transcript::from_entry(entry?)? {
            files.push(file);
        }
    }
    let mut originals = files.iter().filter(|file| file.id == original);
    let Some(mut current) = originals.next() else {
        return Ok(None);
    };
    if originals.next().is_some() {
        return Err(ambiguous(original));
    }
    let mut links: HashMap<_, Vec<_>> = HashMap::new();
    for file in files.iter().filter(|file| file.stamp > current.stamp) {
        check_cancelled(&cancelled)?;
        if let Some(parent) = file.open()?.0.and_then(|h| h.continuation_of) {
            links.entry(parent).or_default().push(file);
        }
    }
    while let Some(children) = links.remove(&current.id) {
        let [child] = children.as_slice() else {
            return Err(ambiguous(current.id));
        };
        if files
            .iter()
            .filter(|file| file.id == child.id)
            .take(2)
            .count()
            != 1
        {
            return Err(ambiguous(child.id));
        }
        prove_link(current, child, worktree, &cancelled)?;
        current = child;
    }
    Ok((current.id != original).then_some(current.id))
}

fn ambiguous(id: CanonicalUuid) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("ambiguous session continuation at {id}"),
    )
}

fn stamp(path: &Path) -> io::Result<(u64, SystemTime)> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session moved during recovery",
        ));
    }
    Ok((metadata.len(), metadata.modified()?))
}

fn prove_link(
    parent: &Transcript,
    child: &Transcript,
    worktree: &Path,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let before = (stamp(&parent.path)?, stamp(&child.path)?);
    let (ancestor, mut prefix) = parent.open()?;
    let (descendant, mut full) = child.open()?;
    let refusal = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} does not preserve session {}", child.id, parent.id),
        )
    };
    let (Some(ancestor), Some(descendant)) = (ancestor, descendant) else {
        return Err(refusal());
    };
    if child.stamp <= parent.stamp
        || ancestor.version != 3
        || descendant.version != ancestor.version
        || ancestor.id != parent.id
        || descendant.id != child.id
        || descendant.continuation_of != Some(parent.id)
        || ancestor.cwd != worktree
        || descendant.cwd != worktree
        || !extends(&mut prefix, &mut full, cancelled)?
        || before != (stamp(&parent.path)?, stamp(&child.path)?)
    {
        return Err(refusal());
    }
    Ok(())
}

fn extends(
    prefix: &mut impl BufRead,
    full: &mut impl BufRead,
    cancelled: &impl Fn() -> bool,
) -> io::Result<bool> {
    let mut last = b'\n';
    loop {
        check_cancelled(cancelled)?;
        let left = prefix.fill_buf()?;
        if left.is_empty() {
            return Ok(last == b'\n');
        }
        let right = full.fill_buf()?;
        let count = left.len().min(right.len());
        if count == 0 || left[..count] != right[..count] {
            return Ok(false);
        }
        last = left[count - 1];
        prefix.consume(count);
        full.consume(count);
    }
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> io::Result<()> {
    if cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "lane start cancelled",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
