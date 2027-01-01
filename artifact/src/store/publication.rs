//! The journal, not a second filesystem rename, publishes a staged image manifest.

use serde::{Deserialize, Serialize};
use wire::CanonicalUuid;

use super::*;

const PREPARED_IMAGES: &str = "prepared-images.json";

/// Admission of a staged image manifest. Run the callback under the store lock;
/// it must not acquire the store again. Only a committed journal token admits it.
pub struct ImagePublication<'a> {
    pub token: CanonicalUuid,
    pub admit: &'a mut dyn FnMut() -> Result<(), Error>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedImages<M> {
    version: u16,
    token: CanonicalUuid,
    manifest: M,
}

impl Store {
    pub(super) fn image_authority<'a>(
        &self,
        changes_images: bool,
        publication: Option<ImagePublication<'a>>,
    ) -> Result<Option<ImagePublication<'a>>, Error> {
        if !changes_images {
            return Ok(None);
        }
        if self.journal.is_some() && publication.is_none() {
            return Err(Error::refused(
                "image publication",
                "image changes require journal admission",
            ));
        }
        Ok(publication)
    }
    /// Supply the authority that resolves a publication interrupted by shutdown.
    #[must_use]
    pub fn with_journal(mut self, path: impl Into<PathBuf>) -> Self {
        self.journal = Some(path.into());
        self
    }

    pub(super) fn read_current(
        &self,
        task_dir: &Path,
        task: &TaskStamp,
    ) -> Result<Manifest, Error> {
        let Some(prepared) = Self::prepared(task_dir, task)? else {
            return read_manifest(task_dir, task);
        };
        let path = self.journal.as_ref().ok_or_else(|| {
            Error::environment(
                "resolve prepared image manifest",
                "the journal authority was not supplied",
            )
        })?;
        let journal_error = |error: &dyn std::fmt::Display| {
            Error::environment("resolve prepared image manifest", error.to_string())
        };
        let journal = journal::JournalReader::open(path).map_err(|error| journal_error(&error))?;
        let admitted = journal
            .read_with(|read| read.image_publication(task))
            .map_err(|error| journal_error(&error))?
            == Some(prepared.token);
        if admitted {
            return Ok(prepared.manifest);
        }
        read_manifest(task_dir, task)
    }

    pub(super) fn read_for_write(
        &self,
        task_dir: &Path,
        task: &TaskStamp,
    ) -> Result<Manifest, Error> {
        let current = self.read_current(task_dir, task)?;
        if task_dir
            .join(PREPARED_IMAGES)
            .try_exists()
            .map_err(|error| Error::io("inspect prepared image manifest", task_dir, error))?
        {
            if !current.artifacts.is_empty()
                || manifest_path(task_dir)
                    .try_exists()
                    .map_err(|error| Error::io("inspect prior image manifest", task_dir, error))?
            {
                publish_manifest(task_dir, &current)?;
            }
            clear_prepared(task_dir)?;
        }
        Ok(current)
    }

    fn prepared(
        task_dir: &Path,
        task: &TaskStamp,
    ) -> Result<Option<PreparedImages<Manifest>>, Error> {
        if !admitted_directory(task_dir, true)? {
            return Ok(None);
        }
        let path = task_dir.join(PREPARED_IMAGES);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::io("inspect prepared image manifest", &path, error)),
            Ok(_) => {
                let bytes = read_regular(&path, "prepared image manifest")?;
                let prepared: PreparedImages<Manifest> =
                    decode_canonical(&bytes, &path.display().to_string())?;
                validate_manifest(task_dir, task, &prepared.manifest, false)?;
                Ok(Some(prepared))
            }
        }
    }

    pub(super) fn publish_change(
        &self,
        task_dir: &Path,
        manifest: &Manifest,
        publication: Option<ImagePublication<'_>>,
    ) -> Result<bool, Error> {
        let Some(publication) = publication else {
            publish_manifest(task_dir, manifest)?;
            return Ok(true);
        };
        let path = task_dir.join(PREPARED_IMAGES);
        if admitted_directory(&task_dir.join(OBJECTS), true)? {
            sync_directory(&task_dir.join(OBJECTS))?;
        }
        let bytes = wire::encode(&PreparedImages {
            version: STORE_VERSION,
            token: publication.token,
            manifest,
        })
        .map_err(|error| Error::corrupt(path.display().to_string(), error.to_string()))?;
        publish(&path, &bytes)?;
        // The containing task directory (and the artifact root on a first upload)
        // must already be reachable after a crash when the journal commits.
        sync_directory(task_dir)?;
        sync_directory(&self.root)?;
        if let Some(parent) = self.root.parent() {
            sync_directory(parent)?;
        }
        (publication.admit)()?;
        // This is compaction, not publication. Keep both payload generations
        // when compaction fails; recovery will select the admitted manifest.
        Ok(publish_manifest(task_dir, manifest)
            .and_then(|()| clear_prepared(task_dir))
            .is_ok())
    }
}

fn clear_prepared(task_dir: &Path) -> Result<(), Error> {
    let path = task_dir.join(PREPARED_IMAGES);
    fs::remove_file(&path)
        .map_err(|error| Error::io("retire prepared image manifest", &path, error))?;
    sync_directory(task_dir)
}
