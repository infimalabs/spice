//! The resident's one worker for Git steps that wait on a remote.
//!
//! Steps run one at a time, in the order the live loop submits them, on a
//! thread of their own; the loop keeps serving every other input meanwhile
//! and receives each result as one more ready input.

use std::collections::BTreeMap;
use std::sync::mpsc as std_mpsc;
use std::thread;

use tokio::sync::mpsc;
use wire::CanonicalUuid;

use crate::board_command::{Finished, Step};

/// How a request relates to the remote commands already waiting.
pub(in crate::resident) enum Attachment {
    Fresh(serve::axum::ControlRequest),
    Joined,
    Conflict(serve::axum::ControlRequest),
}

/// Who waits on a remote step's result.
pub(in crate::resident) enum Authority {
    /// One command's control requests: the first that deferred, then each
    /// retry of the same command that arrived while its step ran.
    Command {
        requests: Vec<serve::axum::ControlRequest>,
        lifecycle_released: bool,
    },
    /// The automatic claim for one vacant lane.
    Automatic(CanonicalUuid),
}

pub(in crate::resident) struct Completion {
    pub(in crate::resident) authority: Authority,
    pub(in crate::resident) finished: Finished,
}

pub(in crate::resident) struct Worker {
    steps: Option<std_mpsc::Sender<(u64, Step)>>,
    finished: mpsc::UnboundedReceiver<(u64, Finished)>,
    waiting: BTreeMap<u64, Authority>,
    issued: u64,
    thread: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub(in crate::resident) fn start() -> std::io::Result<Self> {
        let (steps, queue) = std_mpsc::channel::<(u64, Step)>();
        let (sender, finished) = mpsc::unbounded_channel();
        let thread = thread::Builder::new()
            .name("spice-remote-git".to_owned())
            .spawn(move || {
                for (ticket, step) in queue {
                    // An abandoned worker starts nothing more: no one will
                    // record a queued step's result.
                    if sender.is_closed() {
                        break;
                    }
                    if let Err(mpsc::error::SendError((_, finished))) =
                        sender.send((ticket, step.run()))
                    {
                        // The resident stopped receiving; nothing records
                        // this result, so undo what it prepared.
                        let _ = finished.abandon();
                    }
                }
            })?;
        Ok(Self {
            steps: Some(steps),
            finished,
            waiting: BTreeMap::new(),
            issued: 0,
            thread: Some(thread),
        })
    }

    /// Queue `step` behind every step already submitted.
    pub(in crate::resident) fn submit(&mut self, step: Step, authority: Authority) {
        self.issued += 1;
        self.waiting.insert(self.issued, authority);
        self.steps
            .as_ref()
            .expect("the step sender lives until the worker drops")
            .send((self.issued, step))
            .expect("the remote worker thread outlives its sender");
    }

    /// Join only the same principal's exact request to a pending result.
    pub(in crate::resident) fn attach(
        &mut self,
        request: serve::axum::ControlRequest,
    ) -> Attachment {
        let command = request.command().id();
        let waiting = self
            .waiting
            .values_mut()
            .find_map(|authority| match authority {
                Authority::Command { requests, .. } if requests[0].command().id() == command => {
                    Some(requests)
                }
                Authority::Command { .. } | Authority::Automatic(_) => None,
            });
        match waiting {
            Some(requests) => {
                let original = requests[0].command();
                let retry = request.command();
                if original.actor() != retry.actor()
                    || original.canonical_request() != retry.canonical_request()
                {
                    return Attachment::Conflict(request);
                }
                requests.push(request);
                Attachment::Joined
            }
            None => Attachment::Fresh(request),
        }
    }

    /// Whether any submitted step is still owed its completion.
    pub(in crate::resident) fn in_flight(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Receive the next finished step; cancel-safe, so a losing `select!` arm
    /// neither drops a result nor loses its authority.
    pub(in crate::resident) async fn recv(&mut self) -> Completion {
        let (ticket, finished) = self
            .finished
            .recv()
            .await
            .expect("the remote worker thread outlives its receiver");
        let authority = self
            .waiting
            .remove(&ticket)
            .expect("each finished step was submitted with its authority");
        Completion {
            authority,
            finished,
        }
    }
}

impl Drop for Worker {
    /// Let only the step already running finish, then abandon every result
    /// nobody will record; queued steps never start.
    fn drop(&mut self) {
        self.finished.close();
        drop(self.steps.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        while let Ok((_, finished)) = self.finished.try_recv() {
            let _ = finished.abandon();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn uuid(value: u128) -> CanonicalUuid {
        CanonicalUuid::new(uuid::Uuid::from_u128(value))
    }

    /// While the first step blocks, the submitting loop keeps going; each
    /// step then runs alone, and results return in submission order.
    #[test]
    fn steps_run_one_at_a_time_in_submission_order_off_the_loop() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let (release, gate) = std_mpsc::channel::<()>();
        let lanes = [uuid(1), uuid(2), uuid(3)];
        let mut worker = Worker::start().expect("the remote worker starts");
        let first = Arc::clone(&events);
        let blocked = Step::substitute(move || {
            first.lock().expect("events lock").push("first began");
            gate.recv().expect("the test releases the first step");
            first.lock().expect("events lock").push("first ended");
        });
        worker.submit(blocked, Authority::Automatic(lanes[0]));
        for (name, lane) in [("second", lanes[1]), ("third", lanes[2])] {
            let events = Arc::clone(&events);
            let step = Step::substitute(move || events.lock().expect("events lock").push(name));
            worker.submit(step, Authority::Automatic(lane));
        }
        assert!(worker.in_flight());
        release.send(()).expect("the first step waits on its gate");

        let settled = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test runtime builds")
            .block_on(async {
                let mut settled = Vec::new();
                for _ in lanes {
                    match worker.recv().await.authority {
                        Authority::Automatic(lane) => settled.push(lane),
                        Authority::Command { .. } => panic!("only automatic steps were submitted"),
                    }
                }
                settled
            });
        assert_eq!(settled, lanes);
        assert!(!worker.in_flight());
        assert_eq!(
            *events.lock().expect("events lock"),
            ["first began", "first ended", "second", "third"]
        );
    }

    /// Abandonment closes the result channel first, so the running step
    /// finishes unrecorded and the queued one never starts.
    #[test]
    fn an_abandoned_worker_never_starts_a_queued_step() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let (began, running) = std_mpsc::channel::<()>();
        let (release, gate) = std_mpsc::channel::<()>();
        let mut worker = Worker::start().expect("the remote worker starts");
        let first = Arc::clone(&events);
        let blocked = Step::substitute(move || {
            began.send(()).expect("the test watches the running step");
            gate.recv().expect("the test releases the running step");
            first.lock().expect("events lock").push("running ended");
        });
        worker.submit(blocked, Authority::Automatic(uuid(1)));
        let queued = Arc::clone(&events);
        let step = Step::substitute(move || queued.lock().expect("events lock").push("queued ran"));
        worker.submit(step, Authority::Automatic(uuid(2)));
        running.recv().expect("the first step starts");

        worker.finished.close();
        release
            .send(())
            .expect("the running step waits on its gate");
        drop(worker);

        assert_eq!(*events.lock().expect("events lock"), ["running ended"]);
    }
}
