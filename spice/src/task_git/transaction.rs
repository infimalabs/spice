use super::*;

pub(super) fn materialize_and_update(
    root: Worktree<'_>,
    target: &str,
    expected: &str,
    action: &str,
) -> Result<(), Error> {
    materialize_and_update_with_hooks(root, target, expected, action, true, None)
}

/// Materialize a task-owned synthesized commit and advance the branch by CAS.
///
/// Completion has already enforced possession, ancestry, footprint, and tree
/// admission. Its unreferenced commit cannot acquire repository-hook admission
/// before this update, so this one owned transition must not invoke hooks that
/// guard operator-authored reference changes.
pub(super) fn materialize_and_update_owned(
    root: Worktree<'_>,
    target: &str,
    expected: &str,
    action: &str,
) -> Result<(), Error> {
    materialize_and_update_with_hooks(root, target, expected, action, false, None)
}

pub(super) fn materialize_release(
    root: Worktree<'_>,
    target: &str,
    expected: &str,
    snapshot: &snapshot::Captured,
) -> Result<(), Error> {
    materialize_and_update_with_hooks(
        root,
        target,
        expected,
        "return dirty lane to published history",
        true,
        Some(snapshot),
    )
}

fn materialize_and_update_with_hooks(
    root: Worktree<'_>,
    target: &str,
    expected: &str,
    action: &str,
    hooks: bool,
    dirty: Option<&snapshot::Captured>,
) -> Result<(), Error> {
    let marker = transaction_path(root)?;
    write_pending(
        &marker,
        &Pending::Move {
            expected: expected.to_owned(),
            target: target.to_owned(),
            dirty: dirty.map(|snapshot| snapshot.rollback().clone()),
        },
    )?;
    if let Some(snapshot) = dirty {
        // Make saved untracked paths visible to read-tree's removal logic.
        let indexed = run(root, &["read-tree", snapshot.commit()])
            .map_err(|error| restore_move_failure(root, error))?;
        if !indexed.success() {
            let error = Error::fault(
                "git::snapshot-index-failed",
                indexed.detail("install release snapshot index"),
            );
            return Err(restore_move_failure(root, error));
        }
    }
    let materialized = run(root, &["read-tree", "--reset", "-u", target])
        .map_err(|error| restore_move_failure(root, error))?;
    if !materialized.success() {
        let detail = materialized.detail(action);
        recover_pending(root)?;
        return Err(Error::fault("git::materialize-failed", detail));
    }
    let reference = required_read(
        root,
        &["symbolic-ref", "--quiet", "HEAD"],
        "resolve HEAD ref",
    )
    .map_err(|error| restore_move_failure(root, error))?;
    let updated = update_ref(root, &reference, target, expected, hooks)
        .map_err(|error| restore_move_failure(root, error))?;
    let current = required_read(root, &["rev-parse", "HEAD"], "read updated HEAD")
        .map_err(|error| restore_move_failure(root, error))?;
    if updated.success() || current == target {
        remove_marker(&marker)?;
        return Ok(());
    }
    let detail = updated.detail(action);
    recover_pending(root)?;
    let combined = format!("{}\n{}", updated.stdout, updated.stderr).to_ascii_lowercase();
    let reason = if combined.contains("cannot lock ref")
        && combined.contains(" is at ")
        && combined.contains(" but expected ")
    {
        "git::ref-race"
    } else {
        "git::ref-update-refused"
    };
    Err(Error::refusal(
        reason,
        detail,
        concat!(
            "inspect the restored clean checkout and retry the ",
            "same task boundary",
        ),
    ))
}

pub(super) fn materialize_resolution(
    root: Worktree<'_>,
    target: &str,
    expected: &str,
    tree: &str,
    label: &str,
) -> Result<(), Error> {
    let marker = transaction_path(root)?;
    write_pending(
        &marker,
        &Pending::Resolution {
            expected: expected.to_owned(),
            target: target.to_owned(),
            tree: tree.to_owned(),
        },
    )?;
    let materialized = run(root, &["read-tree", "--reset", "-u", target])?;
    if !materialized.success() {
        let detail = materialized.detail("materialize admitted task resolution");
        recover_pending(root)?;
        return Err(Error::fault("git::materialize-failed", detail));
    }
    let reference = required_read(
        root,
        &["symbolic-ref", "--quiet", "HEAD"],
        "resolve resolution HEAD ref",
    )?;
    let updated = update_ref(root, &reference, target, expected, false)?;
    let current = required_read(root, &["rev-parse", "HEAD"], "read resolution HEAD")?;
    if updated.success() || current == target {
        clear_merge_state(root)?;
        remove_marker(&marker)?;
        return Ok(());
    }
    let detail = updated.detail("advance branch to admitted task resolution");
    recover_pending(root)?;
    Err(Error::refusal(
        "git::resolution-ref-race",
        detail,
        format!("inspect the retained resolution, then retry task completion for {label}"),
    ))
}

