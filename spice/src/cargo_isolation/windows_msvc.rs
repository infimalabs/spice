//! Pinned Windows MSVC C toolchain materialization and target-scoped admission.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sill::{Environment, authority};

use super::IsolationError;

const DECLARATION: &str = "dist/windows/msvc.toml";
/// The Visual Studio channel manifest `DECLARATION` pins by digest. Every xwin
/// run reads it instead of Microsoft's mutable live channel, which a Visual
/// Studio servicing update rewrites.
const CHANNEL_MANIFEST: &str = "dist/windows/msvc-channel.json";
const ACCEPTANCE: &str = "dist/windows/msvc.local.toml";
const HOSTED_XWIN: &str = "dist/windows/xwin-hosted.toml";
/// The `ARCH-OS` platform whose xwin, LLVM, and host closure `DECLARATION`
/// pins; every other host's xwin comes from `HOSTED_XWIN`.
const RELEASE_HOST: &str = "aarch64-macos";
const STORE: &str = "spice/windows-msvc-v1";
const RECEIPT: &str = "receipt.json";
const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";
const SCHEMA: u64 = 1;
const LAYOUT_VERSION: u64 = 1;
const SHA256_HEX_LENGTH: usize = 64;
const HOST_CLOSURE_REASON: &str = "cargo-isolation::windows-msvc-host-closure-altered";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    schema: u64,
    target: String,
    crt: String,
    sdk: String,
    channel_manifest_sha256: String,
    package_manifest_sha256: String,
    /// The release host's pinned xwin.
    xwin: ToolPin,
    clang_cl: ToolPin,
    llvm_lib: ToolPin,
    llvm_ml: ToolPin,
    lld_link: ToolPin,
    host_closure: HostClosurePin,
}

/// `dist/windows/msvc.local.toml`: exactly one of the operator's directive
/// key, resolved in the journal, or the acceptance statement a
/// continuous-integration host writes from the repository's secret.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LicenceAcceptance {
    operator_acceptance: Option<String>,
    statement: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolPin {
    version: String,
    path: PathBuf,
    sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostClosurePin {
    files: Vec<PathBuf>,
    trees: Vec<PathBuf>,
    sha256: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Receipt {
    schema: u64,
    generation: String,
    payload_sha256: String,
    channel_manifest_sha256: String,
    package_manifest_sha256: String,
}

/// One completed Windows toolchain publication.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WindowsMsvcReport {
    /// Content-addressed local generation.
    pub generation: String,
    /// Materialized CRT/SDK root.
    pub sysroot: PathBuf,
    /// Whether the exact generation already existed.
    pub reused: bool,
    /// Pinned xwin release.
    pub xwin: String,
    /// Pinned LLVM release.
    pub llvm: String,
}

#[derive(Debug)]
struct Admitted {
    root: PathBuf,
    declaration: Declaration,
}

/// Materialize the declared Windows CRT and SDK under the acceptance that
/// `dist/windows/msvc.local.toml` names: an operator directive recorded in
/// `authority` on a release host, or the statement continuous integration
/// writes from the repository's secret.
///
/// This host's pinned xwin must already be installed at its pinned path; this
/// surface verifies its bytes before xwin can fetch Microsoft payloads.
///
/// # Errors
///
/// Refuses an absent, malformed, or non-accepting acceptance, malformed
/// declaration, a host without a pinned or with an altered xwin, a vendored
/// channel manifest or downloaded package manifest unlike its pin, failed xwin
/// run, or corrupt publication.
pub fn materialize(
    repository: &Path,
    bootstrap_home: &Path,
    authority: &Path,
) -> Result<WindowsMsvcReport, IsolationError> {
    let (declaration, generation) = read_declaration(repository)?;
    require_acceptance(repository, authority)?;
    let (xwin, generation) = host_xwin(repository, &declaration, generation)?;
    require_hash(
        &xwin.path,
        &xwin.sha256,
        "cargo-isolation::windows-msvc-tool-altered",
    )?;
    let generations = bootstrap_home.join(STORE).join("generations");
    fs::create_dir_all(&generations).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            &generations,
            error,
        )
    })?;
    let destination = generations.join(&generation);
    if destination.exists() {
        let admitted = admit_at(&declaration, &generation, &destination)?;
        return Ok(report(admitted, generation, true, &xwin));
    }

    let staging = generations.join(format!(".{generation}-{}.tmp", std::process::id()));
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|error| {
            IsolationError::io(
                "cargo-isolation::windows-msvc-publication-failed",
                &staging,
                error,
            )
        })?;
    }
    fs::create_dir(&staging).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            &staging,
            error,
        )
    })?;
    let channel_manifest = repository.join(CHANNEL_MANIFEST);
    let result = populate(
        &declaration,
        &xwin,
        &channel_manifest,
        &generation,
        &staging,
    );
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    match fs::rename(&staging, &destination) {
        Ok(()) => {}
        Err(error) if destination.exists() => {
            fs::remove_dir_all(&staging).map_err(|cleanup| {
                IsolationError::io(
                    "cargo-isolation::windows-msvc-publication-failed",
                    &staging,
                    cleanup,
                )
            })?;
            let _ = error;
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(IsolationError::io(
                "cargo-isolation::windows-msvc-publication-failed",
                &destination,
                error,
            ));
        }
    }
    let admitted = admit_at(&declaration, &generation, &destination)?;
    Ok(report(admitted, generation, false, &xwin))
}

