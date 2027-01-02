use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{CanonicalUuid, Seq};

/// Inspect the resident’s last published live replay decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayDiagnosticsRead {}

/// An owner-local replay diagnostic, not a journal snapshot or cursor witness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayDiagnosticsAnswer {
    pub resident: CanonicalUuid,
    pub replay: ReplayStatus,
}

/// State of the resident’s bounded replay observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayStatus {
    /// Startup replay has not published its initial generation.
    InitialReplay,
    /// No live decision is available yet; a page may be in flight.
    NoCompletedLivePage,
    /// The owner retired the previous policy's observation.
    PolicyChanged,
    /// The snapshot could not be copied immediately.
    PublicationBusy,
    /// The owner could not publish usable evidence.
    PublicationUnavailable,
    /// The last published page, not necessarily the current replay target.
    Completed { page: ReplayPageSnapshot },
}

/// The exact completed page and the budget actually used to read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayPageSnapshot {
    pub policy_revision: u64,
    pub admitted: Seq,
    pub span: ReplayPageSpan,
    pub budget_rows: usize,
    pub budget_decoded_bytes: usize,
    pub reason: ReplayPageReason,
}

/// One completed page in an admitted generation’s catch-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayPageSpan {
    pub sequence: u64,
    pub start: Seq,
    pub target: Seq,
    pub through: Seq,
}

/// Why this budget was used, not a claim about current writer pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayPageReason {
    Pinned,
    Initial,
    Missing {
        source: Option<ReplayPageSpan>,
    },
    Inconclusive {
        source: ReplayPageSpan,
    },
    Observed {
        source: ReplayPageSpan,
        reading: ReplayReading,
        adjustment: ReplayAdjustment,
    },
}

/// The eligible predecessor’s reading and the criterion evaluated for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayReading {
    Quiet {
        consecutive: u8,
        required: u8,
    },
    Contended {
        elapsed: Duration,
        wait: Duration,
        required: Duration,
    },
}

/// Outcome of applying the existing policy to the eligible reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayAdjustment {
    Held,
    Narrowed,
    Restored,
    Ineligible,
}