/// Advance the lane to an unpublished integration and retire its merge.
///
/// Only the branch and the merge controls move. The index and worktree keep the
/// complete sealed resolution staged against the integration's admitted task
/// tree.
pub(super) fn materialize_integration(
    root: Worktree<'_>,
    target: &str,
    expected: &str,
    label: &str,
) -> Result<(), Error> {
    let marker = transaction_path(root)?;
    write_pending(
        &marker,
        &Pending::Integration {
            expected: expected.to_owned(),
            target: target.to_owned(),
        },
    )?;
    let reference = required_read(
        root,
        &["symbolic-ref", "--quiet", "HEAD"],
        "resolve integration HEAD ref",
    )?;
    let updated = update_ref(root, &reference, target, expected, false)?;
    let current = required_read(root, &["rev-parse", "HEAD"], "read integration HEAD")?;
    if updated.success() || current == target {
        clear_merge_state(root)?;
        return remove_marker(&marker);
    }
    let detail = updated.detail("advance branch to unpublished task integration");
    recover_pending(root)?;
    Err(Error::refusal(
        "git::resolution-ref-race",
        detail,
        format!("inspect the retained resolution, then retry task completion for {label}"),
    ))
}

fn update_ref(
    root: Worktree<'_>,
    reference: &str,
    target: &str,
    expected: &str,
    hooks: bool,
) -> Result<GitOutput, Error> {
    if hooks {
        run(root, &["update-ref", reference, target, expected])
    } else {
        run(
            root,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "update-ref",
                reference,
                target,
                expected,
            ],
        )
    }
}

fn restore_move_failure(root: Worktree<'_>, error: Error) -> Error {
    match recover_pending(root) {
        Ok(()) => error,
        Err(recovery) => recovery,
    }
}

pub(super) fn materialize_conflict(
    root: Worktree<'_>,
    merged_tree: &str,
    records: &[String],
    agent: &str,
    upstream: &str,
    message: &str,
) -> Result<(), Error> {
    let previous = snapshot_merge_state(root)?;
    let marker = transaction_path(root)?;
    write_pending(
        &marker,
        &Pending::Conflict {
            agent: agent.to_owned(),
            upstream: upstream.to_owned(),
            previous,
        },
    )?;
    let result = install_conflict(root, merged_tree, records, agent, upstream, message);
    if let Err(error) = result {
        recover_pending(root)?;
        return Err(error);
    }
    remove_marker(&marker)
}

