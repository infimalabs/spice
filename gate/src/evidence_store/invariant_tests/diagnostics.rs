use super::*;
use crate::execution_diagnostics::{
    CargoArtifactCounts, CargoPrebuildObservation, CargoTestInterval, CargoTestTiming,
    ExecutionDiagnostics, ExecutionPhase, PhaseTiming,
};

#[test]
fn execution_diagnostics_and_producer_never_change_what_a_receipt_proves() {
    let action = derive_action_key(b"diagnosed action");
    let bare = receipt(&action, b"result");
    let diagnosed = PassReceipt::new(PassReceiptFields {
        action_key: action.clone(),
        action_spec: bare.action_spec().clone(),
        input_manifest: bare.input_manifest().clone(),
        typed_result: bare.typed_result().clone(),
        started_at: "2026-09-04T13:00:00.000Z".parse().unwrap(),
        finished_at: "2026-09-04T13:02:31.361Z".parse().unwrap(),
        duration_millis: 151_361,
        artifacts: Vec::new(),
        producer: ProducerRecord {
            appliance_generation: Some(Digest::compute(Domain::DistArtifact, b"appliance")),
            target: Some("aarch64-macos".to_owned()),
            profile: Some("release".to_owned()),
            run: Some("00000000-0000-4000-8000-000000000001".parse().unwrap()),
            ..ProducerRecord::default()
        },
        diagnostics: Some(ExecutionDiagnostics {
            queue_millis: Some(3),
            phases: vec![
                PhaseTiming {
                    phase: ExecutionPhase::Prebuild,
                    millis: 151_292,
                },
                PhaseTiming {
                    phase: ExecutionPhase::Execution,
                    millis: 30,
                },
            ],
            cargo: Some(CargoArtifactCounts {
                fresh: 12,
                rebuilt: 340,
            }),
            output_tail: Some("Finished `release` profile".to_owned()),
            cargo_test_v1: Some(CargoTestTiming {
                prebuild: CargoPrebuildObservation::Owner {
                    interval: CargoTestInterval {
                        start_us: 10,
                        end_us: 151_292_010,
                    },
                    ready: true,
                },
                available_executables: Some(1),
                executables: vec![crate::CargoExecutableObservation::Returned {
                    interval: CargoTestInterval {
                        start_us: 151_292_020,
                        end_us: 151_322_020,
                    },
                    end: crate::CargoExecutableEnd::Passed,
                }],
                truncated: false,
            }),
        }),
    })
    .unwrap();

    assert_eq!(
        PassReceipt::decode(&diagnosed.encode().unwrap()).unwrap(),
        diagnosed
    );
    assert_ne!(bare.id().unwrap(), diagnosed.id().unwrap());
    assert_eq!(bare.action(), diagnosed.action());
    assert_eq!(bare.input_manifest(), diagnosed.input_manifest());
    assert_eq!(bare.typed_result(), diagnosed.typed_result());
    for receipt in [&bare, &diagnosed] {
        assert_eq!(reused_alone(receipt), Some(receipt.id().unwrap()));
    }
}
