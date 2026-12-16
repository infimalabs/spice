//! OMP gives a write-conflict continuation a new session ID. Only a unique
//! chain preserving the retained bytes and active branch can change the launch pin.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;
use wire::CanonicalUuid;

mod ancestry;

const HEADER_BYTES: u64 = 16 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Opening<T> {
    Title,
    Session(T),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claim {
    id: String,
    #[serde(default)]
    continuation_of: serde_json::Value,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Header {
    version: u8,
    id: CanonicalUuid,
    cwd: PathBuf,
    continuation_of: Option<CanonicalUuid>,
}

#[derive(Debug)]
pub(super) struct Transcript {
    pub(super) path: PathBuf,
    stamp: String,
    pub(super) id: CanonicalUuid,
}

fn generated_name(path: &Path) -> Option<(&str, CanonicalUuid)> {
    let (stamp, id) = path.file_stem()?.to_str()?.rsplit_once('_')?;
    Some((stamp, id.parse().ok()?))
}

fn open<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<(Option<T>, BufReader<File>)> {
    let mut file = BufReader::new(File::open(path)?);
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

fn opening<T: serde::de::DeserializeOwned>(
    file: &mut impl BufRead,
    line: &mut Vec<u8>,
) -> io::Result<Option<Opening<T>>> {
    line.clear();
    file.take(HEADER_BYTES).read_until(b'\n', line)?;
    Ok(
        (line.ends_with(b"\n") || (line.len() as u64) < HEADER_BYTES)
            .then(|| serde_json::from_slice(line).ok())
            .flatten(),
    )
}

#[derive(Default)]
struct Inventory {
    duplicate: HashMap<CanonicalUuid, bool>,
    original: Option<Transcript>,
    links: HashMap<CanonicalUuid, Vec<Transcript>>,
}

impl Inventory {
    fn observe(&mut self, entry: fs::DirEntry, original: CanonicalUuid) -> io::Result<()> {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            return Ok(());
        }
        let kind = entry.file_type()?;
        // An alternative name may still claim the same ID in its header.
        // A link can count against uniqueness but cannot supply proof.
        if !(kind.is_file() || kind.is_symlink() && path.is_file()) {
            return Ok(());
        }
        let (header, _) = open::<Claim>(&path)?;
        let claimed = header.as_ref().and_then(|h| {
            h.id.parse()
                .or_else(|_| h.id.to_ascii_lowercase().parse())
                .ok()
        });
        let named = generated_name(&path);
        let name_id = named.map(|(_, id)| id);
        for id in [name_id, claimed.filter(|id| Some(*id) != name_id)]
            .into_iter()
            .flatten()
        {
            self.duplicate
                .entry(id)
                .and_modify(|duplicate| *duplicate = true)
                .or_insert(false);
        }
        if let Some((stamp, id)) = named.filter(|_| kind.is_file()) {
            let file = || Transcript {
                stamp: stamp.to_owned(),
                path: path.clone(),
                id,
            };
            if id == original {
                self.original = Some(file());
            } else if let Some(parent) = header
                .as_ref()
                .and_then(|h| h.continuation_of.as_str()?.parse().ok())
            {
                self.links.entry(parent).or_default().push(file());
            }
        }
        Ok(())
    }

    fn require_unique(&self, id: CanonicalUuid) -> io::Result<()> {
        if self.duplicate.get(&id) == Some(&true) {
            return Err(ambiguous(id));
        }
        Ok(())
    }
}

pub(super) fn select(
    directory: &Path,
    worktree: &Path,
    original: CanonicalUuid,
    cancelled: impl Fn() -> bool,
) -> io::Result<Option<Transcript>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut inventory = Inventory::default();
    for entry in entries {
        check_cancelled(&cancelled)?;
        inventory.observe(entry?, original)?;
    }
    inventory.require_unique(original)?;
    let Some(mut current) = inventory.original.take() else {
        return Ok(None);
    };
    let oldest = current.stamp.clone();
    while let Some(children) = inventory.links.remove(&current.id) {
        let mut later = children.into_iter().filter(|file| file.stamp > oldest);
        let Some(child) = later.next() else {
            break;
        };
        if later.next().is_some() {
            return Err(ambiguous(current.id));
        }
        inventory.require_unique(child.id)?;
        prove_link(&current, &child, worktree, &cancelled)?;
        current = child;
    }
    Ok((current.id != original).then_some(current))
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
    let (ancestor, mut prefix) = open::<Header>(&parent.path)?;
    let (descendant, mut full) = open::<Header>(&child.path)?;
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
        || !ancestry::extends(&mut prefix, &mut full, cancelled)?
        || before != (stamp(&parent.path)?, stamp(&child.path)?)
    {
        return Err(refusal());
    }
    Ok(())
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
