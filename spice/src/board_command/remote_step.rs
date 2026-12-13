//! Git work that waits on a remote, run where the resident schedules it.
//!
//! A board command reaches fetching or pushing Git work through [`step`].
//! Without [`RemoteSteps`] the work runs inline, as it always has. With them,
//! the command's first pass records the work as a [`Step`] and unwinds before
//! it writes anything. The resident runs the step on its remote worker, then
//! dispatches the same command again with the step's [`Finished`] result,
//! which the same [`step`] call returns in place of the work. A pass whose
//! inputs changed meanwhile records a fresh step instead, and the stale result
//! is abandoned.
//!
//! A publication's push cannot be taken back, so while its step is pending
//! the subjects its command witnessed are fenced: a command witnessing any of
//! them waits behind the step on a hold, and dispatches again only after the
//! publication has settled.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use wire::intent::CommandAnswer;
use wire::{CanonicalUuid, Outcome, TaskStamp, Witness};

use super::read_guard::CompletionGit;

/// One dispatch's view of remote steps: the result it may consume and the
/// step it recorded instead, beside the fences of pending publications.
#[derive(Default)]
pub(crate) struct RemoteSteps {
    finished: RefCell<Option<Finished>>,
    deferred: RefCell<Option<Step>>,
    /// The subjects each pending publication's command witnessed, by the key
    /// of the step it waits on.
    fences: RefCell<BTreeMap<String, Subjects>>,
}

impl fmt::Debug for RemoteSteps {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RemoteSteps(..)")
    }
}

impl RemoteSteps {
    /// Offer a finished step to the next dispatch. The publication it settles
    /// no longer fences anything.
    pub(crate) fn offer(&self, finished: Finished) {
        self.fences.borrow_mut().remove(&finished.key);
        *self.finished.borrow_mut() = Some(finished);
    }

    /// The step the last dispatch recorded instead of running it.
    pub(crate) fn take_deferred(&self) -> Option<Step> {
        self.deferred.borrow_mut().take()
    }

    /// A finished step the last dispatch did not consume.
    pub(crate) fn take_unconsumed(&self) -> Option<Finished> {
        self.finished.borrow_mut().take()
    }

    /// Whether a pending publication fences `task`.
    pub(crate) fn fences_task(&self, task: &TaskStamp) -> bool {
        self.fences
            .borrow()
            .values()
            .any(|fence| fence.tasks.contains(task))
    }

    /// When `command` witnesses a subject a pending publication fences,
    /// record a hold behind it and answer the pending fault its dispatch
    /// returns in place of running.
    pub(crate) fn hold(&self, command: &wire::AdmittedCommand) -> Option<Outcome<CommandAnswer>> {
        let subjects = Subjects::of(command);
        if !self
            .fences
            .borrow()
            .values()
            .any(|fence| fence.overlaps(&subjects))
        {
            return None;
        }
        *self.deferred.borrow_mut() = Some(Step {
            key: String::new(),
            work: Box::new(|| StepResult::Hold),
        });
        Some(pending())
    }
}

/// The tasks and lanes a command's witnesses bind.
#[derive(Default)]
struct Subjects {
    tasks: BTreeSet<TaskStamp>,
    lanes: BTreeSet<CanonicalUuid>,
}

impl Subjects {
    fn of(command: &wire::AdmittedCommand) -> Self {
        let mut subjects = Self::default();
        for witness in command.expected() {
            match witness {
                Witness::Task { task, .. }
                | Witness::Workflow { task, .. }
                | Witness::Completion { task, .. }
                | Witness::Claim { task, .. }
                | Witness::Lease { task, .. }
                | Witness::Deferral { task, .. }
                | Witness::Assignment { task, .. } => {
                    subjects.tasks.insert(task.clone());
                }
                Witness::Residency { lane, .. } => {
                    subjects.lanes.insert(*lane);
                }
                _ => {}
            }
        }
        subjects
    }

    fn overlaps(&self, other: &Self) -> bool {
        !self.tasks.is_disjoint(&other.tasks) || !self.lanes.is_disjoint(&other.lanes)
    }
}

/// Remote Git work recorded by a command's first pass, owning its inputs.
pub(crate) struct Step {
    key: String,
    work: Box<dyn FnOnce() -> StepResult + Send>,
}

impl Step {
    /// Run the work; this is where the remote waiting happens.
    pub(crate) fn run(self) -> Finished {
        Finished {
            result: (self.work)(),
            key: self.key,
        }
    }

