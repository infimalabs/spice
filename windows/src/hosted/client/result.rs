//! Provider-authenticated Windows results and publication of admitted outputs.

use std::fs;
use std::path::{Path, PathBuf};

use wire::Domain;

use crate::hosted::release_inputs::ResultManifest;
use crate::hosted::{AdmissionError, Request, ResultDocument, WORKFLOW, admit_result};
use crate::protocol::Completion;

use super::{
    Cancellation, DeclaredSubjects, HostedExecution, HostedOutput, HostedRun,
    PreparedBundleTransport, RESULT_PATH, RUNNER_PATH, RunAuthority, StageLayout,
    WindowsHostedError, canvas, digest_file, prepared, publish_artifacts, source,
    verify_attestation, watch_run,
};

pub(super) struct SettledWindowsRun {
    run_id: u64,
    layout: StageLayout,
    declared: DeclaredSubjects,
    runner_path: PathBuf,
    result: ResultDocument,
}

impl SettledWindowsRun {
    pub(super) fn load(
        run: &HostedRun<'_>,
        request: &Request,
        authority: &RunAuthority,
        prepared_bundles: Option<&dyn PreparedBundleTransport>,
        cancellation: &Cancellation,
    ) -> Result<Self, WindowsHostedError> {
        watch_run(run, authority, cancellation)?;
        let run_id = authority.run_id();
        let (layout, declared, runner_path, result_path) =
            prepared::admitted_artifact(run, request, run_id, prepared_bundles)?;
        let result_bytes = fs::read(&result_path).map_err(|source| WindowsHostedError::Io {
            path: result_path,
            source,
        })?;
        let result: ResultDocument =
            serde_json::from_slice(&result_bytes).map_err(WindowsHostedError::ResultSchema)?;
        if result.identity.run_id != run_id {
            return Err(WindowsHostedError::RunIdentity {
                dispatched: run_id,
                signed: result.identity.run_id,
            });
        }
        Ok(Self {
            run_id,
            layout,
            declared,
            runner_path,
            result,
        })
    }

    pub(super) fn retained_request(&self) -> &Request {
        &self.result.request
    }

    pub(super) fn complete(
        self,
        run: &HostedRun<'_>,
        request: &Request,
        destination: Option<(&Path, Option<&canvas::LinuxCanvas>, Option<&ResultManifest>)>,
    ) -> Result<HostedExecution, WindowsHostedError> {
        let runner = digest_file(Domain::ProofNativeRunner, &self.runner_path)?;
        if let Some(pin) = &request.cross_bundle
            && pin.runner.strip_prefix("sha256:")
                != Some(source::file_sha256(&self.runner_path)?.as_str())
        {
            return Err(WindowsHostedError::ProviderResponse(
                "the attested runner is not the cross-built bundle runner the request pinned"
                    .to_owned(),
            ));
        }
        let result = self.result;
        admit_result(request, &result, &runner).map_err(WindowsHostedError::Admission)?;
        let stage = self.layout.stage();
        let mut files = vec![PathBuf::from(RESULT_PATH), PathBuf::from(RUNNER_PATH)];
        files.extend(
            result
                .artifacts
                .iter()
                .map(|artifact| PathBuf::from("stage").join(&artifact.path)),
        );
        self.declared.admit_exact(&files)?;
        for artifact in &result.artifacts {
            verify_attestation(run, WORKFLOW, self.run_id, &stage.join(&artifact.path))?;
        }
        let outputs = captured_outputs(&result)?;
        if let Some((destination, canvas, release_inputs)) = destination {
            if outputs
                .iter()
                .all(|output| matches!(output.completion, Completion::Exited { code: 0 }))
            {
                publish_artifacts(
                    &stage,
                    &result.artifacts,
                    destination,
                    &request.source,
                    canvas,
                    release_inputs,
                )?;
            }
        } else if !result.artifacts.is_empty() {
            return Err(WindowsHostedError::ProviderResponse(
                "hosted execution returned unrequested artifacts".to_owned(),
            ));
        }
        Ok(HostedExecution { result, outputs })
    }
}

fn captured_outputs(result: &ResultDocument) -> Result<Vec<HostedOutput>, WindowsHostedError> {
    let invalid_capture = |_| WindowsHostedError::Admission(AdmissionError::Capture);
    result
        .outputs
        .iter()
        .map(|output| {
            Ok(HostedOutput {
                completion: output.completion.clone(),
                stdout: output.stdout.bytes().map_err(invalid_capture)?,
                stderr: output.stderr.bytes().map_err(invalid_capture)?,
            })
        })
        .collect()
}
