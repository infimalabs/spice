use super::observation::{
    Annotation, Resume, RunJobs, RunState, StateErrorAction, WATCH_RESUMES, WatchAction, WatchEnd,
    WatchObservation, job_evidence, resume_action, state_error_action, watch_action,
    watch_recovery,
};
use super::provider_process::forward_failure_output_to;
use super::{
    CapturedStdout, PreparedBundleError, WindowsHostedError, admit_public_attestation_visibility,
    captured_diagnostics, finish_run_cleanup, prepared_bundle_error, retains_provider_state,
};

#[test]
fn watcher_exit_defers_to_the_provider_run_state() {
    for status in ["queued", "in_progress", "waiting", "pending"] {
        assert_eq!(resume_action(status, "", 0), Resume::Watch);
        assert_eq!(resume_action(status, "", WATCH_RESUMES - 1), Resume::Watch);
        assert_eq!(resume_action(status, "", WATCH_RESUMES), Resume::Detach);
    }
    assert_eq!(resume_action("completed", "success", 0), Resume::Complete);
    assert_eq!(
        resume_action("completed", "success", WATCH_RESUMES),
        Resume::Complete
    );
    for conclusion in ["failure", "cancelled", "timed_out", ""] {
        assert_eq!(resume_action("completed", conclusion, 0), Resume::Failed);
    }
}

#[test]
fn a_concluded_run_names_each_unsuccessful_job_and_its_annotations() {
    const UNACQUIRED_JOB: u64 = 11;
    const FAILED_JOB: u64 = 14;
    const RUN: u64 = 46;
    let jobs: RunJobs = serde_json::from_str(
        r#"{"total_count":4,"jobs":[
            {"id":11,"name":"Stage macOS","status":"completed","conclusion":"cancelled"},
            {"id":12,"name":"Sign staged macOS","status":"completed","conclusion":"skipped"},
            {"id":13,"name":"Attest macOS","status":"completed","conclusion":"success"},
            {"id":14,"name":"Retain staged macOS bundle","status":"completed","conclusion":"failure"}
        ]}"#,
    )
    .unwrap();
    let mut read = Vec::new();
    let failed = job_evidence(jobs, |job_id| {
        read.push(job_id);
        let annotations = if job_id == UNACQUIRED_JOB {
            r#"[{"path":".github","annotation_level":"failure","message":"The job was not acquired by Runner of type hosted even after multiple attempts"},
                {"path":".github","annotation_level":"notice","message":"Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times."}]"#
        } else {
            "[]"
        };
        Ok(serde_json::from_str::<Vec<Annotation>>(annotations).unwrap())
    });
    assert_eq!(
        read,
        [UNACQUIRED_JOB, FAILED_JOB],
        "only unsuccessful jobs are read"
    );
    let concluded = WindowsHostedError::Concluded {
        run_id: RUN,
        conclusion: "failure".to_owned(),
        jobs: failed.map_err(Box::new),
    }
    .to_string();
    for fact in [
        "run 46 concluded \"failure\"",
        "job 11 \"Stage macOS\" concluded \"cancelled\"",
        "failure: The job was not acquired by Runner of type hosted even after multiple attempts",
        "notice: Due to capacity constraints",
        "job 14 \"Retain staged macOS bundle\" concluded \"failure\"",
    ] {
        assert!(concluded.contains(fact), "{concluded:?} omits {fact:?}");
    }
    for absent in ["job 12", "job 13", "lost observation"] {
        assert!(
            !concluded.contains(absent),
            "{concluded:?} names {absent:?}"
        );
    }

    let jobs =
        serde_json::from_str(r#"{"jobs":[{"id":11,"name":"Stage macOS","conclusion":"failure"}]}"#)
            .unwrap();
    let unreadable = WindowsHostedError::Concluded {
        run_id: RUN,
        conclusion: "failure".to_owned(),
        jobs: job_evidence(jobs, |_| {
            Err(WindowsHostedError::ProviderResponse(
                "annotations unavailable".to_owned(),
            ))
        })
        .map_err(Box::new),
    }
    .to_string();
    assert!(
        unreadable.contains("run 46 concluded \"failure\""),
        "{unreadable:?}"
    );
    assert!(
        unreadable.contains("annotations unavailable"),
        "{unreadable:?}"
    );
}

#[test]
fn exact_state_deadline_preempts_quota_recovery() {
    let deadline = WindowsHostedError::Deadline {
        operation: "workflow state".to_owned(),
        command: "gh run view 43".to_owned(),
        run_id: Some(43),
        seconds: 300,
    };
    assert_eq!(state_error_action(&deadline), StateErrorAction::Refuse);
    assert_eq!(
        state_error_action(&WindowsHostedError::ProviderResponse(
            "shared quota may be spent".to_owned()
        )),
        StateErrorAction::ProbeQuota
    );
    assert!(retains_provider_state(&deadline));
}

