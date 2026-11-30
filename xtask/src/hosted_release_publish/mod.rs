use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::SystemTime;
use windows_execution::hosted::client::{
    Attach, ReleaseInputs, require_public_attestation_repository,
};

use crate::windows_hosted::{
    CrossHost, hosted_release_inputs, hosted_release_inputs_dispatch,
    hosted_release_stage_with_inputs_into, landed_commit,
};

mod package;
mod plan;
mod proof_stage;
mod provider;
mod session;
mod timeline;

use plan::PublicationPlan;
use session::{PublicationSession, Publications};
use timeline::{Phase, Timeline};

/// What one `prepare-hosted-release` invocation asks of the pinned request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PrepareRequest {
    /// Pin landed `main` as a new request using locally curated Markdown.
    New { notes: PathBuf },
    /// Pin the source named by a complete notes record already admitted
    /// against canonical history.
    NewAdmitted { notes: PathBuf },
    /// Continue the pending request using locally curated Markdown.
    Resume { commit: String, notes: PathBuf },
    /// Continue the pending request using a complete notes record already
    /// admitted against canonical history.
    ResumeAdmitted { commit: String, notes: PathBuf },
    /// Drop the pending request pinned to exactly this commit before any
    /// release mutation.
    Abandon(String),
}

impl PrepareRequest {
    fn notes(&self) -> Option<&Path> {
        match self {
            Self::New { notes }
            | Self::NewAdmitted { notes }
            | Self::Resume { notes, .. }
            | Self::ResumeAdmitted { notes, .. } => Some(notes),
            Self::Abandon(_) => None,
        }
    }

    const fn notes_are_admitted(&self) -> bool {
        matches!(self, Self::NewAdmitted { .. } | Self::ResumeAdmitted { .. })
    }
}

/// Create or resume all hosted native stages, prove them, and persist their
/// exact executables and shared sealed evidence without mutating a tag or
/// GitHub Release.
///
/// A new Markdown request reads `main` once; a source-bound admitted notes
/// record pins the repository commit it already names. Exact-source admitted
/// requests resume retained authority. A different admitted source replaces
/// retained authority only while the earlier preparation remains unpublished.
/// The local checkout never selects the release.
pub fn prepare_hosted_release(
    request: &PrepareRequest,
    host: &CrossHost,
    output: &mut impl Write,
    error_output: &mut impl Write,
) -> Result<(), PublishError> {
    let worktree = current_worktree()?;
    let publications = Publications::lock(&worktree)?;
    if let PrepareRequest::Abandon(commit) = request {
        publications.abandon(commit)?;
        return writeln!(
            output,
            "abandoned the pending release preparation for {commit}"
        )
        .map_err(PublishError::Output);
    }
    let mut timeline = Timeline::begin();
    let candidate_path = request
        .notes()
        .expect("only an abandon request carries no release notes");
    let candidate = fs::read_to_string(candidate_path).map_err(|source| PublishError::Io {
        path: candidate_path.to_path_buf(),
        source,
    })?;
    let admitted_notes = request
        .notes_are_admitted()
        .then(|| decode_admitted_notes(&candidate, None))
        .transpose()?;
    let retained = admitted_notes.as_ref().map_or_else(
        || publications.admit(request),
        |notes| publications.admit_admitted(request, &notes.release_commit),
    )?;
    let source_commit = match recorded_source_commit(retained, admitted_notes.as_ref()) {
        Some(commit) => commit,
        None => landed_commit()?,
    };
    let session = publications.begin(&source_commit)?;
    if session.publication_may_have_started()? {
        return Err(PublishError::Refused(format!(
            "release {source_commit} already crossed its explicit publication boundary"
        )));
    }
    let input_commit = source_commit.clone();
    let (notes, inputs) = std::thread::scope(|scope| {
        let notes = scope.spawn(|| {
            timed(|| {
                admit_notes(
                    &worktree,
                    &candidate,
                    &source_commit,
                    &session,
                    admitted_notes,
                )
            })
        });
        let inputs = scope.spawn(|| timed(|| admit_inputs(&session, input_commit, host)));
        (
            notes.join().expect("release notes admission panicked"),
            inputs.join().expect("release input staging panicked"),
        )
    });
    timeline.record(Phase::Notes, notes.started, notes.finished, None);
    timeline.record(
        Phase::Inputs,
        inputs.started,
        inputs.finished,
        inputs
            .result
            .as_ref()
            .ok()
            .map(|inputs| inputs.manifest().run_id),
    );
    let notes = notes.result?;
    let inputs = Arc::new(inputs.result?);
    let stage_root = session.stage_root();
    let spans = hosted_release_stage_with_inputs_into(
        inputs.manifest().run_id,
        &inputs,
        host,
        &stage_root,
        output,
        error_output,
    )?;
    for span in spans {
        timeline.record_target(span);
    }
    timeline.measure(Phase::Proofs, || {
        proof_stage::materialize(&stage_root, &inputs, output)
    })?;
    let plan = timeline.measure(Phase::Plan, || {
        let plan = PublicationPlan::capture(&stage_root, session.root(), &inputs, &notes)?;
        plan.persist(session.root())?;
        Ok(plan)
    })?;
    timeline.persist(session.root(), output)?;
    session.mark_unpublished()?;
    report_prepared(output, &session, &plan)
}

