use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use windows_execution::hosted::client::ReleaseInputs;
use windows_execution::hosted::release_inputs::ResultManifest;
use wire::manifest::{ReleaseTarget, TARGET_PAYLOAD_VERSION, TargetPayload};
use wire::{Digest, Domain};

use super::PublishError;
use super::package;

pub(super) const CHECKSUMS: &str = "SHA256SUMS";
/// Release asset carrying every prepared OCI manifest the published release retains.
const PREPARED_REFERENCES: &str = "spice-prepared-references.json";
/// The admitted plan a request persists before any tag or release mutation.
pub(super) const PLAN_FILE: &str = "plan.json";
const SCHEMA: u16 = 2;
const PREPARED_REFERENCES_SCHEMA: u16 = 1;
const EXECUTABLE_MODE: u32 = 0o755;
const SHA256_HEX_LENGTH: usize = 64;
pub(super) const TARGETS: [ReleaseTarget; 3] = [
    ReleaseTarget::Aarch64AppleDarwin,
    ReleaseTarget::X86_64UnknownLinuxMusl,
    ReleaseTarget::X86_64PcWindowsMsvc,
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PublicationPlan {
    pub(super) schema: u16,
    pub(super) source_commit: String,
    pub(super) version: wire::manifest::ProductVersion,
    pub(super) tag: String,
    pub(super) notes: String,
    pub(super) assets: Vec<PublicationAsset>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PublicationAsset {
    pub(super) name: String,
    pub(super) bytes: u64,
    pub(super) sha256: String,
}

#[derive(Serialize)]
struct PreparedReferences<'a> {
    schema: u16,
    manifests: [&'a str; 1],
}

impl PublicationPlan {
    /// Load and re-admit the exact persisted plan and every local asset before
    /// any provider mutation.
    pub(super) fn load(operation: &Path) -> Result<Self, PublishError> {
        let path = operation.join(PLAN_FILE);
        let bytes = read(&path)?;
        let plan: Self = serde_json::from_slice(&bytes).map_err(PublishError::Decode)?;
        plan.admit()?;
        plan.admit_assets(operation)?;
        Ok(plan)
    }

    /// Refuse a resumed request whose persisted plan names different notes.
    pub(super) fn admit_existing_notes(
        operation: &Path,
        source_commit: &str,
        notes: &wire::ReleaseNotes,
    ) -> Result<(), PublishError> {
        let path = operation.join(PLAN_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => return Err(PublishError::Io { path, source }),
        };
        let plan: Self = serde_json::from_slice(&bytes).map_err(PublishError::Decode)?;
        plan.admit()?;
        if plan.source_commit != source_commit || plan.notes != notes.document {
            return Err(PublishError::Refused(
                "publication notes moved from the admitted plan".into(),
            ));
        }
        Ok(())
    }

    /// Capture the plan for the commit `inputs` signed: its version comes from
    /// the admitted source archive's build record and its bytes from
    /// `stage_root`, never from the checkout's own commit or worktree stage.
    pub(super) fn capture(
        stage_root: &Path,
        operation: &Path,
        release_inputs: &ReleaseInputs,
        notes: &wire::ReleaseNotes,
    ) -> Result<Self, PublishError> {
        let inputs = release_inputs.manifest();
        let build = spice::version::build_info(release_inputs.tree(), dist::Build::Staged)
            .map_err(PublishError::Refused)?;
        let version = build.product.clone();
        let source = build.source.ok_or_else(|| {
            PublishError::Refused("release source has no immutable commit".into())
        })?;
        if source.commit != inputs.source_commit {
            return Err(PublishError::Refused(format!(
                "admitted source archive names {}, not preflight {}",
                source.commit, inputs.source_commit
            )));
        }
        if notes.release_commit != inputs.source_commit
            || notes.release_version != build.product.to_string()
        {
            return Err(PublishError::Refused(
                "release notes do not name the admitted source commit and version".into(),
            ));
        }
        let assets_root = operation.join("assets");
        fs::create_dir_all(&assets_root).map_err(|source| PublishError::Io {
            path: assets_root.clone(),
            source,
        })?;
        let mut assets = Vec::with_capacity(TARGETS.len() + 3);
        for target in TARGETS {
            assets.push(capture_target(stage_root, &assets_root, inputs, target)?);
        }
        let package = package::capture(stage_root, &assets_root, &version, notes)?;
        assets.push(PublicationAsset {
            name: package::ASSET_NAME.to_owned(),
            bytes: package.bytes,
            sha256: package.sha256,
        });
        assets.push(capture_prepared_references(&assets_root, inputs)?);
        let checksums = checksum_document(&assets);
        publish(&assets_root.join(CHECKSUMS), checksums.as_bytes())?;
        assets.push(PublicationAsset {
            name: CHECKSUMS.to_owned(),
            bytes: checksums.len() as u64,
            sha256: sha256(checksums.as_bytes()),
        });
        let tag = format!("v{version}");
        Ok(Self {
            schema: SCHEMA,
            source_commit: inputs.source_commit.clone(),
            notes: notes.document.clone(),
            version,
            tag,
            assets,
        })
    }

    pub(super) fn admit(&self) -> Result<(), PublishError> {
        if self.schema != SCHEMA || self.tag != format!("v{}", self.version) {
            return Err(PublishError::Refused(
                "publication plan schema or tag moved".into(),
            ));
        }
        if self.assets.len() != TARGETS.len() + 3
            || TARGETS
                .iter()
                .zip(&self.assets)
                .any(|(target, asset)| asset.name != asset_name(*target))
            || self
                .assets
                .get(TARGETS.len())
                .is_none_or(|asset| asset.name != package::ASSET_NAME)
            || self
                .assets
                .get(TARGETS.len() + 1)
                .is_none_or(|asset| asset.name != PREPARED_REFERENCES)
            || self
                .assets
                .last()
                .is_none_or(|asset| asset.name != CHECKSUMS)
            || self
                .assets
                .iter()
                .any(|asset| !canonical_sha256(&asset.sha256))
        {
            return Err(PublishError::Refused(
                "publication asset inventory is not canonical".into(),
            ));
        }
        Ok(())
    }
    fn admit_assets(&self, operation: &Path) -> Result<(), PublishError> {
        for asset in &self.assets {
            let path = self.asset_path(operation, asset);
            let bytes = read(&path)?;
            if bytes.len() as u64 != asset.bytes || sha256(&bytes) != asset.sha256 {
                return Err(PublishError::Refused(format!(
                    "prepared release asset {} moved from the publication plan",
                    asset.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn persist(&self, operation: &Path) -> Result<(), PublishError> {
        self.admit()?;
        let path = operation.join(PLAN_FILE);
        let bytes = serde_json::to_vec(self).map_err(PublishError::Encode)?;
        match fs::read(&path) {
            Ok(existing) if existing == bytes => Ok(()),
            Ok(_) => Err(PublishError::Refused(
                "publication plan moved from its first admitted bytes".into(),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => publish(&path, &bytes),
            Err(source) => Err(PublishError::Io { path, source }),
        }
    }

    pub(super) fn asset_path(&self, operation: &Path, asset: &PublicationAsset) -> PathBuf {
        operation.join("assets").join(&asset.name)
    }
}

fn source_identities_match(
    payload_commit: &Digest,
    payload_archive: &Digest,
    source_commit: &str,
    source_archive: &Digest,
) -> bool {
    payload_commit == &Digest::compute(Domain::DistSourceCommit, source_commit.as_bytes())
        && payload_archive == source_archive
}

pub(super) fn admit_target_payload(
    stage_root: &Path,
    inputs: &ResultManifest,
    target: ReleaseTarget,
) -> Result<(Vec<u8>, TargetPayload), PublishError> {
    let payload_path = stage_root.join(format!("targets/{target}/payload.json"));
    let payload_bytes = read(&payload_path)?;
    let payload: TargetPayload = wire::decode(&payload_bytes).map_err(PublishError::Decode)?;
    if wire::encode(&payload).map_err(PublishError::Encode)? != payload_bytes
        || payload.version != TARGET_PAYLOAD_VERSION
        || payload.target != target
        || !source_identities_match(
            &payload.source,
            &payload.archive,
            &inputs.source_commit,
            &inputs.source,
        )
        || payload.app != inputs.app
        || payload.canvas != inputs.canvas
    {
        return Err(PublishError::Refused(format!(
            "staged {target} payload differs from the admitted release inputs"
        )));
    }
    Ok((payload_bytes, payload))
}

fn capture_prepared_references(
    assets_root: &Path,
    inputs: &ResultManifest,
) -> Result<PublicationAsset, PublishError> {
    let bytes = prepared_reference_document(inputs.proof_manifest.as_str())?;
    let path = assets_root.join(PREPARED_REFERENCES);
    publish(&path, &bytes)?;
    Ok(PublicationAsset {
        name: PREPARED_REFERENCES.to_owned(),
        bytes: bytes.len() as u64,
        sha256: sha256(&bytes),
    })
}

fn prepared_reference_document(manifest: &str) -> Result<Vec<u8>, PublishError> {
    manifest
        .strip_prefix("sha256:")
        .filter(|digest| canonical_sha256(digest))
        .ok_or_else(|| {
            PublishError::Refused(
                "release inputs name no canonical prepared proof manifest".to_owned(),
            )
        })?;
    serde_json::to_vec(&PreparedReferences {
        schema: PREPARED_REFERENCES_SCHEMA,
        manifests: [manifest],
    })
    .map_err(PublishError::Encode)
}

fn capture_target(
    stage_root: &Path,
    assets_root: &Path,
    inputs: &ResultManifest,
    target: ReleaseTarget,
) -> Result<PublicationAsset, PublishError> {
    let (_payload_bytes, payload) = admit_target_payload(stage_root, inputs, target)?;
    let executable = payload
        .inventory
        .iter()
        .find(|entry| entry.path == target.executable_path())
        .ok_or_else(|| PublishError::Refused(format!("staged {target} has no executable")))?;
    let object = stage_root.join(format!(
        "objects/{}-{:04o}",
        executable.digest, executable.mode
    ));
    let bytes = read(&object)?;
    if executable.mode != EXECUTABLE_MODE
        || executable.bytes != bytes.len() as u64
        || executable.digest != Digest::compute(Domain::DistArtifact, &bytes)
    {
        return Err(PublishError::Refused(format!(
            "staged {target} executable moved"
        )));
    }
    let name = asset_name(target);
    publish(&assets_root.join(&name), &bytes)?;
    Ok(PublicationAsset {
        name,
        bytes: bytes.len() as u64,
        sha256: sha256(&bytes),
    })
}

fn asset_name(target: ReleaseTarget) -> String {
    let suffix = if target == ReleaseTarget::X86_64PcWindowsMsvc {
        ".exe"
    } else {
        ""
    };
    format!("spice-{target}{suffix}")
}

fn checksum_document(assets: &[PublicationAsset]) -> String {
    assets
        .iter()
        .map(|asset| format!("{}  {}\n", asset.sha256, asset.name))
        .collect()
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn canonical_sha256(value: &str) -> bool {
    value.len() == SHA256_HEX_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn read(path: &Path) -> Result<Vec<u8>, PublishError> {
    fs::read(path).map_err(|source| PublishError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub(super) fn publish(path: &Path, bytes: &[u8]) -> Result<(), PublishError> {
    let mut staged = atomic::Destination::new(path)
        .map_err(|source| PublishError::Atomic {
            path: path.to_path_buf(),
            source,
        })?
        .stage()
        .map_err(|source| PublishError::Atomic {
            path: path.to_path_buf(),
            source,
        })?;
    staged.write_all(bytes).map_err(|source| PublishError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    staged.commit().map_err(|source| PublishError::Atomic {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "spice-publication-plan-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).expect("scratch");
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn plan() -> PublicationPlan {
        PublicationPlan {
            schema: SCHEMA,
            source_commit: "1".repeat(40),
            version: wire::manifest::ProductVersion::parse("1.2.3").expect("version"),
            tag: "v1.2.3".to_owned(),
            notes: "# Spice v1.2.3\n".to_owned(),
            assets: vec![
                PublicationAsset {
                    name: "spice-aarch64-apple-darwin".to_owned(),
                    bytes: 3,
                    sha256: "1".repeat(64),
                },
                PublicationAsset {
                    name: "spice-x86_64-unknown-linux-musl".to_owned(),
                    bytes: 4,
                    sha256: "2".repeat(64),
                },
                PublicationAsset {
                    name: "spice-x86_64-pc-windows-msvc.exe".to_owned(),
                    bytes: 5,
                    sha256: "3".repeat(64),
                },
                PublicationAsset {
                    name: package::ASSET_NAME.to_owned(),
                    bytes: 6,
                    sha256: "4".repeat(64),
                },
                PublicationAsset {
                    name: PREPARED_REFERENCES.to_owned(),
                    bytes: 7,
                    sha256: "5".repeat(64),
                },
                PublicationAsset {
                    name: CHECKSUMS.to_owned(),
                    bytes: 9,
                    sha256: "7".repeat(64),
                },
            ],
        }
    }

    fn notes(document: &str) -> wire::ReleaseNotes {
        wire::ReleaseNotes {
            version: wire::manifest::RELEASE_NOTES_VERSION,
            identity: Digest::compute(Domain::DistReleaseNotes, document.as_bytes()),
            release_version: "1.2.3".to_owned(),
            release_commit: "1".repeat(40),
            previous_tag: Some("v1.2.2".to_owned()),
            bounded_recent_window: false,
            baseline: None,
            entries: Vec::new(),
            document: document.to_owned(),
        }
    }

    #[test]
    fn source_identity_admission_distinguishes_commit_from_archive() {
        let source_commit = "1".repeat(40);
        let commit = Digest::compute(Domain::DistSourceCommit, source_commit.as_bytes());
        let archive = Digest::compute(Domain::DistSourceArchive, b"archive");

        assert!(source_identities_match(
            &commit,
            &archive,
            &source_commit,
            &archive,
        ));
        assert!(!source_identities_match(
            &archive,
            &archive,
            &source_commit,
            &archive,
        ));
        assert!(!source_identities_match(
            &commit,
            &Digest::compute(Domain::DistSourceArchive, b"other archive"),
            &source_commit,
            &archive,
        ));
    }

    #[test]
    fn release_reference_asset_carries_the_exact_prepared_manifest() {
        let manifest = format!("sha256:{}", "a".repeat(SHA256_HEX_LENGTH));
        let bytes = prepared_reference_document(&manifest).expect("reference document");
        let document: serde_json::Value =
            serde_json::from_slice(&bytes).expect("reference document decodes");
        assert_eq!(document["schema"], PREPARED_REFERENCES_SCHEMA);
        assert_eq!(document["manifests"], serde_json::json!([manifest]));
        assert!(matches!(
            prepared_reference_document("sha256:short"),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn publication_plan_requires_the_complete_sealed_package() {
        let mut missing = plan();
        missing.assets.remove(TARGETS.len());
        assert!(matches!(missing.admit(), Err(PublishError::Refused(_))));

        let mut renamed = plan();
        renamed.assets[TARGETS.len()].name = "another-package.zip".to_owned();
        assert!(matches!(renamed.admit(), Err(PublishError::Refused(_))));

        let mut missing_references = plan();
        missing_references.assets.remove(TARGETS.len() + 1);
        assert!(matches!(
            missing_references.admit(),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn retained_plan_allows_exact_resume_and_refuses_moved_bytes() {
        let scratch = Scratch::new();
        let plan = plan();
        plan.persist(&scratch.0).expect("first publication plan");
        plan.persist(&scratch.0).expect("exact plan resumes");

        let mut moved = plan;
        moved.assets[0].sha256 = "f".repeat(64);
        assert!(matches!(
            moved.persist(&scratch.0),
            Err(PublishError::Refused(_))
        ));
    }

    #[test]
    fn retained_plan_re_admits_every_asset_before_publication() {
        let scratch = Scratch::new();
        let mut plan = plan();
        fs::create_dir(scratch.0.join("assets")).expect("assets root");
        for asset in &mut plan.assets {
            let bytes = format!("prepared {}", asset.name).into_bytes();
            asset.bytes = bytes.len() as u64;
            asset.sha256 = sha256(&bytes);
            fs::write(scratch.0.join("assets").join(&asset.name), bytes).expect("prepared asset");
        }
        plan.persist(&scratch.0).expect("persist plan");
        PublicationPlan::load(&scratch.0).expect("exact retained plan");

        fs::write(
            scratch.0.join("assets").join(&plan.assets[0].name),
            b"moved",
        )
        .expect("move asset");
        let error = PublicationPlan::load(&scratch.0).expect_err("moved asset refuses");
        assert!(error.to_string().contains(&plan.assets[0].name));
    }

    #[test]
    fn retained_plan_refuses_moved_release_notes_before_resumption() {
        let scratch = Scratch::new();
        let plan = plan();
        plan.persist(&scratch.0).expect("first publication plan");

        PublicationPlan::admit_existing_notes(&scratch.0, &plan.source_commit, &notes(&plan.notes))
            .expect("exact notes resume");
        assert!(matches!(
            PublicationPlan::admit_existing_notes(
                &scratch.0,
                &plan.source_commit,
                &notes("## Highlights\n\n- Different overview.\n"),
            ),
            Err(PublishError::Refused(_))
        ));
    }
}