#[test]
fn provider_uncertainty_retains_provider_state() {
    let detached = WindowsHostedError::Detached {
        run_id: 42,
        reason: Box::new(WindowsHostedError::ProviderResponse("offline".to_owned())),
    };
    let unreadable = WindowsHostedError::DispatchUnreadable {
        run_id: 43,
        challenge: "hosted-challenge".to_owned(),
        observations: 5,
        reason: Box::new(WindowsHostedError::ProviderResponse("not found".to_owned())),
    };
    let deadline = WindowsHostedError::Deadline {
        operation: "workflow state".to_owned(),
        command: "gh run view 43".to_owned(),
        run_id: Some(43),
        seconds: 300,
    };
    assert!(retains_provider_state(&unreadable));
    assert!(retains_provider_state(&detached));
    assert!(retains_provider_state(&deadline));
    for retired in [
        WindowsHostedError::Cancelled { run_id: Some(42) },
        WindowsHostedError::Cancelled { run_id: None },
        WindowsHostedError::RunIdentity {
            dispatched: 42,
            signed: 43,
        },
        WindowsHostedError::AttachRefused("unrelated".to_owned()),
    ] {
        assert!(!retains_provider_state(&retired));
    }
}

#[test]
fn prepared_bundle_deadline_keeps_the_provider_run_attachable() {
    let error = prepared_bundle_error(
        47,
        PreparedBundleError::Deadline {
            operation: "prepared bundle fetch".to_owned(),
            command: "oras pull".to_owned(),
            seconds: 300,
        },
    );
    assert!(matches!(
        error,
        WindowsHostedError::Deadline {
            run_id: Some(47),
            ..
        }
    ));
    assert!(retains_provider_state(&error));
}

#[test]
fn release_attestation_requires_public_repository_visibility() {
    assert!(admit_public_attestation_visibility("owner/repo", "public").is_ok());
    assert!(matches!(
        admit_public_attestation_visibility("owner/repo", "private"),
        Err(WindowsHostedError::PublicAttestationRequired {
            repository,
            visibility,
        }) if repository == "owner/repo" && visibility == "private"
    ));
}

#[test]
fn transport_diagnostics_preserve_protocol_stdout_and_forward_every_stderr() {
    let stdout = b"{\"id\":42}";
    let stderr = b"provider warning\n";
    let (protocol_stdout, protocol_stderr) =
        captured_diagnostics(stdout, stderr, CapturedStdout::Protocol);
    assert_eq!(protocol_stdout, None);
    assert_eq!(protocol_stderr, stderr);

    let (diagnostic_stdout, diagnostic_stderr) =
        captured_diagnostics(stdout, stderr, CapturedStdout::Diagnostic);
    assert_eq!(diagnostic_stdout, Some(stdout.as_slice()));
    assert_eq!(diagnostic_stderr, stderr);
}

#[test]
fn failed_provider_commands_forward_protocol_stdout_and_stderr() {
    let stdout = b"partial protocol response";
    let stderr = b"provider diagnostic";
    let mut forwarded_stdout = Vec::new();
    let mut forwarded_stderr = Vec::new();
    forward_failure_output_to(stdout, stderr, &mut forwarded_stdout, &mut forwarded_stderr)
        .unwrap();
    assert_eq!(forwarded_stdout, stdout);
    assert_eq!(forwarded_stderr, stderr);
}

#[test]
fn cancellation_preempts_every_provider_watch_observation() {
    for observation in [
        WatchObservation::Running,
        WatchObservation::Refresh,
        WatchObservation::Exited {
            success: true,
            code: Some(0),
        },
        WatchObservation::Exited {
            success: false,
            code: Some(1),
        },
    ] {
        assert_eq!(watch_action(true, observation), WatchAction::Cancel);
    }
}

#[test]
fn provider_watch_outcomes_remain_typed_without_cancellation() {
    assert_eq!(
        watch_action(false, WatchObservation::Running),
        WatchAction::Wait
    );
    assert_eq!(
        watch_action(false, WatchObservation::Refresh),
        WatchAction::Refresh
    );
    assert_eq!(
        watch_action(
            false,
            WatchObservation::Exited {
                success: true,
                code: Some(0),
            }
        ),
        WatchAction::Complete(Some(0))
    );
    assert_eq!(
        watch_action(
            false,
            WatchObservation::Exited {
                success: false,
                code: Some(23),
            }
        ),
        WatchAction::Failed(Some(23))
    );
}

#[test]
fn live_watcher_cannot_hide_terminal_provider_state() {
    assert_eq!(
        watch_action(false, WatchObservation::Running),
        WatchAction::Wait,
        "a live watcher alone carries no provider conclusion"
    );
    assert_eq!(
        watch_action(false, WatchObservation::Refresh),
        WatchAction::Refresh,
        "the bounded refresh must yield to exact provider state"
    );
    for (status, conclusion, expected) in [
        ("completed", Some("success"), Resume::Complete),
        ("completed", Some("failure"), Resume::Failed),
        ("in_progress", None, Resume::Watch),
    ] {
        assert_eq!(
            watch_recovery(
                WatchEnd::Refresh,
                &RunState {
                    status: status.to_owned(),
                    conclusion: conclusion.map(str::to_owned),
                },
                7,
            ),
            (expected, 7),
        );
    }
}

#[test]
fn run_cleanup_preserves_operation_and_cleanup_failures() {
    let run_and_cleanup_failed = finish_run_cleanup::<()>(
        Err(WindowsHostedError::Cancelled { run_id: Some(42) }),
        Err(WindowsHostedError::PolicyIdentity),
    );
    assert!(matches!(
        run_and_cleanup_failed,
        Err(WindowsHostedError::RunOperationAndCleanup {
            operation,
            cleanup,
        }) if matches!(*operation, WindowsHostedError::Cancelled { run_id: Some(42) })
            && matches!(*cleanup, WindowsHostedError::PolicyIdentity)
    ));
}
