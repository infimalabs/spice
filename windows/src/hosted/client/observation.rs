//! Bounded provider watcher recovery.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use super::{
    Cancellation, CapturedStdout, HostedRun, RunAuthority, VisibleOperation, WatchEvent,
    WindowsHostedError, attach, ownership, provider_command, quota, successful_text,
    visible_command,
};

/// Watcher restarts admitted while the provider reports the run unfinished.
pub(super) const WATCH_RESUMES: u32 = 16;

/// Seconds between watcher polls. Every poll spends shared provider API quota,
/// and exhausting it ends every watcher on the account at once.
pub(super) const WATCH_INTERVAL_SECONDS: u64 = 30;
/// Longest one watcher process may own observation before exact-state refresh.
pub(super) const WATCH_REFRESH_SECONDS: u64 = 4 * 60;

/// What the provider's run state asks of a client whose watcher exited
/// unsuccessfully.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Resume {
    Watch,
    Complete,
    Failed,
    Detach,
}

pub(super) fn resume_action(status: &str, conclusion: &str, resumes: u32) -> Resume {
    match (status, conclusion) {
        ("completed", "success") => Resume::Complete,
        ("completed", _) => Resume::Failed,
        _ if resumes < WATCH_RESUMES => Resume::Watch,
        _ => Resume::Detach,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WatchObservation {
    Running,
    Refresh,
    Exited { success: bool, code: Option<i32> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WatchAction {
    Wait,
    Refresh,
    Complete(Option<i32>),
    Cancel,
    Failed(Option<i32>),
}

pub(super) fn watch_action(cancel_requested: bool, observation: WatchObservation) -> WatchAction {
    if cancel_requested {
        return WatchAction::Cancel;
    }
    match observation {
        WatchObservation::Running => WatchAction::Wait,
        WatchObservation::Refresh => WatchAction::Refresh,
        WatchObservation::Exited {
            success: true,
            code,
        } => WatchAction::Complete(code),
        WatchObservation::Exited {
            success: false,
            code,
        } => WatchAction::Failed(code),
    }
}

/// Why one watcher yielded to exact provider-state observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WatchEnd {
    Refresh,
    Exited(Option<i32>),
}

#[derive(Deserialize)]
pub(super) struct RunState {
    pub(super) status: String,
    pub(super) conclusion: Option<String>,
}

pub(super) fn watch_recovery(end: WatchEnd, state: &RunState, resumes: u32) -> (Resume, u32) {
    let conclusion = state.conclusion.as_deref().unwrap_or_default();
    let action = resume_action(&state.status, conclusion, resumes);
    let resumes = if action == Resume::Watch && matches!(end, WatchEnd::Exited(_)) {
        resumes + 1
    } else {
        resumes
    };
    (action, resumes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StateErrorAction {
    Refuse,
    ProbeQuota,
}

pub(super) fn state_error_action(error: &WindowsHostedError) -> StateErrorAction {
    if matches!(error, WindowsHostedError::Deadline { .. }) {
        StateErrorAction::Refuse
    } else {
        StateErrorAction::ProbeQuota
    }
}

/// Observe the run to its end. A watcher exit is not the run's: the client
/// asks the provider, restarts the watcher while the run is unfinished, waits
/// out a spent provider quota, and detaches without touching the run once it
/// cannot observe it otherwise.
pub(super) fn watch_run(
    run: &HostedRun<'_>,
    authority: &RunAuthority,
    cancellation: &Cancellation,
) -> Result<(), WindowsHostedError> {
    let run_id = authority.run_id();
    let phase = run.run_title_prefix.trim_end_matches(" · ");
    let detached = |reason| WindowsHostedError::Detached {
        run_id,
        reason: Box::new(reason),
    };
    let mut resumes = 0;
    eprintln!("{phase}: observing hosted provider run {run_id}");
    loop {
        let end = watch_once(run.root, run.repository, authority, cancellation)?;
        let state = match run_state(run.root, run.repository, run_id, phase) {
            Ok(state) => state,
            Err(error) => match state_error_action(&error) {
                StateErrorAction::Refuse => return Err(error),
                StateErrorAction::ProbeQuota => {
                    match quota::spent_until(run.root, Some(run_id), phase)? {
                        Some(reset) => {
                            eprintln!(
                                "{phase}: provider run {run_id} watcher yielded as {end:?}; shared quota is spent, waiting for reset at {reset}"
                            );
                            quota::await_reset(run.root, authority, reset, cancellation)?;
                            continue;
                        }
                        None => {
                            eprintln!(
                                "{phase}: provider run {run_id} exact-state refresh failed after {end:?}: {error}"
                            );
                            return Err(detached(error));
                        }
                    }
                }
            },
        };
        let conclusion = state.conclusion.as_deref().unwrap_or_default();
        let (action, next_resumes) = watch_recovery(end, &state, resumes);
        match action {
            Resume::Watch => {
                match end {
                    WatchEnd::Refresh => eprintln!(
                        "{phase}: provider run {run_id} remains {:?}; refreshed its local watcher",
                        state.status
                    ),
                    WatchEnd::Exited(code) => eprintln!(
                        "{phase}: provider run {run_id} remains {:?} after watcher exit {code:?}; restarting watcher {}/{}",
                        state.status, next_resumes, WATCH_RESUMES
                    ),
                }
                resumes = next_resumes;
            }
            Resume::Complete => {
                eprintln!("{phase}: provider run {run_id} completed successfully");
                return Ok(());
            }
            Resume::Failed => {
                eprintln!(
                    "{phase}: provider run {run_id} completed with conclusion {conclusion:?}"
                );
                return Err(WindowsHostedError::Concluded {
                    run_id,
                    conclusion: conclusion.to_owned(),
                    jobs: failed_jobs(run.root, run.repository, run_id, phase).map_err(Box::new),
                });
            }
            Resume::Detach => {
                let error = WindowsHostedError::ProviderResponse(format!(
                    "its watcher exited {} times while the run stayed {}",
                    WATCH_RESUMES + 1,
                    state.status
                ));
                eprintln!("{phase}: provider run {run_id} observation detached: {error}");
                return Err(detached(error));
            }
        }
    }
}

fn run_state(
    root: &Path,
    repository: &str,
    run_id: u64,
    phase: &str,
) -> Result<RunState, WindowsHostedError> {
    let state = visible_command(
        root,
        "gh",
        [
            OsString::from("run"),
            OsString::from("view"),
            OsString::from(run_id.to_string()),
            OsString::from("--repo"),
            OsString::from(repository),
            OsString::from("--json"),
            OsString::from("status,conclusion"),
        ],
        VisibleOperation::new(phase, "workflow state", CapturedStdout::Protocol).with_run(run_id),
        |output| successful_text("workflow state", output),
    )?;
    serde_json::from_str(&state).map_err(WindowsHostedError::Decode)
}

/// One job of a concluded provider run that did not succeed, with the
/// provider's check-run annotations for it as `level: message`.
#[derive(Debug)]
pub struct FailedJob {
    pub id: u64,
    pub name: String,
    pub conclusion: String,
    pub annotations: Vec<String>,
}

pub(super) fn display_concluded(
    formatter: &mut fmt::Formatter<'_>,
    run_id: u64,
    conclusion: &str,
    jobs: &Result<Vec<FailedJob>, Box<WindowsHostedError>>,
) -> fmt::Result {
    write!(
        formatter,
        "hosted provider run {run_id} concluded {conclusion:?}"
    )?;
    let jobs = match jobs {
        Ok(jobs) => jobs,
        Err(error) => return write!(formatter, "; its job evidence is unreadable: {error}"),
    };
    for job in jobs {
        write!(
            formatter,
            "; job {} {:?} concluded {:?}",
            job.id, job.name, job.conclusion
        )?;
        if job.annotations.is_empty() {
            formatter.write_str(" with no annotations")?;
        } else {
            write!(formatter, ": {}", job.annotations.join(" | "))?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct RunJobs {
    jobs: Vec<RunJob>,
}

#[derive(Deserialize)]
struct RunJob {
    id: u64,
    name: String,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Annotation {
    annotation_level: String,
    message: String,
}

/// Each job of a concluded run that did not succeed, with the provider's
/// check-run annotations for it: the provider's own account of why.
fn failed_jobs(
    root: &Path,
    repository: &str,
    run_id: u64,
    phase: &str,
) -> Result<Vec<FailedJob>, WindowsHostedError> {
    let jobs = attach::api(
        root,
        phase,
        Some(run_id),
        format!("repos/{repository}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"),
    )?;
    job_evidence(jobs, |job_id| {
        attach::api(
            root,
            phase,
            Some(run_id),
            format!("repos/{repository}/check-runs/{job_id}/annotations?per_page=100"),
        )
    })
}

/// Select the jobs that did not succeed and attach each one's annotations.
/// Unfinished, successful, skipped, and neutral jobs carry no failure.
pub(super) fn job_evidence(
    jobs: RunJobs,
    mut annotations: impl FnMut(u64) -> Result<Vec<Annotation>, WindowsHostedError>,
) -> Result<Vec<FailedJob>, WindowsHostedError> {
    jobs.jobs
        .into_iter()
        .filter_map(|job| match job.conclusion {
            Some(conclusion)
                if !matches!(conclusion.as_str(), "success" | "skipped" | "neutral") =>
            {
                Some((job.id, job.name, conclusion))
            }
            _ => None,
        })
        .map(|(id, name, conclusion)| {
            let annotations = annotations(id)?
                .into_iter()
                .map(|annotation| {
                    format!("{}: {}", annotation.annotation_level, annotation.message)
                })
                .collect();
            Ok(FailedJob {
                id,
                name,
                conclusion,
                annotations,
            })
        })
        .collect()
}

/// Run one provider watcher until it exits or cancellation arrives. An
/// explicit cancellation ends observation through [`ownership::interrupt`]:
/// only an owned run still exactly as dispatched is cancelled.
fn watch_once(
    root: &Path,
    repository: &str,
    authority: &RunAuthority,
    cancellation: &Cancellation,
) -> Result<WatchEnd, WindowsHostedError> {
    let run_id = authority.run_id();
    let launch = |source| WindowsHostedError::Detached {
        run_id,
        reason: Box::new(WindowsHostedError::Launch {
            program: "gh".to_owned(),
            source,
        }),
    };
    let mut child = provider_command(root, "gh")
        .args([
            OsString::from("run"),
            OsString::from("watch"),
            OsString::from(run_id.to_string()),
            OsString::from("--repo"),
            OsString::from(repository),
            OsString::from("--compact"),
            OsString::from("--interval"),
            OsString::from(WATCH_INTERVAL_SECONDS.to_string()),
            OsString::from("--exit-status"),
        ])
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(launch)?;
    let (events, receiver) = mpsc::channel();
    cancellation.wake(events.clone());
    let exit = sill::ProcessExitObserver::or_ended(child.id()).map_err(launch)?;
    thread::spawn(move || {
        let _ = events.send(match exit.wait() {
            Ok(()) => WatchEvent::Exited,
            Err(error) => WatchEvent::ObserverFailed(error),
        });
    });
    let mut refresh = false;
    loop {
        let observation = match child.try_wait().map_err(launch)? {
            None if refresh => WatchObservation::Refresh,
            None => WatchObservation::Running,
            Some(status) => WatchObservation::Exited {
                success: status.success(),
                code: status.code(),
            },
        };
        // Read after observing the watcher, so cancellation racing either its
        // exit or a refresh still ends observation through the run's authority.
        match watch_action(cancellation.requested(), observation) {
            WatchAction::Wait => {
                match receiver.recv_timeout(Duration::from_secs(WATCH_REFRESH_SECONDS)) {
                    Ok(WatchEvent::Exited) => {}
                    #[cfg(unix)]
                    Ok(WatchEvent::Cancel) => {}
                    Ok(WatchEvent::ObserverFailed(source)) => return Err(launch(source)),
                    Err(mpsc::RecvTimeoutError::Timeout) => refresh = true,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(launch(io::Error::other(
                            "the watcher's exit observer ended without a wake",
                        )));
                    }
                }
            }
            WatchAction::Refresh => {
                stop_watch(&mut child)?;
                return Ok(WatchEnd::Refresh);
            }
            WatchAction::Complete(code) => return Ok(WatchEnd::Exited(code)),
            WatchAction::Cancel => {
                stop_watch(&mut child)?;
                return Err(ownership::interrupt(root, authority));
            }
            WatchAction::Failed(code) => return Ok(WatchEnd::Exited(code)),
        }
    }
}

fn stop_watch(child: &mut Child) -> Result<(), WindowsHostedError> {
    match child.kill() {
        Ok(()) => {}
        Err(source) if source.kind() == io::ErrorKind::InvalidInput => {}
        Err(source) => {
            return Err(WindowsHostedError::Launch {
                program: "gh".to_owned(),
                source,
            });
        }
    }
    child
        .wait()
        .map(|_| ())
        .map_err(|source| WindowsHostedError::Launch {
            program: "gh".to_owned(),
            source,
        })
}
