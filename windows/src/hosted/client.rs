//! Provider client for disposable hosted Windows execution.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{
    AdmissionError, GITHUB_PROVIDER, ImagePin, PreparedBundlePin, Request, ResultDocument,
    ToolchainPins, WORKFLOW, admit_result,
    stage_layout::{RESULT_PATH, RUNNER_PATH, StageLayout},
};
use crate::protocol::{
    Command as HostedCommand, Completion, Limits, MAX_OUTPUT_BYTES, MAX_RUNTIME_SECONDS,
};
use serde::Deserialize;
use wire::{Digest, Domain};

mod attach;
mod attestation;
mod canvas;
mod control;
mod dispatch;
mod inputs;
mod lifecycle;
mod linux;
mod macos;
mod observation;
mod ownership;
mod prepared;
mod provider_process;
mod quota;
mod release_stage;
mod source;
mod subjects;
mod transport;
pub use attach::Attach;
use attestation::verify_attestation;
pub use control::{
    HostedRunBinding, HostedRunControl, HostedRunObserver, HostedWorkflow, PreparedBundleError,
    PreparedBundleTransport, ReleaseWorkflowBlobs,
};
pub use inputs::{Preflight, ReleaseInputs, landed_commit, release_inputs};
#[cfg(test)]
use lifecycle::retains_provider_state;
use lifecycle::{HostedRun, drive};
pub use linux::{LinuxHostedStage, linux_hosted_stage, linux_hosted_stage_controlled};
pub use macos::{MacosHostedStage, macos_hosted_stage, macos_hosted_stage_controlled};
pub use observation::FailedJob;
use observation::{display_concluded, watch_run};
use ownership::RunAuthority;
use provider_process::{command, command_named, command_with_input_named};
pub use release_stage::windows_release_commands_into_controlled;
use source::PreparedSource;
use subjects::DeclaredSubjects;

const POLICY: &str = ::std::include_str!("../../../dist/windows/hosted.toml");
const WORKFLOW_PATH: &str = ".github/workflows/windows.yml";
const RUN_TITLE_PREFIX: &str = "Release Staging Windows · ";

/// Complete observed outcome of one provider-authenticated command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostedOutput {
    pub completion: Completion,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Complete observed outcome of one provider-authenticated batch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostedExecution {
    pub result: ResultDocument,
    pub outputs: Vec<HostedOutput>,
}

impl HostedExecution {
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        self.outputs[0].completion.exit_code()
    }
}

/// Dispatch one argv with the exact selected worktree to a fresh hosted machine.
pub fn windows_hosted(
    arguments: Vec<OsString>,
    output: &mut impl Write,
    error_output: &mut impl Write,
) -> Result<HostedExecution, WindowsHostedError> {
    let (program, command_arguments) = arguments
        .split_first()
        .ok_or(WindowsHostedError::MissingProgram)?;
    let command = HostedCommand::new(
        unicode("program", program)?,
        command_arguments
            .iter()
            .map(|argument| unicode("argument", argument))
            .collect::<Result<Vec<_>, _>>()?,
    );
    let execution = windows_hosted_commands(vec![command])?;
    let first = &execution.outputs[0];
    output
        .write_all(&first.stdout)
        .map_err(WindowsHostedError::Output)?;
    error_output
        .write_all(&first.stderr)
        .map_err(WindowsHostedError::Output)?;
    Ok(execution)
}

/// Dispatch a bounded argv batch on one fresh hosted machine and signed run.
pub fn windows_hosted_commands(
    commands: Vec<HostedCommand>,
) -> Result<HostedExecution, WindowsHostedError> {
    windows_hosted_commands_into(commands, None, HostedSource::Worktree, None, false)
}

/// Which source tree one hosted run builds.
#[derive(Clone, Copy, Debug)]
pub enum HostedSource<'a> {
    /// The exact worktree as it stands, uncommitted changes included.
    Worktree,
    /// The release source archive at this path. Its exact bytes are delivered
    /// directly to the provider and the signed request binds every identity.
    Archive(&'a Path),
}

/// Require the configured repository to be public before a release proof can
/// dispatch work whose authority is a public GitHub Sigstore attestation, and
/// answer that `OWNER/NAME` repository.
///
/// Ordinary private hosted development remains available through
/// [`windows_hosted_commands`]. Release proof calls this boundary first so a
/// private repository cannot be mistaken for an attestation-capable one.
pub fn require_public_attestation_repository() -> Result<String, WindowsHostedError> {
    let policy: Policy = toml::from_str(POLICY).map_err(WindowsHostedError::Policy)?;
    policy.admit()?;
    let root = workspace_root()?;
    let visibility = visible_command(
        &root,
        "gh",
        [
            OsString::from("api"),
            OsString::from(format!("repos/{}", policy.repository)),
            OsString::from("--jq"),
            OsString::from(".visibility"),
        ],
        VisibleOperation::new(
            "Hosted provider preflight",
            "repository visibility",
            CapturedStdout::Protocol,
        ),
        |output| successful_text("repository visibility", output),
    )?;
    admit_public_attestation_visibility(&policy.repository, visibility.trim())?;
    Ok(policy.repository)
}

fn admit_public_attestation_visibility(
    repository: &str,
    visibility: &str,
) -> Result<(), WindowsHostedError> {
    if visibility == "public" {
        Ok(())
    } else {
        Err(WindowsHostedError::PublicAttestationRequired {
            repository: repository.to_owned(),
            visibility: visibility.to_owned(),
        })
    }
}

