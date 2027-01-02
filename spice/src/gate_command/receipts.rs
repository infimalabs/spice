//! Explain retained proof measurements without running or admitting a proof.

use std::fmt;

use gate::{
    ActionKey, CargoTestTiming, ExecutionPhase, PassReceipt, PhaseTiming, ReceiptId, ReceiptReader,
};
use kens::evidence::Evidence;
use serde::{Serialize, Serializer};
use wire::{CanonicalUuid, Digest, Outcome};

use super::{Failure, current_repository, direct};

mod timing;

pub(crate) fn receipts(matches: &clap::ArgMatches) -> Outcome<ReceiptReport> {
    match inspect(matches) {
        Ok(report) => direct(report),
        Err(failure) => failure.outcome(),
    }
}

fn inspect(matches: &clap::ArgMatches) -> Result<ReceiptReport, Failure> {
    let ids = matches
        .get_many::<String>("RECEIPT")
        .expect("the command requires receipt IDs")
        .map(|id| id.parse().map_err(|error| invalid("receipt digest", error)))
        .collect::<Result<Vec<ReceiptId>, _>>()?;
    let run = matches
        .get_one::<String>("run")
        .map(|run| {
            run.parse()
                .map_err(|error| invalid("producer run UUID", error))
        })
        .transpose()?;
    let repository = current_repository()?;
    let reader = ReceiptReader::open(repository.common_dir()).map_err(|error| Failure::Fault {
        reason: error.reason(),
        detail: error.detail().to_owned(),
    })?;
    Ok(ReceiptReport::read(&reader, ids, run))
}

fn invalid(expected: &str, error: impl fmt::Display) -> Failure {
    Failure::Refusal {
        reason: "gate::receipt-query-invalid",
        expected: expected.to_owned(),
        observed: error.to_string(),
        detail: "inspect the exact receipt IDs from the JSON proof report".to_owned(),
    }
}

#[derive(Serialize)]
pub(crate) struct ReceiptReport {
    scope: &'static str,
    requested_run: Option<CanonicalUuid>,
    executable_overlap_us: Measurement,
    #[serde(skip_serializing_if = "Option::is_none")]
    executable_overlap_witness: Option<timing::Witness>,
    receipts: Vec<Row>,
}

impl ReceiptReport {
    fn read(reader: &ReceiptReader, ids: Vec<ReceiptId>, run: Option<CanonicalUuid>) -> Self {
        let receipts: Vec<_> = ids
            .into_iter()
            .map(|receipt| {
                let reading = match reader.read(&receipt) {
                    Ok(Some(record)) => {
                        Reading::Recorded(Box::new(Recorded::from_receipt(record, run)))
                    }
                    Ok(None) => Reading::Missing,
                    Err(error) => Reading::Unreadable {
                        reason: error.reason(),
                        detail: error.detail().to_owned(),
                    },
                };
                Row { receipt, reading }
            })
            .collect();
        let overlap = timing::overlap(&receipts, run);
        Self {
            scope: "requested-receipts-only",
            requested_run: run,
            executable_overlap_us: Measurement::observed(overlap.exact),
            executable_overlap_witness: overlap.witness,
            receipts,
        }
    }
}

