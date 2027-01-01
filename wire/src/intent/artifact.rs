use serde::{Deserialize, Serialize};

use crate::{Digest, Instant, TaskHandle};

/// Add one bounded artifact payload or remove one citation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskArtifactEdit {
    pub task: TaskHandle,
    pub change: ArtifactEdit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ArtifactEdit {
    Add {
        name: String,
        media_type: Option<String>,
        prunable: bool,
        base64: String,
    },
    Remove {
        id: String,
    },
}

/// The exact changed citation, returned without having to re-read a later manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactEditAnswer {
    pub task: TaskHandle,
    pub id: String,
    pub name: String,
    pub digest: Digest,
    pub media_type: String,
    pub bytes: u64,
    pub created_at: Instant,
    pub source: String,
    pub prunable: bool,
    pub count: u64,
}
