use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use sill::Deadlines;
use spice::ambient::Ambient;

mod proof_image_cli;
mod release_cli;
mod stage_cli;

const USAGE_EXIT: u8 = 2;
type CommandResult = Result<(), Box<dyn std::error::Error>>;
const USAGE: &str = concat!(
    "usage: spice dev xtask -- <help|verify --package PACKAGE|",
    "gate [--report] ARM|app [--stage-root DIR]|app-demo [--open] [--scripted-omp]|",
    "install [--host IP] [--port PORT] [--release] [--no-symbols] [--no-resident] ",
    "[-- UP-OPTION...]|",
    "build-cache [--dry-run|--apply] [--max-bytes BYTES] ",
    "[--free-space-floor BYTES] [--retain-live-worktrees N]|",
    "proof-image <build [--cache-from SPEC] [--cache-to SPEC] [--build-key SHA256] [ARCHIVE]|load ARCHIVE|verify [ARCHIVE]>|prepared-artifact <build-key BUILD_KEY.json|vendor-set Cargo.lock|manifest KIND PLATFORM BUILD_KEY.json MEDIA_TYPE PAYLOAD INVENTORY_ROOT RUNTIME|- MANIFEST.json|publish REPOSITORY TAG MANIFEST.json PAYLOAD|resolve REPOSITORY:TAG BUILD_KEY|resolve-image[-if-present] REPOSITORY:proof-TAG|REPOSITORY@DIGEST BUILD_KEY|fetch REPOSITORY@DIGEST BUILD_KEY OUT|fetch-extract REPOSITORY@DIGEST BUILD_KEY OUT|pack ROOT ARCHIVE|admit-tree MANIFEST.json ROOT>|",
    "declare-native-stage TARGET ROOT|prove-staged-target TARGET|",
    "release-inputs OUT|seal-darwin [--output DIR] [--unsigned]|source-archive [OUT]|",
    "share-darwin EXECUTABLE --identity IDENTITY --notary-profile PROFILE|",
    "sign-staged-darwin INPUT OUTPUT --identity IDENTITY --notary-profile PROFILE|",
    "finalize-staged-darwin INPUT SIGNED_NATIVE OUTPUT|verify-staged-darwin STAGE|",
    "rebuild-release-symbols RECIPE RELEASED_BINARY OUTPUT [--windows-evidence DIR]|",
    "stage-hosted-release INPUTS_RUN|admit-hosted-release-notes RECORD COMMIT IDENTITY|dispatch-hosted-release --source COMMIT --notes FILE [--baseline TAG] [--symbols]|prepare-hosted-release <--notes FILE|--admitted-notes FILE|COMMIT --notes FILE|COMMIT --admitted-notes FILE>|prepare-hosted-release --abandon COMMIT|publish-prepared-release COMMIT --admitted-notes FILE|stage-target TARGET [--unsigned] [--proof-container IMAGE] [--proof-runner RUNNER] [--staged-app|--app-only] [--symbols]|stage-target x86_64-unknown-linux-musl --unsigned --hosted --release-inputs RUN [--attach [RUN_ID]]|stage-target aarch64-apple-darwin --proof-container IMAGE --hosted --release-inputs RUN [--attach [RUN_ID]]|stage-target x86_64-pc-windows-msvc --unsigned --proof-container IMAGE --hosted --release-inputs RUN [--attach [RUN_ID]]|stage-target x86_64-pc-windows-msvc --unsigned --proof-container IMAGE --prebuilt MANIFEST ROOT|windows-appliance --unsigned|windows-cross|windows-cross-build OUT --cross-image IMAGE --msvc-generation GENERATION [--staged-app|--symbols]|windows-msvc|windows-hosted -- PROGRAM [ARG...]|",
    "windows-guest <provision [--replace]|start|stop|status|reset|",
    "sync [--artifact PATH]... [--source PATH]...|",
    "run [--timeout SECONDS] [--output-bytes BYTES] -- PROGRAM [ARG...]>>"
);

