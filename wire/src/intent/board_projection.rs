use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{CanonicalUuid, Seq};

/// Inspect the resident's last completed Board projection page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardProjectionRead {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardProjectionAnswer {
    pub resident: CanonicalUuid,
    pub projection: BoardProjectionStatus,
}

/// Process-local history, not a reading of current writer pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoardProjectionStatus {
    Pinned,
    NoCompletedPage,
    PublicationBusy,
    PublicationUnavailable,
    Completed { page: BoardProjectionPage },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardProjectionPage {
    pub target: Option<Seq>,
    pub progress: BoardProjectionProgress,
    pub budget_rows: usize,
    /// The next choice for the same phase if qualified demand is still present.
    pub next_budget_rows: Option<usize>,
    pub reason: BoardProjectionReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoardProjectionProgress {
    Facts {
        after: Option<Seq>,
        through: Option<Seq>,
    },
    ColdTaskHeads {
        before: usize,
        through: usize,
    },
    TrustHeads {
        before: usize,
        through: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoardProjectionReason {
    /// No qualifying runnable demand changed the incumbent choice for this page.
    Incumbent,
    /// The queued writer could invalidate the warm trust scan.
    PendingWrite,
    /// Runnable demand qualified this page for measurement. Compare applied and next rows.
    RunnableDemand { elapsed: Duration },
}
