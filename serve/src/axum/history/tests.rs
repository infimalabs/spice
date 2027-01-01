use super::*;
use std::time::{Duration, Instant};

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

fn trace_clock() -> impl Fn(u32) -> Instant {
    // Let a real cancellation and return after the scripted events use the
    // same monotonic clock without waiting for the scripted pressure delays.
    let origin = Instant::now() - Duration::from_secs(1);
    let step = Duration::from_millis(10);
    move |event| origin + step * event
}

fn probe(limits: &HistoryLimits, queued: Instant) -> BlockingProbe {
    limits
        .blocking_probe_with(|observer| observer.admit_at(|| queued))
        .unwrap()
}

fn dispatch(probe: BlockingProbe, entered: Instant) {
    let report = probe.demand.dispatch_at(entered);
    BlockingProbe::deliver(&probe.scheduler, report);
}

#[test]
fn late_dispatch_delivery_cannot_borrow_a_later_scan_completion() {
    let limits = HistoryLimits::new();
    let mut requests: Vec<_> = (0..5).map(|_| limits.admit().unwrap()).collect();
    let mut scans: Vec<_> = requests
        .iter_mut()
        .take(4)
        .map(|request| ready_slot(request.start()))
        .collect();
    let at = trace_clock();
    let probe = probe(&limits, at(0));
    let mut late = scans.pop().unwrap();
    let service = late.observer.take().unwrap().shared();
    // The foreground worker entered first; its report reaches the observer
    // after the later scan return, but reaches the owner before that scan.
    late.report = Some(service.complete_at(at(2)));
    dispatch(probe, at(1));
    drop(late);
    let fourth = ready_slot(requests[4].start());
    drop((fourth, scans));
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
    let at = trace_clock();
    dispatch(probe(&limits, at(0)), at(1));
    scans.pop().unwrap().complete_at(at(2));
    scans.push(ready_slot(requests[4].start()));

    let scheduled = probe(&limits, at(3));
    scans.pop().unwrap().complete_at(at(4));
    dispatch(scheduled, at(5));
    check_waiting(&mut requests[5]);
    // These scans started at the old width and cannot corroborate recovery.
    for scan in scans {
        scan.complete();
    }
    let first = ready_slot(requests[5].start());
    let second = ready_slot(requests[6].start());
    let third = ready_slot(requests[7].start());
    check_waiting(&mut requests[8]);

    let in_flight = probe(&limits, at(6));
    first.complete_at(at(7));
    let fourth = ready_slot(requests[8].start());
    second.complete_at(at(8));
    let fifth = ready_slot(requests[9].start());
    check_waiting(&mut requests[10]);
    dispatch(in_flight, at(6));
    third.complete_at(at(9));
    let sixth = ready_slot(requests[10].start());
    // A prompt dispatch between quiet completions is not renewed pressure.
    let prompt = Instant::now();
    dispatch(probe(&limits, prompt), prompt);
    check_waiting(&mut requests[11]);
    // A cancelled probe releases demand without supplying a sample.
    drop(probe(&limits, Instant::now()));
    fourth.complete();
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
    let at = trace_clock();
    ready_slot(requests[0].start()).complete_at(at(0));
    let busy = ready_slot(requests[1].start());
    let probe = probe(&limits, at(1));
    busy.complete_at(at(2));
    dispatch(probe, at(3));

    ready_slot(requests[2].start()).complete();
    let last_quiet = ready_slot(requests[3].start());
    check_waiting(&mut requests[4]);
    last_quiet.complete();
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
    let at = trace_clock();
    let stale = probe(&limits, at(0));

    control.set(HistoryPolicy::Pinned(HistoryWidth::MAX));
    assert!(limits.blocking_probe().is_none());
    control.set(HistoryPolicy::Adaptive);
    scans.pop().unwrap().complete_at(at(1));
    dispatch(stale, at(2));
    let newest = ready_slot(requests[4].start());
    drop((newest, scans));
}
