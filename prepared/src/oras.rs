//! Exact ORAS resolution and execution for the prepared-artifact contract.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use flate2::read::GzDecoder;
use tar::Archive;

use super::{PreparedArtifactError, Scratch, sha256_file};

const ORAS_VERSION: &str = "1.3.0";
const TRANSPORT_RUNTIME: Duration = Duration::from_secs(5 * 60);
const OUTPUT_DRAIN: Duration = Duration::from_secs(10);
const REAP: Duration = Duration::from_secs(10);
const GRACE: Duration = Duration::from_secs(5);
const TRANSPORT_OUTPUT_LIMIT: usize = 128 * 1024 * 1024;

/// Distinguishes concurrent provisions within one process.
static STAGING: AtomicU64 = AtomicU64::new(0);

const ORAS_ASSETS: &[OrasAsset] = &[
    OrasAsset {
        os: "macos",
        arch: "x86_64",
        asset: 290_827_354,
        archive_digest: "sha256:82c33f7da8430ea7fa7e7bdf7721be0a0d0481e5ccb2472ea438490d5e8641a9",
        binary_digest: "sha256:f905ecfec4fbaaee5759a174feb7984004e7d8d1f8007205dc55d60536caf93b",
        archive: OrasArchive::TarGz,
    },
    OrasAsset {
        os: "macos",
        arch: "aarch64",
        asset: 290_827_346,
        archive_digest: "sha256:e10c6552c02d5a7c7eaf7170d3b6f7f094b675a98a1e0edf4d4478a909447245",
        binary_digest: "sha256:48490b6af9ef6929487c34f816637ea9cb56b2b5e303b032c091425b576ffb8d",
        archive: OrasArchive::TarGz,
    },
    OrasAsset {
        os: "linux",
        arch: "x86_64",
        asset: 290_827_355,
        archive_digest: "sha256:6cdc692f929100feb08aa8de584d02f7bcc30ec7d88bc2adc2054d782db57c64",
        binary_digest: "sha256:040e140304b7dbdd9b40dacd798e2303cea44ad84eeb210750afdf15f1dcf8b4",
        archive: OrasArchive::TarGz,
    },
    OrasAsset {
        os: "linux",
        arch: "aarch64",
        asset: 290_827_345,
        archive_digest: "sha256:7649738b48fde10542bcc8b0e9b460ba83936c75fb5be01ee6d4443764a14352",
        binary_digest: "sha256:e2b67c4efb35f20a546aacc680e0f81f907d3cf4cf9f1b2040c34bb471c428f1",
        archive: OrasArchive::TarGz,
    },
    OrasAsset {
        os: "windows",
        arch: "x86_64",
        asset: 290_827_344,
        archive_digest: "sha256:b050e93aa0dc7a79a61fa8e4074dfa302c41d4af01b634fe393c5dd687536aee",
        binary_digest: "sha256:6ed8d5b18a88a2bea32f4a562bf4fb646931590de9152ed55b646a43ed970247",
        archive: OrasArchive::Zip,
    },
];

#[derive(Clone, Copy)]
struct OrasAsset {
    os: &'static str,
    arch: &'static str,
    asset: u64,
    archive_digest: &'static str,
    binary_digest: &'static str,
    archive: OrasArchive,
}