fn install_conflict(
    root: Worktree<'_>,
    merged_tree: &str,
    records: &[String],
    agent: &str,
    upstream: &str,
    message: &str,
) -> Result<(), Error> {
    let parsed = records
        .iter()
        .map(|record| parse_conflict_record(record))
        .collect::<Result<Vec<_>, _>>()?;
    let materialized = run(root, &["read-tree", "--reset", "-u", merged_tree])?;
    if !materialized.success() {
        return Err(Error::fault(
            "git::conflict-materialize-failed",
            materialized.detail("materialize conflicted merge tree"),
        ));
    }
    let paths = parsed
        .iter()
        .map(|(_, path)| path.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    for path in paths {
        let removed = run(root, &["update-index", "--force-remove", "--", path])?;
        if !removed.success() {
            return Err(Error::fault(
                "git::conflict-index-failed",
                removed.detail(&format!("prepare conflict index for {path}")),
            ));
        }
    }
    let index = parsed
        .iter()
        .map(|(metadata, path)| format!("{metadata}\t{path}\0"))
        .collect::<String>();
    let staged = run_with_input(
        root,
        &["update-index", "-z", "--index-info"],
        index.as_bytes(),
    )?;
    if !staged.success() {
        return Err(Error::fault(
            "git::conflict-index-failed",
            staged.detail("install conflict index stages"),
        ));
    }
    write_git_state(root, "ORIG_HEAD", &format!("{agent}\n"))?;
    write_git_state(root, "MERGE_MODE", "no-ff\n")?;
    write_git_state(root, "MERGE_MSG", &format!("{message}\n"))?;
    write_git_state(root, "MERGE_HEAD", &format!("{upstream}\n"))
}

fn parse_conflict_record(record: &str) -> Result<(String, String), Error> {
    let (metadata, path) = record.split_once('\t').ok_or_else(|| {
        Error::fault(
            "git::conflict-record-invalid",
            format!("malformed record {record:?}"),
        )
    })?;
    if metadata.split_whitespace().count() != 3 || path.is_empty() {
        return Err(Error::fault(
            "git::conflict-record-invalid",
            format!("malformed record {record:?}"),
        ));
    }
    Ok((metadata.to_owned(), path.to_owned()))
}

pub(super) fn conflict_error(label: &str, upstream: &str) -> Error {
    Error::refusal(
        "git::recoverable-conflict",
        format!(
            concat!(
                "task {label} overlaps baseline {upstream}; Git is ",
                "paused with MERGE_HEAD and complete index stages",
            ),
            label = label,
            upstream = upstream
        ),
        format!(
            concat!(
                "resolve every conflicted path, git add the ",
                "resolution, then run `spice task done --validation ",
                "\"<evidence>\"` while MERGE_HEAD exists; do not create ",
                "the merge with git commit because task completion owns it ",
                "for {label}",
            ),
            label = label
        ),
    )
}

pub(super) fn require_no_open_merge(root: Worktree<'_>, label: &str) -> Result<(), Error> {
    if let Some(upstream) = try_read(root, &["rev-parse", "--verify", "MERGE_HEAD"])? {
        return Err(conflict_error(label, &upstream));
    }
    Ok(())
}

/// Refuse a dirty lane with recovery's generic advice.
pub(super) fn require_clean(root: Worktree<'_>, action: &str) -> Result<(), Error> {
    require_clean_or(
        root,
        action,
        "commit or clear every reported path before retrying",
    )
}

/// Refuse a dirty lane with advice for the caller's own route.
///
/// An open merge overrides `remedy`: its paths are a merge to resolve, and
/// committing it by hand would bypass the completion that owns it.
pub(super) fn require_clean_or(
    root: Worktree<'_>,
    action: &str,
    remedy: &str,
) -> Result<(), Error> {
    let paths = dirty_paths(root)?;
    if paths.is_empty() {
        return Ok(());
    }
    let merging = try_read(root, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?.is_some();
    let remedy = if merging {
        concat!(
            "a Git merge is open: resolve and git add its paths without committing, ",
            "then retry task completion under the claim that owns it, ",
            "or run git merge --abort to drop it",
        )
    } else {
        remedy
    };
    Err(Error::refusal(
        "git::worktree-dirty",
        format!("{action} requires a clean worktree:\n{}", paths.rendered()),
        remedy,
    ))
}

pub(super) fn is_ancestor(
    root: Worktree<'_>,
    ancestor: &str,
    descendant: &str,
) -> Result<bool, Error> {
    let output = run(root, &["merge-base", "--is-ancestor", ancestor, descendant])?;
    match output.status {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(Error::fault(
            "git::ancestry-failed",
            output.detail("inspect commit ancestry"),
        )),
    }
}

pub(super) fn merge_first_parent(
    root: Worktree<'_>,
    commit: &str,
) -> Result<Option<String>, Error> {
    let line = required_read(
        root,
        &["rev-list", "--parents", "-n", "1", commit],
        "read merge parents",
    )?;
    let parents = line.split_whitespace().skip(1).collect::<Vec<_>>();
    Ok((parents.len() >= 2).then(|| parents[0].to_owned()))
}

pub(super) fn merge_second_parent(
    root: Worktree<'_>,
    commit: &str,
) -> Result<Option<String>, Error> {
    let line = required_read(
        root,
        &["rev-list", "--parents", "-n", "1", commit],
        "read merge parents",
    )?;
    let parents = line.split_whitespace().skip(1).collect::<Vec<_>>();
    Ok((parents.len() >= 2).then(|| parents[1].to_owned()))
}

pub(super) fn recovered_lane_head(
    root: Worktree<'_>,
    head: &str,
    meta: Metadata<'_>,
) -> Result<Option<String>, Error> {
    let Some(message) = try_read(root, &["show", "-s", "--format=%B", head])? else {
        return Ok(None);
    };
    if !landing_message_matches(&message, meta) {
        return Ok(None);
    }
    let Some(candidate) = merge_second_parent(root, head)? else {
        return Ok(None);
    };
    Ok(is_ancestor(root, &candidate, head)?.then_some(candidate))
}

/// Recognize this task's landing from its scoped title block and pitch alone.
///
/// An admitted title may contain line breaks, including blank lines. Its
/// written handle and phase end the block. The journal supplies the expected
/// scope, stamp, phase, and pitch, not the original title or trailer block.
fn landing_message_matches(message: &str, meta: Metadata<'_>) -> bool {
    let Some(message) = message.strip_prefix(&landing_scope(meta.topic)) else {
        return false;
    };
    let phase = landing_phase(meta.phase);
    let stamp = task_stamp(meta.label);
    let mut lines = message.trim_end_matches(['\r', '\n']).lines().peekable();
    let Some(mut title_end) = lines.next() else {
        return false;
    };
    while let Some(line) = lines.next() {
        if line.trim().is_empty()
            && lines.peek() == Some(&meta.pitch)
            && landing_title_ends_with(title_end, &phase, stamp)
        {
            lines.next();
            return lines.next().is_none_or(|line| line.trim().is_empty());
        }
        title_end = line;
    }
    false
}

fn landing_title_ends_with(line: &str, phase: &str, stamp: &str) -> bool {
    line.strip_suffix(phase)
        .and_then(|rest| rest.rsplit_once(' '))
        .and_then(|(_, label)| label.rsplit_once('-'))
        .is_some_and(|(_, found)| found == stamp)
}

fn task_stamp(label: &str) -> &str {
    label.rsplit_once('-').map_or(label, |(_, stamp)| stamp)
}

/// The subject's `scope: ` prefix, keeping the full topic path.
fn landing_scope(topic: &str) -> String {
    if topic.is_empty() {
        return String::new();
    }
    format!("{}: ", topic.strip_prefix('/').unwrap_or(topic))
}

/// The subject's ` (phase)` suffix; todo needs none.
fn landing_phase(phase: &str) -> String {
    if phase == "todo" || phase.is_empty() {
        String::new()
    } else {
        format!(" ({phase})")
    }
}

/// Compose a landing message: subject, blank line, and the pitch line.
pub(super) fn compose_message(meta: Metadata<'_>) -> Result<String, Error> {
    wire::pitch::admit(meta.pitch).map_err(|error| {
        Error::refusal(
            "git::task-pitch-unavailable",
            error.reason(),
            error.remedy(),
        )
    })?;
    let title = if meta.title.trim().is_empty() {
        meta.label
    } else {
        meta.title.trim()
    };
    // A pitch is admitted as one content line. Presentation, not durable Git
    // history, owns wrapping it to the reader's viewport.
    Ok(format!(
        "{}{title} {}{}\n\n{}",
        landing_scope(meta.topic),
        meta.label,
        landing_phase(meta.phase),
        meta.pitch
    ))
}

pub(super) fn recover_pending(root: Worktree<'_>) -> Result<(), Error> {
    let marker = transaction_path(root)?;
    let bytes = match fs::read(&marker) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(());
        }
        Err(error) => {
            return Err(filesystem_fault(
                "read task Git transaction",
                &marker,
                error,
            ));
        }
    };
    let pending: Pending = serde_json::from_slice(&bytes).map_err(|error| {
        Error::fault(
            "git::transaction-invalid",
            format!("{}: {error}", marker.display()),
        )
    })?;
    match pending {
        Pending::Move {
            expected,
            target,
            dirty,
        } => {
            recover_move(root, &expected, &target, dirty.as_ref())?;
        }
        Pending::Conflict {
            agent,
            upstream,
            previous,
        } => recover_conflict(root, &agent, &upstream, &previous)?,
        Pending::Resolution {
            expected,
            target,
            tree,
        } => recover_resolution(root, &expected, &target, &tree)?,
        Pending::Integration { expected, target } => {
            recover_integration(root, &expected, &target)?;
        }
        Pending::Snapshot { commit } => return snapshot::resume(root, &commit),
        Pending::SnapshotStarted { replay } => return replay.recover(root, &marker),
        Pending::SnapshotCleanup { cleanup } => return cleanup.finish(root, &marker),
    }
    remove_marker(&marker)
}