fn populate(
    declaration: &Declaration,
    xwin: &ToolPin,
    channel_manifest: &Path,
    generation: &str,
    staging: &Path,
) -> Result<(), IsolationError> {
    require_hash(
        channel_manifest,
        &declaration.channel_manifest_sha256,
        "cargo-isolation::windows-msvc-manifest-mismatch",
    )?;
    let cache = staging.join("cache");
    let payload = staging.join("payload");
    let sysroot = payload.join("sysroot");
    fs::create_dir_all(&payload).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            &payload,
            error,
        )
    })?;

    run_xwin(declaration, xwin, &cache, channel_manifest, ["list"])?;
    package_manifest(&cache, &declaration.package_manifest_sha256)?;
    run_xwin(
        declaration,
        xwin,
        &cache,
        channel_manifest,
        [
            "splat",
            "--use-winsysroot-style",
            "--preserve-ms-arch-notation",
            "--output",
            sysroot.to_str().ok_or_else(|| {
                IsolationError::new(
                    "cargo-isolation::windows-msvc-publication-failed",
                    format!("non-UTF-8 sysroot path {sysroot:?}"),
                )
            })?,
        ],
    )?;
    write_wrappers(declaration, &payload.join("bin"))?;
    fs::remove_dir_all(&cache).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            &cache,
            error,
        )
    })?;
    make_immutable(&payload)?;
    let receipt = Receipt {
        schema: SCHEMA,
        generation: generation.to_owned(),
        payload_sha256: tree_digest(&payload)?,
        channel_manifest_sha256: declaration.channel_manifest_sha256.clone(),
        package_manifest_sha256: declaration.package_manifest_sha256.clone(),
    };
    let receipt_path = staging.join(RECEIPT);
    fs::write(
        &receipt_path,
        serde_json::to_vec_pretty(&receipt).expect("receipt serialization cannot fail"),
    )
    .map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            &receipt_path,
            error,
        )
    })?;
    seal(&receipt_path, 0o400)?;
    seal(staging, 0o500)?;
    debug_assert_eq!(receipt.generation, generation);
    Ok(())
}

fn run_xwin<'a>(
    declaration: &Declaration,
    xwin: &ToolPin,
    cache: &Path,
    manifest: &Path,
    operation: impl IntoIterator<Item = &'a str>,
) -> Result<(), IsolationError> {
    let mut command = Command::new(&xwin.path);
    command
        .arg("--accept-license")
        .args(["--arch", "x86_64", "--cache-dir"])
        .arg(cache)
        .args(["--crt-version", &declaration.crt])
        .args(["--sdk-version", &declaration.sdk])
        .arg("--manifest")
        .arg(manifest);
    let output = command.args(operation).output().map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-materialization-failed",
            &xwin.path,
            error,
        )
    })?;
    require_success("xwin", output)
}

fn require_success(name: &str, output: Output) -> Result<(), IsolationError> {
    if output.status.success() {
        return Ok(());
    }
    Err(IsolationError::new(
        "cargo-isolation::windows-msvc-materialization-failed",
        format!(
            "{name} exited {:?}; stdout={}; stderr={}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    ))
}

fn package_manifest(cache: &Path, expected: &str) -> Result<PathBuf, IsolationError> {
    let directory = cache.join("dl");
    let entries = fs::read_dir(&directory).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-manifest-mismatch",
            &directory,
            error,
        )
    })?;
    let mut matched = None;
    for entry in entries {
        let path = entry
            .map_err(|error| {
                IsolationError::io(
                    "cargo-isolation::windows-msvc-manifest-mismatch",
                    &directory,
                    error,
                )
            })?
            .path();
        if path.extension() == Some(OsStr::new("vsman"))
            && sha256_file(&path)? == expected
            && matched.replace(path).is_some()
        {
            return Err(IsolationError::new(
                "cargo-isolation::windows-msvc-manifest-mismatch",
                "more than one package manifest has the pinned identity",
            ));
        }
    }
    matched.ok_or_else(|| {
        IsolationError::new(
            "cargo-isolation::windows-msvc-manifest-mismatch",
            format!("downloaded no package manifest with sha256 {expected}"),
        )
    })
}