#[derive(Clone, Copy)]
enum OrasArchive {
    TarGz,
    Zip,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CapturedStdout {
    Protocol,
    Diagnostic,
}

pub(super) fn run_oras(arguments: &[OsString]) -> Result<(), PreparedArtifactError> {
    visible_oras(
        None,
        arguments,
        "ORAS command",
        CapturedStdout::Diagnostic,
        |output| admitted_oras_output(arguments, output).map(drop),
    )
}

pub(super) fn run_oras_in(
    directory: &Path,
    arguments: &[OsString],
) -> Result<(), PreparedArtifactError> {
    visible_oras(
        Some(directory),
        arguments,
        "ORAS command",
        CapturedStdout::Diagnostic,
        |output| admitted_oras_output(arguments, output).map(drop),
    )
}

pub(super) fn run_oras_stdout(arguments: &[OsString]) -> Result<Vec<u8>, PreparedArtifactError> {
    visible_oras(
        None,
        arguments,
        "ORAS protocol query",
        CapturedStdout::Protocol,
        |output| {
            let output = admitted_oras_output(arguments, output)?;
            Ok(output.stdout)
        },
    )
}

fn visible_oras<T>(
    directory: Option<&Path>,
    arguments: &[OsString],
    operation: &'static str,
    stdout: CapturedStdout,
    finish: impl FnOnce(Output) -> Result<T, PreparedArtifactError>,
) -> Result<T, PreparedArtifactError> {
    visible_transport(
        operation,
        stdout,
        || {
            let command = exact_oras_command()?;
            bounded_output(
                operation,
                command.get_program().to_owned(),
                arguments,
                directory,
                true,
            )
        },
        finish,
    )
}

fn visible_transport<T>(
    operation: &'static str,
    stdout: CapturedStdout,
    launch: impl FnOnce() -> Result<Output, PreparedArtifactError>,
    finish: impl FnOnce(Output) -> Result<T, PreparedArtifactError>,
) -> Result<T, PreparedArtifactError> {
    eprintln!("Prepared artifact transport: {operation} started");
    let output = match launch() {
        Ok(output) => output,
        Err(error) => {
            eprintln!("Prepared artifact transport: {operation} failed: {error}");
            return Err(error);
        }
    };
    if let Err(error) = forward_captured_output(&output, stdout) {
        eprintln!("Prepared artifact transport: {operation} failed: {error}");
        return Err(error);
    }
    match finish(output) {
        Ok(value) => {
            eprintln!("Prepared artifact transport: {operation} completed");
            Ok(value)
        }
        Err(error) => {
            eprintln!("Prepared artifact transport: {operation} failed: {error}");
            Err(error)
        }
    }
}

fn forward_captured_output(
    output: &Output,
    stdout: CapturedStdout,
) -> Result<(), PreparedArtifactError> {
    let mut diagnostics = io::stderr().lock();
    forward_captured_output_to(&output.stdout, &output.stderr, stdout, &mut diagnostics)
}

fn forward_captured_output_to(
    stdout: &[u8],
    stderr: &[u8],
    capture: CapturedStdout,
    diagnostics: &mut impl Write,
) -> Result<(), PreparedArtifactError> {
    let (stdout, stderr) = captured_diagnostics(stdout, stderr, capture);
    if let Some(stdout) = stdout {
        diagnostics
            .write_all(stdout)
            .map_err(PreparedArtifactError::Output)?;
    }
    diagnostics
        .write_all(stderr)
        .map_err(PreparedArtifactError::Output)
}

fn captured_diagnostics<'a>(
    stdout: &'a [u8],
    stderr: &'a [u8],
    capture: CapturedStdout,
) -> (Option<&'a [u8]>, &'a [u8]) {
    let stdout = (capture == CapturedStdout::Diagnostic).then_some(stdout);
    (stdout, stderr)
}

fn admitted_oras_output(
    arguments: &[OsString],
    output: Output,
) -> Result<Output, PreparedArtifactError> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(classify_oras(arguments, output))
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "this registry process-launch boundary preserves the invoking tool environment"
)]
fn transport_environment() -> BTreeMap<OsString, OsString> {
    std::env::vars_os().collect()
}

