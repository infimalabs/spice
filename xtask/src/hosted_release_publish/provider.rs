use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

use super::PublishError;
use super::plan::{CHECKSUMS, PublicationAsset, PublicationPlan, sha256};

struct ReleaseView {
    tag_name: String,
    name: String,
    body: String,
    is_draft: bool,
    is_prerelease: bool,
    assets: Vec<AssetView>,
}

#[derive(Deserialize)]
struct AssetView {
    name: String,
    digest: Option<String>,
    state: String,
}

struct ReleaseAdmission {
    is_draft: bool,
    missing: Vec<PublicationAsset>,
}

#[derive(Deserialize)]
struct ApiReleaseView {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<AssetView>,
}

#[derive(Deserialize)]
struct ApiTagView {
    sha: String,
    tag: String,
    message: String,
    object: ApiGitObjectView,
}

#[derive(Deserialize)]
struct ApiGitObjectView {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

impl From<ApiReleaseView> for ReleaseView {
    fn from(view: ApiReleaseView) -> Self {
        Self {
            tag_name: view.tag_name,
            name: view.name.unwrap_or_default(),
            body: view.body.unwrap_or_default(),
            is_draft: view.draft,
            is_prerelease: view.prerelease,
            assets: view.assets,
        }
    }
}

pub(super) fn publish_and_verify(
    root: &Path,
    operation: &Path,
    plan: &PublicationPlan,
    tag_credential: Option<&str>,
) -> Result<(), PublishError> {
    converge_tag(root, plan, tag_credential)?;
    converge_release(root, operation, plan)?;
    verify_fresh_download(root, operation, plan)
}

/// Admit whether the provider already exposes the complete exact plan.
///
/// An absent or partial provider record may resume. A complete release is a
/// consumed preparation, while any moved provider bytes refuse.
pub(super) fn publication_complete(
    root: &Path,
    operation: &Path,
    plan: &PublicationPlan,
) -> Result<bool, PublishError> {
    let reference = format!("refs/tags/{}", plan.tag);
    let peeled = format!("{reference}^{{}}");
    let observed = git(root, &["ls-remote", "origin", &reference, &peeled])?;
    let tag = remote_tag(&observed, &reference, &peeled)?;
    let release = release_view(root, &plan.tag)?;
    match (tag, release) {
        (None, None) => Ok(false),
        (None, Some(_)) => Err(PublishError::Refused(format!(
            "GitHub Release {} exists without its admitted tag",
            plan.tag
        ))),
        (Some(commit), _) if commit != plan.source_commit => Err(PublishError::Refused(format!(
            "remote tag {} names {commit}, not {}",
            plan.tag, plan.source_commit
        ))),
        (Some(_), None) => Ok(false),
        (Some(_), Some(view)) => {
            let admission = admit_release(view, plan)?;
            if admission.is_draft || !admission.missing.is_empty() {
                return Ok(false);
            }
            verify_fresh_download(root, operation, plan)?;
            Ok(true)
        }
    }
}

fn converge_tag(
    root: &Path,
    plan: &PublicationPlan,
    credential: Option<&str>,
) -> Result<(), PublishError> {
    let reference = format!("refs/tags/{}", plan.tag);
    let peeled = format!("{reference}^{{}}");
    let observed = git(root, &["ls-remote", "origin", &reference, &peeled])?;
    match remote_tag(&observed, &reference, &peeled)? {
        Some(commit) if commit == plan.source_commit => return Ok(()),
        Some(commit) => {
            return Err(PublishError::Refused(format!(
                "remote tag {} names {commit}, not {}",
                plan.tag, plan.source_commit
            )));
        }
        None => {}
    }

    let tag_object = create_remote_tag_object(root, plan, credential)?;
    let reference_field = format!("ref={reference}");
    let sha_field = format!("sha={tag_object}");
    let creation = tag_api(
        root,
        &[
            "api",
            "--method",
            "POST",
            "repos/{owner}/{repo}/git/refs",
            "-f",
            &reference_field,
            "-f",
            &sha_field,
        ],
        credential,
    )?;
    let observed = git(root, &["ls-remote", "origin", &reference, &peeled])?;
    match remote_tag(&observed, &reference, &peeled)? {
        Some(commit) if commit == plan.source_commit => Ok(()),
        Some(commit) => Err(PublishError::Refused(format!(
            "remote tag {} names {commit}, not {}",
            plan.tag, plan.source_commit
        ))),
        None if !creation.status.success() => {
            let detail = String::from_utf8_lossy(&creation.stderr).trim().to_owned();
            let advice = if credential.is_none() {
                "; a source whose workflow files differ from the default branch needs the \
                 release-publication RELEASE_TAG_TOKEN secret with contents and workflows write"
            } else {
                ""
            };
            Err(PublishError::Command {
                program: "gh".into(),
                detail: format!("{detail}{advice}"),
            })
        }
        None => Err(PublishError::Refused(format!(
            "remote tag {} did not converge to {}",
            plan.tag, plan.source_commit
        ))),
    }
}

fn create_remote_tag_object(
    root: &Path,
    plan: &PublicationPlan,
    credential: Option<&str>,
) -> Result<String, PublishError> {
    let date = git(root, &["show", "-s", "--format=%cI", &plan.source_commit])?;
    let tag = format!("tag={}", plan.tag);
    let message = format!("message=Spice {}", plan.tag);
    let object = format!("object={}", plan.source_commit);
    let date = format!("tagger[date]={date}");
    let created = tag_api(
        root,
        &[
            "api",
            "--method",
            "POST",
            "repos/{owner}/{repo}/git/tags",
            "-f",
            &tag,
            "-f",
            &message,
            "-f",
            &object,
            "-f",
            "type=commit",
            "-f",
            "tagger[name]=Spice Release",
            "-f",
            "tagger[email]=release@infimalabs.com",
            "-f",
            &date,
        ],
        credential,
    )
    .and_then(|output| successful("gh", output))?;
    let view = serde_json::from_str(&text(&created)?).map_err(PublishError::Decode)?;
    admit_created_tag(view, plan)
}

fn admit_created_tag(view: ApiTagView, plan: &PublicationPlan) -> Result<String, PublishError> {
    if !wire::manifest::git_commit_is_canonical(&view.sha)
        || view.tag != plan.tag
        || view.message != format!("Spice {}", plan.tag)
        || view.object.kind != "commit"
        || view.object.sha != plan.source_commit
    {
        return Err(PublishError::Refused(
            "GitHub created a tag object outside the publication plan".into(),
        ));
    }
    Ok(view.sha)
}

/// Run one tag-creation API call, authenticated by the tag credential when one
/// is held and otherwise by the ambient provider identity.
fn tag_api(
    root: &Path,
    arguments: &[&str],
    credential: Option<&str>,
) -> Result<Output, PublishError> {
    let mut gh = Command::new("gh");
    gh.current_dir(root).args(arguments);
    if let Some(token) = credential {
        gh.env("GH_TOKEN", token);
    }
    gh.output().map_err(|source| PublishError::Launch {
        program: "gh".to_owned(),
        source,
    })
}

fn remote_tag(output: &str, reference: &str, peeled: &str) -> Result<Option<String>, PublishError> {
    let rows = output
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(object, name)| (name, object))
        .collect::<BTreeMap<_, _>>();
    match (rows.get(reference), rows.get(peeled)) {
        (None, None) => Ok(None),
        (Some(_), Some(commit)) => Ok(Some((*commit).to_owned())),
        _ => Err(PublishError::Refused(
            "release tag exists but is not one annotated tag".into(),
        )),
    }
}

