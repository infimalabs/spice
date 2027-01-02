use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::CanonicalUuid;

/// Read the last history next-start cap decision on this Serve surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryCapRead {}

/// An owner-local observation, not a measurement of current pool pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryCapAnswer {
    pub resident: CanonicalUuid,
    pub policy_revision: u32,
    /// `None` means the snapshot was unavailable; no older value is substituted.
    pub last_decision: Option<HistoryCapDecision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryCapDecision {
    pub cap: usize,
    pub previous_cap: Option<usize>,
    pub basis: HistoryCapBasis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoryCapBasis {
    Initial,
    Pinned,
    Reentered,
    Observed {
        /// The consumed observer scope, which a cap change may have retired.
        scope: u64,
        /// Accepted report ordinal within that scope.
        turn: u64,
        boundary: HistoryCapBoundary,
        elapsed: Duration,
        evidence: HistoryCapEvidence,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryCapBoundary {
    WorkerEntry,
    ScanReturn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoryCapEvidence {
    Quiet,
    Contended { wait: Duration },
    Unknown,
}