/// Dispatch a hosted batch, or re-enter the provider run `attach` names, and
/// publish its signed artifact files when requested. A `linux_canvas` release
/// stage binds the canvas of the Linux payload staged in `destination`, and
/// admits only a returned payload linking it.
pub fn windows_hosted_commands_into(
    commands: Vec<HostedCommand>,
    destination: Option<&Path>,
    source: HostedSource<'_>,
    attach: Option<Attach>,
    linux_canvas: bool,
) -> Result<HostedExecution, WindowsHostedError> {
    let policy: Policy = toml::from_str(POLICY).map_err(WindowsHostedError::Policy)?;
    policy.admit()?;
    let root = workspace_root()?;
    let destination = destination.map(|path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        }
    });
    let scratch = Scratch::new()?;
    let cancellation = Cancellation::install()?;
    let bound = Bound::new(
        &root,
        scratch.path(),
        ProviderRoute {
            repository: &policy.repository,
            branch: &policy.branch,
            workflow: WORKFLOW_PATH,
        },
        source,
        attach,
        &cancellation,
    )?;
    let canvas = match destination.as_deref() {
        Some(stage) if linux_canvas => Some(canvas::locate(
            &root,
            &policy.repository,
            stage,
            &bound.source.archive.to_string(),
        )?),
        _ if linux_canvas => {
            return Err(WindowsHostedError::Canvas(
                "a release stage adopting the Linux canvas publishes no stage".to_owned(),
            ));
        }
        _ => None,
    };
    let request = Request {
        version: super::PROTOCOL_VERSION,
        challenge: bound.challenge.clone(),
        provider: policy.provider,
        repository: policy.repository.clone(),
        workflow_ref: format!("refs/heads/{}", policy.branch),
        source_commit: bound.source.canonical_commit.clone(),
        source: bound.source.archive.to_string(),
        archive_sha256: bound.source.archive_sha256.clone(),
        transport_asset: Some(bound.transport.asset_id),
        release_inputs: None,
        tree: bound.source.tree.clone(),
        image: policy.image,
        toolchain: policy.toolchain,
        limits: Limits {
            runtime_seconds: MAX_RUNTIME_SECONDS,
            output_bytes: MAX_OUTPUT_BYTES,
        },
        commands,
        canvas: canvas.as_ref().map(|canvas| canvas.pin.clone()),
        prepared_bundle: PreparedBundlePin::new(
            &bound.challenge,
            &bound.source.archive.to_string(),
            &bound.source.tree,
            &bound.source.workflow_blob,
        ),
        cross_bundle: None,
    };

    let run = bound.run(&root, scratch.path(), &policy.repository, &policy.branch);
    let request_json = request
        .admit()
        .map_err(WindowsHostedError::Admission)
        .and_then(|()| serde_json::to_string(&request).map_err(WindowsHostedError::Encode));
    drive(
        &run,
        bound.attached,
        &cancellation,
        WORKFLOW_PATH,
        request_json.map(|request| {
            serde_json::json!({
                "challenge": bound.challenge,
                "request": request,
            })
        }),
        HostedRunControl::default(),
        |authority| {
            complete_dispatched_run(
                &run,
                &request,
                authority,
                destination
                    .as_deref()
                    .map(|stage| (stage, canvas.as_ref(), None)),
                None,
                &cancellation,
            )
        },
    )
}

#[derive(Clone, Copy)]
struct ProviderRoute<'a> {
    repository: &'a str,
    branch: &'a str,
    workflow: &'a str,
}

/// One hosted stage's challenge, canonical source archive, provider transport,
/// and provider run when attached.
struct Bound {
    challenge: String,
    source: PreparedSource,
    transport: transport::Transport,
    attached: Option<u64>,
}

impl Bound {
    /// Prepare the canonical archive, upload a fresh immutable transport or
    /// admit the retained transport and provider run named by `attach`.
    fn new(
        root: &Path,
        scratch: &Path,
        provider: ProviderRoute<'_>,
        selected: HostedSource<'_>,
        attach: Option<Attach>,
        cancellation: &Cancellation,
    ) -> Result<Self, WindowsHostedError> {
        let ProviderRoute {
            repository,
            branch,
            workflow,
        } = provider;
        let source = source::prepare(root, scratch, workflow, selected)?;
        let (challenge, transport, attached) = match (selected, attach) {
            (_, None) => {
                attach::admit_branch_workflow(
                    root,
                    repository,
                    branch,
                    workflow,
                    &source.workflow_blob,
                )?;
                let challenge = challenge()?;
                let transport = transport::create(root, repository, &challenge, &source)?;
                if cancellation.requested() {
                    let operation = WindowsHostedError::Cancelled { run_id: None };
                    return Err(
                        match transport::delete(root, repository, transport.release_id) {
                            Ok(()) => operation,
                            Err(cleanup) => WindowsHostedError::OperationAndCleanup {
                                operation: Box::new(operation),
                                cleanup: Box::new(cleanup),
                            },
                        },
                    );
                }
                (challenge, transport, None)
            }
            (HostedSource::Archive(_), Some(attach)) => {
                let attached = attach::attach(root, repository, branch, workflow, &source, attach)?;
                (
                    attached.challenge,
                    attached.transport,
                    Some(attached.run_id),
                )
            }
            (HostedSource::Worktree, Some(_)) => {
                return Err(WindowsHostedError::AttachRefused(
                    "a worktree snapshot run cannot be re-entered".to_owned(),
                ));
            }
        };
        Ok(Self {
            challenge,
            source,
            transport,
            attached,
        })
    }

