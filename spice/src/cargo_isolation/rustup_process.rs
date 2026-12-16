//! Rustup operations that are part of an unadmitted lane start.

use std::io;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use sill::{
    Argv, Cancellation, CancellationToken, CapturedOutput, Completion, Deadlines, Environment,
    ProcessGroup, Redaction, RestartDisposition, Spec, StdinPolicy, StreamPolicy, WaitPolicy,
};

const TOOLCHAIN_DEADLINE: Duration = Duration::from_secs(15);
const CLEANUP_DEADLINE: Duration = Duration::from_secs(2);
const TERMINATION_GRACE: Duration = Duration::from_millis(100);
const OUTPUT_LIMIT: usize = 256 * 1024;

/// Manual Cargo retains its own toolchain setup; a lane start cannot leave
/// Rustup running past rejection while it waits for discovery or installation.
pub(super) fn output(
    command: &mut Command,
    repository: &Path,
    cancellation: Option<&CancellationToken>,
) -> io::Result<Output> {
    let Some(cancellation) = cancellation else {
        return command.output();
    };
    if cancellation.is_cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "lane start rejected",
        ));
    }
    let capture = StreamPolicy::Capture {
        limit: OUTPUT_LIMIT,
    };
    let child = sill::spawn(Spec {
        argv: Argv::new(command.get_program(), command.get_args()).map_err(io::Error::other)?,
        cwd: command.get_current_dir().unwrap_or(repository).to_owned(),
        environment: Environment::new(
            command
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned()))),
        )
        .map_err(io::Error::other)?,
        group: ProcessGroup::New,
        deadlines: Deadlines::new(TOOLCHAIN_DEADLINE, CLEANUP_DEADLINE, CLEANUP_DEADLINE)
            .map_err(io::Error::other)?,
        wait: WaitPolicy::new(
            "lane Rustup preparation",
            Cancellation::Token(cancellation.clone()),
            RestartDisposition::Never,
        )
        .map_err(io::Error::other)?,
        output: sill::Output::new(StdinPolicy::Null, capture, capture),
        redaction: Redaction::All,
        grace: TERMINATION_GRACE,
    })
    .map_err(io::Error::other)?;
    let result = child.wait().map_err(io::Error::other)?;
    let status = match result.completion() {
        Completion::Exited(status) => *status,
        Completion::Cancelled(_) => return Err(io::ErrorKind::Interrupted.into()),
        Completion::TimedOut(_) => return Err(io::ErrorKind::TimedOut.into()),
    };
    Ok(Output {
        status,
        stdout: captured(result.stdout())?,
        stderr: captured(result.stderr())?,
    })
}

fn captured(output: Option<&CapturedOutput>) -> io::Result<Vec<u8>> {
    output
        .filter(|output| output.complete() && !output.truncated())
        .map(|output| output.bytes().to_vec())
        .ok_or_else(|| io::Error::other("Rustup output was incomplete"))
}
