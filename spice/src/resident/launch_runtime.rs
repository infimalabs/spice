//! Off-loop supervisor proof establishment, remote Git steps, and
//! resident-owned continuations.

use tokio::sync::mpsc;
use wire::CanonicalUuid;

use super::{CommandLaunch, CommandLaunchCompletion, CommandResult, lifecycle, supervisor};

pub(super) mod remote;

pub(super) enum Authority {
    Command {
        request: Box<serve::axum::ControlRequest>,
        completion: CommandLaunchCompletion,
        lane: CanonicalUuid,
        lifecycle_released: bool,
        command: CanonicalUuid,
        epoch: CanonicalUuid,
    },
    Automatic(lifecycle::PendingLaunch),
}

pub(super) struct Completion {
    pub(super) authority: Authority,
    pub(super) result: CommandResult<supervisor::Launch>,
}

pub(super) struct Runtime {
    sender: mpsc::UnboundedSender<Completion>,
    receiver: mpsc::UnboundedReceiver<Completion>,
    /// Spawned launches whose completion the loop has not received yet.
    in_flight: usize,
    /// The one worker that runs Git steps waiting on a remote.
    pub(super) remote: remote::Worker,
}

impl Runtime {
    pub(super) fn new() -> CommandResult<Self> {
        let remote = remote::Worker::start().map_err(|error| {
            super::environment_fault("resident::remote-worker-unavailable", &error.to_string())
        })?;
        Ok(Self::with_remote(remote))
    }

    pub(super) fn with_remote(remote: remote::Worker) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            sender,
            receiver,
            in_flight: 0,
            remote,
        }
    }

    /// Whether any spawned occupant is still owed its completion.
    pub(super) fn in_flight(&self) -> bool {
        self.in_flight > 0
    }

    pub(super) fn start_command(
        &mut self,
        launch: CommandLaunch,
        request: serve::axum::ControlRequest,
        lifecycle_released: bool,
        command: CanonicalUuid,
        epoch: CanonicalUuid,
    ) {
        self.start(
            launch.launch,
            Authority::Command {
                request: Box::new(request),
                completion: launch.completion,
                lane: launch.lane,
                lifecycle_released,
                command,
                epoch,
            },
        );
    }

    pub(super) fn start_automatic(
        &mut self,
        launch: supervisor::PendingLaunch,
        pending: lifecycle::PendingLaunch,
    ) {
        self.start(launch, Authority::Automatic(pending));
    }

    fn start(&mut self, launch: supervisor::PendingLaunch, authority: Authority) {
        let completed = self.sender.clone();
        self.in_flight += 1;
        tokio::task::spawn_blocking(move || {
            let result = launch.establish();
            let _resident_stopped = completed.send(Completion { authority, result });
        });
    }

    /// Receive the next launch completion; cancel-safe, so a losing `select!`
    /// arm neither drops a completion nor miscounts it.
    pub(super) async fn recv(&mut self) -> Completion {
        let completed = self.receiver.recv().await;
        self.received(completed)
    }

    /// Receive the next launch completion or finished remote step;
    /// cancel-safe like each receive it races.
    pub(super) async fn next(&mut self) -> Continuation {
        tokio::select! {
            completed = self.receiver.recv() => Continuation::Launch(self.received(completed)),
            completed = self.remote.recv() => Continuation::Remote(completed),
        }
    }

    fn received(&mut self, completed: Option<Completion>) -> Completion {
        self.in_flight -= 1;
        completed.expect("launch completion sender remains owned by its runtime")
    }
}

/// One off-loop continuation the live loop settles.
pub(super) enum Continuation {
    Launch(Completion),
    Remote(remote::Completion),
}
