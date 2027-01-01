use super::*;

#[test]
fn exclusive_service_counts_preexisting_and_in_window_demand_without_charging_late_arrival() {
    let observer = Observer::new();
    let start = Instant::now();
    let duration = Duration::from_millis(8);
    let done = start + duration;
    let preexisting = observer.admit_at(|| start);
    let full = observer.exclusive_at(|| start);
    assert_eq!(
        observer.accept(full.complete_at(|| done)).unwrap().evidence,
        Evidence::Contended(duration)
    );
    let _ = observer.accept(preexisting.dispatch_at(|| done));

    let partial = observer.exclusive_at(|| done);
    let arrived = observer.admit_at(|| done + duration / 4);
    assert_eq!(
        observer
            .accept(partial.complete_at(|| done + duration))
            .unwrap()
            .evidence,
        Evidence::Contended(duration - duration / 4)
    );
    let _ = observer.accept(arrived.dispatch_at(|| done));

    let quiet = observer.exclusive_at(|| done + duration);
    let future = observer.admit_at(|| done + duration * 3);
    assert_eq!(
        observer
            .accept(quiet.complete_at(|| done + duration * 2))
            .unwrap()
            .evidence,
        Evidence::Quiet
    );
    let next = observer.exclusive_at(|| done + duration * 3);
    assert_eq!(
        observer
            .accept(next.complete_at(|| done + duration * 4))
            .unwrap()
            .evidence,
        Evidence::Contended(duration)
    );
    drop(future);
}

#[test]
fn dispatch_can_only_cite_completions_acquired_while_the_request_waited() {
    let observer = Observer::new();
    let first = observer.clone().shared();
    let demand = observer.admit();
    let prompt = demand.dispatch();
    let later = first.complete();
    assert_eq!(prompt.reading.evidence, Evidence::Unknown);
    assert_eq!(observer.accept(later).unwrap().evidence, Evidence::Quiet);
    assert!(
        observer.accept(prompt).is_none(),
        "older delivery cannot undo quiet"
    );

    let second = observer.clone().shared();
    let demand = observer.admit();
    let while_waiting = second.complete();
    let dispatch = demand.dispatch();
    assert_eq!(while_waiting.reading.evidence, Evidence::Unknown);
    assert_eq!(
        dispatch.reading.evidence,
        Evidence::Contended(dispatch.reading.elapsed)
    );
    assert!(observer.accept(dispatch).is_some());
    assert!(observer.accept(while_waiting).is_none());
}

#[test]
fn abandoned_work_is_not_a_completion_and_cancelled_demand_does_not_mask_quiet() {
    let observer = Observer::new();
    let unstarted = observer.clone().shared();
    let demand = observer.admit();
    drop(unstarted);
    assert_eq!(
        observer.accept(demand.dispatch()).unwrap().evidence,
        Evidence::Unknown
    );

    let work = observer.clone().shared();
    let cancelled = observer.admit();
    drop(cancelled);
    assert_eq!(
        observer.accept(work.complete()).unwrap().evidence,
        Evidence::Quiet
    );

    let exclusive = observer.exclusive();
    let cancelled = observer.admit();
    drop(cancelled);
    assert_eq!(
        observer.accept(exclusive.complete()).unwrap().evidence,
        Evidence::Unknown
    );
}

#[test]
fn another_scope_and_a_replayed_acquisition_never_change_evidence() {
    let retired = Observer::new();
    let current = Observer::new();
    let earlier = retired.shared().complete();
    assert!(current.accept(earlier).is_none());
    let reading = current.clone().shared().complete();
    let duplicate = Report {
        origin: reading.origin.clone(),
        sequence: reading.sequence,
        reading: reading.reading,
    };
    assert_eq!(current.accept(reading).unwrap().evidence, Evidence::Quiet);
    assert!(current.accept(duplicate).is_none());
}