/// Publish one fully prepared release restored from a named preparation
/// artifact. This boundary only re-admits retained notes, plan, and assets; it
/// never invokes a builder or regenerates release history.
///
/// Every provider call uses the ambient job token. GitHub refuses that token a
/// tag reference whose commit carries workflow files that differ from the
/// default branch, so such a source must be prepared again at the head.
pub fn publish_prepared_release(
    source_commit: &str,
    admitted_notes: &Path,
    output: &mut impl Write,
) -> Result<(), PublishError> {
    let candidate = fs::read_to_string(admitted_notes).map_err(|source| PublishError::Io {
        path: admitted_notes.to_path_buf(),
        source,
    })?;
    let notes = decode_admitted_notes(&candidate, None)?;
    admit_notes_source(&notes, source_commit)?;
    let worktree = current_worktree()?;
    let publications = Publications::lock(&worktree)?;
    let session = publications.prepared(source_commit)?;
    let plan = PublicationPlan::load(session.root())?;
    if plan.source_commit != source_commit
        || plan.notes != notes.document
        || plan.version.to_string() != notes.release_version
    {
        return Err(PublishError::Refused(
            "prepared publication moved from its admitted source or notes".into(),
        ));
    }
    if provider::publication_complete(&worktree, session.root(), &plan)? {
        return Err(PublishError::Refused(format!(
            "prepared release {} was already consumed",
            plan.tag
        )));
    }
    admit_publishable_source(&worktree, source_commit)?;
    session.withdraw_unpublished()?;
    provider::publish_and_verify(&worktree, session.root(), &plan)?;
    publications.finish()?;
    writeln!(
        output,
        "published and freshly verified prepared {} at {}",
        plan.tag, plan.source_commit
    )
    .map_err(PublishError::Output)
}

fn admit_publishable_source(worktree: &Path, source_commit: &str) -> Result<(), PublishError> {
    let repository = require_public_attestation_repository()?;
    let main = landed_commit()?;
    let comparison = format!("repos/{repository}/compare/{source_commit}...{main}");
    let relation = Command::new("gh")
        .current_dir(worktree)
        .args(["api", &comparison, "--jq", ".status"])
        .output()
        .map_err(|source| PublishError::Launch {
            program: "gh".to_owned(),
            source,
        })?;
    if !relation.status.success() {
        return Err(PublishError::Command {
            program: "gh api".to_owned(),
            detail: String::from_utf8_lossy(&relation.stderr).trim().to_owned(),
        });
    }
    let relation = String::from_utf8(relation.stdout)
        .map_err(|_| PublishError::Refused("GitHub returned non-UTF-8 source ancestry".into()))?;
    if !matches!(relation.trim(), "ahead" | "identical") {
        return Err(PublishError::Refused(format!(
            "prepared source {source_commit} is not an ancestor of current main {main}"
        )));
    }
    Ok(())
}

struct Timed<T> {
    started: SystemTime,
    finished: SystemTime,
    result: Result<T, PublishError>,
}