fn write_wrappers(declaration: &Declaration, directory: &Path) -> Result<(), IsolationError> {
    fs::create_dir(directory).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            directory,
            error,
        )
    })?;
    let clang = shell_path(&declaration.clang_cl.path)?;
    let assembler = shell_path(&declaration.llvm_ml.path)?;
    let relative_sysroot = "${0%/*}/../sysroot";
    for (name, body) in [
        (
            "cl.exe",
            format!(
                "#!/bin/sh\nexec '{clang}' --driver-mode=cl --target={WINDOWS_TARGET} /winsysroot \"{relative_sysroot}\" \"$@\"\n"
            ),
        ),
        (
            "ml64.exe",
            format!("#!/bin/sh\nexec '{assembler}' --m64 \"$@\"\n"),
        ),
        ("lib.exe", wrapper(&shell_path(&declaration.llvm_lib.path)?)),
        (
            "link.exe",
            format!(
                "#!/bin/sh\nexec '{}' /winsysroot:\"{relative_sysroot}\" \"$@\"\n",
                shell_path(&declaration.lld_link.path)?
            ),
        ),
    ] {
        let path = directory.join(name);
        fs::write(&path, body).map_err(|error| {
            IsolationError::io(
                "cargo-isolation::windows-msvc-publication-failed",
                &path,
                error,
            )
        })?;
        seal(&path, 0o700)?;
    }
    Ok(())
}

fn wrapper(tool: &str) -> String {
    format!("#!/bin/sh\nexec '{tool}' \"$@\"\n")
}

fn shell_path(path: &Path) -> Result<String, IsolationError> {
    let text = path.to_str().filter(|text| !text.contains('\''));
    text.map(str::to_owned).ok_or_else(|| {
        IsolationError::new(
            "cargo-isolation::windows-msvc-tool-invalid",
            format!("toolchain path cannot be represented safely in a wrapper: {path:?}"),
        )
    })
}

/// Bind the verified toolchain only when Cargo selects the Windows MSVC target,
/// by its arguments or the caller's `CARGO_BUILD_TARGET`, prepending the bound
/// tools to the caller's `PATH`.
///
/// # Errors
///
/// Refuses a missing or altered declared generation or host LLVM component.
pub fn bind_if_selected(
    repository: &Path,
    bootstrap_home: &Path,
    arguments: &[OsString],
    build_target: Option<&OsStr>,
    path: OsString,
    command: &mut Command,
) -> Result<(), IsolationError> {
    if !selects_windows_target(arguments, build_target) {
        return Ok(());
    }
    let bin = admitted_bin(repository, bootstrap_home)?;
    let bindings = toolchain_bindings(&bin, path)?;
    command.envs(bindings);
    Ok(())
}

/// Bind the verified Windows toolchain into one already admitted Cargo
/// environment when its argument vector selects the Windows target.
pub fn environment_if_selected(
    repository: &Path,
    bootstrap_home: &Path,
    arguments: &[String],
    environment: Environment,
) -> Result<Environment, IsolationError> {
    let ambient = environment
        .entries()
        .iter()
        .find(|(name, _)| name == OsStr::new("CARGO_BUILD_TARGET"))
        .map(|(_, value)| value.as_os_str());
    let arguments = arguments.iter().map(OsString::from).collect::<Vec<_>>();
    if !selects_windows_target(&arguments, ambient) {
        return Ok(environment);
    }
    let bin = admitted_bin(repository, bootstrap_home)?;
    let mut entries = environment
        .entries()
        .iter()
        .cloned()
        .collect::<std::collections::BTreeMap<_, _>>();
    let path = entries.remove(OsStr::new("PATH")).unwrap_or_default();
    entries.extend(toolchain_bindings(&bin, path)?);
    Environment::new(entries).map_err(|error| {
        IsolationError::new(
            "cargo-isolation::windows-msvc-environment-invalid",
            error.to_string(),
        )
    })
}

fn admitted_bin(repository: &Path, bootstrap_home: &Path) -> Result<PathBuf, IsolationError> {
    let (declaration, generation) = read_declaration(repository)?;
    verify_tools(&declaration)?;
    let root = bootstrap_home
        .join(STORE)
        .join("generations")
        .join(&generation);
    let admitted = admit_at(&declaration, &generation, &root)?;
    Ok(admitted.root.join("payload/bin"))
}

fn toolchain_bindings(
    bin: &Path,
    path: OsString,
) -> Result<std::collections::BTreeMap<OsString, OsString>, IsolationError> {
    let mut paths = vec![bin.to_path_buf()];
    paths.extend(std::env::split_paths(&path));
    let path = std::env::join_paths(paths).map_err(|error| {
        IsolationError::new(
            "cargo-isolation::windows-msvc-environment-invalid",
            error.to_string(),
        )
    })?;
    Ok([
        (OsString::from("PATH"), path),
        (
            OsString::from("CC_x86_64_pc_windows_msvc"),
            OsString::from("cl.exe"),
        ),
        (
            OsString::from("CXX_x86_64_pc_windows_msvc"),
            OsString::from("cl.exe"),
        ),
        (
            OsString::from("AR_x86_64_pc_windows_msvc"),
            OsString::from("lib.exe"),
        ),
        (
            OsString::from("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"),
            bin.join("link.exe").into_os_string(),
        ),
    ]
    .into_iter()
    .collect())
}