    /// A step whose work is `work`, standing in for a remote.
    #[cfg(test)]
    pub(crate) fn substitute(work: impl FnOnce() + Send + 'static) -> Self {
        Self {
            key: String::new(),
            work: Box::new(move || {
                work();
                StepResult::Completion(Ok(CompletionGit {
                    parked: None,
                    published: None,
                }))
            }),
        }
    }
}

/// A step's result, awaiting the dispatch that consumes it.
pub(crate) struct Finished {
    key: String,
    result: StepResult,
}

impl Finished {
    /// Undo Git state prepared for a journal write that will not happen.
    pub(crate) fn abandon(self) -> Result<(), spice::task_git::Error> {
        match self.result {
            StepResult::Completion(Ok(CompletionGit {
                parked: Some(parked),
                ..
            })) => parked.rollback(),
            StepResult::Claim(Ok(prepared)) => prepared.rollback(),
            StepResult::Completion(_) | StepResult::Claim(Err(_)) | StepResult::Hold => Ok(()),
        }
    }

    /// The same step's result replaced by `result`, as a test's remote would
    /// have produced it.
    #[cfg(test)]
    pub(crate) fn completion_of(
        step: &Step,
        result: Result<CompletionGit, Outcome<CommandAnswer>>,
    ) -> Self {
        Self {
            key: step.key.clone(),
            result: StepResult::Completion(result),
        }
    }

    /// The same claim step's result replaced by `result`, as a test's remote
    /// would have produced it.
    #[cfg(test)]
    pub(crate) fn claim_of(
        step: &Step,
        result: Result<spice::task_git::ClaimPreparation, spice::task_git::Error>,
    ) -> Self {
        Self {
            key: step.key.clone(),
            result: StepResult::Claim(result),
        }
    }
}

pub(crate) enum StepResult {
    Completion(Result<CompletionGit, Outcome<CommandAnswer>>),
    Claim(Result<spice::task_git::ClaimPreparation, spice::task_git::Error>),
    /// A fenced command's turn behind the publication it waited on.
    Hold,
}

pub(in crate::board_command) trait StepOutput:
    Sized + Send + 'static
{
    fn wrap(self) -> StepResult;
    fn unwrap(result: StepResult) -> Option<Self>;
}

impl StepOutput for Result<CompletionGit, Outcome<CommandAnswer>> {
    fn wrap(self) -> StepResult {
        StepResult::Completion(self)
    }

    fn unwrap(result: StepResult) -> Option<Self> {
        match result {
            StepResult::Completion(result) => Some(result),
            StepResult::Claim(_) | StepResult::Hold => None,
        }
    }
}

impl StepOutput for Result<spice::task_git::ClaimPreparation, spice::task_git::Error> {
    fn wrap(self) -> StepResult {
        StepResult::Claim(self)
    }

    fn unwrap(result: StepResult) -> Option<Self> {
        match result {
            StepResult::Claim(result) => Some(result),
            StepResult::Completion(_) | StepResult::Hold => None,
        }
    }
}

/// Run `work`, whose Git fetches or pushes, inline or as a resident step.
///
/// `inputs` names every input `work` reads, so a re-dispatch consumes a
/// finished result only when it would have run the very same work. When
/// `work` publishes for `publisher`, a deferred step fences every subject
/// that command witnessed until the step is offered back.
pub(in crate::board_command) fn step<T: StepOutput>(
    remote: Option<&RemoteSteps>,
    inputs: String,
    publisher: Option<&wire::AdmittedCommand>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Outcome<CommandAnswer>> {
    let Some(remote) = remote else {
        return Ok(work());
    };
    let key = format!("{}{inputs}", std::any::type_name::<T>());
    let offered = remote.finished.borrow_mut().take();
    match offered {
        Some(finished) if finished.key == key => {
            return Ok(T::unwrap(finished.result).expect("a step key names its output type"));
        }
        Some(finished) => *remote.finished.borrow_mut() = Some(finished),
        None => {}
    }
    if let Some(publisher) = publisher {
        remote
            .fences
            .borrow_mut()
            .insert(key.clone(), Subjects::of(publisher));
    }
    *remote.deferred.borrow_mut() = Some(Step {
        key,
        work: Box::new(move || work().wrap()),
    });
    Err(pending())
}

fn pending() -> Outcome<CommandAnswer> {
    super::environment_fault(
        "resident::remote-step-pending",
        "the command waits on its remote Git step",
    )
}
