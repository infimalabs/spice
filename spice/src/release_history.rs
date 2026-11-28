//! Git bounds and durable task authority for release-note folding.

use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::fmt;
use std::path::Path;
use std::process::Command;

use dist::{
    BaselineObservation, Correction, Landing, NotesInput, ReleaseCommit, ReviewStanding, TagObject,
};
use wire::manifest::ProductVersion;
use wire::{ReleaseNotes, ReleaseNotesBaseline};

const RECENT_LANDING_LIMIT: usize = 5;

/// Resolve and fold release notes from repository-local Git and journal authority.
///
/// An explicit `baseline` tag replaces automatic prior-release selection and
/// is admitted only as an annotated canonical release tag older than the
/// release and on its first-parent history.
///
/// # Errors
///
/// Refuses an unavailable repository state, an unusable baseline, or any
/// invalid release history.
pub fn draft(
    root: &Path,
    revision: Option<&str>,
    baseline: Option<&str>,
) -> Result<ReleaseNotes, Error> {
    let repository = crate::repository::Repository::discover(root)
        .map_err(|error| Error::Journal(error.to_string()))?;
    let state = repository
        .admit_state()
        .map_err(|error| Error::Journal(error.to_string()))?;
    let reader = journal::JournalReader::open(state.journal())
        .map_err(|error| Error::Journal(error.to_string()))?;
    draft_with_reader(repository.worktree_root(), &reader, revision, baseline)
}

/// Resolve and fold release notes at one repository commit.
fn draft_with_reader(
    root: &Path,
    reader: &journal::JournalReader,
    revision: Option<&str>,
    baseline: Option<&str>,
) -> Result<ReleaseNotes, Error> {
    let history_commit = resolve_commit(root, revision.unwrap_or("HEAD"))?;
    let release_commit = history_commit.clone();
    let product = dist::revision_build_info(root, &history_commit, dist::Build::Staged)
        .map_err(Error::Encoding)?
        .product;
    let release_version = product.to_string();
    let ancestry = first_parent_commits(root, &history_commit)?
        .into_iter()
        .collect::<BTreeSet<_>>();
    let bounds = window_bounds(root, &history_commit, &product, baseline, &ancestry)?;
    let mut window = first_parent_window(root, bounds.base.as_deref(), &history_commit)?;
    if bounds.previous_tag.is_none() {
        exclude_parentless_root(root, &mut window)?;
    }
    let authority = reader
        .read(|read| read.release_note_authority())
        .map_err(|error| Error::Journal(error.to_string()))?;
    let landings = authority
        .landings
        .into_iter()
        .filter(|landing| ancestry.contains(&landing.commit))
        .map(|landing| Landing {
            sequence: landing.seq.get(),
            commit: landing.commit,
            task: landing.task.as_str().to_owned(),
            topic: landing.topic.to_string(),
            title: landing.title,
            contributes: landing.contributes,
            verdict: landing.verdict.map(|verdict| match verdict {
                wire::body::Verdict::Clean => ReviewStanding::Clean,
                wire::body::Verdict::Finding => ReviewStanding::Finding,
            }),
        })
        .collect::<Vec<_>>();
    let relevant_tasks = landings
        .iter()
        .map(|landing| landing.task.as_str())
        .collect::<BTreeSet<_>>();
    let corrections = authority
        .corrections
        .into_iter()
        .filter(|correction| relevant_tasks.contains(correction.correction.as_str()))
        .map(|correction| Correction {
            parent: correction.parent.as_str().to_owned(),
            correction: correction.correction.as_str().to_owned(),
        })
        .collect();
    dist::release_notes(NotesInput {
        release_version,
        release_commit,
        previous_tag: bounds.previous_tag,
        baseline: bounds.baseline,
        window,
        landings,
        corrections,
    })
    .map_err(Error::Fold)
}

/// The prior release bounding one window and the revision its range excludes.
struct WindowBounds {
    previous_tag: Option<String>,
    baseline: Option<ReleaseNotesBaseline>,
    base: Option<String>,
}