#[derive(Serialize)]
struct Row {
    receipt: ReceiptId,
    #[serde(flatten)]
    reading: Reading,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum Reading {
    Recorded(Box<Recorded>),
    Missing,
    Unreadable {
        reason: &'static str,
        detail: String,
    },
}

#[derive(Serialize)]
struct Recorded {
    action_key: ActionKey,
    action: Option<String>,
    action_spec: Digest,
    input_manifest: Digest,
    producer_run: Option<CanonicalUuid>,
    appliance_revision: Option<Digest>,
    run_relation: RunRelation,
    action_elapsed_ms: u64,
    lease_wait_ms: Measurement,
    phase_timings: Option<Vec<PhaseTiming>>,
    cargo_test_v1: Option<CargoTestTiming>,
    #[serde(skip)]
    target: Option<String>,
    #[serde(skip)]
    profile: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum RunRelation {
    SameRun,
    OtherRun,
    RunUnavailable,
    NotCompared,
}

impl RunRelation {
    const fn label(&self) -> &'static str {
        match self {
            Self::SameRun => "same run",
            Self::OtherRun => "other run; historical timing",
            Self::RunUnavailable => "producer run unknown",
            Self::NotCompared => "no comparison run requested",
        }
    }
}

impl Recorded {
    fn from_receipt(receipt: PassReceipt, run: Option<CanonicalUuid>) -> Self {
        let producer = receipt.producer();
        let diagnostics = receipt.diagnostics();
        let mut recorded = Self {
            action_key: receipt.action().clone(),
            action: producer.action.clone(),
            action_spec: receipt.action_spec().clone(),
            input_manifest: receipt.input_manifest().clone(),
            producer_run: producer.run,
            appliance_revision: producer.appliance_generation.clone(),
            target: producer.target.clone(),
            profile: producer.profile.clone(),
            run_relation: match (run, producer.run) {
                (None, _) => RunRelation::NotCompared,
                (Some(_), None) => RunRelation::RunUnavailable,
                (Some(expected), Some(actual)) if expected == actual => RunRelation::SameRun,
                (Some(_), Some(_)) => RunRelation::OtherRun,
            },
            action_elapsed_ms: receipt.duration_millis(),
            lease_wait_ms: Measurement::observed(diagnostics.and_then(|d| d.queue_millis)),
            phase_timings: None,
            cargo_test_v1: None,
        };
        if let Some(diagnostics) = receipt.into_diagnostics() {
            recorded.phase_timings = Some(diagnostics.phases);
            recorded.cargo_test_v1 = diagnostics.cargo_test_v1;
        }
        recorded
    }
}

struct Measurement(Evidence<u64>);

impl Measurement {
    fn observed(value: Option<u64>) -> Self {
        Self(value.map_or(Evidence::Unavailable, Evidence::Exact))
    }
}

impl Serialize for Measurement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Evidence::Exact(value) => serializer.serialize_u64(value),
            Evidence::Bounded { lower, upper } => (lower, upper).serialize(serializer),
            Evidence::Unavailable => serializer.serialize_none(),
        }
    }
}

impl fmt::Display for Measurement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Evidence::Exact(value) => write!(f, "{value}"),
            Evidence::Bounded { lower, upper } => write!(f, "{lower}..={upper}"),
            Evidence::Unavailable => f.write_str("unknown"),
        }
    }
}

impl fmt::Display for ReceiptReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Proof costs (requested receipts only; milliseconds)")?;
        if let Some(run) = self.requested_run {
            writeln!(f, "comparison run: {run}")?;
        }
        for row in &self.receipts {
            write!(f, "{}: ", row.receipt)?;
            match &row.reading {
                Reading::Missing => writeln!(f, "no retained receipt")?,
                Reading::Unreadable { reason, detail } => writeln!(f, "{reason}: {detail}")?,
                Reading::Recorded(record) => record.fmt(f)?,
            }
        }
        write!(
            f,
            "test launcher overlap (µs): {}",
            self.executable_overlap_us
        )?;
        if let Some(witness) = &self.executable_overlap_witness {
            write!(f, "\n{witness}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Recorded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let action = self
            .action
            .as_deref()
            .unwrap_or_else(|| self.action_key.as_str());
        write!(f, "{action} ({})", self.run_relation.label())?;
        if let Some(run) = self.producer_run {
            write!(f, " run={run}")?;
        }
        if let Some(revision) = &self.appliance_revision {
            write!(f, " appliance={revision}")?;
        }
        write!(
            f,
            "\n  action={} lease-wait={} phases:",
            self.action_elapsed_ms, self.lease_wait_ms,
        )?;
        match self.phase_timings.as_deref() {
            None | Some([]) => write!(f, " unknown")?,
            Some(timings) => {
                for timing in timings {
                    let name = match timing.phase {
                        ExecutionPhase::Clippy => "clippy",
                        ExecutionPhase::Trunk => "trunk",
                        ExecutionPhase::Prebuild => "prebuild",
                        ExecutionPhase::Execution => "execution",
                    };
                    write!(f, " {name}={}", timing.millis)?;
                }
            }
        }
        write!(f, "\n  cargo test: ")?;
        match &self.cargo_test_v1 {
            Some(timing) => timing::display(timing, f)?,
            None => write!(f, "prebuild role and launcher coverage unknown")?,
        }
        writeln!(f)
    }
}