fn recover_resolution(
    root: Worktree<'_>,
    expected: &str,
    target: &str,
    tree: &str,
) -> Result<(), Error> {
    let current = required_read(root, &["rev-parse", "HEAD"], "recover task resolution")?;
    if current == target {
        let restored = run(root, &["read-tree", "--reset", "-u", target])?;
        if !restored.success() {
            return Err(Error::fault(
                "git::transaction-recovery-failed",
                restored.detail("restore committed task resolution"),
            ));
        }
        return clear_merge_state(root);
    }
    if current != expected {
        return Err(Error::refusal(
            "git::transaction-head-moved",
            format!("task resolution expected {expected} or {target}, but HEAD is {current}"),
            "inspect HEAD and the retained merge state before retrying task completion",
        ));
    }
    let restored = run(root, &["read-tree", "--reset", "-u", tree])?;
    if restored.success() {
        Ok(())
    } else {
        Err(Error::fault(
            "git::transaction-recovery-failed",
            restored.detail("restore staged task resolution"),
        ))
    }
}

fn recover_integration(root: Worktree<'_>, expected: &str, target: &str) -> Result<(), Error> {
    let current = required_read(root, &["rev-parse", "HEAD"], "recover task integration")?;
    if current == target {
        return clear_merge_state(root);
    }
    if current == expected {
        return Ok(());
    }
    Err(Error::refusal(
        "git::transaction-head-moved",
        format!("task integration expected {expected} or {target}, but HEAD is {current}"),
        "inspect HEAD and the retained merge state before retrying task completion",
    ))
}