    fn run<'a>(
        &'a self,
        root: &'a Path,
        scratch: &'a Path,
        repository: &'a str,
        branch: &'a str,
    ) -> HostedRun<'a> {
        HostedRun {
            root,
            scratch,
            repository,
            branch,
            challenge: &self.challenge,
            workflow_blob: &self.source.workflow_blob,
            run_title_prefix: RUN_TITLE_PREFIX,
            transport: Some(self.transport),
        }
    }
}

fn complete_dispatched_run(
    run: &HostedRun<'_>,
    request: &Request,
    authority: &RunAuthority,
    destination: Option<(
        &Path,
        Option<&canvas::LinuxCanvas>,
        Option<&super::release_inputs::ResultManifest>,
    )>,
    prepared_bundles: Option<&dyn PreparedBundleTransport>,
    cancellation: &Cancellation,
) -> Result<HostedExecution, WindowsHostedError> {
    watch_run(run, authority, cancellation)?;
    let run_id = authority.run_id();
    let (layout, declared, runner_path, result_path) =
        prepared::admitted_artifact(run, request, run_id, prepared_bundles)?;
    let runner = digest_file(Domain::ProofNativeRunner, &runner_path)?;
    if let Some(pin) = &request.cross_bundle
        && pin.runner.strip_prefix("sha256:") != Some(source::file_sha256(&runner_path)?.as_str())
    {
        return Err(WindowsHostedError::ProviderResponse(
            "the attested runner is not the cross-built bundle runner the request pinned"
                .to_owned(),
        ));
    }
    let result_bytes = fs::read(&result_path).map_err(|source| WindowsHostedError::Io {
        path: result_path.clone(),
        source,
    })?;
    let result: ResultDocument =
        serde_json::from_slice(&result_bytes).map_err(WindowsHostedError::ResultSchema)?;
    let identity =
        admit_result(request, &result, &runner).map_err(WindowsHostedError::Admission)?;
    if identity.run_id != run_id {
        return Err(WindowsHostedError::RunIdentity {
            dispatched: run_id,
            signed: identity.run_id,
        });
    }
    let stage = layout.stage();
    let mut files = vec![PathBuf::from(RESULT_PATH), PathBuf::from(RUNNER_PATH)];
    files.extend(
        result
            .artifacts
            .iter()
            .map(|artifact| PathBuf::from("stage").join(&artifact.path)),
    );
    declared.admit_exact(&files)?;
    for artifact in &result.artifacts {
        verify_attestation(run, WORKFLOW, run_id, &stage.join(&artifact.path))?;
    }
    let outputs = result
        .outputs
        .iter()
        .map(|output| {
            Ok(HostedOutput {
                completion: output.completion.clone(),
                stdout: output
                    .stdout
                    .bytes()
                    .map_err(|_| WindowsHostedError::Admission(AdmissionError::Capture))?,
                stderr: output
                    .stderr
                    .bytes()
                    .map_err(|_| WindowsHostedError::Admission(AdmissionError::Capture))?,
            })
        })
        .collect::<Result<Vec<_>, WindowsHostedError>>()?;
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

fn finish_run_cleanup<T>(
    operation: Result<T, WindowsHostedError>,
    cleanup: Result<(), WindowsHostedError>,
) -> Result<T, WindowsHostedError> {
    match (operation, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(cleanup)) => Err(cleanup),
        (Err(operation), Err(cleanup)) => Err(WindowsHostedError::RunOperationAndCleanup {
            operation: Box::new(operation),
            cleanup: Box::new(cleanup),
        }),
    }
}

fn download_attested_artifact(
    run: &HostedRun<'_>,
    challenge: &str,
    run_id: u64,
) -> Result<(StageLayout, DeclaredSubjects, PathBuf, PathBuf), WindowsHostedError> {
    let layout = StageLayout::new(download_artifact(run, run_id, &result_artifact(challenge))?);
    let declared = DeclaredSubjects::load(run, WORKFLOW, run_id, &layout)?;
    declared.require(&[RESULT_PATH, RUNNER_PATH])?;
    let result_path = layout.result();
    let runner_path = layout.runner();
    for path in [&runner_path, &result_path] {
        verify_attestation(run, WORKFLOW, run_id, path)?;
    }
    Ok((layout, declared, runner_path, result_path))
}

/// The run artifact through which an ad hoc batch's workflow returns its
/// attested result; release requests fetch a prepared bundle instead.
fn result_artifact(challenge: &str) -> String {
    format!("windows-{challenge}")
}

