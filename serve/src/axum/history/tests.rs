use std::sync::atomic::AtomicBool;
use std::task::Wake;

use super::*;

fn ready_slot(future: impl Future<Output = ScanSlot>) -> ScanSlot {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(slot) => slot,
        Poll::Pending => panic!("the oldest history request should be able to start"),
    }
}

fn check_waiting(request: &mut HistoryDemand) {
    let mut future = std::pin::pin!(request.start());
    assert!(
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
}

#[test]
fn changing_next_start_width_never_releases_slots_or_reorders_demand() {
    let limits = HistoryLimits::with(HistoryPolicy::Adaptive, 3);
    let mut first = limits.admit().unwrap();
    let first_slot = ready_slot(first.start());
    let foreground_a = limits.foreground();
    let foreground_b = limits.foreground();
    let mut oldest = limits.admit().unwrap();
    let mut abandoned = limits.admit().unwrap();
    check_waiting(&mut oldest);
    check_waiting(&mut abandoned);
    drop(first); // disconnected, but the scan is still running
    let mut newest = limits.admit().unwrap();
    check_waiting(&mut newest);
    assert!(limits.admit().is_none());
    drop(abandoned);
    let mut last = limits.admit().unwrap();
    check_waiting(&mut last);
    drop(first_slot);
    check_waiting(&mut newest);
    let oldest_slot = ready_slot(oldest.start()); // sustained pressure permits progress
    drop(foreground_a);
    check_waiting(&mut newest); // a partial drain must not immediately widen
    drop(foreground_b);
    check_waiting(&mut last);
    let newest_slot = ready_slot(newest.start());
    let last_slot = ready_slot(last.start());
    assert!(limits.admit().is_none());
    drop((oldest_slot, newest_slot, last_slot));
}

#[derive(Default)]
struct ReadyNotice(AtomicBool);

impl Wake for ReadyNotice {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[test]
fn reentering_adaptation_reads_work_that_spans_the_pin() {
    let limits = HistoryLimits::new();
    let control = limits.policy_control();
    let before_pin = limits.foreground();
    control.set(HistoryPolicy::Pinned(HistoryWidth::new(2).unwrap()));
    let during_pin = limits.foreground();
    let mut first = limits.admit().unwrap();
    let mut second = limits.admit().unwrap();
    let mut third = limits.admit().unwrap();
    let first_slot = ready_slot(first.start());
    let second_slot = ready_slot(second.start());
    check_waiting(&mut third);
    // Pinned mode allowed both starts even with two foreground operations.
    control.set(HistoryPolicy::Adaptive);
    check_waiting(&mut third);
    drop(first_slot);
    check_waiting(&mut third);
    drop(before_pin);
    let notice = Arc::new(ReadyNotice::default());
    let waker = Waker::from(Arc::clone(&notice));
    let mut pending = std::pin::pin!(third.start());
    assert!(
        pending
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    drop(during_pin);
    assert!(
        notice.0.load(Ordering::Relaxed),
        "the drain wakes the waiting scan"
    );
    let third_slot = ready_slot(pending);
    drop((second_slot, third_slot));
}