/// Admit the requested baseline, or select the newest reachable prior tag.
///
/// An explicit window starts at the admitted commit itself, so the tag cannot
/// move between admission and the history read.
fn window_bounds(
    root: &Path,
    release_commit: &str,
    release_version: &ProductVersion,
    requested: Option<&str>,
    ancestry: &BTreeSet<String>,
) -> Result<WindowBounds, Error> {
    if let Some(tag) = requested {
        let object = tag_object(root, tag)?;
        let on_first_parent = object
            .as_ref()
            .is_some_and(|object| ancestry.contains(&object.commit));
        let observation = BaselineObservation {
            tag: tag.to_owned(),
            object,
            on_first_parent,
        };
        let baseline = dist::admit_baseline(observation, release_version).map_err(Error::Fold)?;
        return Ok(WindowBounds {
            previous_tag: Some(baseline.tag.clone()),
            base: Some(baseline.commit.clone()),
            baseline: Some(baseline),
        });
    }
    let current_tag = format!("v{release_version}");
    let previous_tag = reachable_tags(root, release_commit)?
        .into_iter()
        .find(|tag| tag != &current_tag);
    Ok(WindowBounds {
        base: previous_tag.as_ref().map(|tag| format!("refs/tags/{tag}")),
        previous_tag,
        baseline: None,
    })
}

/// Observe the exact tag reference `refs/tags/{tag}`, absent when missing.
fn tag_object(root: &Path, tag: &str) -> Result<Option<TagObject>, Error> {
    let reference = format!("refs/tags/{tag}");
    let raw = read(
        root,
        &[
            "for-each-ref".to_owned(),
            "--format=%(refname)%00%(objecttype)%00%(tag)%00%(objectname)%00%(*objectname)"
                .to_owned(),
            reference.clone(),
        ],
        "read the release-note baseline tag",
    )?;
    let Some(fields) = raw
        .lines()
        .map(|line| line.split('\0').collect::<Vec<_>>())
        .find(|fields| fields.first() == Some(&reference.as_str()))
    else {
        return Ok(None);
    };
    let [_, kind, declared, object, peeled] = fields.as_slice() else {
        return Err(Error::Encoding(format!(
            "Git tag row for {reference} has an unexpected shape"
        )));
    };
    let annotated = *kind == "tag";
    Ok(Some(TagObject {
        annotated,
        declared_name: (!declared.is_empty()).then(|| (*declared).to_owned()),
        commit: if annotated { peeled } else { object }.to_string(),
    }))
}

fn resolve_commit(root: &Path, revision: &str) -> Result<String, Error> {
    read(
        root,
        &[
            "rev-parse".to_owned(),
            "--verify".to_owned(),
            format!("{revision}^{{commit}}"),
        ],
        "resolve the release commit",
    )
}

fn reachable_tags(root: &Path, release_commit: &str) -> Result<Vec<String>, Error> {
    let raw = read(
        root,
        &[
            "tag".to_owned(),
            "--merged".to_owned(),
            release_commit.to_owned(),
            "--list".to_owned(),
            "v*".to_owned(),
            "--sort=-v:refname".to_owned(),
        ],
        "resolve reachable release tags",
    )?;
    Ok(nonempty_lines(&raw))
}

fn first_parent_commits(root: &Path, release_commit: &str) -> Result<Vec<String>, Error> {
    let raw = read(
        root,
        &[
            "log".to_owned(),
            "--first-parent".to_owned(),
            "--format=%H".to_owned(),
            release_commit.to_owned(),
        ],
        "read first-parent release bounds",
    )?;
    Ok(nonempty_lines(&raw))
}

