//! Admission of an explicitly retained prior release as the notes baseline.

use std::cmp::Ordering;

use wire::manifest::ProductVersion;
use wire::{ReleaseNotes, ReleaseNotesBaseline};

use super::NotesError;

/// Inventory bullet that binds an explicit baseline into the document bytes.
const BASELINE_BULLET: &str = "- Retained baseline: ";
/// Spelling used when a document carries no explicit baseline.
const AUTOMATIC: &str = "automatic selection";

/// What Git observed about one requested baseline tag.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BaselineObservation {
    /// Tag name the operator requested.
    pub tag: String,
    /// Object the tag reference names, absent when no such reference exists.
    pub object: Option<TagObject>,
    /// Whether the peeled commit lies on the release commit's first-parent chain.
    pub on_first_parent: bool,
}

/// One tag reference's target as Git stores it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagObject {
    /// Whether the reference names an annotated tag object.
    pub annotated: bool,
    /// Tag name recorded inside the annotated tag object.
    pub declared_name: Option<String>,
    /// Fully resolved commit the tag peels to.
    pub commit: String,
}

/// Admit one explicit baseline for the release named `release_version`.
///
/// # Errors
///
/// Refuses a tag that is not a canonical release tag, names the target
/// release, is not older than it, is missing, lightweight, internally
/// inconsistent, or off the release commit's first-parent chain.
pub fn admit_baseline(
    observation: BaselineObservation,
    release_version: &ProductVersion,
) -> Result<ReleaseNotesBaseline, NotesError> {
    let BaselineObservation {
        tag,
        object,
        on_first_parent,
    } = observation;
    let Some(version) = tag
        .strip_prefix('v')
        .and_then(|text| ProductVersion::parse(text).ok())
    else {
        return Err(NotesError::BaselineNotCanonical { tag });
    };
    if version == *release_version {
        return Err(NotesError::BaselineIsTarget { tag });
    }
    if version.precedence(release_version) != Ordering::Less {
        return Err(NotesError::BaselineNotOlder {
            tag,
            release: release_version.to_string(),
        });
    }
    let Some(object) = object else {
        return Err(NotesError::BaselineMissing { tag });
    };
    if !object.annotated {
        return Err(NotesError::BaselineLightweight { tag });
    }
    if object.declared_name.as_deref() != Some(tag.as_str()) {
        return Err(NotesError::BaselineInconsistent {
            tag,
            declared: object.declared_name.unwrap_or_default(),
        });
    }
    if !on_first_parent {
        return Err(NotesError::BaselineOffFirstParent { tag });
    }
    Ok(ReleaseNotesBaseline {
        tag,
        commit: object.commit,
    })
}

/// The generated inventory line binding `baseline`.
pub(super) fn baseline_line(baseline: &ReleaseNotesBaseline) -> String {
    format!(
        "{BASELINE_BULLET}`{}` at `{}`",
        baseline.tag, baseline.commit
    )
}

/// The baseline binding a generated inventory carries, if any.
fn declared(inventory: &str) -> Option<&str> {
    inventory
        .lines()
        .map(str::trim_end)
        .find(|line| line.starts_with(BASELINE_BULLET))
}

/// Refuse a curated draft whose inventory was generated for another baseline.
pub(super) fn admit_draft_baseline(
    candidate_inventory: &str,
    canonical_inventory: &str,
) -> Result<(), NotesError> {
    let candidate = declared(candidate_inventory);
    let canonical = declared(canonical_inventory);
    if candidate == canonical {
        return Ok(());
    }
    Err(NotesError::BaselineDiverged {
        draft: describe(candidate),
        canonical: describe(canonical),
    })
}

/// Refuse a record whose baseline fields disagree with its document.
pub(super) fn admit_record_baseline(
    notes: &ReleaseNotes,
    inventory: &str,
) -> Result<(), NotesError> {
    let expected = notes.baseline.as_ref().map(baseline_line);
    let fields_agree = notes.baseline.as_ref().is_none_or(|baseline| {
        notes.previous_tag.as_deref() == Some(baseline.tag.as_str()) && !notes.bounded_recent_window
    });
    if fields_agree && declared(inventory) == expected.as_deref() {
        return Ok(());
    }
    Err(NotesError::BaselineRecord)
}

fn describe(line: Option<&str>) -> String {
    line.and_then(|line| line.strip_prefix(BASELINE_BULLET))
        .unwrap_or(AUTOMATIC)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "1111111111111111111111111111111111111111";

    fn release() -> ProductVersion {
        ProductVersion::parse("0.7.300000").expect("fixture version parses")
    }

    fn observed(tag: &str) -> BaselineObservation {
        BaselineObservation {
            tag: tag.to_owned(),
            object: Some(TagObject {
                annotated: true,
                declared_name: Some(tag.to_owned()),
                commit: COMMIT.to_owned(),
            }),
            on_first_parent: true,
        }
    }

    #[test]
    fn an_older_annotated_first_parent_release_tag_is_admitted_at_its_commit() {
        assert_eq!(
            admit_baseline(observed("v0.7.190214"), &release()),
            Ok(ReleaseNotesBaseline {
                tag: "v0.7.190214".to_owned(),
                commit: COMMIT.to_owned(),
            })
        );
    }

    #[test]
    fn every_unusable_baseline_refuses_with_its_own_reason() {
        let tag = |text: &str| text.to_owned();
        let mut missing = observed("v0.7.1");
        missing.object = None;
        let mut lightweight = observed("v0.7.1");
        lightweight
            .object
            .as_mut()
            .expect("fixture object")
            .annotated = false;
        let mut renamed = observed("v0.7.1");
        renamed
            .object
            .as_mut()
            .expect("fixture object")
            .declared_name = Some(tag("v0.7.2"));
        let mut side_branch = observed("v0.7.1");
        side_branch.on_first_parent = false;
        let cases = [
            (
                observed("release-0.7.1"),
                NotesError::BaselineNotCanonical {
                    tag: tag("release-0.7.1"),
                },
            ),
            (
                observed("v0.7.300000"),
                NotesError::BaselineIsTarget {
                    tag: tag("v0.7.300000"),
                },
            ),
            (
                observed("v0.7.300000+other"),
                NotesError::BaselineNotOlder {
                    tag: tag("v0.7.300000+other"),
                    release: tag("0.7.300000"),
                },
            ),
            (
                observed("v0.8.0"),
                NotesError::BaselineNotOlder {
                    tag: tag("v0.8.0"),
                    release: tag("0.7.300000"),
                },
            ),
            (missing, NotesError::BaselineMissing { tag: tag("v0.7.1") }),
            (
                lightweight,
                NotesError::BaselineLightweight { tag: tag("v0.7.1") },
            ),
            (
                renamed,
                NotesError::BaselineInconsistent {
                    tag: tag("v0.7.1"),
                    declared: tag("v0.7.2"),
                },
            ),
            (
                side_branch,
                NotesError::BaselineOffFirstParent { tag: tag("v0.7.1") },
            ),
        ];
        for (observation, refusal) in cases {
            assert_eq!(admit_baseline(observation, &release()), Err(refusal));
        }
    }
}
