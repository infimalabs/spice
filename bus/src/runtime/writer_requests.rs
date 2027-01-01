//! One synchronous writer FIFO. An admission hook runs only once a request
//! has a place in the queue, before the writer can observe that request.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use kens::contention::{Observer, Reading, Report, Service};

pub(super) struct Sender<T>(Arc<Queue<T>>);
pub(super) struct Receiver<T>(Arc<Queue<T>>);

struct Queue<T> {
    state: Mutex<State<T>>,
    capacity: usize,
    senders: AtomicUsize,
    readable: Condvar,
    writable: Condvar,
}

struct State<T> {
    requests: VecDeque<T>,
    closed: bool,
    replay: Option<Observer>,
}

pub(super) fn channel<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity != 0, "a writer queue needs a buffer");
    let queue = Arc::new(Queue {
        state: Mutex::new(State {
            requests: VecDeque::with_capacity(capacity),
            closed: false,
            replay: None,
        }),
        capacity,
        senders: AtomicUsize::new(1),
        readable: Condvar::new(),
        writable: Condvar::new(),
    });
    (Sender(Arc::clone(&queue)), Receiver(queue))
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        let queue = Arc::clone(&self.0);
        queue.senders.fetch_add(1, Ordering::Relaxed);
        Self(queue)
    }
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriterRequestSender")
            .finish_non_exhaustive()
    }
}

impl<T> Sender<T> {
    pub(super) fn send(&self, request: T) -> Result<(), ()> {
        self.send_with(move |_| request)
    }

    pub(super) fn send_with(&self, admit: impl FnOnce(Option<&Observer>) -> T) -> Result<(), ()> {
        let queue = &self.0;
        let mut state = queue
            .writable
            .wait_while(queue.state.lock().expect("writer queue lock"), |state| {
                !state.closed && state.requests.len() == queue.capacity
            })
            .expect("writer queue lock");
        if state.closed {
            return Err(());
        }
        let request = admit(state.replay.as_ref());
        state.requests.push_back(request);
        drop(state);
        queue.readable.notify_one();
        Ok(())
    }

    pub(super) fn set_replay_observation(&self, enabled: bool) {
        let mut state = self.0.state.lock().expect("writer queue lock");
        if enabled {
            state.replay.get_or_insert_with(Observer::new);
        } else {
            state.replay = None;
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let queue = &self.0;
        if queue.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Pair the last departure with the receiver's check-and-sleep.
            let _state = queue.state.lock().unwrap_or_else(PoisonError::into_inner);
            queue.readable.notify_one();
        }
    }
}

impl<T> Receiver<T> {
    pub(super) fn begin_replay(&self, admitted: &Observer) -> Option<Service> {
        let state = self.0.state.lock().expect("writer queue lock");
        let observer = state
            .replay
            .as_ref()
            .filter(|current| current.same_scope(admitted))?;
        Some(observer.exclusive())
    }

    pub(super) fn accept_replay(&self, report: Report) -> Option<Reading> {
        let state = self.0.state.lock().expect("writer queue lock");
        state.replay.as_ref()?.accept(report)
    }

    pub(super) fn recv(&self) -> Option<T> {
        let queue = &self.0;
        let state = queue
            .readable
            .wait_while(queue.state.lock().expect("writer queue lock"), |state| {
                state.requests.is_empty() && queue.senders.load(Ordering::Acquire) != 0
            })
            .expect("writer queue lock");
        self.take(state).ok()
    }

    pub(super) fn try_recv(&self) -> Result<T, TryRecvError> {
        self.take(self.0.state.lock().expect("writer queue lock"))
    }

    /// Inspect only requests that have already secured an open FIFO slot.
    pub(super) fn any(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        self.0
            .state
            .lock()
            .expect("writer queue lock")
            .requests
            .iter()
            .any(predicate)
    }

    fn take(&self, mut state: MutexGuard<'_, State<T>>) -> Result<T, TryRecvError> {
        if let Some(request) = state.requests.pop_front() {
            drop(state);
            self.0.writable.notify_one();
            Ok(request)
        } else if self.0.senders.load(Ordering::Acquire) == 0 {
            Err(TryRecvError::Disconnected)
        } else {
            Err(TryRecvError::Empty)
        }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        let unread = std::mem::take(&mut state.requests);
        drop(state);
        self.0.writable.notify_all();
        drop(unread);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_queue_keeps_request_order_and_drains_before_disconnect() {
        let (send, receive) = channel(1);
        send.send(1).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || send.send_with(|_| 2).unwrap());
            assert_eq!(receive.recv(), Some(1));
            assert_eq!(receive.recv(), Some(2));
            assert_eq!(receive.recv(), None);
        });
    }

    #[test]
    fn on_writer_close_pending_requests_drop_and_admission_is_not_run() {
        let (send, receive) = channel(1);
        let (answer, pending) = std::sync::mpsc::channel::<()>();
        send.send(answer).unwrap();
        drop(receive);
        assert!(pending.recv().is_err());
        assert!(
            send.send_with(|_| panic!("closed writer cannot admit work"))
                .is_err()
        );
    }
}