fn selects_windows_target(arguments: &[OsString], ambient: Option<&OsStr>) -> bool {
    let windows = OsStr::new(WINDOWS_TARGET);
    let mut flagged = false;
    let mut selects_windows = false;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let target = if argument == OsStr::new("--target") {
            arguments.next().map(OsString::as_os_str)
        } else if let Some(target) = argument
            .to_str()
            .and_then(|argument| argument.strip_prefix("--target="))
        {
            Some(OsStr::new(target))
        } else {
            continue;
        };
        flagged = true;
        selects_windows |= target == Some(windows);
    }
    if flagged {
        selects_windows
    } else {
        ambient == Some(windows)
    }
}

fn admit_at(
    declaration: &Declaration,
    generation: &str,
    root: &Path,
) -> Result<Admitted, IsolationError> {
    let receipt_path = root.join(RECEIPT);
    let bytes = fs::read(&receipt_path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-toolchain-unavailable",
            &receipt_path,
            error,
        )
    })?;
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|error| {
        IsolationError::new(
            "cargo-isolation::windows-msvc-toolchain-corrupt",
            format!("{} is invalid: {error}", receipt_path.display()),
        )
    })?;
    if receipt.schema != SCHEMA
        || receipt.generation != generation
        || receipt.channel_manifest_sha256 != declaration.channel_manifest_sha256
        || receipt.package_manifest_sha256 != declaration.package_manifest_sha256
    {
        return Err(IsolationError::new(
            "cargo-isolation::windows-msvc-toolchain-corrupt",
            format!("{} disagrees with {DECLARATION}", receipt_path.display()),
        ));
    }
    let observed = tree_digest(&root.join("payload"))?;
    if observed != receipt.payload_sha256 {
        return Err(IsolationError::new(
            "cargo-isolation::windows-msvc-toolchain-corrupt",
            format!(
                "{} expected payload {}, observed {observed}",
                root.display(),
                receipt.payload_sha256
            ),
        ));
    }
    Ok(Admitted {
        root: root.to_path_buf(),
        declaration: declaration.clone(),
    })
}

fn require_acceptance(repository: &Path, authority: &Path) -> Result<(), IsolationError> {
    let path = repository.join(ACCEPTANCE);
    let unaccepted = |detail: String| {
        IsolationError::new("cargo-isolation::windows-msvc-license-unaccepted", detail)
    };
    let bytes = fs::read(&path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-license-unaccepted",
            &path,
            error,
        )
    })?;
    let acceptance: LicenceAcceptance = toml::from_slice(&bytes)
        .map_err(|error| unaccepted(format!("{}: {error}", path.display())))?;
    let (text, source) = match (acceptance.operator_acceptance, acceptance.statement) {
        (Some(key), None) => {
            let authority = journal::JournalReader::open(authority).map_err(|error| {
                unaccepted(format!("cannot read recorded operator acceptance: {error}"))
            })?;
            (operator_directive(&authority, &key)?, format!("{key:?}"))
        }
        (None, Some(statement)) => (statement, path.display().to_string()),
        _ => {
            return Err(unaccepted(format!(
                "{} must name exactly one of operator_acceptance or statement",
                path.display()
            )));
        }
    };
    if acceptance_text_matches(&text) {
        Ok(())
    } else {
        Err(unaccepted(format!(
            "{source} does not record acceptance of the Microsoft CRT and Windows SDK terms"
        )))
    }
}

/// The text of `key`'s directive when an operator-role human authored it.
fn operator_directive(
    authority: &journal::JournalReader,
    key: &str,
) -> Result<String, IsolationError> {
    authority
        .read(|read| {
            let Some(presentation) = bus::SteeringPresentation::read(read, key)? else {
                return Ok(None);
            };
            let actor = &presentation.created().actor;
            let roles = read.principal_roles()?;
            let text = &presentation.head().body().text;
            Ok(operator_authored(actor, &roles).then(|| text.clone()))
        })
        .map_err(|error| {
            IsolationError::new(
                "cargo-isolation::windows-msvc-license-unaccepted",
                format!("cannot resolve recorded operator acceptance {key:?}: {error}"),
            )
        })?
        .ok_or_else(|| {
            IsolationError::new(
                "cargo-isolation::windows-msvc-license-unaccepted",
                format!("{key:?} is not an operator-authored human directive"),
            )
        })
}

fn operator_authored(actor: &wire::Actor, roles: &wire::principal::PrincipalRoles) -> bool {
    matches!(actor, wire::Actor::Principal(_))
        && roles.holds(actor, wire::principal::PrincipalRole::Operator)
}

/// The xwin pinned for the platform this process runs on, and the generation
/// it materializes. The release host keeps the declaration's own generation; any
/// other host's generation also binds the hosted pin file, so changing that
/// pin never reuses a sysroot another xwin produced.
fn host_xwin(
    repository: &Path,
    declaration: &Declaration,
    generation: String,
) -> Result<(ToolPin, String), IsolationError> {
    let platform = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    if platform == RELEASE_HOST {
        return Ok((declaration.xwin.clone(), generation));
    }
    let invalid = |detail: String| {
        IsolationError::new("cargo-isolation::windows-msvc-declaration-invalid", detail)
    };
    let path = repository.join(HOSTED_XWIN);
    let bytes = fs::read(&path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-declaration-unavailable",
            &path,
            error,
        )
    })?;
    let mut pins: BTreeMap<String, ToolPin> = toml::from_slice(&bytes)
        .map_err(|error| invalid(format!("{}: {error}", path.display())))?;
    let pin = pins
        .remove(&platform)
        .ok_or_else(|| invalid(format!("{HOSTED_XWIN} pins no xwin for {platform}")))?;
    require_digest(&pin.sha256)?;
    let generation = generation_digest(&[generation.as_bytes(), b"\0", &bytes].concat());
    Ok((pin, generation))
}