fn recover_move(
    root: Worktree<'_>,
    expected: &str,
    target: &str,
    dirty: Option<&snapshot::Rollback>,
) -> Result<(), Error> {
    let current = required_read(root, &["rev-parse", "HEAD"], "recover task Git transaction")?;
    if current == expected
        && let Some(dirty) = dirty
    {
        return snapshot::restore(root, dirty);
    }
    let restore = if current == target { target } else { &current };
    let restored = run(root, &["read-tree", "--reset", "-u", restore])?;
    if !restored.success() {
        return Err(Error::fault(
            "git::transaction-recovery-failed",
            restored.detail("restore task boundary tree"),
        ));
    }
    if current != expected && current != target {
        return Err(Error::refusal(
            "git::transaction-head-moved",
            format!(
                concat!(
                    "task boundary expected {expected} or ",
                    "{target}, but HEAD is {current}",
                ),
                expected = expected,
                target = target,
                current = current,
            ),
            concat!(
                "inspect the restored current HEAD before ",
                "retrying the task boundary",
            ),
        ));
    }
    Ok(())
}

fn recover_conflict(
    root: Worktree<'_>,
    agent: &str,
    upstream: &str,
    previous: &BTreeMap<String, Option<String>>,
) -> Result<(), Error> {
    if try_read(root, &["rev-parse", "--verify", "MERGE_HEAD"])?.as_deref() == Some(upstream) {
        return Ok(());
    }
    let current = required_read(root, &["rev-parse", "HEAD"], "recover conflict transaction")?;
    if current != agent {
        if is_ancestor(root, agent, &current)? && is_ancestor(root, upstream, &current)? {
            return Ok(());
        }
        return Err(Error::refusal(
            "git::transaction-head-moved",
            format!(
                concat!(
                    "conflict recovery expected {agent}, but HEAD ",
                    "is {current}",
                ),
                agent = agent,
                current = current
            ),
            concat!(
                "inspect the current HEAD before retrying the ",
                "task boundary",
            ),
        ));
    }
    let restored = run(root, &["read-tree", "--reset", "-u", agent])?;
    if !restored.success() {
        return Err(Error::fault(
            "git::transaction-recovery-failed",
            restored.detail("restore pre-conflict tree"),
        ));
    }
    restore_merge_state(root, previous)
}

