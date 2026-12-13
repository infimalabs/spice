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

use std::cell::RefCell;
use std::fmt;

use wire::Outcome;
use wire::intent::CommandAnswer;

use super::read_guard::CompletionGit;

/// One dispatch's view of remote steps: the result it may consume and the
/// step it recorded instead.
#[derive(Default)]
pub(crate) struct RemoteSteps {
    finished: RefCell<Option<Finished>>,
    deferred: RefCell<Option<Step>>,
}

impl fmt::Debug for RemoteSteps {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RemoteSteps(..)")
    }
}

impl RemoteSteps {
    /// Offer a finished step to the next dispatch.
    pub(crate) fn offer(&self, finished: Finished) {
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
            StepResult::Completion(_) | StepResult::Claim(Err(_)) => Ok(()),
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
            StepResult::Claim(_) => None,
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
            StepResult::Completion(_) => None,
        }
    }
}

/// Run `work`, whose Git fetches or pushes, inline or as a resident step.
///
/// `inputs` names every input `work` reads, so a re-dispatch consumes a
/// finished result only when it would have run the very same work.
pub(in crate::board_command) fn step<T: StepOutput>(
    remote: Option<&RemoteSteps>,
    inputs: String,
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
        Some(finished) => remote.offer(finished),
        None => {}
    }
    *remote.deferred.borrow_mut() = Some(Step {
        key,
        work: Box::new(move || work().wrap()),
    });
    Err(super::environment_fault(
        "resident::remote-step-pending",
        "the command waits on its remote Git step",
    ))
}