fn read_declaration(repository: &Path) -> Result<(Declaration, String), IsolationError> {
    let path = repository.join(DECLARATION);
    let bytes = fs::read(&path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-declaration-unavailable",
            &path,
            error,
        )
    })?;
    let declaration: Declaration = toml::from_slice(&bytes).map_err(|error| {
        IsolationError::new(
            "cargo-isolation::windows-msvc-declaration-invalid",
            format!("{}: {error}", path.display()),
        )
    })?;
    if declaration.schema != SCHEMA || declaration.target != WINDOWS_TARGET {
        return Err(IsolationError::new(
            "cargo-isolation::windows-msvc-declaration-invalid",
            format!(
                "{} must declare schema {SCHEMA} and target {WINDOWS_TARGET}",
                path.display()
            ),
        ));
    }
    for digest in [
        &declaration.channel_manifest_sha256,
        &declaration.package_manifest_sha256,
        &declaration.xwin.sha256,
        &declaration.clang_cl.sha256,
        &declaration.llvm_lib.sha256,
        &declaration.llvm_ml.sha256,
        &declaration.lld_link.sha256,
        &declaration.host_closure.sha256,
    ] {
        require_digest(digest)?;
    }
    validate_host_closure(&declaration.host_closure)?;
    let generation = generation_digest(&bytes);
    Ok((declaration, generation))
}

fn acceptance_text_matches(text: &str) -> bool {
    let normalized = text.to_ascii_lowercase();
    let accepts_terms = normalized.contains("i accept the microsoft software license terms")
        || normalized.contains("i accept the applicable microsoft software license terms");
    let names_crt = normalized.contains("microsoft crt") || normalized.contains("the crt");
    accepts_terms && names_crt && normalized.contains("windows sdk")
}

fn verify_tools(declaration: &Declaration) -> Result<(), IsolationError> {
    for (name, pin) in [
        ("xwin", &declaration.xwin),
        ("clang-cl", &declaration.clang_cl),
        ("llvm-lib", &declaration.llvm_lib),
        ("llvm-ml", &declaration.llvm_ml),
        ("lld-link", &declaration.lld_link),
    ] {
        require_hash(
            &pin.path,
            &pin.sha256,
            "cargo-isolation::windows-msvc-tool-altered",
        )
        .map_err(|error| {
            IsolationError::new(
                error.reason(),
                format!("{name} {}: {}", pin.version, error.detail()),
            )
        })?;
    }
    require_host_closure(&declaration.host_closure)?;
    Ok(())
}

fn validate_host_closure(closure: &HostClosurePin) -> Result<(), IsolationError> {
    if closure.files.is_empty() || closure.trees.is_empty() {
        return Err(IsolationError::new(
            "cargo-isolation::windows-msvc-declaration-invalid",
            "host_closure must name at least one file and one tree",
        ));
    }
    for paths in [&closure.files, &closure.trees] {
        if paths.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(IsolationError::new(
                "cargo-isolation::windows-msvc-declaration-invalid",
                "host_closure paths must be unique and sorted",
            ));
        }
    }
    for path in closure.files.iter().chain(&closure.trees) {
        if !path.is_absolute() {
            return Err(IsolationError::new(
                "cargo-isolation::windows-msvc-declaration-invalid",
                format!("host_closure path must be absolute: {}", path.display()),
            ));
        }
    }
    if closure
        .files
        .iter()
        .any(|file| closure.trees.contains(file))
    {
        return Err(IsolationError::new(
            "cargo-isolation::windows-msvc-declaration-invalid",
            "host_closure files and trees must be disjoint",
        ));
    }
    Ok(())
}

fn require_host_closure(closure: &HostClosurePin) -> Result<(), IsolationError> {
    let observed = host_closure_digest(closure)?;
    if observed == closure.sha256 {
        Ok(())
    } else {
        Err(IsolationError::new(
            HOST_CLOSURE_REASON,
            format!(
                "expected host closure sha256 {}, observed {observed}",
                closure.sha256
            ),
        ))
    }
}

