//! Windows native staging from one admitted provider input set.

use std::path::Path;

use crate::hosted::release_inputs::ResultManifest;
use crate::hosted::{CrossBundlePin, PreparedBundlePin, ReleaseInputsPin, Request};
use crate::protocol::{Command as HostedCommand, Limits, MAX_OUTPUT_BYTES, MAX_RUNTIME_SECONDS};

use super::{
    Attach, Cancellation, HostedExecution, HostedRun, HostedSource, POLICY, Policy,
    RUN_TITLE_PREFIX, ReleaseInputs, Scratch, SettledWindowsRun, WORKFLOW_PATH, WindowsHostedError,
    attach, drive, source, workspace_root,
};

/// Dispatch or resume a Windows native stage against one release-input set.
/// `cross_inputs` prepares a new bundle only for dispatch. For attachment it
/// admits the original bundle named by the provider-verified result and
/// derives the commands the current release expects from that bundle.
pub fn windows_release_commands_into_controlled(
    destination: &Path,
    release_inputs: &ReleaseInputs,
    attach: Option<Attach>,
    control: super::HostedRunControl<'_>,
    mut cross_inputs: impl FnMut(
        &str,
        Option<&CrossBundlePin>,
    )
        -> Result<(CrossBundlePin, Vec<HostedCommand>), WindowsHostedError>,
) -> Result<HostedExecution, WindowsHostedError> {
    let policy: Policy = toml::from_str(POLICY).map_err(WindowsHostedError::Policy)?;
    policy.admit()?;
    let root = workspace_root()?;
    let destination = if destination.is_absolute() {
        destination.to_path_buf()
    } else {
        root.join(destination)
    };
    let scratch = Scratch::new()?;
    let cancellation = Cancellation::install()?;
    let source = source::prepare(
        &root,
        scratch.path(),
        WORKFLOW_PATH,
        HostedSource::Archive(release_inputs.source()),
    )?;
    let workflow_blob = control.workflow_blob(
        &root,
        &policy.repository,
        &policy.branch,
        WORKFLOW_PATH,
        &source.workflow_blob,
        attach.is_some(),
    )?;
    let (challenge, attached) = attach::dispatch_or_attach(
        &root,
        &policy.repository,
        &policy.branch,
        WORKFLOW_PATH,
        &workflow_blob,
        RUN_TITLE_PREFIX,
        attach,
    )?;
    let inputs = release_inputs.manifest();
    let mut request = Request {
        version: crate::hosted::PROTOCOL_VERSION,
        challenge: challenge.clone(),
        provider: policy.provider,
        repository: policy.repository.clone(),
        workflow_ref: format!("refs/heads/{}", policy.branch),
        source_commit: source.canonical_commit.clone(),
        source: source.archive.to_string(),
        archive_sha256: source.archive_sha256.clone(),
        transport_asset: None,
        release_inputs: Some(release_inputs_pin(inputs)),
        tree: source.tree.clone(),
        image: policy.image,
        toolchain: policy.toolchain,
        limits: Limits {
            runtime_seconds: MAX_RUNTIME_SECONDS,
            output_bytes: MAX_OUTPUT_BYTES,
        },
        commands: Vec::new(),
        canvas: None,
        prepared_bundle: PreparedBundlePin::new(
            &challenge,
            &source.archive.to_string(),
            &source.tree,
            &workflow_blob,
        ),
        cross_bundle: None,
    };
    let run = HostedRun {
        root: &root,
        scratch: scratch.path(),
        repository: &policy.repository,
        branch: &policy.branch,
        challenge: &challenge,
        workflow_blob: &workflow_blob,
        run_title_prefix: RUN_TITLE_PREFIX,
        transport: None,
    };
    let request_json = dispatch_request(&mut request, attached, &mut cross_inputs);
    drive(
        &run,
        attached,
        &cancellation,
        WORKFLOW_PATH,
        request_json,
        control,
        |authority| {
            let settled = SettledWindowsRun::load(
                &run,
                &request,
                authority,
                control.prepared_bundles,
                &cancellation,
            )?;
            if attached.is_some() {
                admit_retained_request(
                    &mut request,
                    settled.retained_request(),
                    |repository, pin| cross_inputs(repository, Some(pin)),
                )?;
            }
            settled.complete(&run, &request, Some((&destination, None, Some(inputs))))
        },
    )
}

