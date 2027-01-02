use journal::{FactCause, JournalWrite};
use wire::body::{ConsentAsked, ConsentQueueCause, ConsentQueued};
use wire::intent::{ReplayAdjustment, ReplayPageReason};
use wire::{Actor, CanonicalUuid, Producer};

use super::*;

fn uuid(id: u32) -> CanonicalUuid {
    format!("10000000-0000-4000-8000-{id:012x}")
        .parse()
        .expect("fixture UUID")
}

fn write() -> JournalWrite {
    JournalWrite::new(
        Actor::Lane(uuid(1)),
        super::super::resident_origin(uuid(2)).expect("fixture origin"),
        "2025-01-01T00:00:00.000Z".parse().expect("fixture instant"),
        Producer::CommandDoor,
    )
}

fn ask(write: &mut JournalWrite, id: u32, operation: String) {
    let request = uuid(id);
    let lane = uuid(1);
    let asked = write
        .fact(
            ConsentAsked {
                request,
                lane,
                operation,
            },
            FactCause::Root,
        )
        .expect("consent ask builds");
    write
        .fact(
            ConsentQueued {
                request,
                lane,
                rule: "fixture".to_owned(),
                cause: ConsentQueueCause::Policy {},
            },
            FactCause::Pending(asked),
        )
        .expect("consent queue fact builds");
}

fn append(bus: &Bus, write: JournalWrite) -> Seq {
    match bus.commit(write).expect("replay fixture commit answered") {
        bus::CommitOutcome::Committed(committed) => Seq::new(committed.last()).expect("cursor"),
        other => panic!("replay fixture did not commit: {other:?}"),
    }
}

fn full_queue(bus: &Bus, policy: &consent::Policy) -> consent::Queue {
    let snapshot = bus
        .transact(|journal| bus::JournalTransaction::settled(journal.fact_snapshot()))
        .expect("snapshot answered")
        .expect("fixture snapshot readable");
    consent::Queue::from_snapshot(&snapshot, policy).expect("complete fixture replay")
}

#[test]
fn noncompeting_live_reads_and_mode_switches_preserve_exact_replay() {
    let policy = consent::Policy::new(consent::Answer::Queue, Vec::new()).expect("fixture policy");
    let budget = journal::FactReadBudget::RETAINED;
    let bus =
        Bus::start(journal::Journal::in_memory().expect("fixture journal")).expect("fixture bus");
    let mut seed = write();
    ask(&mut seed, 10, "seed".to_owned());
    let initial = append(&bus, seed);
    let reads = CurrentReads::initialize(&bus, &policy, budget).expect("initial state");
    let reader = &reads.reader;
    assert_eq!(
        reads.replay_diagnostics(uuid(2)).replay,
        ReplayStatus::InitialReplay
    );
    finish(&reads, &policy, &bus, initial);
    assert_eq!(
        reads.replay_diagnostics(uuid(2)).replay,
        ReplayStatus::NoCompletedLivePage
    );
    reads.set_live_page_mode(LivePageMode::Adaptive).unwrap();

    let mut delta = write();
    for id in 100..720 {
        ask(&mut delta, id, "bounded replay".to_owned());
    }
    let mut authority = append(&bus, delta);
    let mut through = initial.get();
    let mut page = |rows, authority| {
        let start = through + 1;
        through += rows;
        assert!(step(&reads));
        let diagnostic = reads.replay_diagnostics(uuid(2));
        assert_eq!(diagnostic.resident, uuid(2));
        let ReplayStatus::Completed { page } = diagnostic.replay else {
            panic!("published page did not produce a diagnostic: {diagnostic:?}");
        };
        assert_eq!(page.admitted, initial);
        assert_eq!(page.span.start.get(), start);
        assert_eq!(page.span.through.get(), through);
        assert_eq!(page.span.target, authority);
        assert_eq!(page.budget_rows, rows as usize);
        page
    };
    reader.app_heads().expect("background publication barrier");
    reader.cursor().expect("consent currency barrier");
    let probe = page(128, authority);
    assert_eq!(probe.reason, ReplayPageReason::Initial);
    let held = page(128, authority);
    assert!(matches!(held.reason, ReplayPageReason::Observed {
        source, adjustment: ReplayAdjustment::Held, ..
    } if source == probe.span));
    let widened = page(256, authority);
    assert!(matches!(widened.reason, ReplayPageReason::Observed {
        source, adjustment: ReplayAdjustment::Restored, ..
    } if source == held.span));
    let mut extension = write();
    ask(&mut extension, 800, "new authority".to_owned());
    authority = append(&bus, extension);
    assert_eq!(
        reads.replay_diagnostics(uuid(2)).replay,
        ReplayStatus::Completed { page: widened }
    );
    reader
        .foreground_app_heads()
        .expect("app history between pages");
    let extended = page(256, authority);
    assert!(
        matches!(extended.reason, ReplayPageReason::Observed { source, .. }
        if source == widened.span && source.target < extended.span.target)
    );
    let pin = journal::FactReadBudget::new(7, budget.decoded_bytes()).unwrap();
    reads.set_live_page_mode(LivePageMode::Pinned(pin)).unwrap();
    assert_eq!(
        reads.replay_diagnostics(uuid(2)).replay,
        ReplayStatus::PolicyChanged
    );
    let pinned = page(7, authority);
    assert_eq!(pinned.reason, ReplayPageReason::Pinned);
    assert_ne!(pinned.policy_revision, widened.policy_revision);
    assert!(
        reads
            .state
            .lock()
            .unwrap()
            .current
            .unwrap()
            .last
            .unwrap()
            .turn
            .is_none()
    );
    reader
        .foreground_app_heads()
        .expect("interactive work while pinned");
    page(7, authority);
    reads.set_live_page_mode(LivePageMode::Adaptive).unwrap();
    assert_eq!(
        reads.replay_diagnostics(uuid(2)).replay,
        ReplayStatus::PolicyChanged
    );
    assert_eq!(page(256, authority).reason, ReplayPageReason::Initial);
    reader
        .foreground_app_heads()
        .expect("foreground read without a competing page after unpin");
    finish(&reads, &policy, &bus, authority);
    let ReplayStatus::Completed { page } = reads.replay_diagnostics(uuid(2)).replay else {
        panic!("settled replay lost its final diagnostic");
    };
    assert_eq!(page.span.through, authority);
    assert!(!step(&reads));
    assert_eq!(
        reads.replay_diagnostics(uuid(2)).replay,
        ReplayStatus::Completed { page }
    );
}

