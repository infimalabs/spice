//! GIT-08, the landing footprint: a task lands only what it wrote.
//!
//! A task lands as a merge whose first parent is the baseline it integrated
//! against. Every path that merge changes against that baseline has to come
//! from one of the task's own commits. Anything else was already on the shared
//! branch before the task started, which makes it a peer's, and overwriting it
//! here is silent: the landing carries no conflict, no warning, and nothing
//! recording that the replaced content was ever there.
//!
//! A machine merge cannot drift, because merging the baseline with the lane
//! changes only what the lane changed. Hand resolution can, and this port
//! reaches hand resolution by design -- [`super::materialize_conflict`] hands a
//! conflicted tree to the agent and takes back whatever it commits. That
//! returning tree is the one landing nothing else inspects, which is what this
//! boundary is for.
//!
//! Allocator-owned resolution does not make this boundary redundant. It proves
//! that the active claimant owns the handoff, seals the merge controls and
//! resolved index around source evidence, and refuses if either moves. Source
//! evidence proves that the sealed tree is valid; it cannot prove that every
//! valid path in that tree was authored for this task. An unrelated baseline
//! path can be rewritten to other valid content without becoming a conflict or
//! failing any source gate. Only the first-parent landing diff compared with
//! non-merge task commits retains that authorship distinction.
//!
//! The refusal names every drifted path and classifies it, because the two
//! classes need opposite recoveries: a path the baseline still holds is put
//! back by restoring its content, and a path the baseline never had is put back
//! by removing it. A recipe that offered only one of those would be wrong half
//! the time.
//!
//! A resolution can need to adapt a baseline path no task commit names, such
//! as a caller of a function the task changed, and Git admits no non-merge
//! commit while the merge stays open. So a drifted resolution still lands
//! nothing. It moves the lane to an unpublished two-parent commit whose tree is
//! exactly the admitted task tree and leaves the complete sealed resolution
//! staged. The task tree remains a valid proof base; a non-merge commit then
//! records every integration adaptation explicitly, or restoring the whole
//! stage abandons the resolution and returns to the admitted task tree.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use super::{Error, Worktree, required_read, run};
use crate::shell_quote;

/// Where a drifted path stood at the baseline, which decides how it is put back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Drift {
    /// The baseline holds this path, so the landing rewrote a peer's content.
    RewritesBaseline,
    /// The baseline never held it, so the landing invented it outside the task.
    AddsToBaseline,
}

impl fmt::Display for Drift {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RewritesBaseline => formatter.write_str("rewrites-baseline"),
            Self::AddsToBaseline => formatter.write_str("adds-to-baseline"),
        }
    }
}

/// Refuse a landing whose first-parent diff leaves the task's own footprint.
///
/// `landing` is the merge or tree being judged and `agent_head` the lane work
/// it claims to carry; both are compared against `upstream_head`, the baseline
/// the landing takes as its first parent.
pub(super) fn require_landing_within_footprint(
    root: Worktree<'_>,
    label: &str,
    upstream_head: &str,
    landing: &str,
    agent_head: &str,
) -> Result<(), Error> {
    let drifted = drift(root, upstream_head, landing, agent_head)?;
    if drifted.is_empty() {
        return Ok(());
    }
    Err(drift_refusal(label, upstream_head, &drifted))
}

/// Every path `landing` changes against the baseline that no non-merge task
/// commit names, classified by where it stood at the baseline. A baseline
/// rename of a task path carries the task's edit, so its destination belongs
/// to the footprint too.
///
/// Every path list is read in Git's quoted spelling, so one path has one
/// ASCII spelling in each of them whatever bytes name it.
pub(super) fn drift(
    root: Worktree<'_>,
    upstream_head: &str,
    landing: &str,
    agent_head: &str,
) -> Result<Vec<(String, Drift)>, Error> {
    let landed = read_listing(
        root,
        &[
            "diff",
            "--no-renames",
            "--name-status",
            upstream_head,
            landing,
        ],
        "read the landing diff",
    )?;
    let log = read_listing(
        root,
        &[
            "log",
            "--no-renames",
            "--format=%x00%H %P",
            "--name-only",
            &format!("{upstream_head}..{agent_head}"),
        ],
        "read the task footprint",
    )?;
    let history = records(&log);
    let mut footprint = attributed_footprint(&history, |baseline, commit| {
        read_paths(
            root,
            &["diff", "--no-renames", "--name-only", baseline, commit],
            "separate incoming paths from integration adaptations",
        )
    })?;
    let authored = authored_head(&history, agent_head);
    let base = required_read(
        root,
        &["merge-base", upstream_head, authored],
        "read the task merge base",
    )?;
    let renamed = read_listing(
        root,
        &["diff", "-M", "--name-status", &base, upstream_head],
        "read baseline renames",
    )?;
    follow_renames(&mut footprint, &renamed);
    Ok(classified(&landed)
        .filter(|(path, _)| !footprint.contains(path))
        .collect())
}

