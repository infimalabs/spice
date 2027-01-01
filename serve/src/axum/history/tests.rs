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

#[test]
fn pin_and_reentry_change_next_start_without_reusing_old_observations() {
    let limits = HistoryLimits::new();
    let control = limits.policy_control();
    let stale = (limits.foreground(), limits.foreground());
    control.set(HistoryPolicy::Pinned(HistoryWidth::new(2).unwrap()));
    let mut first = limits.admit().unwrap();
    let mut second = limits.admit().unwrap();
    let mut third = limits.admit().unwrap();
    let first_slot = ready_slot(first.start());
    let second_slot = ready_slot(second.start());
    check_waiting(&mut third);
    assert!(limits.foreground().is_none());
    control.set(HistoryPolicy::Adaptive);
    check_waiting(&mut {
        // A later admission still cannot overtake the queued third request.
        limits.admit().unwrap()
    });
    drop(stale);
    let third_slot = ready_slot(third.start());
    drop((first_slot, second_slot, third_slot));
}