fn snapshot_merge_state(root: Worktree<'_>) -> Result<BTreeMap<String, Option<String>>, Error> {
    MERGE_STATE_FILES
        .iter()
        .map(|name| {
            let path = git_state_path(root, name)?;
            let content = match fs::read_to_string(&path) {
                Ok(content) => Some(content),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(filesystem_fault("snapshot Git state", &path, error));
                }
            };
            Ok(((*name).to_owned(), content))
        })
        .collect()
}

fn restore_merge_state(
    root: Worktree<'_>,
    previous: &BTreeMap<String, Option<String>>,
) -> Result<(), Error> {
    for name in MERGE_STATE_FILES {
        let path = git_state_path(root, name)?;
        match previous.get(*name).and_then(Option::as_ref) {
            Some(content) => fs::write(&path, content)
                .map_err(|error| filesystem_fault("restore Git state", &path, error))?,
            None => match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(filesystem_fault("clear partial Git state", &path, error));
                }
            },
        }
    }
    Ok(())
}

pub(super) fn clear_merge_state(root: Worktree<'_>) -> Result<(), Error> {
    for name in MERGE_STATE_FILES {
        let path = git_state_path(root, name)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(filesystem_fault("clear admitted merge state", &path, error)),
        }
    }
    Ok(())
}

fn write_git_state(root: Worktree<'_>, name: &str, content: &str) -> Result<(), Error> {
    let path = git_state_path(root, name)?;
    fs::write(&path, content).map_err(|error| filesystem_fault("write Git state", &path, error))
}

pub(super) fn git_state_path(root: Worktree<'_>, name: &str) -> Result<PathBuf, Error> {
    let written = required_read(
        root,
        &["rev-parse", "--git-path", name],
        "resolve Git state path",
    )?;
    let path = PathBuf::from(written);
    Ok(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

/// `index` as a `GIT_INDEX_FILE` value Git accepts: the worktree root is
/// canonical, so on Windows a joined state path is verbatim, which Git for
/// Windows cannot create a lock beside.
pub(super) fn git_index_spelling<'a>(
    index: &'a Path,
    code: &'static str,
) -> Result<std::borrow::Cow<'a, str>, Error> {
    crate::repository::git_spelling(index)
        .map_err(|reason| Error::fault(code, format!("{} {reason}", index.display())))
}

pub(super) fn transaction_path(root: Worktree<'_>) -> Result<PathBuf, Error> {
    git_state_path(root, TRANSACTION_FILE)
}

pub(super) fn write_pending(path: &Path, pending: &Pending) -> Result<(), Error> {
    let bytes = serde_json::to_vec(pending).map_err(|error| {
        Error::fault(
            "git::transaction-invalid",
            format!("encode transaction: {error}"),
        )
    })?;
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temporary, bytes)
        .map_err(|error| filesystem_fault("stage task Git transaction", &temporary, error))?;
    fs::rename(&temporary, path)
        .map_err(|error| filesystem_fault("publish task Git transaction", path, error))
}

pub(super) fn remove_marker(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(filesystem_fault("retire task Git transaction", path, error)),
    }
}