fn timed<T>(operation: impl FnOnce() -> Result<T, PublishError>) -> Timed<T> {
    let started = SystemTime::now();
    let result = operation();
    Timed {
        started,
        finished: SystemTime::now(),
        result,
    }
}

fn recorded_source_commit(
    pinned: Option<String>,
    admitted_notes: Option<&wire::ReleaseNotes>,
) -> Option<String> {
    pinned.or_else(|| admitted_notes.map(|notes| notes.release_commit.clone()))
}

fn admit_notes(
    worktree: &Path,
    candidate: &str,
    source_commit: &str,
    session: &PublicationSession,
    admitted: Option<wire::ReleaseNotes>,
) -> Result<wire::ReleaseNotes, PublishError> {
    let notes = if let Some(notes) = admitted {
        admit_notes_source(&notes, source_commit)?;
        notes
    } else {
        let canonical = spice::release_history::draft(worktree, Some(source_commit), None)
            .map_err(|error| PublishError::Refused(error.to_string()))?;
        dist::curated_release_notes(candidate, &canonical)
            .map_err(|error| PublishError::Refused(error.to_string()))?
    };
    PublicationPlan::admit_existing_notes(session.root(), source_commit, &notes)?;
    Ok(notes)
}

/// Admit one complete journal-derived notes record before any hosted release
/// setup or provider dispatch.
pub fn admit_hosted_release_notes(
    path: &Path,
    source_commit: &str,
    identity: &str,
) -> Result<wire::ReleaseNotes, PublishError> {
    let candidate = fs::read_to_string(path).map_err(|source| PublishError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let notes = decode_admitted_notes(&candidate, Some(identity))?;
    admit_notes_source(&notes, source_commit)?;
    Ok(notes)
}

fn decode_admitted_notes(
    candidate: &str,
    expected_identity: Option<&str>,
) -> Result<wire::ReleaseNotes, PublishError> {
    let notes: wire::ReleaseNotes =
        serde_json::from_str(candidate).map_err(PublishError::Decode)?;
    dist::admit_curated_release_notes(&notes)
        .map_err(|error| PublishError::Refused(error.to_string()))?;
    if expected_identity.is_some_and(|identity| identity != notes.identity.to_string()) {
        return Err(PublishError::Refused(
            "dispatched release-note identity does not match the admitted document".to_owned(),
        ));
    }
    Ok(notes)
}

fn admit_notes_source(notes: &wire::ReleaseNotes, source_commit: &str) -> Result<(), PublishError> {
    if notes.release_commit != source_commit {
        return Err(PublishError::Refused(format!(
            "release notes name {}, not the requested {source_commit}",
            notes.release_commit
        )));
    }
    Ok(())
}

/// Attach to the session's recorded provider preflight or dispatch it and
/// admit that it names the pinned commit.
fn admit_inputs(
    session: &PublicationSession,
    source_commit: String,
    host: &CrossHost,
) -> Result<ReleaseInputs, PublishError> {
    let inputs = match session.inputs_run()? {
        Some(run) => hosted_release_inputs(Attach::Run(run))?,
        None => hosted_release_inputs_dispatch(source_commit, host)?,
    };
    if inputs.manifest().source_commit != session.source_commit() {
        return Err(PublishError::Refused(format!(
            "provider preflight {} names {}, not the requested {}",
            inputs.manifest().run_id,
            inputs.manifest().source_commit,
            session.source_commit()
        )));
    }
    session.record_inputs(inputs.manifest())?;
    Ok(inputs)
}

fn report_prepared(
    output: &mut impl Write,
    session: &PublicationSession,
    plan: &PublicationPlan,
) -> Result<(), PublishError> {
    let commit = &plan.source_commit;
    let mut report = format!(
        "prepared {} at {commit} without publishing; assets in {}\n",
        plan.tag,
        session.root().join("assets").display()
    );
    for asset in &plan.assets {
        report.push_str(&format!(
            "  {}  {}  {} bytes\n",
            asset.sha256, asset.name, asset.bytes
        ));
    }
    report.push_str(
        "publish only through the manual Release / Orchestration / Publish workflow naming this preparation",
    );
    writeln!(output, "{report}").map_err(PublishError::Output)
}

fn current_worktree() -> Result<PathBuf, PublishError> {
    let current = std::env::current_dir().map_err(|source| PublishError::Io {
        path: PathBuf::from("."),
        source,
    })?;
    let repository = spice::repository::Repository::discover(&current)
        .map_err(|error| PublishError::Refused(error.to_string()))?;
    Ok(repository.worktree_root().to_path_buf())
}

#[derive(Debug)]
pub enum PublishError {
    Hosted(crate::HostedReleaseError),
    HostedClient(crate::WindowsHostedError),
    Package(proof::PackageError),
    Archive(zip::result::ZipError),
    Refused(String),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Atomic {
        path: PathBuf,
        source: atomic::Error,
    },
    Encode(serde_json::Error),
    Decode(serde_json::Error),
    Launch {
        program: String,
        source: std::io::Error,
    },
    Command {
        program: String,
        detail: String,
    },
    Output(std::io::Error),
}

impl fmt::Display for PublishError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hosted(error) => error.fmt(formatter),
            Self::HostedClient(error) => error.fmt(formatter),
            Self::Package(error) => error.fmt(formatter),
            Self::Archive(error) => error.fmt(formatter),
            Self::Refused(detail) => detail.fmt(formatter),
            Self::Io { path, source } => write!(formatter, "{}: {source}", path.display()),
            Self::Atomic { path, source } => write!(formatter, "{}: {source}", path.display()),
            Self::Encode(error) | Self::Decode(error) => error.fmt(formatter),
            Self::Launch { program, source } => {
                write!(formatter, "cannot launch {program}: {source}")
            }
            Self::Command { program, detail } => write!(formatter, "{program} failed: {detail}"),
            Self::Output(error) => error.fmt(formatter),
        }
    }
}