/// A `git diff --no-renames --name-status` listing as paths classified by
/// where each stood at the baseline: an added path was absent there.
fn classified(name_status: &str) -> impl Iterator<Item = (String, Drift)> + '_ {
    name_status.lines().filter_map(|line| {
        let (status, path) = line.split_once('\t')?;
        let drift = if status == "A" {
            Drift::AddsToBaseline
        } else {
            Drift::RewritesBaseline
        };
        Some((path.to_owned(), drift))
    })
}

/// One commit and the paths it names in the task history.
struct FootprintRecord<'a> {
    commit: &'a str,
    parents: Vec<&'a str>,
    paths: Vec<&'a str>,
}

/// Parse one `git log --format=%x00%H %P --name-only` record per commit.
fn records(log: &str) -> Vec<FootprintRecord<'_>> {
    log.split('\0')
        .filter_map(|record| {
            let mut lines = record.lines();
            let mut header = lines.next()?.split_whitespace();
            Some(FootprintRecord {
                commit: header.next()?,
                parents: header.collect(),
                paths: lines.filter(|line| !line.is_empty()).collect(),
            })
        })
        .collect()
}

/// Use the authored side of leading baseline-first integrations to find where
/// the lane and baseline diverged before those integrations. The history range
/// excludes upstream ancestors, so a first parent still in it is task-side
/// history, not an integrated baseline.
fn authored_head<'a>(history: &[FootprintRecord<'a>], mut head: &'a str) -> &'a str {
    while let Some([baseline, authored]) = history
        .iter()
        .find(|record| record.commit == head)
        .map(|record| record.parents.as_slice())
    {
        if history.iter().any(|record| record.commit == *baseline) {
            break;
        }
        head = authored;
    }
    head
}

