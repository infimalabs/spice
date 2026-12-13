//! Resident-owned completion of remote Git steps.

use super::*;
use crate::resident::launch_runtime::remote::{Authority, Completion};

/// What one settled step still owes the live loop.
pub(super) enum Settled {
    /// A command answered its requests, or waits on a further step; a released
    /// lifecycle owes this reconciliation witness.
    Command(Option<lifecycle::ReconciliationWitness>),
    Automatic,
}

pub(super) async fn accept(
    command_surface: &command_surface::Surface<'_>,
    seats: &mut Seats,
    wakes: &mut Wakes,
    controls: &mut Controls,
    diagnostic: &mut dyn io::Write,
    completed: Completion,
) -> CommandResult<()> {
    let settled = settle(
        command_surface,
        seats,
        &mut wakes.lifecycle,
        &mut wakes.launches,
        controls,
        diagnostic,
        completed,
    )
    .await;
    wakes.release_held_timers(command_surface, seats, diagnostic)?;
    match settled {
        Settled::Command(witness) => {
            if let Some(witness) = witness {
                wakes.reconciliation.request(witness);
            }
            wakes.settle_for_control(command_surface, seats, diagnostic)
        }
        Settled::Automatic => wakes.reconcile(command_surface, seats, diagnostic),
    }
}

/// Settle one finished step. A command dispatches again with the result and
/// answers every request waiting on it, unless the new pass waits on a
/// further step; an automatic claim keeps the result for its lane's next
/// attempt.
pub(super) async fn settle(
    command_surface: &command_surface::Surface<'_>,
    seats: &mut Seats,
    lifecycle: &mut lifecycle::Runtime,
    launches: &mut super::super::launch_runtime::Runtime,
    controls: &mut Controls,
    diagnostic: &mut dyn io::Write,
    completed: Completion,
) -> Settled {
    let (requests, lifecycle_released) = match completed.authority {
        Authority::Command {
            requests,
            lifecycle_released,
        } => (requests, lifecycle_released),
        Authority::Automatic(lane) => {
            lifecycle.finish_remote(lane, completed.finished, diagnostic);
            return Settled::Automatic;
        }
    };
    let (command, epoch) = (requests[0].command().id(), requests[0].command().epoch());
    let dispatched =
        command_surface.dispatch_finished(seats, requests[0].command(), completed.finished);
    let (outcome, effects) = match dispatched {
        CommandDispatch::Complete { outcome, effects } => (outcome, effects),
        CommandDispatch::Remote(step) => {
            let authority = Authority::Command {
                requests,
                lifecycle_released,
            };
            launches.remote.submit(step, authority);
            return Settled::Command(None);
        }
        CommandDispatch::Launch(_) => {
            unreachable!("only board commands wait on a remote step, and none launches")
        }
    };
    controls.live_changes.owe(effects.live_changes);
    for lane in effects.inbox_lanes {
        controls.inbox_deliveries.insert(lane);
    }
    let witness = lifecycle_released.then(|| {
        let position = match &outcome {
            Outcome::Reply(reply) => Some(reply.position),
            Outcome::Refusal(_) | Outcome::Fault(_) => None,
        };
        lifecycle::ReconciliationWitness::new(command, epoch, position)
    });
    for request in requests {
        control_dispatch::complete_response(request, outcome.clone()).await;
    }
    Settled::Command(witness)
}
