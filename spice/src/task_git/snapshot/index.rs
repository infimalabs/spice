//! A snapshot's staged partition: the released index tree, named by a message
//! trailer so the snapshot keeps the single parent every replay picks against.

use super::*;

use std::collections::BTreeSet;

const SUBJECT: &str = "Spice parked worktree snapshot (uncommitted work)";
/// Message trailer naming the index tree the released lane had staged.
const TRAILER: &str = "Spice-Index: ";
/// `update-index --index-info` removes a path given this mode and object.
const REMOVED: &str = "0 0000000000000000000000000000000000000000";

/// The snapshot message, naming the index tree when the lane has one.
///
/// The tree is written from the scratch copy of the lane index, so capture
/// never rewrites the lane's own index file.
pub(super) fn message(
    root: Worktree<'_>,
    indexed: bool,
    environment: &[(&str, &str)],
) -> Result<String, Error> {
    if !indexed {
        return Ok(SUBJECT.to_owned());
    }
    let tree = checked(
        run_with_environment(root, &["write-tree"], environment)?,
        "write snapshot index tree",
    )?;
    Ok(format!("{SUBJECT}\n\n{TRAILER}{tree}"))
}

/// Return a restored snapshot's staged partition to the index.
///
/// The no-commit pick stages the whole delta. The index restarts at HEAD and
/// takes each path the release had staged, so unstaged edits stay unstaged
/// and untracked files stay untracked. A staged path that HEAD changed since
/// the capture keeps its merged worktree content staged. A snapshot without
/// the trailer stays fully staged.
pub(super) fn restore(root: Worktree<'_>, commit: &str) -> Result<(), Error> {
    let message = required_read(
        root,
        &["show", "--no-patch", "--format=%B", commit],
        "read snapshot message",
    )?;
    let Some(tree) = message.lines().find_map(|line| line.strip_prefix(TRAILER)) else {
        return Ok(());
    };
    let base = format!("{commit}^1");
    let moved = raw(
        root,
        &["diff", "-z", "--name-only", "--no-renames", &base, "HEAD"],
        "read paths HEAD changed since the snapshot",
    )?;
    let moved = moved.split('\0').collect::<BTreeSet<_>>();
    let staged = raw(
        root,
        &[
            "diff",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            &base,
            tree,
        ],
        "read the snapshot staged paths",
    )?;
    let mut entries = String::new();
    let mut merged = String::new();
    let mut fields = staged.split('\0');
    while let (Some(header), Some(path)) = (fields.next(), fields.next()) {
        if moved.contains(path) {
            merged.push_str(path);
            merged.push('\0');
            continue;
        }
        let mut columns = header.trim_start_matches(':').split(' ');
        let (Some(_), Some(mode), Some(_), Some(object)) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        ) else {
            return Err(Error::fault(
                "git::snapshot-index-invalid",
                format!("snapshot staged path {path} has no raw diff header"),
            ));
        };
        let entry = if object.bytes().all(|byte| byte == b'0') {
            REMOVED.to_owned()
        } else {
            format!("{mode} {object}")
        };
        entries.push_str(&format!("{entry}\t{path}\0"));
    }
    checked(
        run(root, &["reset", "--quiet"])?,
        "unstage restored snapshot",
    )?;
    checked(
        run_with_input(
            root,
            &["update-index", "-z", "--index-info"],
            entries.as_bytes(),
        )?,
        "restage snapshot paths",
    )?;
    checked(
        run_with_input(
            root,
            &["update-index", "-z", "--add", "--remove", "--stdin"],
            merged.as_bytes(),
        )?,
        "restage merged snapshot paths",
    )?;
    Ok(())
}

/// The exact applied tree and its staged partition before claim admission.
#[derive(Debug)]
pub(in crate::task_git) struct ReplayIndex {
    applied: String,
    staged: String,
}

pub(super) fn restore_for_rollback(root: Worktree<'_>, commit: &str) -> Result<ReplayIndex, Error> {
    let applied = write_tree(root)?;
    let staged = restore(root, commit).and_then(|()| write_tree(root));
    match staged {
        Ok(staged) => Ok(ReplayIndex { applied, staged }),
        Err(error) => {
            checked(
                run(root, &["read-tree", &applied])?,
                "retain ownership of applied paths",
            )?;
            Err(error)
        }
    }
}

impl ReplayIndex {
    /// Make the discarded replay's untracked additions visible to read-tree.
    /// Validate in a scratch index first so independent edits are not undone.
    pub(in crate::task_git) fn reindex_for_rollback(
        self,
        root: Worktree<'_>,
        before: &str,
    ) -> Result<(), Error> {
        if write_tree(root)? != self.staged {
            return Err(rollback_refusal("the lane's staged changes moved"));
        }
        let path = scratch_index(root)?;
        let spelling = transaction::git_index_spelling(&path, "git::snapshot-index-path")?;
        let environment = [("GIT_INDEX_FILE", spelling.as_ref())];
        let preflight = (|| {
            checked(
                run_with_environment(root, &["read-tree", &self.applied], &environment)?,
                "load the applied snapshot",
            )?;
            let refresh = run_with_environment(root, &["update-index", "--refresh"], &environment)?;
            if !refresh.success() {
                return Err(rollback_refusal(
                    &refresh.detail("verify the applied snapshot"),
                ));
            }
            let reset = run_with_environment(
                root,
                &["read-tree", "-n", "-m", "-u", &self.applied, before],
                &environment,
            )?;
            if !reset.success() {
                return Err(rollback_refusal(&reset.detail("check the pre-claim tree")));
            }
            Ok(())
        })();
        let _ = fs::remove_file(path.with_extension("lock"));
        let _ = fs::remove_file(path);
        preflight?;
        checked(
            run(root, &["read-tree", &self.applied])?,
            "index discarded snapshot paths",
        )?;
        Ok(())
    }
}

fn write_tree(root: Worktree<'_>) -> Result<String, Error> {
    required_read(root, &["write-tree"], "read the replay index tree")
}

fn rollback_refusal(detail: &str) -> Error {
    Error::refusal(
        "git::snapshot-rollback-moved",
        detail,
        "retain and reconcile the lane's changes before retrying the task",
    )
}

fn raw(root: Worktree<'_>, args: &[&str], action: &str) -> Result<String, Error> {
    let output = run(root, args)?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(Error::fault("git::snapshot-failed", output.detail(action)))
    }
}
