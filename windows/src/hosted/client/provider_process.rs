//! Deterministic bounds for provider and registry subprocesses.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::process::Output;
use std::time::Duration;

use super::WindowsHostedError;

const PROVIDER_RUNTIME: Duration = Duration::from_secs(5 * 60);
const OUTPUT_DRAIN: Duration = Duration::from_secs(10);
const REAP: Duration = Duration::from_secs(10);
const GRACE: Duration = Duration::from_secs(5);
const PROVIDER_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

pub(super) fn command<I>(
    root: &Path,
    program: &str,
    arguments: I,
) -> Result<Output, WindowsHostedError>
where
    I: IntoIterator<Item = OsString>,
{
    command_named(root, program, None, program, arguments)
}

pub(super) fn command_named<I>(
    root: &Path,
    operation: &str,
    run_id: Option<u64>,
    program: &str,
    arguments: I,
) -> Result<Output, WindowsHostedError>
where
    I: IntoIterator<Item = OsString>,
{
    bounded_command(root, operation, run_id, program, arguments, None)
}

pub(super) fn command_with_input_named<I>(
    root: &Path,
    operation: &str,
    run_id: Option<u64>,
    program: &str,
    arguments: I,
    input: Vec<u8>,
) -> Result<Output, WindowsHostedError>
where
    I: IntoIterator<Item = OsString>,
{
    bounded_command(
        root,
        operation,
        run_id,
        program,
        arguments,
        Some(input.as_slice()),
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "this provider process-launch boundary preserves the invoking tool environment"
)]
fn provider_environment() -> BTreeMap<OsString, OsString> {
    std::env::vars_os().collect()
}

fn bounded_command<I>(
    root: &Path,
    operation: &str,
    run_id: Option<u64>,
    program: &str,
    arguments: I,
    input: Option<&[u8]>,
) -> Result<Output, WindowsHostedError>
where
    I: IntoIterator<Item = OsString>,
{
    let arguments = arguments.into_iter().collect::<Vec<_>>();
    let command = std::iter::once(OsString::from(program))
        .chain(arguments.iter().cloned())
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let mut environment = provider_environment();
    environment.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    environment.insert(
        "GIT_SSH_COMMAND".into(),
        "ssh -o BatchMode=yes -o ConnectTimeout=5".into(),
    );
    environment.insert("GH_PROMPT_DISABLED".into(), "1".into());
    let configure = |detail: &dyn fmt::Display| {
        WindowsHostedError::ProviderResponse(format!(
            "cannot configure {operation} command {command:?}: {detail}"
        ))
    };
    let spec = sill::Spec {
        argv: sill::Argv::new(program, arguments).map_err(|error| configure(&error))?,
        cwd: root.to_path_buf(),
        environment: sill::Environment::new(environment).map_err(|error| configure(&error))?,
        group: sill::ProcessGroup::New,
        deadlines: sill::Deadlines::new(PROVIDER_RUNTIME, OUTPUT_DRAIN, REAP)
            .map_err(|error| configure(&error))?,
        wait: sill::WaitPolicy::new(
            operation,
            sill::Cancellation::Never,
            sill::RestartDisposition::Never,
        )
        .map_err(|error| configure(&error))?,
        output: sill::Output::new(
            if input.is_some() {
                sill::StdinPolicy::Pipe
            } else {
                sill::StdinPolicy::Null
            },
            sill::StreamPolicy::CaptureBounded {
                limit: PROVIDER_OUTPUT_LIMIT,
            },
            sill::StreamPolicy::CaptureBounded {
                limit: PROVIDER_OUTPUT_LIMIT,
            },
        ),
        redaction: sill::Redaction::None,
        grace: GRACE,
    };
    let mut running = sill::spawn(spec).map_err(|source| WindowsHostedError::Launch {
        program: command.clone(),
        source,
    })?;
    if let Some(input) = input {
        running
            .write_stdin(input)
            .map_err(WindowsHostedError::Output)?;
    }
    let outcome = running.wait().map_err(|error| {
        WindowsHostedError::ProviderResponse(format!(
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
        return Err(WindowsHostedError::ProviderResponse(format!(
            "{operation} command {command:?} exceeded its {PROVIDER_OUTPUT_LIMIT} byte output bound"
        )));
    }
    match outcome.completion() {
        sill::Completion::Exited(_) => Ok(Output {
            status,
            stdout,
            stderr,
        }),
        sill::Completion::TimedOut(_) => Err(WindowsHostedError::Deadline {
            operation: operation.to_owned(),
            command,
            run_id,
            seconds: PROVIDER_RUNTIME.as_secs(),
        }),
        sill::Completion::Cancelled(_) => Err(WindowsHostedError::ProviderResponse(format!(
            "{operation} command {command:?} was cancelled unexpectedly"
        ))),
    }
}

fn forward_failure_output(stdout: &[u8], stderr: &[u8]) -> Result<(), WindowsHostedError> {
    let mut stdout_writer = io::stdout().lock();
    let mut stderr_writer = io::stderr().lock();
    forward_failure_output_to(stdout, stderr, &mut stdout_writer, &mut stderr_writer)
}

pub(super) fn forward_failure_output_to(
    stdout: &[u8],
    stderr: &[u8],
    stdout_writer: &mut impl Write,
    stderr_writer: &mut impl Write,
) -> Result<(), WindowsHostedError> {
    stdout_writer
        .write_all(stdout)
        .map_err(WindowsHostedError::Output)?;
    stderr_writer
        .write_all(stderr)
        .map_err(WindowsHostedError::Output)
}