pub(super) fn filesystem_fault(action: &str, path: &Path, error: std::io::Error) -> Error {
    Error::fault(
        "git::transaction-filesystem",
        format!("could not {action} at {}: {error}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PITCH: &str = "Automatic landings need durable task rationale.";

    fn landing_metadata() -> Metadata<'static> {
        Metadata {
            label: "GIT-1kQb17Ytx",
            title: "Finish task landing trailer cleanup",
            pitch: PITCH,
            topic: "/task/git",
            phase: "todo",
            actor: "lane:00000000-0000-4000-8000-000000000123",
        }
    }

    #[test]
    fn landing_messages_keep_the_full_topic_and_only_the_pitch() {
        for (phase, suffix) in [("todo", ""), ("review", " (review)")] {
            let message = compose_message(Metadata {
                topic: "/task/git/landings",
                phase,
                ..landing_metadata()
            })
            .expect("admitted pitch");
            assert_eq!(
                message,
                format!(
                    "task/git/landings: Finish task landing trailer cleanup GIT-1kQb17Ytx{suffix}\n\n{PITCH}"
                ),
            );
        }
    }

    #[test]
    fn admitted_pitches_remain_one_verbatim_body_line_and_read_back() {
        let prose = concat!(
            "Design pass operations belong beside the task lifecycle they inspect and settle, ",
            "not in a two-command top-level namespace."
        );
        let unbroken = "é".repeat(wire::pitch::PITCH_CHARS);
        for pitch in [prose, unbroken.as_str()] {
            wire::pitch::admit(pitch).expect("admitted pitch");
            let meta = Metadata {
                pitch,
                ..landing_metadata()
            };
            let message = compose_message(meta).expect("admitted pitch");
            let lines: Vec<_> = message.lines().collect();
            assert_eq!(lines[2], pitch, "the pitch stays one body line");
            assert!(lines[2].chars().count() > crate::commit_message::WRAP_LIMIT);
            assert!(landing_message_matches(&message, meta));

            let folded =
                message.replace(pitch, &crate::commit_message::fold_prose(pitch).join("\n"));
            assert!(!landing_message_matches(&folded, meta));
        }
    }

    #[test]
    fn landing_reader_recognizes_scope_stamp_phase_and_pitch_from_the_subject() {
        let meta = Metadata {
            phase: "review",
            ..landing_metadata()
        };
        let canonical = concat!(
            "task/git: Retitled landing GIT-1kQb17Ytx (review)\n\n",
            "Automatic landings need durable task rationale.\n",
        );
        assert!(landing_message_matches(canonical, meta));
        let renamed = canonical.replace("GIT-1kQb17Ytx", "TASK-1kQb17Ytx");
        assert!(landing_message_matches(&renamed, meta));

        for mismatch in [
            canonical.replace("GIT-1kQb17Ytx", "GIT-2kQb17Ytx"),
            canonical.replace("GIT-1kQb17Ytx", "1kQb17Ytx"),
            canonical.replace(" (review)", ""),
            canonical.replace(" (review)", " (todo)"),
            canonical.replace("task/git: ", "task/other: "),
            canonical.replace("task/git: ", "task: "),
            canonical.replace(
                "Automatic landings need durable task rationale.",
                "Different rationale.",
            ),
            canonical.replace("\n\n", "\n"),
        ] {
            assert!(!landing_message_matches(&mismatch, meta), "{mismatch:?}");
        }
    }

    #[test]
    fn recovery_reads_multiline_titles() {
        let title = "See GIT-1kQb17Ytx (review)\n\nRefresh the lookup";
        wire::title::admit(title).expect("admitted multiline title");
        let meta = Metadata {
            title,
            phase: "review",
            ..landing_metadata()
        };
        let current = Metadata {
            title: "Refresh and verify the lookup",
            ..meta
        };
        let message = compose_message(meta).expect("admitted landing");
        assert!(landing_message_matches(&message, current));
        assert!(!landing_message_matches(
            &message.replacen("lookup GIT-1kQb17Ytx", "lookup GIT-2kQb17Ytx", 1),
            current
        ));
        assert!(!landing_message_matches(
            &message.replacen("lookup GIT-1kQb17Ytx (review)", "lookup GIT-1kQb17Ytx", 1),
            current
        ));
        assert!(!landing_message_matches(
            &message.replacen("task/git: ", "task/other: ", 1),
            current
        ));
        assert!(!landing_message_matches(
            &message.replacen(PITCH, "Unrelated rationale.", 1),
            current
        ));
    }

    #[test]
    fn recovery_ignores_paragraphs_after_the_matching_pitch() {
        let meta = landing_metadata();
        let message = compose_message(meta).expect("admitted pitch");
        let additional = format!("{message}\n\nSigned-off-by: Example <author@example.test>");
        assert!(landing_message_matches(&additional, meta));
        assert!(!landing_message_matches(
            &additional.replacen(meta.label, "GIT-2kQb17Ytx", 1),
            meta
        ));
    }

    #[test]
    fn landing_message_refuses_an_unavailable_pitch() {
        let mut meta = landing_metadata();
        meta.pitch = "";
        let error = compose_message(meta).expect_err("missing pitch must refuse");
        assert_eq!(error.reason(), "git::task-pitch-unavailable");
        assert_eq!(error.class(), ErrorClass::Refusal);
    }
}
