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
    let probe = limits.blocking_probe().unwrap();
    let mut late = scans.pop().unwrap();
    let service = late.observer.take().unwrap().shared();
    // The foreground worker entered first; its report reaches the observer
    // after the later scan return, but reaches the owner before that scan.
    late.report = Some(service.complete_at(at(2)));
    probe.dispatched(Some(at(0)), at(1));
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
fn only_a_witnessed_blocking_wait_reduces_width() {
    let limits = HistoryLimits::new();
    assert_eq!(
        limits.last_decision(),
        Some(HistoryCapDecision {
            cap: 4,
            previous_cap: None,
            basis: HistoryCapBasis::Initial,
        })
    );
    let mut requests: Vec<_> = (0..13).map(|_| limits.admit().unwrap()).collect();
    let mut scans: Vec<_> = requests
        .iter_mut()
        .take(4)
        .map(|request| ready_slot(request.start()))
        .collect();
    let at = trace_clock();
    let before_submission = limits.blocking_probe().unwrap();
    scans.pop().unwrap().complete_at(at(1));
    let submitted = at(2);
    before_submission.dispatched(Some(submitted), submitted + Duration::from_millis(1));
    assert!(matches!(
        limits.last_decision(),
        Some(HistoryCapDecision {
            cap: 4,
            previous_cap: Some(4),
            basis: HistoryCapBasis::Observed {
                boundary: HistoryCapBoundary::WorkerEntry,
                evidence: HistoryCapEvidence::Unknown,
                ..
            },
        })
    ));
    scans.push(ready_slot(requests[4].start()));

    let worker_won = limits.blocking_probe().unwrap();
    scans.pop().unwrap().complete_at(at(3));
    let before_entry = limits.last_decision();
    worker_won.dispatched(None, at(4));
    assert_eq!(limits.last_decision(), before_entry);
    scans.push(ready_slot(requests[5].start()));

    let scheduled = limits.blocking_probe().unwrap();
    scans.pop().unwrap().complete_at(at(6));
    scheduled.dispatched(Some(at(5)), at(7));
    let narrowed = limits.last_decision().unwrap();
    let HistoryCapBasis::Observed {
        scope,
        boundary: HistoryCapBoundary::WorkerEntry,
        elapsed,
        evidence: HistoryCapEvidence::Contended { wait },
        ..
    } = narrowed.basis
    else {
        panic!("narrowing reports the accepted worker-entry evidence");
    };
    assert_eq!((narrowed.previous_cap, narrowed.cap), (Some(4), 3));
    assert_eq!(elapsed, at(7).duration_since(at(5)));
    assert_eq!(wait, elapsed);
    check_waiting(&mut requests[6]);
    // These scans started at the old width and cannot corroborate recovery.
    for scan in scans {
        scan.complete();
    }
    assert_eq!(limits.last_decision(), Some(narrowed));
    let first = ready_slot(requests[6].start());
    let second = ready_slot(requests[7].start());
    let third = ready_slot(requests[8].start());
    check_waiting(&mut requests[9]);

    let in_flight = limits.blocking_probe().unwrap();
    first.complete_at(at(9));
    let fourth = ready_slot(requests[9].start());
    second.complete_at(at(10));
    let fifth = ready_slot(requests[10].start());
    check_waiting(&mut requests[11]);
    in_flight.dispatched(Some(at(8)), at(8));
    third.complete_at(at(11));
    let sixth = ready_slot(requests[11].start());
    // A prompt dispatch between quiet completions is not renewed pressure.
    let prompt = Instant::now();
    limits
        .blocking_probe()
        .unwrap()
        .dispatched(Some(prompt), prompt);
    check_waiting(&mut requests[12]);
    // A cancelled probe releases demand without supplying a sample.
    drop(limits.blocking_probe().unwrap());
    let before_recovery = limits.last_decision();
    assert!(before_recovery.is_some_and(|decision| decision.cap == 3));
    fourth.complete();
    let recovered = limits.last_decision().unwrap();
    assert_eq!((recovered.previous_cap, recovered.cap), (Some(3), 4));
    assert!(matches!(
        recovered.basis,
        HistoryCapBasis::Observed {
            scope: recovery_scope,
            boundary: HistoryCapBoundary::ScanReturn,
            evidence: HistoryCapEvidence::Quiet,
            ..
        } if recovery_scope > scope
    ));
    let seventh = ready_slot(requests[12].start());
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
    let probe = limits.blocking_probe().unwrap();
    busy.complete_at(at(2));
    probe.dispatched(Some(at(1)), at(3));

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
    let stale = limits.blocking_probe().unwrap();

    control.set(HistoryPolicy::Pinned(HistoryWidth::MAX));
    assert!(matches!(
        limits.last_decision(),
        Some(HistoryCapDecision {
            cap: 4,
            basis: HistoryCapBasis::Pinned,
            ..
        })
    ));
    assert!(limits.blocking_probe().is_none());
    control.set(HistoryPolicy::Adaptive);
    let reentered = limits.last_decision();
    assert!(matches!(
        reentered,
        Some(HistoryCapDecision {
            cap: 4,
            basis: HistoryCapBasis::Reentered,
            ..
        })
    ));
    scans.pop().unwrap().complete_at(at(1));
    stale.dispatched(Some(at(0)), at(2));
    assert_eq!(limits.last_decision(), reentered);
    let newest = ready_slot(requests[4].start());
    drop((newest, scans));
}

#[test]
fn occupied_history_state_returns_no_snapshot() {
    let limits = HistoryLimits::new();
    let initial = limits.last_decision().unwrap();
    let guard = limits.scheduler.state.lock().unwrap();
    assert_eq!(limits.last_decision(), None);
    drop(guard);
    assert_eq!(limits.last_decision(), Some(initial));
}