fn release_inputs_pin(inputs: &ResultManifest) -> ReleaseInputsPin {
    ReleaseInputsPin {
        run_id: inputs.run_id,
        challenge: inputs.challenge.clone(),
        app: inputs.app.clone(),
        canvas: inputs.canvas.clone(),
        proof_build_key: inputs.proof_build_key.clone(),
        proof_manifest: inputs.proof_manifest.clone(),
        proof_identity: inputs.proof_identity.clone(),
        workflow_sha: inputs.workflow_sha.clone(),
    }
}

fn dispatch_request(
    request: &mut Request,
    attached: Option<u64>,
    cross_inputs: impl FnOnce(
        &str,
        Option<&CrossBundlePin>,
    ) -> Result<(CrossBundlePin, Vec<HostedCommand>), WindowsHostedError>,
) -> Result<serde_json::Value, WindowsHostedError> {
    if attached.is_some() {
        // `drive` does not dispatch or send inputs for an attached run.
        return Ok(serde_json::Value::Null);
    }
    let (pin, commands) = cross_inputs(&request.repository, None)?;
    request.cross_bundle = Some(pin);
    request.commands = commands;
    request.admit().map_err(WindowsHostedError::Admission)?;
    let encoded = serde_json::to_string(request).map_err(WindowsHostedError::Encode)?;
    Ok(serde_json::json!({ "challenge": request.challenge, "request": encoded }))
}

fn admit_retained_request(
    request: &mut Request,
    retained: &Request,
    cross_inputs: impl FnOnce(
        &str,
        &CrossBundlePin,
    ) -> Result<(CrossBundlePin, Vec<HostedCommand>), WindowsHostedError>,
) -> Result<(), WindowsHostedError> {
    retained.admit().map_err(|error| {
        WindowsHostedError::OutputContract(format!("retained Windows request: {error}"))
    })?;
    let pin = retained.cross_bundle.as_ref().ok_or_else(|| {
        WindowsHostedError::OutputContract(
            "retained Windows request has no cross bundle".to_owned(),
        )
    })?;
    let (expected_pin, commands) = cross_inputs(&request.repository, pin)?;
    request.cross_bundle = Some(expected_pin);
    request.commands = commands;
    if &*request != retained {
        return Err(WindowsHostedError::OutputContract(
            "retained Windows request differs from the current release request".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosted::tests::bundle_request;

    #[test]
    fn windows_release_retry_admits_only_the_exact_request_and_bundle_commands() {
        let retained = bundle_request();
        let pin = retained.cross_bundle.clone().unwrap();
        let fresh_request = || Request {
            cross_bundle: None,
            commands: Vec::new(),
            ..retained.clone()
        };

        let mut exact = fresh_request();
        dispatch_request(&mut exact, Some(7), |_, _| {
            panic!("an attached run cannot start cross preparation")
        })
        .unwrap();
        admit_retained_request(&mut exact, &retained, |_, _| {
            Ok((pin.clone(), retained.commands.clone()))
        })
        .unwrap();
        assert_eq!(exact, retained);

        let mut other = fresh_request();
        other.release_inputs.as_mut().unwrap().run_id += 1;
        assert!(matches!(
            admit_retained_request(&mut other, &retained, |_, _| {
                Ok((pin.clone(), retained.commands.clone()))
            }),
            Err(WindowsHostedError::OutputContract(_))
        ));

        let mut moved_commands = retained.clone();
        moved_commands.commands[0]
            .arguments
            .push("--ignored".to_owned());
        assert!(matches!(
            admit_retained_request(&mut fresh_request(), &moved_commands, |_, _| {
                Ok((pin, retained.commands.clone()))
            }),
            Err(WindowsHostedError::OutputContract(_))
        ));

        assert!(matches!(
            admit_retained_request(&mut fresh_request(), &fresh_request(), |_, _| {
                panic!("an absent cross pin cannot authorize registry lookup")
            }),
            Err(WindowsHostedError::OutputContract(_))
        ));
    }
}