impl Error for PublishError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Hosted(error) => Some(error),
            Self::HostedClient(error) => Some(error),
            Self::Package(error) => Some(error),
            Self::Archive(error) => Some(error),
            Self::Io { source, .. } | Self::Launch { source, .. } | Self::Output(source) => {
                Some(source)
            }
            Self::Atomic { source, .. } => Some(source),
            Self::Encode(error) | Self::Decode(error) => Some(error),
            Self::Refused(_) | Self::Command { .. } => None,
        }
    }
}

impl From<crate::HostedReleaseError> for PublishError {
    fn from(error: crate::HostedReleaseError) -> Self {
        Self::Hosted(error)
    }
}

impl From<crate::WindowsHostedError> for PublishError {
    fn from(error: crate::WindowsHostedError) -> Self {
        Self::HostedClient(error)
    }
}

impl From<proof::PackageError> for PublishError {
    fn from(error: proof::PackageError) -> Self {
        Self::Package(error)
    }
}

impl From<zip::result::ZipError> for PublishError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Archive(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admitted_notes_are_bound_to_the_requested_source_commit() {
        let document =
            "## Highlights\n\n- Exact notes.\n\n<details>\n</details>\n\n## Package Notes\n";
        let notes = wire::ReleaseNotes {
            version: wire::manifest::RELEASE_NOTES_VERSION,
            identity: wire::Digest::compute(wire::Domain::DistReleaseNotes, document.as_bytes()),
            release_version: "0.0.0".to_owned(),
            release_commit: "a".repeat(40),
            previous_tag: None,
            bounded_recent_window: true,
            baseline: None,
            entries: Vec::new(),
            document: document.to_owned(),
        };
        let encoded = serde_json::to_string(&notes).expect("record encodes");

        let decoded = decode_admitted_notes(&encoded, None).expect("admitted record decodes");
        assert_eq!(
            recorded_source_commit(None, Some(&decoded)),
            Some("a".repeat(40)),
            "a new admitted record carries its source pin"
        );

        let error =
            admit_notes_source(&decoded, &"b".repeat(40)).expect_err("another commit refuses");
        assert!(error.to_string().contains("not the requested"));

        let error = decode_admitted_notes(&encoded, Some(&"c".repeat(64)))
            .expect_err("another identity refuses");
        assert!(error.to_string().contains("identity"));
    }
}
