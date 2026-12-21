use super::*;

/// Retain a synchronized quarantine after the caller proves its sealed task
/// has settled and the original worktree is still exclusively held.
///
/// This moves only the recovery store: it does not replay files, restore the
/// index, or advance a Git reference.
pub fn retain_settled_recovery(
    repository: &Repository,
    ambient: &Ambient,
    recovery: &Recovery,
    authorized: &RecoveryClaim,
) -> Result<PathBuf, Error> {
    let root = recovery_root(repository)?;
    let manifest = read_expected(&root, recovery)?;
    if manifest.claim.as_ref() != Some(authorized)
        || !matches!(
            &manifest.state,
            RecoveryState::Synchronized { boundary } if *boundary == authorized.boundary
        )
    {
        return Err(recovery_refusal(
            "git::recovery-retain-generation-moved",
            "the pending adoption is not the authorized synchronized generation",
            "preserve the quarantine and inspect the recovery manifest",
        ));
    }
    verify_retained_objects(&root, &manifest.payload)?;
    let worktree = Worktree::new(repository.worktree_root(), ambient);
    verify_rollback_authority(repository, worktree, &manifest)?;
    verify_text(
        "synchronized HEAD",
        &authorized.boundary.head,
        &current_head(worktree)?,
    )?;
    refuse_pending_transaction(worktree)?;
    retain_recovery(&root, "settled", recovery.transaction())
}

fn refuse_pending_transaction(worktree: Worktree<'_>) -> Result<(), Error> {
    let marker = transaction_path(worktree)?;
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(recovery_filesystem(
            "inspect Git transaction",
            &marker,
            error,
        )),
        Ok(_) => Err(recovery_refusal(
            "git::recovery-retain-transaction-active",
            format!("{} still names a pending Git transaction", marker.display()),
            "finish the Git transaction before retaining the adoption",
        )),
    }
}

fn verify_retained_objects(root: &Path, payload: &Payload) -> Result<(), Error> {
    let metadata = [
        &payload.index,
        &payload.staged_patch,
        &payload.unstaged_patch,
    ];
    let files = payload
        .tracked
        .iter()
        .chain(&payload.untracked)
        .filter_map(|state| state.entry.as_ref().map(|entry| &entry.content));
    for blob in metadata.into_iter().chain(files) {
        read_blob(root, blob)?;
    }
    Ok(())
}