fn host_closure_digest(closure: &HostClosurePin) -> Result<String, IsolationError> {
    let mut hasher = Sha256::new();
    hasher.update(b"spice-windows-msvc-host-closure-v1\0");

    for path in &closure.files {
        let metadata = fs::metadata(path).map_err(host_closure_error(path))?;
        if !metadata.is_file() {
            return Err(IsolationError::new(
                HOST_CLOSURE_REASON,
                format!(
                    "host closure file is not a regular file: {}",
                    path.display()
                ),
            ));
        }
        hash_host_file(&mut hasher, b"file", path, path)?;
    }

    for root in &closure.trees {
        let metadata = fs::symlink_metadata(root).map_err(host_closure_error(root))?;
        if !metadata.is_dir() {
            return Err(IsolationError::new(
                HOST_CLOSURE_REASON,
                format!("host closure tree is not a directory: {}", root.display()),
            ));
        }
        let mut paths = Vec::new();
        collect_host_files(root, &mut paths)?;
        paths.sort();
        for path in paths {
            let relative = path
                .strip_prefix(root)
                .expect("collected host path is beneath its root");
            hash_host_file(
                &mut hasher,
                root.as_os_str().as_encoded_bytes(),
                relative,
                &path,
            )?;
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn hash_host_file(
    hasher: &mut Sha256,
    category: &[u8],
    identity: &Path,
    path: &Path,
) -> Result<(), IsolationError> {
    hasher.update(category);
    hasher.update(b"\0");
    hasher.update(identity.as_os_str().as_encoded_bytes());
    hasher.update(b"\0");
    let mut file = fs::File::open(path).map_err(host_closure_error(path))?;
    let length = file.metadata().map_err(host_closure_error(path))?.len();
    hasher.update(length.to_le_bytes());
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(host_closure_error(path))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(())
}

fn collect_host_files(directory: &Path, paths: &mut Vec<PathBuf>) -> Result<(), IsolationError> {
    let entries = fs::read_dir(directory).map_err(host_closure_error(directory))?;
    for entry in entries {
        let path = entry.map_err(host_closure_error(directory))?.path();
        let metadata = fs::symlink_metadata(&path).map_err(host_closure_error(&path))?;
        if metadata.is_dir() {
            collect_host_files(&path, paths)?;
        } else if metadata.is_file() {
            paths.push(path);
        } else {
            return Err(IsolationError::new(
                HOST_CLOSURE_REASON,
                format!("unsupported host closure entry: {}", path.display()),
            ));
        }
    }
    Ok(())
}

fn host_closure_error(path: &Path) -> impl FnOnce(std::io::Error) -> IsolationError + '_ {
    move |error| IsolationError::io(HOST_CLOSURE_REASON, path, error)
}

fn report(
    admitted: Admitted,
    generation: String,
    reused: bool,
    xwin: &ToolPin,
) -> WindowsMsvcReport {
    WindowsMsvcReport {
        generation,
        sysroot: admitted.root.join("payload/sysroot"),
        reused,
        xwin: xwin.version.clone(),
        llvm: admitted.declaration.clang_cl.version,
    }
}

fn require_hash(path: &Path, expected: &str, reason: &'static str) -> Result<(), IsolationError> {
    let observed =
        sha256_file(path).map_err(|error| IsolationError::new(reason, error.detail()))?;
    if observed == expected {
        Ok(())
    } else {
        Err(IsolationError::new(
            reason,
            format!(
                "{} expected sha256 {expected}, observed {observed}",
                path.display()
            ),
        ))
    }
}

fn sha256_file(path: &Path) -> Result<String, IsolationError> {
    let mut file = fs::File::open(path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-toolchain-unavailable",
            path,
            error,
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            IsolationError::io(
                "cargo-isolation::windows-msvc-toolchain-unavailable",
                path,
                error,
            )
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn generation_digest(declaration: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"spice-windows-msvc-generation-v1\0");
    hasher.update(LAYOUT_VERSION.to_le_bytes());
    hasher.update(declaration);
    format!("{:x}", hasher.finalize())
}

fn require_digest(digest: &str) -> Result<(), IsolationError> {
    if digest.len() == SHA256_HEX_LENGTH && digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(IsolationError::new(
            "cargo-isolation::windows-msvc-declaration-invalid",
            format!("invalid sha256 identity {digest:?}"),
        ))
    }
}

fn tree_digest(root: &Path) -> Result<String, IsolationError> {
    let mut paths = Vec::new();
    collect(root, &mut paths)?;
    paths.sort();
    let mut hasher = Sha256::new();
    hasher.update(b"spice-windows-msvc-payload-v1\0");
    for path in paths {
        let relative = path
            .strip_prefix(root)
            .expect("collected path is beneath root");
        hasher.update(relative.as_os_str().as_encoded_bytes());
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            IsolationError::io(
                "cargo-isolation::windows-msvc-toolchain-unavailable",
                &path,
                error,
            )
        })?;
        if metadata.file_type().is_symlink() {
            hasher.update(b"\0link\0");
            let target = fs::read_link(&path).map_err(|error| {
                IsolationError::io(
                    "cargo-isolation::windows-msvc-toolchain-unavailable",
                    &path,
                    error,
                )
            })?;
            hasher.update(target.as_os_str().as_encoded_bytes());
        } else if metadata.is_file() {
            hasher.update(b"\0file\0");
            hasher.update(owner_mode(&path)?.to_le_bytes());
            hasher.update(sha256_file(&path)?.as_bytes());
        } else {
            return Err(IsolationError::new(
                "cargo-isolation::windows-msvc-toolchain-corrupt",
                format!("unsupported payload entry {path:?}"),
            ));
        }
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn collect(directory: &Path, paths: &mut Vec<PathBuf>) -> Result<(), IsolationError> {
    let entries = fs::read_dir(directory).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-toolchain-unavailable",
            directory,
            error,
        )
    })?;
    for entry in entries {
        let path = entry
            .map_err(|error| {
                IsolationError::io(
                    "cargo-isolation::windows-msvc-toolchain-unavailable",
                    directory,
                    error,
                )
            })?
            .path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            IsolationError::io(
                "cargo-isolation::windows-msvc-toolchain-unavailable",
                &path,
                error,
            )
        })?;
        if metadata.is_dir() {
            collect(&path, paths)?;
        } else {
            paths.push(path);
        }
    }
    Ok(())
}

