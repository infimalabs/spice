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
        observer.accept(full.complete_at(done)).unwrap().evidence,
        Evidence::Contended(duration)
    );
    drop(preexisting);

    let partial = observer.exclusive_at(|| done);
    let arrived = observer.admit_at(|| done + duration / 4);
    assert_eq!(
        observer
            .accept(partial.complete_at(done + duration))
            .unwrap()
            .evidence,
        Evidence::Contended(duration - duration / 4)
    );
    drop(arrived);

    let quiet = observer.exclusive_at(|| done + duration);
    let future = observer.admit_at(|| done + duration * 3);
    assert_eq!(
        observer
            .accept(quiet.complete_at(done + duration * 2))
            .unwrap()
            .evidence,
        Evidence::Quiet
    );
    let next = observer.exclusive_at(|| done + duration * 3);
    assert_eq!(
        observer
            .accept(next.complete_at(done + duration * 4))
            .unwrap()
            .evidence,
        Evidence::Contended(duration)
    );
    drop(future);
}

#[test]
fn dispatch_can_only_cite_completions_acquired_while_the_request_waited() {
    let observer = Observer::new_shared();
    let entered = Instant::now();
    let wait = Duration::from_millis(10);
    let dispatched = entered + wait;
    let first = observer.clone().shared();
    let demand = observer.admit();
    let later = first.complete_at(dispatched + wait);
    let prompt = demand.dispatch_at(Some(entered), dispatched).unwrap();
    assert_eq!(prompt.reading.evidence, Evidence::Unknown);
    assert_eq!(prompt.reading.elapsed, wait);
    assert_eq!(observer.accept(later).unwrap().evidence, Evidence::Unknown);
    assert!(
        observer.accept(prompt).is_none(),
        "older delivery cannot undo quiet"
    );

    let second = observer.clone().shared();
    let queued = dispatched + wait * 2;
    let demand = observer.admit();
    let while_waiting = second.complete_at(queued + wait);
    let dispatch = demand.dispatch_at(Some(queued), queued + wait * 2).unwrap();
    assert_eq!(while_waiting.reading.evidence, Evidence::Unknown);
    assert_eq!(
        dispatch.reading.evidence,
        Evidence::Contended(dispatch.reading.elapsed)
    );
    assert!(observer.accept(dispatch).is_some());
    assert!(observer.accept(while_waiting).is_none());
}

#[test]
fn late_service_report_cannot_claim_quiet_before_demand_retires() {
    let observer = Observer::new_shared();
    let queued = Instant::now();
    let turn = Duration::from_millis(10);
    let demand = observer.admit();
    let service = observer.clone().shared();
    let dispatch = demand.dispatch_at(Some(queued), queued + turn * 2).unwrap();
    let completion = service.complete_at(queued + turn);
    assert_eq!(completion.reading.evidence, Evidence::Unknown);
    assert_eq!(
        observer.accept(dispatch).unwrap().evidence,
        Evidence::Unknown
    );
    assert!(observer.accept(completion).is_none());
    let service = observer.clone().shared();
    let after = service.complete_at(queued + turn * 3);
    assert_eq!(observer.accept(after).unwrap().evidence, Evidence::Quiet);
}

#[test]
fn abandoned_work_is_not_a_completion_and_cancelled_demand_does_not_mask_quiet() {
    let observer = Observer::new_shared();
    let unstarted = observer.clone().shared();
    let submitted = Instant::now();
    let demand = observer.admit();
    drop(unstarted);
    let dispatch = demand.dispatch_at(Some(submitted), Instant::now()).unwrap();
    assert_eq!(
        observer.accept(dispatch).unwrap().evidence,
        Evidence::Unknown
    );

    let work = observer.clone().shared();
    let cancelled = observer.admit();
    drop(cancelled);
    assert_eq!(
        observer.accept(work.complete()).unwrap().evidence,
        Evidence::Quiet
    );

    let observer = Observer::new();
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
    let retired = Observer::new_shared();
    let current = Observer::new_shared();
    let earlier = retired.shared().complete();
    assert!(current.accept(earlier).is_none());
    let reading = current.clone().shared().complete();
    let duplicate = Report {
        origin: reading.origin.clone(),
        acquisition: reading.acquisition,
        reading: reading.reading,
    };
    assert_eq!(current.accept(reading).unwrap().evidence, Evidence::Quiet);
    assert!(current.accept(duplicate).is_none());
}