fn help() -> String {
    let arms = gate::GateId::ALL.map(gate::GateId::as_str).join("\n  ");
    format!(
        concat!(
            "{usage}\n\n",
            "For focused arms, gate ARM emits bounded diagnostics only on refusal; ",
            "gate --report ARM emits one canonical machine report.\n",
            "build-cache inventories and collects Cargo's configured managed build roots ",
            "and Cargo-tagged worktree target roots through one lock-aware policy.\n\n",
            "gate ARM accepts:\n  {arms}"
        ),
        usage = USAGE,
        arms = arms,
    )
}

fn main() -> ExitCode {
    let ambient = capture_ambient();
    let mut arguments = env::args_os().skip(1);
    let command = arguments.next();

    let mut output = command_output();
    // Dispatch only current spellings; removed command names have no alias arm.
    let result: CommandResult = match command.as_deref() {
        Some(value) if is_exact_command(value, "help", arguments.len(), 0) => {
            writeln!(output, "{}", help()).map_err(Into::into)
        }
        Some(value) if value == OsStr::new("verify") => {
            run_verify(arguments.collect(), &ambient, &mut output)
        }
        Some(value) if value == OsStr::new("gate") => run_gate(
            arguments.collect(),
            &ambient,
            &mut output,
            &mut command_errors(),
        ),
        Some(value) if value == OsStr::new("app") => {
            run_app(arguments.collect(), &ambient, &mut output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("app-demo") => {
            run_app_demo(arguments.collect(), &ambient, &mut output)
        }
        Some(value) if value == OsStr::new("build-cache") => {
            run_build_cache(arguments.collect(), &mut output)
        }
        Some(value) if value == OsStr::new("install") => {
            return run_install(arguments.collect(), &ambient);
        }
        Some(value) if value == OsStr::new("proof-image") => {
            return proof_image_cli::run_proof_image(arguments.collect());
        }
        Some(value) if value == OsStr::new("prepared-artifact") => {
            xtask::prepared_artifact(arguments.collect(), &mut output).map_err(Into::into)
        }
        Some(value) if value == OsStr::new("declare-native-stage") => {
            run_declare_native_stage(arguments.collect())
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("seal-darwin") => {
            run_seal_darwin(arguments.collect(), &ambient, &mut output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("share-darwin") => {
            run_share_darwin(arguments.collect(), &mut output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("sign-staged-darwin") => {
            run_sign_staged_darwin(arguments.collect(), &mut output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("finalize-staged-darwin") => {
            run_finalize_staged_darwin(arguments.collect(), &mut output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("verify-staged-darwin") => {
            run_verify_staged_darwin(arguments.collect())
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("source-archive") => {
            run_source_archive(arguments.collect(), &ambient)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if value == OsStr::new("release-inputs") => {
            run_release_inputs(arguments.collect(), &ambient, &mut output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(value) if is_hosted_release_command(value) => run_hosted_release_command(
            value,
            arguments.collect(),
            &ambient,
            &mut output,
            &mut command_errors(),
        ),
        Some(value) if value == OsStr::new("prove-staged-target") => {
            run_prove_staged_target(arguments.collect(), &mut output)
        }
        Some(value) if value == OsStr::new("stage-target") => stage_cli::run_stage_target(
            arguments.collect(),
            &ambient,
            &mut output,
            &mut command_errors(),
        ),
        Some(value) if value == OsStr::new("rebuild-release-symbols") => {
            run_rebuild_release_symbols(arguments.collect(), &ambient, &mut output)
        }
        Some(value) if value == OsStr::new("windows-appliance") => {
            run_windows_appliance(arguments.collect(), &ambient, &mut output)
        }
        Some(value) if is_exact_command(value, "windows-cross", arguments.len(), 0) => {
            run_windows_cross(&ambient, &mut output)
        }
        Some(value) if value == OsStr::new("windows-cross-build") => {
            run_windows_cross_build(arguments.collect(), &ambient, &mut output)
        }
        Some(value) if is_exact_command(value, "windows-msvc", arguments.len(), 0) => {
            run_windows_msvc(&ambient, &mut output)
        }
        Some(value) if value == OsStr::new("windows-hosted") => {
            return run_windows_hosted(arguments.collect());
        }
        #[cfg(target_os = "macos")]
        Some(value) if value == OsStr::new("windows-guest") => {
            return run_windows_guest(arguments.collect(), &ambient);
        }
        _ => {
            eprintln!("{}", help());
            return ExitCode::from(USAGE_EXIT);
        }
    };
    finish(result)
}

fn run_rebuild_release_symbols(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    release_cli::run_rebuild_release_symbols(arguments, ambient, output, &mut command_errors())
}

/// This command's standard output. Each write takes the process-wide stream
/// lock only for its own duration: hosted work reports from worker threads
/// while the command runs, and a lock held for the command would block them.
fn command_output() -> io::Stdout {
    io::stdout()
}

/// This command's standard error, locked per write as [`command_output`] is.
fn command_errors() -> io::Stderr {
    io::stderr()
}

fn is_exact_command(
    command: &OsStr,
    expected: &str,
    actual_arity: usize,
    expected_arity: usize,
) -> bool {
    command == OsStr::new(expected) && actual_arity == expected_arity
}

fn finish(result: Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.is::<UsageError>() => ExitCode::from(USAGE_EXIT),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run_verify(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    match arguments.as_slice() {
        [option, package] if option == OsStr::new("--package") => {
            let Some(package) = package.to_str() else {
                eprintln!("{}", help());
                return Err(usage_error().into());
            };
            xtask::verify_package(package, ambient, output).map_err(Into::into)
        }
        _ => {
            eprintln!("{}", help());
            Err(usage_error().into())
        }
    }
}

fn run_app(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    match arguments.as_slice() {
        [] => xtask::app(&release_environment(ambient), output).map_err(Into::into),
        [option, root] if option == OsStr::new("--stage-root") => xtask::app_to(
            &release_environment(ambient),
            std::path::Path::new(root),
            output,
        )
        .map_err(Into::into),
        _ => {
            eprintln!("{}", help());
            Err(usage_error().into())
        }
    }
}

fn run_windows_appliance(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    let unsigned = match arguments.as_slice() {
        [] => false,
        [flag] if flag == OsStr::new("--unsigned") => true,
        _ => {
            eprintln!("{}", help());
            return Err(usage_error().into());
        }
    };
    stage_cli::require_unsigned("x86_64-pc-windows-msvc", unsigned)?;
    xtask::build_windows_appliance(release_environment(ambient), ambient.environment()?, output)
        .map(|_| ())
        .map_err(Into::into)
}

/// The in-image half of `windows-cross`, which names the image it runs in and
/// the MSVC generation that image carries.
fn run_windows_cross_build(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    let (arguments, staged_app, set) = match arguments.as_slice() {
        [rest @ .., flag] if flag == OsStr::new("--staged-app") => {
            (rest, true, xtask::CrossSet::Release)
        }
        [rest @ .., flag] if flag == OsStr::new("--symbols") => {
            (rest, false, xtask::CrossSet::Symbols)
        }
        all => (all, false, xtask::CrossSet::Release),
    };
    let [out, image_flag, image, generation_flag, generation] = arguments else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    if image_flag != OsStr::new("--cross-image")
        || generation_flag != OsStr::new("--msvc-generation")
    {
        eprintln!("{}", help());
        return Err(usage_error().into());
    }
    let (Some(image), Some(generation)) = (image.to_str(), generation.to_str()) else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let environment = release_environment(ambient);
    let app = if staged_app {
        xtask::AppOrigin::Workspace
    } else if environment.release_canvas.is_some() {
        xtask::AppOrigin::Provider
    } else {
        xtask::AppOrigin::Compile
    };
    xtask::cross_build_windows(
        environment,
        xtask::CrossImage {
            image,
            msvc_generation: generation,
        },
        app,
        set,
        Path::new(out),
        output,
    )
    .map_err(Into::into)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_app_demo(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    let mut open = false;
    let mut mode = xtask::AppDemoMode::Browser;
    for argument in arguments {
        if argument == OsStr::new("--open") {
            if open {
                eprintln!("{}", help());
                return Err(usage_error().into());
            }
            open = true;
            continue;
        }
        let text = argument.to_string_lossy();
        if text == "--scripted-omp" && matches!(mode, xtask::AppDemoMode::Browser) {
            mode = xtask::AppDemoMode::ScriptedOmp;
            continue;
        }
        eprintln!("{}", help());
        return Err(usage_error().into());
    }
    xtask::app_demo(&release_environment(ambient), open, mode, output).map_err(Into::into)
}

fn run_gate(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
    progress: &mut impl io::Write,
) -> CommandResult {
    let (arm, emit_report) = match arguments.as_slice() {
        [arm] => (arm, false),
        [flag, arm] if flag == OsStr::new("--report") => (arm, true),
        _ => {
            eprintln!("{}", help());
            return Err(usage_error().into());
        }
    };
    let Some(arm) = arm.to_str() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let Some(gate_id) = gate::GateId::ALL
        .into_iter()
        .find(|gate_id| gate_id.as_str() == arm)
    else {
        eprintln!("unknown gate arm {arm:?}; run `spice dev xtask -- help` for accepted gate arms");
        return Err(usage_error().into());
    };

    if emit_report {
        xtask::gate_arm_report(ambient, gate_id, output, progress).map_err(Into::into)
    } else {
        xtask::gate_arm(ambient, gate_id, output, progress).map_err(Into::into)
    }
}

fn run_build_cache(arguments: Vec<OsString>, output: &mut impl io::Write) -> CommandResult {
    let Some(request) = build_cache_request(&arguments) else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    xtask::build_cache(&request, output)
        .map(|_| ())
        .map_err(Into::into)
}

/// Seal this worktree's runner at HEAD, bind it here, stage the sealed Darwin
/// target, and place the executable: one point-in-time build that touches no
/// other worktree, the installed appliance, or the resident.
#[cfg(not(target_arch = "wasm32"))]
fn run_seal_darwin(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    let mut destination = None;
    let mut unsigned = false;
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        match (argument.to_str(), destination.is_none()) {
            (Some("--output"), true) => {
                let Some(directory) = arguments.next() else {
                    eprintln!("{}", help());
                    return Err(usage_error().into());
                };
                destination = Some(PathBuf::from(directory));
            }
            (Some("--unsigned"), _) if !unsigned => unsigned = true,
            _ => {
                eprintln!("{}", help());
                return Err(usage_error().into());
            }
        }
    }
    const TARGET: &str = "aarch64-apple-darwin";
    let signing = stage_cli::darwin_signing(unsigned)?;
    let root = env::current_dir()?;
    xtask::seal_runner(&root, output)?;
    xtask::source_archive(None, ambient.environment()?)?;
    preflight_native_release(TARGET, None)?;
    let build = xtask::stage_target(
        TARGET,
        release_environment(ambient),
        signing.as_ref(),
        None,
        xtask::AppOrigin::Compile,
        true,
        output,
    )?;
    if let Some(directory) = destination {
        xtask::place_executable(&build.executable, &directory, output)?;
    }
    Ok(())
}
#[cfg(not(target_arch = "wasm32"))]
fn run_share_darwin(arguments: Vec<OsString>, output: &mut impl io::Write) -> CommandResult {
    let [executable, identity_flag, identity, profile_flag, profile] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    if identity_flag != OsStr::new("--identity") || profile_flag != OsStr::new("--notary-profile") {
        eprintln!("{}", help());
        return Err(usage_error().into());
    }
    let (Some(identity), Some(profile)) = (identity.to_str(), profile.to_str()) else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let signing = dist::DarwinSigning::new(
        dist::DeveloperIdentity::new(identity)?,
        dist::NotaryProfile::new(profile)?,
    );
    xtask::share_darwin(&xtask::ShareDarwinRequest::new(executable, signing), output)
        .map_err(Into::into)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_sign_staged_darwin(arguments: Vec<OsString>, output: &mut impl io::Write) -> CommandResult {
    let [
        input,
        destination,
        identity_flag,
        identity,
        profile_flag,
        profile,
    ] = arguments.as_slice()
    else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    if identity_flag != OsStr::new("--identity") || profile_flag != OsStr::new("--notary-profile") {
        eprintln!("{}", help());
        return Err(usage_error().into());
    }
    let (Some(identity), Some(profile)) = (identity.to_str(), profile.to_str()) else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let signing = dist::DarwinSigning::new(
        dist::DeveloperIdentity::new(identity)?,
        dist::NotaryProfile::new(profile)?,
    );
    xtask::sign_staged_darwin(Path::new(input), Path::new(destination), signing, output)
        .map_err(Into::into)
}
#[cfg(not(target_arch = "wasm32"))]
fn run_finalize_staged_darwin(
    arguments: Vec<OsString>,
    output: &mut impl io::Write,
) -> CommandResult {
    let [input, signed_native, destination] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    xtask::finalize_staged_darwin(
        Path::new(input),
        Path::new(signed_native),
        Path::new(destination),
        output,
    )
    .map_err(Into::into)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_verify_staged_darwin(arguments: Vec<OsString>) -> CommandResult {
    let [stage] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    xtask::verify_staged_darwin(Path::new(stage)).map_err(Into::into)
}

fn run_prove_staged_target(arguments: Vec<OsString>, output: &mut impl io::Write) -> CommandResult {
    let [target] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let target = match target.to_str() {
        Some("x86_64-unknown-linux-musl") => wire::manifest::ReleaseTarget::X86_64UnknownLinuxMusl,
        Some("aarch64-apple-darwin") => wire::manifest::ReleaseTarget::Aarch64AppleDarwin,
        _ => {
            eprintln!("{}", help());
            return Err(usage_error().into());
        }
    };
    xtask::prove_staged_target(target, output)
        .map(|_| ())
        .map_err(Into::into)
}

fn is_hosted_release_command(command: &OsStr) -> bool {
    command == OsStr::new("stage-hosted-release")
        || command == OsStr::new("admit-hosted-release-notes")
        || command == OsStr::new("dispatch-hosted-release")
        || command == OsStr::new("prepare-hosted-release")
        || command == OsStr::new("publish-prepared-release")
}

fn run_hosted_release_command(
    command: &OsStr,
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
    error_output: &mut impl io::Write,
) -> CommandResult {
    match command.to_str().expect("exact command is Unicode") {
        "stage-hosted-release" => run_hosted_release(arguments, ambient, output, error_output),
        "admit-hosted-release-notes" => run_admit_hosted_release_notes(arguments, output),
        "dispatch-hosted-release" => release_cli::run_dispatch_hosted_release(arguments, output),
        "prepare-hosted-release" => run_prepare_hosted_release(arguments, ambient, output),
        "publish-prepared-release" => run_publish_prepared_release(arguments, output),
        _ => unreachable!("predicate admits only hosted release commands"),
    }
}

fn run_hosted_release(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
    error_output: &mut impl io::Write,
) -> CommandResult {
    let [run_id] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let attach =
        xtask::Attach::run(run_id.to_str().ok_or_else(usage_error)?).ok_or_else(usage_error)?;
    xtask::hosted_release_stage(attach, &cross_host(ambient)?, output, error_output)
        .map_err(Into::into)
}

/// The environments a hosted Windows release stage cross-builds its bundle
/// under.
fn cross_host(ambient: &Ambient) -> Result<xtask::CrossHost, Box<dyn std::error::Error>> {
    Ok(xtask::CrossHost {
        release: release_environment(ambient),
        ambient: ambient.environment()?,
    })
}

fn run_admit_hosted_release_notes(
    arguments: Vec<OsString>,
    output: &mut impl io::Write,
) -> CommandResult {
    let [record, commit, identity] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let commit = commit.to_str().ok_or_else(usage_error)?;
    let identity = identity.to_str().ok_or_else(usage_error)?;
    let notes = xtask::admit_hosted_release_notes(Path::new(record), commit, identity)?;
    writeln!(
        output,
        "admitted release notes {} for {}",
        notes.identity, notes.release_commit
    )
    .map_err(Into::into)
}

fn run_prepare_hosted_release(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    let arguments = arguments
        .iter()
        .map(|argument| argument.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(usage_error)?;
    let request = match arguments.as_slice() {
        ["--notes", notes] => xtask::PrepareRequest::New {
            notes: PathBuf::from(notes),
        },
        ["--admitted-notes", notes] => xtask::PrepareRequest::NewAdmitted {
            notes: PathBuf::from(notes),
        },
        [commit, "--notes", notes] if !commit.starts_with('-') => xtask::PrepareRequest::Resume {
            commit: (*commit).to_owned(),
            notes: PathBuf::from(notes),
        },
        [commit, "--admitted-notes", notes] if !commit.starts_with('-') => {
            xtask::PrepareRequest::ResumeAdmitted {
                commit: (*commit).to_owned(),
                notes: PathBuf::from(notes),
            }
        }
        ["--abandon", commit] => xtask::PrepareRequest::Abandon((*commit).to_owned()),
        _ => {
            eprintln!("{}", help());
            return Err(usage_error().into());
        }
    };
    xtask::prepare_hosted_release(
        &request,
        &cross_host(ambient)?,
        output,
        &mut command_errors(),
    )
    .map_err(Into::into)
}

fn run_publish_prepared_release(
    arguments: Vec<OsString>,
    output: &mut impl io::Write,
) -> CommandResult {
    let [commit, flag, notes] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    if flag != OsStr::new("--admitted-notes") {
        eprintln!("{}", help());
        return Err(usage_error().into());
    }
    let commit = commit.to_str().ok_or_else(usage_error)?;
    xtask::publish_prepared_release(commit, Path::new(notes), output).map_err(Into::into)
}

fn run_windows_msvc(ambient: &Ambient, output: &mut impl io::Write) -> CommandResult {
    xtask::windows_msvc(&ambient.environment()?, output)
        .map(|_| ())
        .map_err(Into::into)
}

fn run_windows_cross(ambient: &Ambient, output: &mut impl io::Write) -> CommandResult {
    xtask::windows_cross(
        &release_environment(ambient),
        &ambient.environment()?,
        output,
        &mut command_errors(),
    )
    .map_err(Into::into)
}

#[derive(Debug)]
struct UsageError;

impl std::fmt::Display for UsageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("invalid developer xtask invocation")
    }
}

impl std::error::Error for UsageError {}

fn usage_error() -> UsageError {
    UsageError
}

fn run_install(arguments: Vec<OsString>, ambient: &Ambient) -> ExitCode {
    let Some(mut request) = install_request(&arguments) else {
        eprintln!("{}", help());
        return ExitCode::from(USAGE_EXIT);
    };
    request.lane = ambient
        .get(wire::SpiceVariable::Lane.as_str())
        .map(OsStr::to_os_string);
    request.resident = spice::cargo_isolation::ResidentLaunchEnvironment::derive(
        ambient.variables().iter().cloned(),
    );
    let mut output = command_output();
    match xtask::refresh(&request, &release_environment(ambient), &mut output) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Read one `spice dev xtask -- install` invocation, or refuse it.
fn install_request(arguments: &[OsString]) -> Option<xtask::RefreshRequest> {
    let mut request = xtask::RefreshRequest {
        restart: true,
        // Worktree dSYMs exist only on macOS; elsewhere the bare command
        // publishes without them instead of refusing.
        symbols: cfg!(target_os = "macos"),
        ..xtask::RefreshRequest::default()
    };
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str()? {
            "--release" => request.release = true,
            "--no-symbols" => request.symbols = false,
            "--no-resident" => request.restart = false,
            "--host" => request.host = Some(arguments.next()?.to_str()?.to_owned()),
            "--port" => request.port = Some(arguments.next()?.to_str()?.parse().ok()?),
            "--" => {
                request.up_arguments.extend(arguments.cloned());
                break;
            }
            _ => return None,
        }
    }
    Some(request)
}

fn build_cache_request(arguments: &[OsString]) -> Option<xtask::BuildCacheRequest> {
    let mut request = xtask::BuildCacheRequest::default();
    let mut mode = None;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str()? {
            "--dry-run" => {
                if mode.replace(false).is_some() {
                    return None;
                }
                request.apply = false;
            }
            "--apply" => {
                if mode.replace(true).is_some() {
                    return None;
                }
                request.apply = true;
            }
            "--max-bytes" => {
                request.max_bytes =
                    Some(xtask::parse_byte_quantity(arguments.next()?.to_str()?).ok()?);
            }
            "--free-space-floor" => {
                request.free_space_floor =
                    Some(xtask::parse_byte_quantity(arguments.next()?.to_str()?).ok()?);
            }
            "--retain-live-worktrees" => {
                request.retain_live_worktrees = arguments.next()?.to_str()?.parse().ok()?;
            }
            _ => return None,
        }
    }
    Some(request)
}

fn run_windows_hosted(mut arguments: Vec<OsString>) -> ExitCode {
    if arguments.first().is_some_and(|argument| argument == "--") {
        arguments.remove(0);
    }
    let mut stdout = command_output();
    let mut stderr = command_errors();
    match xtask::windows_hosted(arguments, &mut stdout, &mut stderr) {
        Ok(execution) => {
            u8::try_from(execution.exit_code()).map_or_else(|_| ExitCode::FAILURE, ExitCode::from)
        }
        Err(error) => {
            let _ = writeln!(stderr, "{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "macos")]
fn run_windows_guest(arguments: Vec<OsString>, ambient: &Ambient) -> ExitCode {
    let mut stdout = command_output();
    let mut stderr = command_errors();
    let lane = match ambient.get(wire::SpiceVariable::Lane.as_str()) {
        Some(value) => match value.to_str().and_then(|value| value.parse().ok()) {
            Some(lane) => Some(lane),
            None => {
                let _ = writeln!(stderr, "windows-guest: SPICE_LANE is not a canonical UUID");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    match xtask::windows_guest(arguments, lane, &mut stdout, &mut stderr) {
        Ok(code) => u8::try_from(code).map_or_else(|_| ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            let _ = writeln!(stderr, "{error}");
            ExitCode::from(error.exit_code())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_source_archive(arguments: Vec<OsString>, ambient: &Ambient) -> CommandResult {
    let output = match arguments.as_slice() {
        [] => None,
        [output] => Some(Path::new(output)),
        _ => {
            eprintln!("{}", help());
            return Err(usage_error().into());
        }
    };
    xtask::source_archive(output, ambient.environment()?).map_err(Into::into)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_release_inputs(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
) -> CommandResult {
    let [directory] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    xtask::release_inputs(
        Path::new(directory),
        &release_environment(ambient),
        ambient.environment()?,
        output,
    )
    .map(|_| ())
    .map_err(Into::into)
}

fn run_declare_native_stage(arguments: Vec<OsString>) -> CommandResult {
    let [target, root] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let target = target.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "native target is not Unicode")
    })?;
    windows_execution::hosted::declare_native_stage(target, Path::new(root)).map_err(Into::into)
}

fn preflight_native_release(
    target: &str,
    proof_runner: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    if target != "aarch64-apple-darwin" {
        return Ok(());
    }
    let repository = spice::repository::Repository::discover(Path::new("."))?;
    let runner = match proof_runner {
        Some(runner) => PathBuf::from(runner),
        None => spice::config::load_repository(&repository, &[])?
            .root()
            .proof()
            .runner()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    concat!(
                        "proof.runner is required before Darwin release staging; ",
                        "seal and bind this worktree's runner with ",
                        "dist/proof-runner/build.sh or run seal-darwin"
                    ),
                )
            })?
            .as_path()
            .to_path_buf(),
    };
    let deadlines = Deadlines::new(
        Duration::from_secs(60),
        Duration::from_secs(10),
        Duration::from_secs(10),
    )?;
    let limits = proof::Limits::new(deadlines, Duration::from_secs(5), 1024 * 1024)?;
    let admitted = proof::NativeRunner::attest(&runner, repository.worktree_root(), limits)
        .map_err(|error| runner_refused(&runner, &error))?;
    admitted
        .preflight()
        .map_err(|error| runner_refused(&runner, &error))?;
    Ok(())
}

/// Name the selected runner in its refusal: the runner's own stderr already
/// names its sealed commit, the observed HEAD, and the reseal command.
fn runner_refused(runner: &Path, error: &proof::NativeError) -> io::Error {
    io::Error::other(format!(
        "proof.runner {} selected for this worktree refused: {error}",
        runner.display()
    ))
}

/// Capture this process's environment once; `main` threads it to every reader.
#[expect(
    clippy::disallowed_methods,
    reason = "the xtask binary's single capture of its process environment"
)]
fn capture_ambient() -> Ambient {
    Ambient::new(env::vars_os())
}

fn release_environment(ambient: &Ambient) -> xtask::ReleaseEnvironment {
    let read = |name: &str| ambient.get(name).map(OsStr::to_os_string);
    xtask::ReleaseEnvironment {
        path: read("PATH"),
        home: read("HOME"),
        cargo_home: read("CARGO_HOME"),
        rustup_home: read("RUSTUP_HOME"),
        rustup_toolchain: read("RUSTUP_TOOLCHAIN"),
        temporary: read("TMPDIR"),
        temp: read("TEMP"),
        tmp: read("TMP"),
        system_root: read("SystemRoot"),
        path_ext: read("PATHEXT"),
        trunk_offline: read("TRUNK_OFFLINE"),
        cc: read("CC"),
        cxx: read("CXX"),
        include: read("INCLUDE"),
        lib: read("LIB"),
        sdk_root: read("SDKROOT"),
        developer_dir: read("DEVELOPER_DIR"),
        cargo_target_dir: read("CARGO_TARGET_DIR"),
        rustc: read("RUSTC"),
        build_rustc: read("CARGO_BUILD_RUSTC"),
        stage_root: read("SPICE_HOSTED_STAGE"), // env-policy: allow
        source_archive: read("SPICE_SOURCE_ARCHIVE"), // env-policy: allow
        linux_stage: read("SPICE_LINUX_STAGE"), // env-policy: allow
        release_canvas: read("SPICE_RELEASE_CANVAS"), // env-policy: allow
        release_app: read("SPICE_RELEASE_APP"), // env-policy: allow
        sealed_target: read("SPICE_SEALED_TARGET"), // env-policy: allow
    }
}

#[cfg(test)]
mod tests {
    use super::{command_errors, command_output, install_request};
    use std::ffi::OsString;
    use std::io::Write as _;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn worker_threads_write_while_command_writers_are_live() {
        let mut output = command_output();
        let mut errors = command_errors();
        output.flush().expect("command output flushes");
        errors.flush().expect("command errors flush");
        let (written, received) = mpsc::channel();
        // Explicit handles: the test harness redirects print macros away from
        // the process streams, so only these take the locks production
        // diagnostics contend for.
        std::thread::spawn(move || {
            std::io::stderr()
                .write_all(b"")
                .expect("worker diagnostics write");
            std::io::stdout()
                .write_all(b"")
                .expect("worker output writes");
            let _ = written.send(());
        });
        assert!(
            received.recv_timeout(Duration::from_secs(10)).is_ok(),
            "a worker thread blocked on a stream lock the command holds"
        );
    }

    #[test]
    fn install_forwards_every_argument_after_its_delimiter_to_up() {
        let arguments = [
            "--release",
            "--",
            "--host",
            "0.0.0.0",
            "--allow-insecure-bind",
            "--open",
        ]
        .map(OsString::from);

        let request = install_request(&arguments).expect("install arguments parse");

        assert!(request.release);
        assert_eq!(
            request.up_arguments,
            ["--host", "0.0.0.0", "--allow-insecure-bind", "--open"].map(OsString::from)
        );
    }
}