fn bounded_output(
    operation: &str,
    program: OsString,
    arguments: &[OsString],
    directory: Option<&Path>,
    remove_oras_cache: bool,
) -> Result<Output, PreparedArtifactError> {
    let command = std::iter::once(program.clone())
        .chain(arguments.iter().cloned())
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let mut environment = transport_environment();
    environment.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    environment.insert("GH_PROMPT_DISABLED".into(), "1".into());
    if remove_oras_cache {
        environment.remove(std::ffi::OsStr::new("ORAS_CACHE"));
    }
    let configure = |detail: &dyn std::fmt::Display| {
        PreparedArtifactError::Provision(format!(
            "cannot configure {operation} command {command:?}: {detail}"
        ))
    };
    let cwd = match directory {
        Some(directory) => directory.to_path_buf(),
        None => std::env::current_dir().map_err(|source| PreparedArtifactError::Io {
            path: PathBuf::from("."),
            source,
        })?,
    };
    let spec = sill::Spec {
        argv: sill::Argv::new(program, arguments.iter().cloned())
            .map_err(|error| configure(&error))?,
        cwd,
        environment: sill::Environment::new(environment).map_err(|error| configure(&error))?,
        group: sill::ProcessGroup::New,
        deadlines: sill::Deadlines::new(TRANSPORT_RUNTIME, OUTPUT_DRAIN, REAP)
            .map_err(|error| configure(&error))?,
        wait: sill::WaitPolicy::new(
            operation,
            sill::Cancellation::Never,
            sill::RestartDisposition::Never,
        )
        .map_err(|error| configure(&error))?,
        output: sill::Output::new(
            sill::StdinPolicy::Null,
            sill::StreamPolicy::CaptureBounded {
                limit: TRANSPORT_OUTPUT_LIMIT,
            },
            sill::StreamPolicy::CaptureBounded {
                limit: TRANSPORT_OUTPUT_LIMIT,
            },
        ),
        redaction: sill::Redaction::None,
        grace: GRACE,
    };
    let running = sill::spawn(spec).map_err(PreparedArtifactError::Launch)?;
    let outcome = running.wait().map_err(|error| {
        PreparedArtifactError::Provision(format!(
            "cannot wait for {operation} command {command:?}: {error}"
        ))
    })?;
    let truncated = outcome
        .stdout()
        .is_some_and(sill::CapturedOutput::truncated)
        || outcome
            .stderr()
            .is_some_and(sill::CapturedOutput::truncated);
    let status = outcome.completion().status();
    let stdout = outcome
        .stdout()
        .map(|output| output.bytes().to_vec())
        .unwrap_or_default();
    let stderr = outcome
        .stderr()
        .map(|output| output.bytes().to_vec())
        .unwrap_or_default();
    if truncated || !matches!(outcome.completion(), sill::Completion::Exited(_)) {
        forward_failure_output(&stdout, &stderr)?;
    }
    if truncated {
        return Err(PreparedArtifactError::Provision(format!(
            "{operation} command {command:?} exceeded its {TRANSPORT_OUTPUT_LIMIT} byte output bound"
        )));
    }
    match outcome.completion() {
        sill::Completion::Exited(_) => Ok(Output {
            status,
            stdout,
            stderr,
        }),
        sill::Completion::TimedOut(_) => Err(PreparedArtifactError::Deadline {
            operation: operation.to_owned(),
            command,
            seconds: TRANSPORT_RUNTIME.as_secs(),
        }),
        sill::Completion::Cancelled(_) => Err(PreparedArtifactError::Provision(format!(
            "{operation} command {command:?} was cancelled unexpectedly"
        ))),
    }
}

fn forward_failure_output(stdout: &[u8], stderr: &[u8]) -> Result<(), PreparedArtifactError> {
    let mut diagnostics = io::stderr().lock();
    forward_failure_output_to(stdout, stderr, &mut diagnostics)
}

fn forward_failure_output_to(
    stdout: &[u8],
    stderr: &[u8],
    diagnostics: &mut impl Write,
) -> Result<(), PreparedArtifactError> {
    diagnostics
        .write_all(stdout)
        .map_err(PreparedArtifactError::Output)?;
    diagnostics
        .write_all(stderr)
        .map_err(PreparedArtifactError::Output)
}

/// Build a command for the exact repository-pinned ORAS executable.
///
/// The immutable host asset is fetched through the already-required GitHub CLI
/// and cached beside the coordinator executable.
///
/// # Errors
///
/// Refuses unsupported hosts, altered binaries, download failures, and
/// filesystem failures.
pub fn exact_oras_command() -> Result<Command, PreparedArtifactError> {
    let asset = current_oras_asset()?;
    let path = oras_cache_path(asset)?;
    let path = if path.is_file() {
        admit_oras_binary(path, asset)?
    } else {
        provision_oras(&path, asset)?;
        admit_oras_binary(path, asset)?
    };
    let mut command = Command::new(path);
    command.env_remove("ORAS_CACHE");
    Ok(command)
}