fn make_immutable(path: &Path) -> Result<(), IsolationError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            path,
            error,
        )
    })?;
    if authority::is_link_like(&metadata) {
        return Ok(());
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path).map_err(|error| {
            IsolationError::io(
                "cargo-isolation::windows-msvc-publication-failed",
                path,
                error,
            )
        })? {
            make_immutable(
                &entry
                    .map_err(|error| {
                        IsolationError::io(
                            "cargo-isolation::windows-msvc-publication-failed",
                            path,
                            error,
                        )
                    })?
                    .path(),
            )?;
        }
        seal(path, 0o500)
    } else if owner_mode(path)? & 0o111 == 0 {
        seal(path, 0o400)
    } else {
        seal(path, 0o500)
    }
}

fn seal(path: &Path, mode: u32) -> Result<(), IsolationError> {
    authority::set_owner_mode(path, mode).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-publication-failed",
            path,
            error,
        )
    })
}

fn owner_mode(path: &Path) -> Result<u32, IsolationError> {
    authority::owner_mode(path).map_err(|error| {
        IsolationError::io(
            "cargo-isolation::windows-msvc-toolchain-unavailable",
            path,
            error,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_target_selection_is_exact_and_target_scoped() {
        assert!(selects_windows_target(
            &["check".into(), "--target".into(), WINDOWS_TARGET.into()],
            None,
        ));
        assert!(selects_windows_target(
            &[format!("--target={WINDOWS_TARGET}").into()],
            None,
        ));
        assert!(selects_windows_target(
            &[],
            Some(OsStr::new(WINDOWS_TARGET))
        ));
        assert!(!selects_windows_target(
            &["check".into(), "--target=wasm32-unknown-unknown".into()],
            None,
        ));
        assert!(!selects_windows_target(
            &["check".into(), "--target=wasm32-unknown-unknown".into()],
            Some(OsStr::new(WINDOWS_TARGET)),
        ));
        assert!(selects_windows_target(
            &[
                "check".into(),
                "--target".into(),
                WINDOWS_TARGET.into(),
                "--target=aarch64-apple-darwin".into(),
            ],
            None,
        ));
        assert!(selects_windows_target(
            &[
                "--target=aarch64-apple-darwin".into(),
                "--target".into(),
                WINDOWS_TARGET.into(),
            ],
            None,
        ));
    }

    #[test]
    fn payload_identity_changes_with_file_bytes_and_wrapper_mode() {
        let root = std::env::temp_dir().join(format!(
            "spice-windows-msvc-digest-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&root).unwrap();
        let file = root.join("header.h");
        fs::write(&file, "first").unwrap();
        let first = tree_digest(&root).unwrap();
        fs::write(&file, "other").unwrap();
        assert_ne!(tree_digest(&root).unwrap(), first);
        authority::set_owner_mode(&file, 0o700).unwrap();
        let executable = tree_digest(&root).unwrap();
        assert_ne!(executable, first);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn host_closure_refuses_changed_dylib_or_builtin_header() {
        let root = std::env::temp_dir().join(format!(
            "spice-windows-msvc-host-closure-{}",
            uuid::Uuid::new_v4()
        ));
        let includes = root.join("include");
        fs::create_dir_all(&includes).unwrap();
        let llvm = root.join("libLLVM.dylib");
        let lld = root.join("liblldCOFF.dylib");
        let header = includes.join("intrin.h");
        for path in [&llvm, &lld, &header] {
            fs::write(path, "admitted").unwrap();
        }
        let mut closure = HostClosurePin {
            files: vec![llvm.clone(), lld.clone()],
            trees: vec![includes],
            sha256: String::new(),
        };
        closure.sha256 = host_closure_digest(&closure).unwrap();
        require_host_closure(&closure).unwrap();

        for path in [&llvm, &lld, &header] {
            fs::write(path, "altered").unwrap();
            let error = require_host_closure(&closure).unwrap_err();
            assert_eq!(error.reason(), HOST_CLOSURE_REASON);
            fs::write(path, "admitted").unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn admission_refuses_an_altered_materialized_component() {
        let root = std::env::temp_dir().join(format!(
            "spice-windows-msvc-admission-{}",
            uuid::Uuid::new_v4()
        ));
        let payload = root.join("payload");
        fs::create_dir_all(&payload).unwrap();
        let header = payload.join("header.h");
        fs::write(&header, "first").unwrap();

        let declaration = declaration(&"a".repeat(64));
        let generation = "generation";
        let receipt = Receipt {
            schema: SCHEMA,
            generation: generation.into(),
            payload_sha256: tree_digest(&payload).unwrap(),
            channel_manifest_sha256: declaration.channel_manifest_sha256.clone(),
            package_manifest_sha256: declaration.package_manifest_sha256.clone(),
        };
        fs::write(root.join(RECEIPT), serde_json::to_vec(&receipt).unwrap()).unwrap();
        admit_at(&declaration, generation, &root).unwrap();

        fs::write(&header, "other").unwrap();
        let error = admit_at(&declaration, generation, &root).unwrap_err();
        assert_eq!(
            error.reason(),
            "cargo-isolation::windows-msvc-toolchain-corrupt"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_channel_manifest_unlike_its_pin_refuses_before_xwin_runs() {
        let root = std::env::temp_dir().join(format!(
            "spice-windows-msvc-channel-{}",
            uuid::Uuid::new_v4()
        ));
        let staging = root.join("staging");
        fs::create_dir_all(&staging).unwrap();
        let channel = root.join("channel.json");
        fs::write(&channel, "pinned").unwrap();
        let mut declaration = declaration(&"a".repeat(64));
        declaration.channel_manifest_sha256 = sha256_file(&channel).unwrap();
        fs::write(&channel, "rewritten upstream").unwrap();
        // The pinned xwin path does not exist, so a populate that reached xwin
        // would refuse with materialization-failed, not the manifest identity.
        let error = populate(
            &declaration,
            &declaration.xwin,
            &channel,
            "generation",
            &staging,
        )
        .unwrap_err();
        assert_eq!(
            error.reason(),
            "cargo-isolation::windows-msvc-manifest-mismatch"
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn declaration(digest: &str) -> Declaration {
        let tool = ToolPin {
            version: "test".into(),
            path: PathBuf::from("/test/tool"),
            sha256: digest.to_owned(),
        };
        Declaration {
            schema: SCHEMA,
            target: WINDOWS_TARGET.into(),
            crt: "test".into(),
            sdk: "test".into(),
            channel_manifest_sha256: digest.to_owned(),
            package_manifest_sha256: digest.to_owned(),
            xwin: tool.clone(),
            clang_cl: tool.clone(),
            llvm_lib: tool.clone(),
            llvm_ml: tool.clone(),
            lld_link: tool,
            host_closure: HostClosurePin {
                files: vec![PathBuf::from("/test/file")],
                trees: vec![PathBuf::from("/test/tree")],
                sha256: digest.to_owned(),
            },
        }
    }

    #[test]
    fn licence_acceptance_is_an_operator_directive_or_a_statement_naming_the_terms() {
        let root = std::env::temp_dir().join(format!(
            "spice-windows-msvc-acceptance-{}",
            std::process::id()
        ));
        let local = root.join(ACCEPTANCE);
        let authority = root.join("absent-authority");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(local.parent().unwrap()).unwrap();
        let refused = |contents: Option<&str>| {
            if let Some(contents) = contents {
                fs::write(&local, contents).unwrap();
            }
            assert_eq!(
                require_acceptance(&root, &authority).unwrap_err().reason(),
                "cargo-isolation::windows-msvc-license-unaccepted"
            );
        };

        refused(None);
        refused(Some("operator_acceptance = \"dYfzjNJtB\"\n"));
        refused(Some(
            "operator_acceptance = \"dYfzjNJtB\"\nstatement = \"I accept the Microsoft Software License Terms for the Microsoft CRT and Windows SDK.\"\n",
        ));
        refused(Some(
            "statement = \"Install the Microsoft CRT and Windows SDK.\"\n",
        ));
        for accepted in [
            "I accept the applicable Microsoft Software License Terms for the Microsoft CRT and Windows SDK components.",
            "I accept the Microsoft Software License Terms for both the CRT and the Windows SDK.",
        ] {
            fs::write(&local, format!("statement = {accepted:?}\n")).unwrap();
            require_acceptance(&root, &authority).unwrap();
        }
        fs::remove_dir_all(root).unwrap();

        let principal = "018f82d4-6f59-7d06-92e3-bce913116399".parse().unwrap();
        let operator = wire::Actor::Principal(principal);
        let roles = wire::principal::PrincipalRoles::new([wire::principal::PrincipalHead {
            principal,
            born: wire::Seq(std::num::NonZeroU64::new(1).unwrap()),
            profile: wire::principal::PrincipalProfile::default(),
            roles: std::collections::BTreeSet::from([wire::principal::PrincipalRole::Operator]),
            capability: None,
        }]);
        assert!(operator_authored(&operator, &roles));
        assert!(!operator_authored(&wire::Actor::Lane(principal), &roles));
        assert!(!operator_authored(&wire::Actor::TEST_PRINCIPAL, &roles));
    }
}
