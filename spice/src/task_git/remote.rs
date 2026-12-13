//! One remote Git step at a time, in the order the steps asked.
//!
//! A fetch or push holds the process's single remote turn while it runs, so
//! the resident's remote worker, an inline claim, and a launch advance never
//! race on remote-tracking refs or on the remote itself. Turns are tickets:
//! a waiter is admitted strictly after every step that asked before it.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

static TURNS: Turns = Turns::new();

/// The held remote turn; dropping it admits the next ticket.
pub(super) struct Turn<'a> {
    turns: &'a Turns,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.turns.lock().serving += 1;
        self.turns.advanced.notify_all();
    }
}

/// Wait for this process's remote turn.
pub(super) fn turn() -> Turn<'static> {
    TURNS.wait(TURNS.ticket())
}

struct Turns {
    state: Mutex<Tickets>,
    advanced: Condvar,
}

struct Tickets {
    issued: u64,
    serving: u64,
}

impl Turns {
    const fn new() -> Self {
        Self {
            state: Mutex::new(Tickets {
                issued: 0,
                serving: 0,
            }),
            advanced: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Tickets> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ticket(&self) -> u64 {
        let mut tickets = self.lock();
        let ticket = tickets.issued;
        tickets.issued += 1;
        ticket
    }

    fn wait(&self, ticket: u64) -> Turn<'_> {
        let tickets = self.lock();
        drop(
            self.advanced
                .wait_while(tickets, |tickets| tickets.serving != ticket)
                .unwrap_or_else(PoisonError::into_inner),
        );
        Turn { turns: self }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, mpsc};
    use std::thread;

    use super::Turns;

    #[test]
    fn remote_turns_run_one_at_a_time_in_ticket_order() {
        let turns = Turns::new();
        let held = turns.wait(turns.ticket());
        let tickets = [turns.ticket(), turns.ticket(), turns.ticket()];
        let (served, order) = mpsc::channel();
        let inside = Mutex::new(0_u32);
        thread::scope(|scope| {
            // Start the waiters in reverse so admission cannot follow spawn order.
            for &ticket in tickets.iter().rev() {
                let served = served.clone();
                let (turns, inside) = (&turns, &inside);
                scope.spawn(move || {
                    let _turn = turns.wait(ticket);
                    let concurrent = {
                        let mut inside = inside.lock().expect("counter");
                        *inside += 1;
                        *inside
                    };
                    served.send((ticket, concurrent)).expect("order");
                    *inside.lock().expect("counter") -= 1;
                });
            }
            drop(held);
        });
        drop(served);
        assert_eq!(
            order.iter().collect::<Vec<_>>(),
            tickets
                .iter()
                .map(|&ticket| (ticket, 1))
                .collect::<Vec<_>>()
        );
    }
}