/// Download the run's one artifact `name` into a fresh scratch directory.
fn download_artifact(
    run: &HostedRun<'_>,
    run_id: u64,
    name: &str,
) -> Result<PathBuf, WindowsHostedError> {
    let artifact_dir = run.scratch.join("artifact");
    fs::create_dir(&artifact_dir).map_err(|source| WindowsHostedError::Io {
        path: artifact_dir.clone(),
        source,
    })?;
    visible_command(
        run.root,
        "gh",
        [
            OsString::from("run"),
            OsString::from("download"),
            OsString::from(run_id.to_string()),
            OsString::from("--repo"),
            OsString::from(run.repository),
            OsString::from("--name"),
            OsString::from(name),
            OsString::from("--dir"),
            artifact_dir.as_os_str().to_owned(),
        ],
        VisibleOperation::new(
            run.run_title_prefix,
            "artifact download",
            CapturedStdout::Diagnostic,
        )
        .with_run(run_id),
        |output| successful("artifact download", output),
    )?;
    Ok(artifact_dir)
}

fn publish_artifacts(
    source: &Path,
    artifacts: &[super::Artifact],
    destination: &Path,
    source_archive: &str,
    canvas: Option<&canvas::LinuxCanvas>,
    release_inputs: Option<&super::release_inputs::ResultManifest>,
) -> Result<(), WindowsHostedError> {
    admit_artifact_file_set(source, artifacts)?;
    for artifact in artifacts {
        let path = source.join(&artifact.path);
        let metadata = fs::metadata(&path).map_err(|source| WindowsHostedError::Io {
            path: path.clone(),
            source,
        })?;
        if !metadata.is_file()
            || metadata.len() != artifact.bytes
            || digest_file(Domain::DistArtifact, &path)? != artifact.digest
        {
            return Err(WindowsHostedError::ProviderResponse(format!(
                "hosted artifact {} differs from its signed inventory",
                artifact.path
            )));
        }
        if artifact.path.ends_with("/payload.json") {
            admit_payload_source(&path, source_archive, canvas, release_inputs)?;
        }
    }
    let mut published = artifacts.iter().collect::<Vec<_>>();
    published.sort_by_key(|artifact| artifact.path.ends_with("/payload.json"));
    for artifact in published {
        let source = source.join(&artifact.path);
        let path = destination.join(&artifact.path);
        let parent = path.parent().expect("admitted artifact path has a parent");
        fs::create_dir_all(parent).map_err(|source| WindowsHostedError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        let staged = path.with_extension(format!("hosted-{}", std::process::id()));
        fs::copy(&source, &staged).map_err(|source| WindowsHostedError::Io {
            path: staged.clone(),
            source,
        })?;
        fs::rename(&staged, &path).map_err(|source| WindowsHostedError::Io {
            path: path.clone(),
            source,
        })?;
    }
    Ok(())
}

fn admit_artifact_file_set(
    source: &Path,
    artifacts: &[super::Artifact],
) -> Result<(), WindowsHostedError> {
    admit_file_set(
        source,
        artifacts
            .iter()
            .map(|artifact| PathBuf::from(&artifact.path))
            .collect(),
    )
}

fn admit_file_set(root: &Path, mut expected: Vec<PathBuf>) -> Result<(), WindowsHostedError> {
    expected.sort();
    let mut observed = Vec::new();
    collect_artifact_files(root, root, &mut observed)?;
    observed.sort();
    if observed != expected {
        return Err(WindowsHostedError::ProviderResponse(
            "hosted artifact differs from its signed inventory".to_owned(),
        ));
    }
    Ok(())
}

fn collect_artifact_files(
    root: &Path,
    directory: &Path,
    files: &mut Vec<PathBuf>,
) -> Result<(), WindowsHostedError> {
    let entries = fs::read_dir(directory).map_err(|source| WindowsHostedError::Io {
        path: directory.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| WindowsHostedError::Io {
            path: directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| WindowsHostedError::Io {
            path: path.clone(),
            source,
        })?;
        if file_type.is_dir() {
            collect_artifact_files(root, &path, files)?;
        } else if file_type.is_file() {
            files.push(
                path.strip_prefix(root)
                    .expect("collected artifact stays below its root")
                    .to_path_buf(),
            );
        } else {
            return Err(WindowsHostedError::ProviderResponse(format!(
                "hosted stage contains non-regular path {}",
                path.display()
            )));
        }
    }
    Ok(())
}

/// A staged target payload records the source archive this run was bound to,
/// and links the adopted Linux canvas when the stage adopts one.
fn admit_payload_source(
    path: &Path,
    source: &str,
    canvas: Option<&canvas::LinuxCanvas>,
    release_inputs: Option<&super::release_inputs::ResultManifest>,
) -> Result<(), WindowsHostedError> {
    let bytes = fs::read(path).map_err(|source| WindowsHostedError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let payload: wire::manifest::TargetPayload =
        wire::decode(&bytes).map_err(WindowsHostedError::Decode)?;
    if payload.archive.as_str() != source {
        return Err(WindowsHostedError::ProviderResponse(format!(
            "hosted target payload records source archive {}, not the requested {source}",
            payload.archive
        )));
    }
    if let Some(canvas) = canvas {
        canvas::admit_payload(&payload, canvas)?;
    }
    if let Some(inputs) = release_inputs
        && (payload.canvas != inputs.canvas || payload.app != inputs.app)
    {
        return Err(WindowsHostedError::ProviderResponse(
            "hosted target payload links another provider canvas".to_owned(),
        ));
    }
    Ok(())
}

fn digest_file(domain: Domain, path: &Path) -> Result<Digest, WindowsHostedError> {
    let file = fs::File::open(path).map_err(|source| WindowsHostedError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Digest::compute_reader(domain, file, 512 * 1024 * 1024)
        .map(|(_, digest)| digest)
        .map_err(|source| WindowsHostedError::Io {
            path: path.to_path_buf(),
            source,
        })
}

fn cancel_run(root: &Path, repository: &str, run_id: u64) -> Result<(), WindowsHostedError> {
    let phase = "Hosted provider cancellation";
    let cancelled = visible_command(
        root,
        "gh",
        [
            OsString::from("run"),
            OsString::from("cancel"),
            OsString::from(run_id.to_string()),
            OsString::from("--repo"),
            OsString::from(repository),
        ],
        VisibleOperation::new(phase, "workflow cancellation", CapturedStdout::Diagnostic)
            .with_run(run_id),
        Ok,
    )?;
    if cancelled.status.success() {
        // The cancellation request is asynchronous. Wait until the provider
        // reaches a terminal state before inventorying artifacts, otherwise a
        // late upload can race a currently empty inventory.
        visible_command(
            root,
            "gh",
            [
                OsString::from("run"),
                OsString::from("watch"),
                OsString::from(run_id.to_string()),
                OsString::from("--repo"),
                OsString::from(repository),
                OsString::from("--compact"),
                OsString::from("--exit-status"),
            ],
            VisibleOperation::new(
                phase,
                "workflow cancellation observation",
                CapturedStdout::Diagnostic,
            )
            .with_run(run_id),
            |_| Ok(()),
        )?;
    }

    let status = visible_command(
        root,
        "gh",
        [
            OsString::from("run"),
            OsString::from("view"),
            OsString::from(run_id.to_string()),
            OsString::from("--repo"),
            OsString::from(repository),
            OsString::from("--json"),
            OsString::from("status"),
            OsString::from("--jq"),
            OsString::from(".status"),
        ],
        VisibleOperation::new(
            phase,
            "workflow state after cancellation",
            CapturedStdout::Protocol,
        )
        .with_run(run_id),
        |output| successful_text("workflow state after cancellation", output),
    )?;
    if status.trim() == "completed" {
        Ok(())
    } else if cancelled.status.success() {
        Err(WindowsHostedError::ProviderResponse(format!(
            "cancelled provider run {run_id} did not reach a terminal state"
        )))
    } else {
        successful("workflow cancellation", cancelled).map(|_| ())
    }
}

/// What ends one wait inside a hosted run.
enum WatchEvent {
    Exited,
    #[cfg(unix)]
    Cancel,
    ObserverFailed(io::Error),
}

struct Cancellation {
    #[cfg(unix)]
    requested: Arc<AtomicBool>,
    #[cfg(unix)]
    wakers: Arc<Mutex<Vec<mpsc::Sender<WatchEvent>>>>,
    #[cfg(unix)]
    signals: signal_hook::iterator::Handle,
}

impl Cancellation {
    fn install() -> Result<Self, WindowsHostedError> {
        #[cfg(unix)]
        {
            use signal_hook::consts::signal::{SIGINT, SIGTERM};

            let requested = Arc::new(AtomicBool::new(false));
            let wakers = Arc::new(Mutex::new(Vec::<mpsc::Sender<WatchEvent>>::new()));
            let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM])
                .map_err(WindowsHostedError::Signal)?;
            let handle = signals.handle();
            let flag = Arc::clone(&requested);
            let waking = Arc::clone(&wakers);
            thread::Builder::new()
                .name("hosted-cancellation".to_owned())
                .spawn(move || {
                    for _signal in signals.forever() {
                        flag.store(true, Ordering::Release);
                        if let Ok(wakers) = waking.lock() {
                            for waker in wakers.iter() {
                                let _ = waker.send(WatchEvent::Cancel);
                            }
                        }
                    }
                })
                .map_err(WindowsHostedError::Signal)?;
            Ok(Self {
                requested,
                wakers,
                signals: handle,
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {})
        }
    }

    fn requested(&self) -> bool {
        #[cfg(unix)]
        {
            self.requested.load(Ordering::Acquire)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Send `WatchEvent::Cancel` to `events` on every request from now on,
    /// at once when one was already made.
    fn wake(&self, events: mpsc::Sender<WatchEvent>) {
        #[cfg(unix)]
        {
            if let Ok(mut wakers) = self.wakers.lock() {
                wakers.push(events.clone());
            }
            if self.requested() {
                let _ = events.send(WatchEvent::Cancel);
            }
        }
        #[cfg(not(unix))]
        {
            drop(events);
        }
    }
}

#[cfg(unix)]
impl Drop for Cancellation {
    fn drop(&mut self) {
        self.signals.close();
    }
}

fn workspace_root() -> Result<PathBuf, WindowsHostedError> {
    let current = std::env::current_dir().map_err(|source| WindowsHostedError::Io {
        path: PathBuf::from("."),
        source,
    })?;
    let root = successful_text(
        "workspace discovery",
        command(
            &current,
            "git",
            ["rev-parse", "--show-toplevel"].map(OsString::from),
        )?,
    )?;
    Ok(PathBuf::from(root.trim()))
}

fn challenge() -> Result<String, WindowsHostedError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| WindowsHostedError::Random(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn unicode(kind: &'static str, value: &OsStr) -> Result<String, WindowsHostedError> {
    value
        .to_str()
        .map(str::to_owned)
        .ok_or(WindowsHostedError::NonUnicode(kind))
}

/// Starts a provider subprocess in its own process group, so a terminal
/// interrupt reaches only this client, which cancels at its typed
/// checkpoints. Prompts are disabled because a background group cannot read
/// the terminal.
fn provider_command(root: &Path, program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=5",
        )
        .env("GH_PROMPT_DISABLED", "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CapturedStdout {
    Protocol,
    Diagnostic,
}

#[derive(Clone, Copy)]
struct VisibleOperation<'a> {
    phase: &'a str,
    operation: &'static str,
    stdout: CapturedStdout,
    run_id: Option<u64>,
}

impl<'a> VisibleOperation<'a> {
    fn new(phase: &'a str, operation: &'static str, stdout: CapturedStdout) -> Self {
        Self {
            phase,
            operation,
            stdout,
            run_id: None,
        }
    }

    fn with_run(mut self, run_id: u64) -> Self {
        self.run_id = Some(run_id);
        self
    }
}

fn visible_command<I, T>(
    root: &Path,
    program: &str,
    arguments: I,
    visible: VisibleOperation<'_>,
    finish: impl FnOnce(Output) -> Result<T, WindowsHostedError>,
) -> Result<T, WindowsHostedError>
where
    I: IntoIterator<Item = OsString>,
{
    visible_output(
        visible,
        || command_named(root, visible.operation, visible.run_id, program, arguments),
        finish,
    )
}

fn visible_command_with_input<I, T>(
    root: &Path,
    program: &str,
    arguments: I,
    input: Vec<u8>,
    visible: VisibleOperation<'_>,
    finish: impl FnOnce(Output) -> Result<T, WindowsHostedError>,
) -> Result<T, WindowsHostedError>
where
    I: IntoIterator<Item = OsString>,
{
    visible_output(
        visible,
        || {
            command_with_input_named(
                root,
                visible.operation,
                visible.run_id,
                program,
                arguments,
                input,
            )
        },
        finish,
    )
}

fn visible_output<T>(
    visible: VisibleOperation<'_>,
    launch: impl FnOnce() -> Result<Output, WindowsHostedError>,
    finish: impl FnOnce(Output) -> Result<T, WindowsHostedError>,
) -> Result<T, WindowsHostedError> {
    let VisibleOperation {
        phase,
        operation,
        stdout,
        run_id,
    } = visible;
    let phase = phase.trim_end_matches(" · ");
    let subject = run_id.map_or_else(
        || phase.to_owned(),
        |run_id| format!("{phase} run {run_id}"),
    );
    eprintln!("{subject}: {operation} started");
    let output = match launch() {
        Ok(output) => output,
        Err(error) => {
            eprintln!("{subject}: {operation} failed: {error}");
            return Err(error);
        }
    };
    if let Err(error) = forward_captured_output(&output, stdout) {
        eprintln!("{subject}: {operation} failed: {error}");
        return Err(error);
    }
    match finish(output) {
        Ok(value) => {
            eprintln!("{subject}: {operation} completed");
            Ok(value)
        }
        Err(error) => {
            eprintln!("{subject}: {operation} failed: {error}");
            Err(error)
        }
    }
}

fn forward_captured_output(
    output: &Output,
    stdout: CapturedStdout,
) -> Result<(), WindowsHostedError> {
    let mut diagnostics = io::stderr().lock();
    forward_captured_output_to(&output.stdout, &output.stderr, stdout, &mut diagnostics)
}

fn forward_captured_output_to(
    stdout: &[u8],
    stderr: &[u8],
    capture: CapturedStdout,
    diagnostics: &mut impl Write,
) -> Result<(), WindowsHostedError> {
    let (stdout, stderr) = captured_diagnostics(stdout, stderr, capture);
    if let Some(stdout) = stdout {
        diagnostics
            .write_all(stdout)
            .map_err(WindowsHostedError::Output)?;
    }
    diagnostics
        .write_all(stderr)
        .map_err(WindowsHostedError::Output)
}

fn captured_diagnostics<'a>(
    stdout: &'a [u8],
    stderr: &'a [u8],
    capture: CapturedStdout,
) -> (Option<&'a [u8]>, &'a [u8]) {
    let stdout = (capture == CapturedStdout::Diagnostic).then_some(stdout);
    (stdout, stderr)
}

fn visible_transport_phase<T>(
    run: &HostedRun<'_>,
    operation: &'static str,
    action: impl FnOnce() -> Result<T, WindowsHostedError>,
) -> Result<T, WindowsHostedError> {
    let phase = run.run_title_prefix.trim_end_matches(" · ");
    eprintln!("{phase}: {operation} started");
    match action() {
        Ok(value) => {
            eprintln!("{phase}: {operation} completed");
            Ok(value)
        }
        Err(error) => {
            eprintln!("{phase}: {operation} failed: {error}");
            Err(error)
        }
    }
}

fn prepared_bundle_error(run_id: u64, error: PreparedBundleError) -> WindowsHostedError {
    match error {
        PreparedBundleError::Deadline {
            operation,
            command,
            seconds,
        } => WindowsHostedError::Deadline {
            operation,
            command,
            run_id: Some(run_id),
            seconds,
        },
        PreparedBundleError::Other(detail) => WindowsHostedError::ProviderResponse(detail),
    }
}

fn successful(operation: &'static str, output: Output) -> Result<Output, WindowsHostedError> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(WindowsHostedError::Command {
            operation,
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

fn successful_text(operation: &'static str, output: Output) -> Result<String, WindowsHostedError> {
    let output = successful(operation, output)?;
    String::from_utf8(output.stdout).map_err(|_| {
        WindowsHostedError::ProviderResponse(format!("{operation} returned non-UTF-8 output"))
    })
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, WindowsHostedError> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| WindowsHostedError::Clock(error.to_string()))?
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("windows-hosted-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).map_err(|source| WindowsHostedError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _removed = fs::remove_dir_all(&self.0);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema: u16,
    provider: String,
    repository: String,
    workflow: String,
    branch: String,
    image: ImagePin,
    toolchain: ToolchainPins,
}

impl Policy {
    fn admit(&self) -> Result<(), WindowsHostedError> {
        self.admit_route()?;
        if self.workflow != WORKFLOW_PATH {
            return Err(WindowsHostedError::PolicyIdentity);
        }
        Ok(())
    }

    fn admit_route(&self) -> Result<(), WindowsHostedError> {
        if self.schema != 1 || self.provider != GITHUB_PROVIDER || self.branch != "main" {
            return Err(WindowsHostedError::PolicyIdentity);
        }
        Ok(())
    }
}

/// Why no provider-authenticated execution result could be returned.
#[derive(Debug)]
pub enum WindowsHostedError {
    MissingProgram,
    NonUnicode(&'static str),
    Signal(io::Error),
    Policy(toml::de::Error),
    PolicyIdentity,
    Admission(super::AdmissionError),
    Encode(serde_json::Error),
    Decode(serde_json::Error),
    /// A finished run's attested result does not decode under this client's
    /// schema: the run is authentic but was built by a different workflow
    /// revision, so only a fresh dispatch can supply an admissible result.
    ResultSchema(serde_json::Error),
    /// A completed run's attested output omits, adds, or malforms a record
    /// this client requires: the producer is authentic but out of contract,
    /// so only a fresh dispatch of the current workflow can supply it.
    OutputContract(String),
    /// The exact declared subject has not reached the provider's attestation
    /// view yet. The completed run remains eligible for exact attachment.
    AttestationPending {
        path: PathBuf,
    },
    /// The provider exposes an attestation for the exact subject, but it fails
    /// this client's signature or workflow-identity policy.
    AttestationRefused {
        path: PathBuf,
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    Random(String),
    Clock(String),
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Launch {
        program: String,
        source: io::Error,
    },
    Command {
        operation: &'static str,
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    Deadline {
        operation: String,
        command: String,
        run_id: Option<u64>,
        seconds: u64,
    },
    ProviderResponse(String),
    PublicAttestationRequired {
        repository: String,
        visibility: String,
    },
    RunIdentity {
        dispatched: u64,
        signed: u64,
    },
    /// A dispatched run did not enter the provider's readable REST view.
    DispatchUnreadable {
        run_id: u64,
        challenge: String,
        observations: usize,
        reason: Box<WindowsHostedError>,
    },
    Cancelled {
        run_id: Option<u64>,
    },
    /// The client lost observation of a provider run it left untouched.
    Detached {
        run_id: u64,
        reason: Box<WindowsHostedError>,
    },
    /// A provider run concluded other than successfully. `jobs` is the
    /// provider's account of each job that did not succeed, or why that
    /// account could not be read.
    Concluded {
        run_id: u64,
        conclusion: String,
        jobs: Result<Vec<FailedJob>, Box<WindowsHostedError>>,
    },
    /// Observation of a run this client has no authority to cancel was
    /// interrupted.
    Interrupted,
    /// An owned run no longer shows the bindings it was dispatched with.
    OwnershipRefused(String),
    /// No provider run is adoptable for this stage's attachment.
    AttachRefused(String),
    /// A release stage cannot adopt, or returned other than, the staged
    /// Linux canvas.
    Canvas(String),
    Output(io::Error),
    RunOperationAndCleanup {
        operation: Box<WindowsHostedError>,
        cleanup: Box<WindowsHostedError>,
    },
    OperationAndCleanup {
        operation: Box<WindowsHostedError>,
        cleanup: Box<WindowsHostedError>,
    },
}

fn format_attestation_error(
    error: &WindowsHostedError,
    formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    match error {
        WindowsHostedError::AttestationPending { path } => write!(
            formatter,
            "build-provenance attestation for {} is not visible through the provider yet",
            path.display()
        ),
        WindowsHostedError::AttestationRefused {
            path,
            code,
            stdout,
            stderr,
        } => write!(
            formatter,
            "build-provenance attestation for {} was refused with exit {code:?}: stdout={stdout:?} stderr={stderr:?}",
            path.display()
        ),
        _ => unreachable!("only attestation errors are routed here"),
    }
}

fn format_cancellation(run_id: Option<u64>, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    match run_id {
        Some(run_id) => write!(formatter, "hosted provider run {run_id} was cancelled"),
        None => formatter.write_str("hosted execution was cancelled before provider dispatch"),
    }
}

fn display_deadline(
    formatter: &mut fmt::Formatter<'_>,
    operation: &str,
    command: &str,
    run_id: Option<u64>,
    seconds: u64,
) -> fmt::Result {
    match run_id {
        Some(run_id) => write!(
            formatter,
            "{operation} command {command:?} exceeded its {seconds} second deadline while observing provider run {run_id}; the run remains whole for --attach {run_id}"
        ),
        None => write!(
            formatter,
            "{operation} command {command:?} exceeded its {seconds} second deadline; provider state is unknown, so do not retry or redispatch without reconciling the exact provider state"
        ),
    }
}

fn display_static_error(
    error: &WindowsHostedError,
    formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    match error {
        WindowsHostedError::MissingProgram => {
            formatter.write_str("windows-hosted requires PROGRAM [ARG...] after --")
        }
        WindowsHostedError::PolicyIdentity => {
            formatter.write_str("hosted Windows policy names an unsupported provider or workflow")
        }
        WindowsHostedError::Interrupted => formatter.write_str("observation was interrupted"),
        _ => unreachable!("only static hosted errors use the static formatter"),
    }
}

impl fmt::Display for WindowsHostedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            error @ (Self::MissingProgram | Self::PolicyIdentity | Self::Interrupted) => {
                display_static_error(error, formatter)
            }
            Self::NonUnicode(kind) => write!(formatter, "hosted {kind} is not Unicode"),
            Self::Signal(source) => write!(
                formatter,
                "cannot install hosted cancellation handler: {source}"
            ),
            Self::Policy(source) => {
                write!(formatter, "hosted Windows policy does not decode: {source}")
            }
            Self::Admission(source) => source.fmt(formatter),
            Self::Encode(source) => write!(formatter, "hosted request does not encode: {source}"),
            Self::Decode(source) => write!(formatter, "hosted result does not decode: {source}"),
            Self::ResultSchema(source) => write!(
                formatter,
                "attested hosted result does not decode under this client's schema: {source}"
            ),
            Self::OutputContract(detail) => write!(
                formatter,
                "completed hosted workflow violated its output contract: {detail}"
            ),
            error @ (Self::AttestationPending { .. } | Self::AttestationRefused { .. }) => {
                format_attestation_error(error, formatter)
            }
            Self::Random(detail) => {
                write!(formatter, "fresh hosted challenge is unavailable: {detail}")
            }
            Self::Clock(detail) => write!(
                formatter,
                "hosted scratch identity is unavailable: {detail}"
            ),
            Self::Io { path, source } => write!(formatter, "{}: {source}", path.display()),
            Self::Launch { program, source } => {
                write!(formatter, "cannot launch {program}: {source}")
            }
            Self::Command {
                operation,
                code,
                stdout,
                stderr,
            } => write!(
                formatter,
                "{operation} failed with exit {code:?}: stdout={stdout:?} stderr={stderr:?}"
            ),
            Self::Deadline {
                operation,
                command,
                run_id,
                seconds,
            } => display_deadline(formatter, operation, command, *run_id, *seconds),
            Self::ProviderResponse(detail) => formatter.write_str(detail),
            Self::PublicAttestationRequired {
                repository,
                visibility,
            } => write!(
                formatter,
                "public hosted-attestation prerequisite is unsatisfied: repository {repository} has visibility {visibility:?}"
            ),
            Self::RunIdentity { dispatched, signed } => write!(
                formatter,
                "signed provider run {signed} does not match dispatched run {dispatched}"
            ),
            Self::DispatchUnreadable {
                run_id,
                challenge,
                observations,
                reason,
            } => write!(
                formatter,
                "dispatched hosted provider run {run_id} remained unreadable after {observations} bounded observations: {reason}; the run and archive transport for challenge {challenge} remain for --attach {run_id}"
            ),
            Self::Cancelled { run_id } => format_cancellation(*run_id, formatter),
            Self::Detached { run_id, reason } => write!(
                formatter,
                "lost observation of hosted provider run {run_id}: {reason}; the run, its artifacts, and its archive transport remain for --attach {run_id}"
            ),
            Self::Concluded {
                run_id,
                conclusion,
                jobs,
            } => display_concluded(formatter, *run_id, conclusion, jobs),
            Self::OwnershipRefused(detail) => {
                write!(formatter, "provider run cancellation refused: {detail}")
            }
            Self::AttachRefused(detail) => {
                write!(formatter, "hosted attachment refused: {detail}")
            }
            Self::Canvas(detail) => write!(formatter, "hosted release canvas refused: {detail}"),
            Self::Output(source) => write!(formatter, "hosted output failed: {source}"),
            Self::RunOperationAndCleanup { operation, cleanup } => write!(
                formatter,
                "hosted operation failed: {operation}; provider run cleanup also failed: {cleanup}"
            ),
            Self::OperationAndCleanup { operation, cleanup } => write!(
                formatter,
                "hosted operation failed: {operation}; source retirement also failed: {cleanup}"
            ),
        }
    }
}

impl Error for WindowsHostedError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Policy(source) => Some(source),
            Self::Admission(source) => Some(source),
            Self::Encode(source) | Self::Decode(source) | Self::ResultSchema(source) => {
                Some(source)
            }
            Self::Io { source, .. }
            | Self::Launch { source, .. }
            | Self::Output(source)
            | Self::Signal(source) => Some(source),
            Self::Detached { reason, .. }
            | Self::DispatchUnreadable { reason, .. }
            | Self::Concluded {
                jobs: Err(reason), ..
            } => Some(reason),
            Self::OperationAndCleanup { operation, .. }
            | Self::RunOperationAndCleanup { operation, .. } => Some(operation),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
