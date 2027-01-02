use gate::{
    CargoTestInterval, EvidenceProducerRecord, ExecutionDiagnostics, PassReceipt, PassReceiptFields,
};
use wire::{Digest, Domain};

use super::super::Recorded;
use super::*;

fn run() -> CanonicalUuid {
    "00000000-0000-4000-8000-000000000001".parse().unwrap()
}

fn timing(calls: &[(u64, u64)]) -> CargoTestTiming {
    CargoTestTiming {
        prebuild: CargoPrebuildObservation::Available {
            at_us: 3,
            ready: true,
        },
        available_executables: Some(calls.len()),
        executables: calls
            .iter()
            .map(|&(start_us, end_us)| CargoExecutableObservation::Returned {
                interval: CargoTestInterval { start_us, end_us },
                end: CargoExecutableEnd::Passed,
            })
            .collect(),
        truncated: false,
    }
}

fn row(action: &str, producer_run: CanonicalUuid, timing: Option<CargoTestTiming>) -> Row {
    let digest = Digest::compute(Domain::DistArtifact, action.as_bytes());
    let receipt = PassReceipt::new(PassReceiptFields {
        action_key: gate::derive_action_key(action.as_bytes()),
        action_spec: digest.clone(),
        input_manifest: digest.clone(),
        typed_result: digest,
        started_at: "2027-01-01T00:00:00.000Z".parse().unwrap(),
        finished_at: "2027-01-01T00:00:00.001Z".parse().unwrap(),
        duration_millis: 1,
        artifacts: Vec::new(),
        producer: EvidenceProducerRecord {
            action: Some(action.to_owned()),
            run: Some(producer_run),
            ..EvidenceProducerRecord::default()
        },
        diagnostics: Some(ExecutionDiagnostics {
            cargo_test_v1: timing,
            ..ExecutionDiagnostics::default()
        }),
    })
    .unwrap();
    Row {
        receipt: receipt.id().unwrap(),
        reading: Reading::Recorded(Box::new(Recorded::from_receipt(receipt, Some(run())))),
    }
}

#[test]
fn overlap_counts_elapsed_microseconds_not_pairs_or_duplicate_receipts() {
    let a = || row("a", run(), Some(timing(&[(10, 28), (31, 35)])));
    let b = row("b", run(), Some(timing(&[(15, 23), (28, 32)])));
    let c = row("c", run(), Some(timing(&[(20, 31)])));
    assert_eq!(overlap(&[a(), b, a(), c], Some(run())).exact, Some(17));

    let adjacent = row("adjacent", run(), Some(timing(&[(28, 31), (35, 35)])));
    assert_eq!(overlap(&[a(), adjacent], Some(run())).exact, Some(0));
    assert_eq!(overlap(&[a(), a()], Some(run())).exact, None);
}

#[test]
fn incomplete_or_inconsistent_evidence_cannot_report_zero() {
    let a = || row("a", run(), Some(timing(&[(10, 20)])));
    let b = || row("b", run(), Some(timing(&[(21, 30)])));
    assert_eq!(overlap(&[a(), b()], None).exact, None);
    assert_eq!(
        overlap(&[a(), row("b", run(), None)], Some(run())).exact,
        None
    );
    assert_eq!(
        overlap(
            &[a(), row("a", run(), Some(timing(&[(21, 30)])))],
            Some(run())
        )
        .exact,
        None
    );

    let mut missing = b();
    missing.reading = Reading::Missing;
    let foreign = row(
        "b",
        "00000000-0000-4000-8000-000000000002".parse().unwrap(),
        Some(timing(&[(21, 30)])),
    );
    let mut truncated = timing(&[(21, 30)]);
    truncated.truncated = true;
    let mut unreturned = timing(&[(21, 30)]);
    unreturned.executables[0] = CargoExecutableObservation::ReturnUnavailable { start_us: 21 };
    let mut partial = timing(&[(21, 30)]);
    partial.available_executables = Some(2);
    let mut source = b();
    let Reading::Recorded(record) = &mut source.reading else {
        unreachable!()
    };
    record.profile = Some("other profile".to_owned());
    for unavailable in [
        missing,
        foreign,
        source,
        row("b", run(), Some(truncated)),
        row("b", run(), Some(unreturned)),
        row("b", run(), Some(partial)),
        row("b", run(), Some(timing(&[(21, 30), (29, 36)]))),
        row("b", run(), Some(timing(&[(30, 29)]))),
    ] {
        let measured = overlap(&[a(), unavailable], Some(run()));
        assert!(measured.exact.is_none() && measured.witness.is_none());
    }
}

#[test]
fn missing_receipt_preserves_only_the_positive_same_run_witness() {
    let missing = || {
        let mut row = row("missing", run(), None);
        row.reading = Reading::Missing;
        row
    };
    let a = || row("a", run(), Some(timing(&[(10, 28), (31, 35)])));
    let b = || row("b", run(), Some(timing(&[(15, 23), (28, 32)])));
    let c = row("c", run(), Some(timing(&[(20, 31)])));
    let unrelated = row("d", run(), Some(timing(&[(36, 39)])));
    let expected = [a().receipt, b().receipt, c.receipt.clone()];
    let report = overlap(&[missing(), a(), b(), a(), c, unrelated], Some(run()));
    assert_eq!(report.exact, None);
    let witness = report.witness.unwrap();
    assert_eq!(witness.producer_run, run());
    assert_eq!(witness.duration_us.get(), 17);
    assert_eq!(witness.receipt_ids, expected);

    let serial = row("serial", run(), Some(timing(&[(36, 39)])));
    let report = overlap(&[a(), serial, missing()], Some(run()));
    assert!(report.exact.is_none() && report.witness.is_none());

    let malformed = row("broken", run(), Some(timing(&[(15, 25), (24, 26)])));
    let serial = row("serial", run(), Some(timing(&[(36, 39)])));
    let report = overlap(&[a(), malformed, serial], Some(run()));
    assert!(report.exact.is_none() && report.witness.is_none());
}

#[test]
fn conflicting_records_cannot_support_a_partial_witness() {
    let a = || row("a", run(), Some(timing(&[(10, 28)])));
    let b = || row("b", run(), Some(timing(&[(15, 23)])));
    let repeated_action = row("a", run(), Some(timing(&[(11, 28)])));
    let mut clock_conflict = row("c", run(), Some(timing(&[(16, 22)])));
    let Reading::Recorded(record) = &mut clock_conflict.reading else {
        unreachable!()
    };
    record.profile = Some("other profile".to_owned());
    for incompatible in [repeated_action, clock_conflict] {
        let report = overlap(&[a(), b(), incompatible], Some(run()));
        assert!(report.exact.is_none() && report.witness.is_none());
    }
}