/// The paths attributed to the task's own non-merge commits.
///
/// A child of an integration merge can name incoming baseline paths merely
/// because its valid recovery parent carries the pre-integration task tree.
/// Such a path remains baseline-owned when the child content exactly matches
/// that merge's first parent. Only paths that differ from the integration
/// baseline expand the task footprint.
fn attributed_footprint(
    records: &[FootprintRecord<'_>],
    mut difference: impl FnMut(&str, &str) -> Result<BTreeSet<String>, Error>,
) -> Result<BTreeSet<String>, Error> {
    let integrations = records
        .iter()
        .filter(|record| record.parents.len() > 1)
        .map(|record| (record.commit, record.parents[0]))
        .collect::<BTreeMap<_, _>>();
    let mut footprint = BTreeSet::new();
    for record in records.iter().filter(|record| record.parents.len() <= 1) {
        let baseline_difference = record
            .parents
            .first()
            .and_then(|parent| integrations.get(parent))
            .map(|baseline| difference(baseline, record.commit))
            .transpose()?;
        footprint.extend(
            record
                .paths
                .iter()
                .filter(|path| {
                    baseline_difference
                        .as_ref()
                        .is_none_or(|changed| changed.contains(**path))
                })
                .map(|path| (*path).to_owned()),
        );
    }
    Ok(footprint)
}

/// Add the destination of every rename in `name_status`, a `git diff -M
/// --name-status` listing, whose source is in `footprint`. A quoted path
/// escapes its tabs, so a tab always separates fields.
fn follow_renames(footprint: &mut BTreeSet<String>, name_status: &str) {
    for line in name_status.lines() {
        let mut fields = line.split('\t');
        if let (Some(status), Some(source), Some(destination)) =
            (fields.next(), fields.next(), fields.next())
            && status.starts_with('R')
            && footprint.contains(source)
        {
            footprint.insert(destination.to_owned());
        }
    }
}

fn read_paths(root: Worktree<'_>, args: &[&str], action: &str) -> Result<BTreeSet<String>, Error> {
    Ok(read_listing(root, args, action)?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// A Git path listing, untrimmed, with every path byte outside printable
/// ASCII quoted whatever `core.quotePath` the repository sets.
fn read_listing(root: Worktree<'_>, args: &[&str], action: &str) -> Result<String, Error> {
    let quoted = ["-c", "core.quotePath=true"]
        .into_iter()
        .chain(args.iter().copied())
        .collect::<Vec<_>>();
    let output = run(root, &quoted)?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(Error::fault("git::command-failed", output.detail(action)))
    }
}

fn drift_refusal(label: &str, upstream_head: &str, classified: &[(String, Drift)]) -> Error {
    Error::refusal(
        "git::landing-out-of-scope",
        format!(
            "landing {label} changes baseline paths outside its own commits:{}\nthose \
             paths carry work already on the shared branch, and publishing would overwrite \
             it without recording that it was there",
            listing(classified),
        ),
        remedy(label, upstream_head, classified),
    )
}

/// Refuse a drifted resolution after its task-tree integration moved the lane unpublished.
///
/// `integration` retains both histories while carrying the exact admitted
/// `task_head` tree. The lane holds it unpublished and keeps the complete
/// sealed resolution staged, so the claimant can explicitly own every
/// integration adaptation without proving against a pathwise hybrid tree.
pub(super) fn integration_refusal(
    label: &str,
    upstream_head: &str,
    task_head: &str,
    integration: &str,
    classified: &[(String, Drift)],
) -> Error {
    Error::refusal(
        "git::landing-out-of-scope",
        format!(
            "the resolution of {label} changes baseline paths outside its own commits:{}\n\
             nothing was published: the lane holds baseline {upstream_head} integrated with \
             task head {task_head} as {integration}; that commit keeps the admitted task tree \
             and the complete resolved integration stays staged",
            listing(classified),
        ),
        integration_remedy(label, task_head, integration),
    )
}

fn listing(classified: &[(String, Drift)]) -> String {
    classified
        .iter()
        .map(|(path, drift)| format!("\n  {drift} {path}"))
        .collect()
}

/// The recipe's pathspecs, quoted the way the predecessor's `shlex.join` does.
///
/// Only the recipe is quoted, never the listing above it. The listing is prose
/// naming what drifted, and the predecessor leaves it bare for the same reason;
/// the recipe is meant to be pasted, and `diff --name-only` prints a path
/// holding a space verbatim, so leaving it bare there would split one pathspec
/// into two and recover something nobody asked for.
fn quoted(classified: &[(String, Drift)], wanted: Drift) -> String {
    classified
        .iter()
        .filter(|(_, drift)| *drift == wanted)
        .map(|(path, _)| format!(" {}", pathspec(path)))
        .collect()
}

/// One shell word naming the path Git spelled as `path`. Git's C-style quoting
/// uses exactly the escapes a `$'...'` word reads back, so only its own single
/// quotes need escaping.
fn pathspec(path: &str) -> String {
    match path
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
    {
        Some(escaped) => format!("$'{}'", escaped.replace('\'', "\\'")),
        None => shell_quote(path),
    }
}

/// Both recoveries, because the boundary cannot tell which one is meant.
///
/// Drift is equally consistent with a resolution that reached too far and with
/// one that deliberately took the paths over, and only the author knows which.
/// Naming a single recovery would make the refusal decide the question it exists
/// to raise, so it states the branch each recipe belongs to and stops there.
fn remedy(label: &str, upstream_head: &str, classified: &[(String, Drift)]) -> String {
    let rewrites = quoted(classified, Drift::RewritesBaseline);
    let adds = quoted(classified, Drift::AddsToBaseline);
    let mut lines = vec![
        "choose one branch before editing anything".to_owned(),
        "unintended drift, drop the changes: put every path above back as the shared branch \
         has it and commit the restoration"
            .to_owned(),
    ];
    if !rewrites.is_empty() {
        lines.push(format!("git checkout {upstream_head} --{rewrites}"));
    }
    if !adds.is_empty() {
        lines.push(format!("git rm --{adds}"));
    }
    lines.push(format!(
        "deliberate ownership, keep the changes: give every path above a real delta and \
         record them in a new non-merge commit, which is what puts them inside the \
         footprint of {label}"
    ));
    lines.push("then retry task completion".to_owned());
    lines.join("; ")
}

/// Recovery from a valid admitted task tree with the complete resolution staged.
///
/// Deliberate ownership records every integration adaptation in one ordinary
/// non-merge commit. Rejecting the resolution restores the complete stage,
/// because pathwise restoration is what can create a source-invalid hybrid.
fn integration_remedy(label: &str, task_head: &str, integration: &str) -> String {
    [
        format!(
            "nothing was published; the lane holds task head {task_head} integrated as \
             {integration}, with the complete resolution staged against its admitted tree"
        ),
        "choose one branch before editing anything".to_owned(),
        format!(
            "deliberate ownership, keep the resolution: adapt it as needed and git commit the \
             complete staged integration through the pre-commit gate, a non-merge commit that \
             puts every integration adaptation inside the footprint of {label}"
        ),
        "unintended resolution, abandon it: git restore --source=HEAD --staged --worktree -- :/"
            .to_owned(),
        "then retry task completion".to_owned(),
    ]
    .join("; ")
}

#[cfg(test)]
mod tests {
    use super::{
        Drift, Error, attributed_footprint, authored_head, classified, follow_renames, pathspec,
        records,
    };

    const BASE: &str = "1111111111111111111111111111111111111111";
    const TASK: &str = "2222222222222222222222222222222222222222";
    const INTEGRATION: &str = "3333333333333333333333333333333333333333";
    const OWNERSHIP: &str = "4444444444444444444444444444444444444444";

    /// `git log --format=%x00%H %P --name-only`, newest first.
    fn log(records: &[(&str, &[&str], &[&str])]) -> String {
        records
            .iter()
            .map(|(commit, parents, paths)| {
                let names = paths
                    .iter()
                    .map(|path| format!("{path}\n"))
                    .collect::<String>();
                let body = if names.is_empty() {
                    String::new()
                } else {
                    format!("\n{names}")
                };
                let parent_suffix = if parents.is_empty() {
                    String::new()
                } else {
                    format!(" {}", parents.join(" "))
                };
                format!("\0{commit}{parent_suffix}\n{body}")
            })
            .collect()
    }

    #[test]
    fn integration_child_attributes_adaptations_but_not_unchanged_incoming_paths() {
        let log = log(&[
            (
                OWNERSHIP,
                &[INTEGRATION],
                &["src/adapted.rs", "src/incoming.rs"],
            ),
            (
                INTEGRATION,
                &[BASE, TASK],
                &["src/adapted.rs", "src/incoming.rs"],
            ),
            (TASK, &[BASE], &["src/lib.rs"]),
        ]);
        let footprint = attributed_footprint(&records(&log), |baseline, commit| {
            assert_eq!((baseline, commit), (BASE, OWNERSHIP));
            Ok::<_, Error>(["src/adapted.rs"].map(str::to_owned).into())
        })
        .expect("integration attribution is valid");
        assert_eq!(
            footprint,
            ["src/adapted.rs", "src/lib.rs"].map(str::to_owned).into()
        );
    }

    #[test]
    fn a_path_only_an_integration_merge_changes_stays_outside() {
        let log = log(&[
            (
                INTEGRATION,
                &[BASE, TASK],
                &["tests/caller.rs", "src/lib.rs"],
            ),
            (TASK, &[BASE], &["src/lib.rs"]),
        ]);
        let footprint = attributed_footprint(&records(&log), |_, _| {
            panic!("a merge contributes no footprint paths")
        })
        .expect("task history is valid");
        assert_eq!(footprint, ["src/lib.rs"].map(str::to_owned).into());
    }

    #[test]
    fn rename_evidence_looks_past_retries_but_not_task_side_merges() {
        let task_merge = "task-merge";
        let task_parent = "task-parent";
        let log = log(&[
            ("retry", &["fresh-baseline", INTEGRATION], &[]),
            (INTEGRATION, &[BASE, task_merge], &[]),
            (task_merge, &[task_parent, TASK], &[]),
            (task_parent, &[BASE], &["older-name"]),
            (TASK, &[BASE], &["older-name"]),
        ]);
        assert_eq!(authored_head(&records(&log), "retry"), task_merge);
    }

    #[test]
    fn a_baseline_rename_of_a_task_path_joins_the_footprint() {
        let mut footprint = ["\"caf\\303\\251.md\"", "plain.md", "src/lib.rs"]
            .map(str::to_owned)
            .into();
        follow_renames(
            &mut footprint,
            concat!(
                "M\tsrc/lib.rs\n",
                "R091\t\"caf\\303\\251.md\"\tcafe-new.md\n",
                "R100\tplain.md\t\"r\\303\\251sum\\303\\251.md\"\n",
                "R100\tdocs/peer.md\tdocs/dir/peer.md\n",
                "D\t\"\\377old.md\"\n",
            ),
        );
        assert_eq!(
            footprint,
            [
                "\"caf\\303\\251.md\"",
                "\"r\\303\\251sum\\303\\251.md\"",
                "cafe-new.md",
                "plain.md",
                "src/lib.rs",
            ]
            .map(str::to_owned)
            .into()
        );
    }

    #[test]
    fn a_landed_path_absent_from_the_baseline_adds_to_it() {
        let landed = classified("A\tnew.md\nM\t\"caf\\303\\251.md\"\nD\tgone.md\nT\tlink\n")
            .collect::<Vec<_>>();
        assert_eq!(
            landed,
            [
                ("new.md", Drift::AddsToBaseline),
                ("\"caf\\303\\251.md\"", Drift::RewritesBaseline),
                ("gone.md", Drift::RewritesBaseline),
                ("link", Drift::RewritesBaseline),
            ]
            .map(|(path, drift)| (path.to_owned(), drift))
        );
    }

    #[test]
    fn a_git_quoted_path_reads_back_as_one_shell_word() {
        assert_eq!(
            pathspec("\"caf\\303\\251 it's\\t.md\""),
            "$'caf\\303\\251 it\\'s\\t.md'"
        );
        assert_eq!(pathspec("plain path.md"), "'plain path.md'");
    }
}