fn current_oras_asset() -> Result<&'static OrasAsset, PreparedArtifactError> {
    ORAS_ASSETS
        .iter()
        .find(|asset| asset.os == std::env::consts::OS && asset.arch == std::env::consts::ARCH)
        .ok_or_else(|| {
            PreparedArtifactError::Invalid(format!(
                "ORAS {ORAS_VERSION} has no admitted asset for {} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        })
}

fn oras_cache_path(asset: &OrasAsset) -> Result<PathBuf, PreparedArtifactError> {
    let executable = std::env::current_exe().map_err(|error| {
        PreparedArtifactError::Provision(format!(
            "could not locate the coordinator executable for ORAS provisioning: {error}"
        ))
    })?;
    let root = executable.parent().ok_or_else(|| {
        PreparedArtifactError::Invalid(
            "coordinator executable has no parent for ORAS provisioning".to_owned(),
        )
    })?;
    Ok(root
        .join("prepared-tools")
        .join(format!("oras-{ORAS_VERSION}-{}-{}", asset.os, asset.arch))
        .join(if cfg!(windows) { "oras.exe" } else { "oras" }))
}

fn admit_oras_binary(path: PathBuf, asset: &OrasAsset) -> Result<PathBuf, PreparedArtifactError> {
    let observed = sha256_file(&path)?;
    if observed != asset.binary_digest {
        return Err(PreparedArtifactError::Invalid(format!(
            "ORAS binary {} differs from the admitted {} {} asset: expected {}, observed {observed}",
            path.display(),
            asset.os,
            asset.arch,
            asset.binary_digest
        )));
    }
    Ok(path)
}

fn provision_oras(path: &Path, asset: &OrasAsset) -> Result<(), PreparedArtifactError> {
    let scratch = Scratch::new()?;
    let archive = scratch.path.join("oras-archive");
    download_oras_asset(&archive, asset)?;
    let observed = sha256_file(&archive)?;
    if observed != asset.archive_digest {
        return Err(PreparedArtifactError::Invalid(format!(
            "downloaded ORAS archive differs from the admitted {} {} asset: expected {}, observed {observed}",
            asset.os, asset.arch, asset.archive_digest
        )));
    }
    let extracted = scratch
        .path
        .join(if cfg!(windows) { "oras.exe" } else { "oras" });
    extract_oras(&archive, &extracted, asset.archive)?;
    admit_oras_binary(extracted.clone(), asset)?;
    install_oras(&extracted, path, asset)
}

fn download_oras_asset(path: &Path, asset: &OrasAsset) -> Result<(), PreparedArtifactError> {
    let endpoint = format!("repos/oras-project/oras/releases/assets/{}", asset.asset);
    let arguments = [
        OsString::from("api"),
        OsString::from("-H"),
        OsString::from("Accept: application/octet-stream"),
        OsString::from(endpoint),
    ];
    visible_transport(
        "ORAS provision download",
        CapturedStdout::Protocol,
        || {
            bounded_output(
                "ORAS provision download",
                OsString::from("gh"),
                &arguments,
                None,
                false,
            )
        },
        |result| {
            if !result.status.success() {
                return Err(PreparedArtifactError::Provision(format!(
                    "gh refused ORAS {ORAS_VERSION} asset {} with {}: {}",
                    asset.asset,
                    result.status,
                    String::from_utf8_lossy(&result.stderr).trim()
                )));
            }
            fs::write(path, &result.stdout).map_err(|source| PreparedArtifactError::Io {
                path: path.to_path_buf(),
                source,
            })
        },
    )
}

fn extract_oras(
    archive: &Path,
    destination: &Path,
    format: OrasArchive,
) -> Result<(), PreparedArtifactError> {
    match format {
        OrasArchive::TarGz => extract_oras_tar(archive, destination),
        #[cfg(windows)]
        OrasArchive::Zip => extract_oras_zip(archive, destination),
        #[cfg(not(windows))]
        OrasArchive::Zip => Err(PreparedArtifactError::Invalid(
            "the zipped ORAS asset unpacks only on Windows hosts".to_owned(),
        )),
    }
}

fn extract_oras_tar(archive: &Path, destination: &Path) -> Result<(), PreparedArtifactError> {
    let file = File::open(archive).map_err(|source| PreparedArtifactError::Io {
        path: archive.to_path_buf(),
        source,
    })?;
    let mut tar = Archive::new(GzDecoder::new(file));
    let entries = tar.entries().map_err(|source| PreparedArtifactError::Io {
        path: archive.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let mut entry = entry.map_err(|source| PreparedArtifactError::Io {
            path: archive.to_path_buf(),
            source,
        })?;
        if entry.path().is_ok_and(|path| path == Path::new("oras")) {
            entry
                .unpack(destination)
                .map_err(|source| PreparedArtifactError::Io {
                    path: destination.to_path_buf(),
                    source,
                })?;
            return Ok(());
        }
    }
    Err(PreparedArtifactError::Invalid(
        "admitted ORAS archive has no executable".to_owned(),
    ))
}

// Only the Windows ORAS asset is a zip. Keeping the inflating `zip` features
// off every other host leaves the release tool resolving `zip` and `flate2`
// exactly as the product binary does, so both share their compiled units.
#[cfg(windows)]
fn extract_oras_zip(archive: &Path, destination: &Path) -> Result<(), PreparedArtifactError> {
    let file = File::open(archive).map_err(|source| PreparedArtifactError::Io {
        path: archive.to_path_buf(),
        source,
    })?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| PreparedArtifactError::Invalid(format!("ORAS zip is invalid: {error}")))?;
    let mut binary = archive.by_name("oras.exe").map_err(|error| {
        PreparedArtifactError::Invalid(format!("ORAS zip has no executable: {error}"))
    })?;
    let mut output = File::create(destination).map_err(|source| PreparedArtifactError::Io {
        path: destination.to_path_buf(),
        source,
    })?;
    std::io::copy(&mut binary, &mut output).map_err(|source| PreparedArtifactError::Io {
        path: destination.to_path_buf(),
        source,
    })?;
    Ok(())
}

fn install_oras(
    source: &Path,
    destination: &Path,
    asset: &OrasAsset,
) -> Result<(), PreparedArtifactError> {
    let parent = destination.parent().ok_or_else(|| {
        PreparedArtifactError::Invalid("ORAS cache path has no parent".to_owned())
    })?;
    fs::create_dir_all(parent).map_err(|source| PreparedArtifactError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    let staged = parent.join(format!(
        ".oras-{}-{}",
        std::process::id(),
        STAGING.fetch_add(1, Ordering::Relaxed)
    ));
    fs::copy(source, &staged).map_err(|source| PreparedArtifactError::Io {
        path: staged.clone(),
        source,
    })?;
    make_executable(&staged)?;
    match fs::rename(&staged, destination) {
        Ok(()) => Ok(()),
        Err(_) if destination.is_file() => {
            let _ = fs::remove_file(&staged);
            admit_oras_binary(destination.to_path_buf(), asset).map(|_| ())
        }
        Err(source) => Err(PreparedArtifactError::Io {
            path: destination.to_path_buf(),
            source,
        }),
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), PreparedArtifactError> {
    use std::os::unix::fs::PermissionsExt as _;

    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|source| {
        PreparedArtifactError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), PreparedArtifactError> {
    Ok(())
}

pub(super) fn admit_oras_version() -> Result<(), PreparedArtifactError> {
    let arguments = [OsString::from("version")];
    visible_oras(
        None,
        &arguments,
        "ORAS version admission",
        CapturedStdout::Protocol,
        |output| {
            let output = admitted_oras_output(&arguments, output)?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let admitted = stdout.lines().any(|line| {
                line.trim() == ORAS_VERSION
                    || line
                        .trim()
                        .strip_prefix("Version:")
                        .is_some_and(|version| version.trim() == ORAS_VERSION)
            });
            if !admitted {
                return Err(PreparedArtifactError::Invalid(format!(
                    "oras must be exactly {ORAS_VERSION}, observed {}",
                    stdout.trim()
                )));
            }
            Ok(())
        },
    )
}

fn classify_oras(arguments: &[OsString], output: Output) -> PreparedArtifactError {
    let command = format!(
        "oras {}",
        arguments
            .iter()
            .map(|value| value.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if stderr.to_ascii_lowercase().contains("not found") {
        PreparedArtifactError::OrasMissing(command)
    } else {
        PreparedArtifactError::Oras {
            command,
            status: output.status.code(),
            stderr,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_altered_oras_binary_is_refused_before_execution() {
        let scratch = Scratch::new().unwrap();
        let binary = scratch.path.join("oras");
        fs::write(&binary, b"not the admitted executable").unwrap();
        let error = admit_oras_binary(binary, current_oras_asset().unwrap()).unwrap_err();
        assert!(error.to_string().contains("differs from the admitted"));
    }

    #[test]
    fn transport_diagnostics_never_enter_protocol_stdout() {
        let stdout = b"{\"digest\":\"sha256:00\"}";
        let stderr = b"registry warning\n";
        let mut diagnostics = Vec::new();

        assert_eq!(
            captured_diagnostics(stdout, stderr, CapturedStdout::Protocol).0,
            None
        );
        forward_captured_output_to(stdout, stderr, CapturedStdout::Protocol, &mut diagnostics)
            .unwrap();
        assert_eq!(diagnostics, stderr);

        diagnostics.clear();
        forward_captured_output_to(stdout, stderr, CapturedStdout::Diagnostic, &mut diagnostics)
            .unwrap();
        assert_eq!(diagnostics, [stdout.as_slice(), stderr.as_slice()].concat());
    }

    #[test]
    fn failed_transport_diagnostics_use_one_diagnostic_writer() {
        let stdout = b"partial registry response";
        let stderr = b"registry diagnostic";
        let mut diagnostics = Vec::new();
        forward_failure_output_to(stdout, stderr, &mut diagnostics).unwrap();
        assert_eq!(diagnostics, [stdout.as_slice(), stderr.as_slice()].concat());
    }
}
