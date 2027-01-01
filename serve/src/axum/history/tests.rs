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
    let limits = HistoryLimits::pinned_for_test(1, 3);
    let mut first = limits.admit().unwrap();
    let first_slot = ready_slot(first.start());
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
    let oldest_slot = ready_slot(oldest.start());
    check_waiting(&mut newest);
    limits
        .policy_control()
        .set(HistoryPolicy::Pinned(HistoryWidth::MAX));
    check_waiting(&mut last);
    let newest_slot = ready_slot(newest.start());
    let last_slot = ready_slot(last.start());
    assert!(limits.admit().is_none());
    drop((oldest_slot, newest_slot, last_slot));
}

#[test]
fn only_dispatch_delay_across_a_scan_turn_reduces_width() {
    let limits = HistoryLimits::new();
    let mut requests: Vec<_> = (0..12).map(|_| limits.admit().unwrap()).collect();
    let mut scans: Vec<_> = requests
        .iter_mut()
        .take(4)
        .map(|request| ready_slot(request.start()))
        .collect();
    let slow = Duration::from_millis(10);
    limits.blocking_probe().unwrap().sample(slow);
    drop(scans.pop().unwrap());
    scans.push(ready_slot(requests[4].start()));

    let scheduled = limits.blocking_probe().unwrap();
    drop(scans.pop().unwrap());
    scheduled.sample(slow);
    check_waiting(&mut requests[5]);
    // These scans started at the old width and cannot corroborate recovery.
    drop(scans);
    let first = ready_slot(requests[5].start());
    let second = ready_slot(requests[6].start());
    let third = ready_slot(requests[7].start());
    check_waiting(&mut requests[8]);

    let in_flight = limits.blocking_probe().unwrap();
    drop(first);
    let fourth = ready_slot(requests[8].start());
    drop(second);
    let fifth = ready_slot(requests[9].start());
    check_waiting(&mut requests[10]);
    in_flight.sample(Duration::ZERO);
    drop(third);
    let sixth = ready_slot(requests[10].start());
    // A prompt dispatch between quiet completions is not renewed pressure.
    limits.blocking_probe().unwrap().sample(Duration::ZERO);
    check_waiting(&mut requests[11]);
    drop(fourth);
    let seventh = ready_slot(requests[11].start());
    assert_eq!(
        limits.idle_reads(),
        1,
        "two current quiet turns restore the fourth slot"
    );
    drop((fifth, sixth, seventh));
}

#[test]
fn sustained_dispatch_pressure_at_the_floor_restarts_recovery() {
    let limits = HistoryLimits::pinned_for_test(1, 5);
    limits.policy_control().set(HistoryPolicy::Adaptive);
    let mut requests: Vec<_> = (0..5).map(|_| limits.admit().unwrap()).collect();
    drop(ready_slot(requests[0].start()));

    let busy = ready_slot(requests[1].start());
    let probe = limits.blocking_probe().unwrap();
    drop(busy);
    probe.sample(Duration::from_millis(10));

    drop(ready_slot(requests[2].start()));
    let last_quiet = ready_slot(requests[3].start());
    check_waiting(&mut requests[4]);
    drop(last_quiet);
    let newest = ready_slot(requests[4].start());
    assert_eq!(limits.idle_reads(), 1);
    drop(newest);
}

#[test]
fn reentry_rejects_a_probe_submitted_before_pinning() {
    let limits = HistoryLimits::new();
    let control = limits.policy_control();
    let mut requests: Vec<_> = (0..5).map(|_| limits.admit().unwrap()).collect();
    let mut scans: Vec<_> = requests
        .iter_mut()
        .take(4)
        .map(|request| ready_slot(request.start()))
        .collect();
    let stale = limits.blocking_probe().unwrap();

    control.set(HistoryPolicy::Pinned(HistoryWidth::MAX));
    assert!(limits.blocking_probe().is_none());
    control.set(HistoryPolicy::Adaptive);
    drop(scans.pop().unwrap());
    stale.sample(Duration::from_millis(10));
    let newest = ready_slot(requests[4].start());
    drop((newest, scans));
}