fn converge_release(
    root: &Path,
    operation: &Path,
    plan: &PublicationPlan,
) -> Result<(), PublishError> {
    let notes = operation.join("notes.md");
    fs::write(&notes, &plan.notes).map_err(|source| PublishError::Io {
        path: notes.clone(),
        source,
    })?;
    let admission = match release_view(root, &plan.tag)? {
        // The releases list is eventually consistent, so a release this call
        // just created is admitted from the provider's own creation record.
        None => admit_release(create_draft(root, &notes, plan)?, plan)?,
        Some(view) => admit_release(view, plan)?,
    };
    if !admission.missing.is_empty() {
        let mut arguments = vec!["release", "upload", plan.tag.as_str()];
        let paths = admission
            .missing
            .iter()
            .map(|asset| {
                plan.asset_path(operation, asset)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        arguments.extend(paths.iter().map(String::as_str));
        gh(root, &arguments)?;
    }
    if admission.is_draft {
        gh(root, &["release", "edit", &plan.tag, "--draft=false"])?;
    }
    let view = release_view(root, &plan.tag)?
        .ok_or_else(|| PublishError::Refused("GitHub Release remained absent".into()))?;
    let final_admission = admit_release(view, plan)?;
    if !final_admission.is_draft && final_admission.missing.is_empty() {
        Ok(())
    } else {
        Err(PublishError::Refused(
            "GitHub Release remained draft or incomplete after publication".into(),
        ))
    }
}

/// Create the draft for the already converged remote tag and return the
/// provider's record of that exact release.
fn create_draft(
    root: &Path,
    notes: &Path,
    plan: &PublicationPlan,
) -> Result<ReleaseView, PublishError> {
    let created = gh(
        root,
        &[
            "api",
            "--method",
            "POST",
            "repos/{owner}/{repo}/releases",
            "-f",
            &format!("tag_name={}", plan.tag),
            "-f",
            &format!("name={}", plan.tag),
            "-F",
            &format!("body=@{}", notes.display()),
            "-F",
            "draft=true",
            "-F",
            "prerelease=false",
        ],
    )?;
    serde_json::from_str::<ApiReleaseView>(&created)
        .map(ReleaseView::from)
        .map_err(PublishError::Decode)
}

fn admit_release(
    view: ReleaseView,
    plan: &PublicationPlan,
) -> Result<ReleaseAdmission, PublishError> {
    if view.tag_name != plan.tag
        || view.name != plan.tag
        || view.body != plan.notes
        || view.is_prerelease
    {
        return Err(PublishError::Refused(
            "GitHub Release metadata moved from the publication plan".into(),
        ));
    }
    let mut remote = view
        .assets
        .into_iter()
        .map(|asset| (asset.name.clone(), asset))
        .collect::<BTreeMap<_, _>>();
    let mut missing = Vec::new();
    for expected in &plan.assets {
        let Some(observed) = remote.remove(&expected.name) else {
            missing.push(expected.clone());
            continue;
        };
        if observed.state != "uploaded"
            || observed.digest.as_deref() != Some(&format!("sha256:{}", expected.sha256))
        {
            return Err(PublishError::Refused(format!(
                "GitHub Release asset {} moved from the admitted bytes",
                expected.name
            )));
        }
    }
    if let Some(name) = remote.keys().next() {
        return Err(PublishError::Refused(format!(
            "GitHub Release has unexpected asset {name}"
        )));
    }
    Ok(ReleaseAdmission {
        is_draft: view.is_draft,
        missing,
    })
}

fn release_view(root: &Path, tag: &str) -> Result<Option<ReleaseView>, PublishError> {
    let payload = gh(
        root,
        &[
            "api",
            "--paginate",
            "--slurp",
            "repos/{owner}/{repo}/releases?per_page=100",
        ],
    )?;
    let pages = serde_json::from_str(&payload).map_err(PublishError::Decode)?;
    select_release(pages, tag)
}

fn select_release(
    pages: Vec<Vec<ApiReleaseView>>,
    tag: &str,
) -> Result<Option<ReleaseView>, PublishError> {
    let mut matching = pages
        .into_iter()
        .flatten()
        .filter(|view| view.tag_name == tag);
    let Some(view) = matching.next() else {
        return Ok(None);
    };
    if matching.next().is_some() {
        return Err(PublishError::Refused(format!(
            "multiple GitHub Releases name tag {tag}"
        )));
    }
    Ok(Some(view.into()))
}

fn verify_fresh_download(
    root: &Path,
    operation: &Path,
    plan: &PublicationPlan,
) -> Result<(), PublishError> {
    let fresh = FreshDirectory::create(operation)?;
    gh(
        root,
        &[
            "release",
            "download",
            &plan.tag,
            "--dir",
            fresh.path().to_string_lossy().as_ref(),
            "--pattern",
            "*",
        ],
    )?;
    let names = fs::read_dir(fresh.path())
        .map_err(|source| PublishError::Io {
            path: fresh.path().to_path_buf(),
            source,
        })?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|source| PublishError::Io {
            path: fresh.path().to_path_buf(),
            source,
        })?;
    let expected = plan.assets.iter().map(|asset| asset.name.clone()).collect();
    if names != expected {
        return Err(PublishError::Refused(
            "fresh GitHub Release download has a different asset set".into(),
        ));
    }
    for asset in &plan.assets {
        let path = fresh.path().join(&asset.name);
        let bytes = fs::read(&path).map_err(|source| PublishError::Io {
            path: path.clone(),
            source,
        })?;
        if bytes.len() as u64 != asset.bytes || sha256(&bytes) != asset.sha256 {
            return Err(PublishError::Refused(format!(
                "freshly downloaded {} differs from its published checksum",
                asset.name
            )));
        }
    }
    let downloaded = fs::read(fresh.path().join(CHECKSUMS)).map_err(|source| PublishError::Io {
        path: fresh.path().join(CHECKSUMS),
        source,
    })?;
    let admitted = fs::read(
        plan.asset_path(
            operation,
            plan.assets
                .iter()
                .find(|asset| asset.name == CHECKSUMS)
                .expect("plan admits checksums"),
        ),
    )
    .map_err(|source| PublishError::Io {
        path: operation.join("assets").join(CHECKSUMS),
        source,
    })?;
    if downloaded != admitted {
        return Err(PublishError::Refused(
            "fresh checksum document differs from the admitted publication".into(),
        ));
    }
    Ok(())
}

fn git(root: &Path, arguments: &[&str]) -> Result<String, PublishError> {
    text(&successful("git", command(root, "git", arguments, false)?)?)
        .map(|text| text.trim().to_owned())
}

fn gh(root: &Path, arguments: &[&str]) -> Result<String, PublishError> {
    text(&successful("gh", command(root, "gh", arguments, false)?)?)
        .map(|text| text.trim().to_owned())
}

fn command(
    root: &Path,
    program: &str,
    arguments: &[&str],
    allow_failure: bool,
) -> Result<Output, PublishError> {
    let output = Command::new(program)
        .current_dir(root)
        .args(arguments)
        .output()
        .map_err(|source| PublishError::Launch {
            program: program.to_owned(),
            source,
        })?;
    if allow_failure || output.status.success() {
        Ok(output)
    } else {
        successful(program, output)
    }
}

fn successful(program: &str, output: Output) -> Result<Output, PublishError> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(PublishError::Command {
            program: program.to_owned(),
            detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

fn text(output: &Output) -> Result<String, PublishError> {
    String::from_utf8(output.stdout.clone())
        .map_err(|_| PublishError::Refused("provider output was not UTF-8".into()))
}

struct FreshDirectory(PathBuf);

impl FreshDirectory {
    fn create(operation: &Path) -> Result<Self, PublishError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = operation.join(format!(
            ".download-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).map_err(|source| PublishError::Io {
            path: root.clone(),
            source,
        })?;
        Ok(Self(root))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for FreshDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wire::manifest::ProductVersion;

    fn plan() -> PublicationPlan {
        PublicationPlan {
            schema: 1,
            source_commit: "1".repeat(40),
            version: ProductVersion::parse("1.2.3").expect("version"),
            tag: "v1.2.3".to_owned(),
            notes: "# Spice v1.2.3\n".to_owned(),
            assets: vec![
                PublicationAsset {
                    name: "spice-aarch64-apple-darwin".to_owned(),
                    bytes: 3,
                    sha256: "1".repeat(64),
                },
                PublicationAsset {
                    name: CHECKSUMS.to_owned(),
                    bytes: 4,
                    sha256: "2".repeat(64),
                },
            ],
        }
    }

    fn view(plan: &PublicationPlan) -> ReleaseView {
        ReleaseView {
            tag_name: plan.tag.clone(),
            name: plan.tag.clone(),
            body: plan.notes.clone(),
            is_draft: false,
            is_prerelease: false,
            assets: plan
                .assets
                .iter()
                .map(|asset| AssetView {
                    name: asset.name.clone(),
                    digest: Some(format!("sha256:{}", asset.sha256)),
                    state: "uploaded".to_owned(),
                })
                .collect(),
        }
    }

    fn api_view(plan: &PublicationPlan, draft: bool) -> ApiReleaseView {
        let view = view(plan);
        ApiReleaseView {
            tag_name: view.tag_name,
            name: Some(view.name),
            body: Some(view.body),
            draft,
            prerelease: view.is_prerelease,
            assets: view.assets,
        }
    }

    #[test]
    fn provider_release_converges_only_with_the_exact_asset_inventory() {
        let plan = plan();
        let exact = admit_release(view(&plan), &plan).expect("exact release");
        assert!(!exact.is_draft);
        assert!(exact.missing.is_empty());

        let mut partial = view(&plan);
        partial.assets.pop();
        let partial = admit_release(partial, &plan).expect("missing assets may resume");
        assert!(!partial.is_draft);
        assert_eq!(partial.missing, vec![plan.assets[1].clone()]);

        let mut moved = view(&plan);
        moved.assets[0].digest = Some(format!("sha256:{}", "f".repeat(64)));
        assert!(matches!(
            admit_release(moved, &plan),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn matching_draft_resumes_but_moved_draft_refuses() {
        let plan = plan();
        let mut draft = view(&plan);
        draft.is_draft = true;
        draft.assets.pop();
        let admitted = admit_release(draft, &plan).expect("matching draft");
        assert!(admitted.is_draft);
        assert_eq!(admitted.missing, vec![plan.assets[1].clone()]);

        let mut moved = view(&plan);
        moved.is_draft = true;
        moved.body.push_str("moved");
        assert!(matches!(
            admit_release(moved, &plan),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn release_selection_includes_drafts_and_refuses_duplicates() {
        let plan = plan();
        let selected = select_release(vec![vec![api_view(&plan, true)]], &plan.tag)
            .expect("release selection")
            .expect("draft release");
        assert!(selected.is_draft);

        assert!(matches!(
            select_release(
                vec![vec![api_view(&plan, false), api_view(&plan, true)]],
                &plan.tag
            ),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn a_created_draft_is_admitted_from_its_creation_record() {
        let plan = plan();
        let created = serde_json::json!({
            "id": 1,
            "tag_name": plan.tag,
            "target_commitish": "main",
            "name": plan.tag,
            "body": plan.notes,
            "draft": true,
            "prerelease": false,
            "assets": [],
        });
        let view = serde_json::from_value::<ApiReleaseView>(created.clone()).expect("record");
        let admitted = admit_release(view.into(), &plan).expect("created draft");
        assert!(admitted.is_draft);
        assert_eq!(admitted.missing, plan.assets);

        let mut untitled = created;
        untitled["name"] = serde_json::Value::Null;
        let untitled = serde_json::from_value::<ApiReleaseView>(untitled).expect("untitled");
        assert!(matches!(
            admit_release(untitled.into(), &plan),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn annotated_tag_observation_requires_one_peeled_commit() {
        let reference = "refs/tags/v1.2.3";
        let peeled = "refs/tags/v1.2.3^{}";
        let commit = "1".repeat(40);
        let tag = "2".repeat(40);
        let observed = format!("{tag}\t{reference}\n{commit}\t{peeled}\n");
        assert_eq!(
            remote_tag(&observed, reference, peeled).expect("annotated tag"),
            Some(commit)
        );
        assert!(remote_tag(&format!("{tag}\t{reference}\n"), reference, peeled).is_err());
    }

    #[test]
    fn created_tag_object_must_bind_the_exact_publication_plan() {
        let plan = plan();
        let view = ApiTagView {
            sha: "2".repeat(40),
            tag: plan.tag.clone(),
            message: format!("Spice {}", plan.tag),
            object: ApiGitObjectView {
                sha: plan.source_commit.clone(),
                kind: "commit".to_owned(),
            },
        };
        assert_eq!(
            admit_created_tag(view, &plan).expect("exact tag object"),
            "2".repeat(40)
        );

        let moved = ApiTagView {
            sha: "2".repeat(40),
            tag: plan.tag.clone(),
            message: format!("Spice {}", plan.tag),
            object: ApiGitObjectView {
                sha: "3".repeat(40),
                kind: "commit".to_owned(),
            },
        };
        assert!(matches!(
            admit_created_tag(moved, &plan),
            Err(PublishError::Refused(_))
        ));
    }
}