/// Read the first-parent commits after `base`, or the bounded recent window
/// ending at `release_commit` when no prior release bounds it.
fn first_parent_window(
    root: &Path,
    base: Option<&str>,
    release_commit: &str,
) -> Result<Vec<ReleaseCommit>, Error> {
    let arguments = vec![
        "log".to_owned(),
        "--first-parent".to_owned(),
        "--reverse".to_owned(),
        "--format=%H%x00%ct%x00%s".to_owned(),
        base.map_or_else(
            || release_commit.to_owned(),
            |base| format!("{base}..{release_commit}"),
        ),
    ];
    let raw = read(root, &arguments, "read first-parent release notes")?;
    let commits = raw
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (commit, remainder) = line.split_once('\0').ok_or_else(|| {
                Error::Encoding("Git release-note row has no timestamp boundary".to_owned())
            })?;
            let (committed_at, subject) = remainder.split_once('\0').ok_or_else(|| {
                Error::Encoding("Git release-note row has no subject boundary".to_owned())
            })?;
            let committed_at = committed_at.parse::<i64>().map_err(|error| {
                Error::Encoding(format!("Git release-note timestamp is invalid: {error}"))
            })?;
            Ok(ReleaseCommit {
                commit: commit.to_owned(),
                committed_at,
                subject: subject.to_owned(),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(if base.is_none() {
        bound_recent(commits)
    } else {
        commits
    })
}

fn nonempty_lines(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn bound_recent<T>(mut commits: Vec<T>) -> Vec<T> {
    let first = commits.len().saturating_sub(RECENT_LANDING_LIMIT);
    drop(commits.drain(..first));
    commits
}

fn exclude_parentless_root(root: &Path, commits: &mut Vec<ReleaseCommit>) -> Result<(), Error> {
    let Some(first) = commits.first() else {
        return Ok(());
    };
    let object = read(
        root,
        &["cat-file".to_owned(), "-p".to_owned(), first.commit.clone()],
        "read the first release boundary",
    )?;
    if !commit_object_has_parent(&object) {
        commits.remove(0);
    }
    Ok(())
}

fn commit_object_has_parent(object: &str) -> bool {
    object
        .lines()
        .take_while(|line| !line.is_empty())
        .any(|line| line.starts_with("parent "))
}

fn read(root: &Path, arguments: &[String], action: &str) -> Result<String, Error> {
    let output = run(root, arguments)?;
    if output.status == 0 {
        Ok(output.stdout.trim_end_matches('\n').to_owned())
    } else {
        Err(Error::Command(output.detail(action)))
    }
}

fn run(root: &Path, arguments: &[String]) -> Result<GitOutput, Error> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| Error::Launch(error.to_string()))?;
    let status = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout)
        .map_err(|error| Error::Encoding(format!("Git stdout is not UTF-8: {error}")))?;
    let stderr = String::from_utf8(output.stderr)
        .map_err(|error| Error::Encoding(format!("Git stderr is not UTF-8: {error}")))?;
    Ok(GitOutput {
        status,
        stdout,
        stderr,
    })
}

struct GitOutput {
    status: i32,
    stdout: String,
    stderr: String,
}

impl GitOutput {
    fn detail(&self, action: &str) -> String {
        let detail = [&self.stdout, &self.stderr]
            .into_iter()
            .map(|part| part.trim())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if detail.is_empty() {
            format!("could not {action} (git exit {})", self.status)
        } else {
            format!("could not {action} (git exit {})\n{detail}", self.status)
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Launch(String),
    Encoding(String),
    Command(String),
    Journal(String),
    Fold(dist::NotesError),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Launch(detail) => write!(formatter, "could not launch Git: {detail}"),
            Self::Encoding(detail) | Self::Command(detail) | Self::Journal(detail) => {
                formatter.write_str(detail)
            }
            Self::Fold(error) => error.fmt(formatter),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Fold(error) => Some(error),
            Self::Launch(_) | Self::Encoding(_) | Self::Command(_) | Self::Journal(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{bound_recent, commit_object_has_parent};

    #[test]
    fn an_untagged_window_keeps_the_latest_bound_in_first_parent_order() {
        let commits = (1..=7).map(|index| format!("commit-{index}")).collect();

        assert_eq!(
            bound_recent(commits),
            ["commit-3", "commit-4", "commit-5", "commit-6", "commit-7"]
        );
    }

    #[test]
    fn only_a_parent_in_the_commit_header_prevents_the_initial_boundary() {
        assert!(!commit_object_has_parent(
            "tree abc\nauthor A\ncommitter A\n\nparent text in the message\n"
        ));
        assert!(commit_object_has_parent(
            "tree abc\nparent def\nauthor A\ncommitter A\n\nmessage\n"
        ));
    }
}