#[test]
fn bounded_replay_resumes_after_an_indivisible_fact_and_tracks_moving_authority() {
    let policy = consent::Policy::new(consent::Answer::Queue, Vec::new()).expect("fixture policy");
    let budget = journal::FactReadBudget::new(2, 1_024).expect("test budget");
    let bus =
        Bus::start(journal::Journal::in_memory().expect("fixture journal")).expect("fixture bus");
    let mut seed = write();
    ask(&mut seed, 10, "a".repeat(2 * budget.decoded_bytes()));
    let seeded = append(&bus, seed);
    // Start the fixture with the seed already durable, as resident startup does.
    let reads = CurrentReads::initialize(&bus, &policy, budget).expect("initial state");
    let first = Seq::new(seeded.get() - 1).expect("first ask in the commit");
    assert!(step(&reads));
    assert_pending(&reads, first, seeded);
    let mut extension = write();
    ask(&mut extension, 11, "initial horizon advanced".to_owned());
    let initial = append(&bus, extension);
    finish(&reads, &policy, &bus, initial);

    let mut delta = write();
    ask(&mut delta, 12, "b".repeat(2 * budget.decoded_bytes()));
    let started = append(&bus, delta);
    assert!(step(&reads));
    assert_pending(&reads, Seq::new(initial.get() + 1).unwrap(), started);
    let mut extension = write();
    ask(&mut extension, 13, "live horizon advanced".to_owned());
    let current = append(&bus, extension);
    finish(&reads, &policy, &bus, current);
    drop(reads);
    bus.shutdown().expect("fixture bus stops");
}

fn step(reads: &CurrentReads) -> bool {
    publish_step(&reads.reader, &reads.state, &reads.published).unwrap()
}

fn assert_pending(reads: &CurrentReads, position: Seq, target: Seq) {
    assert!(matches!(reads.published.generation.lock().unwrap().value,
        Published::Pending { through: Some(through), authority }
        if through == position && authority == target));
}

fn finish(reads: &CurrentReads, policy: &consent::Policy, bus: &Bus, authority: Seq) {
    for _ in 0..3 {
        let pending = step(reads);
        let published = reads.published.generation.lock().unwrap();
        match &published.value {
            Published::Pending {
                authority: horizon, ..
            } => {
                assert!(pending);
                assert_eq!(*horizon, authority);
            }
            Published::Ready(generation) => {
                assert!(!pending);
                assert_eq!(generation.cursor(), authority);
                assert_eq!(generation.consent(), &full_queue(bus, policy));
                return;
            }
            Published::Fault(detail) => panic!("replay fault: {detail}"),
        }
    }
    panic!("replay did not reach the moved authority");
}
