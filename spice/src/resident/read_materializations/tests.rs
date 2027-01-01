use journal::{FactCause, JournalWrite};
use wire::body::{ConsentAsked, ConsentQueueCause, ConsentQueued};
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
fn live_replay_shortens_for_interactive_heads_and_resumes_full_pages() {
    let policy = consent::Policy::new(consent::Answer::Queue, Vec::new()).expect("fixture policy");
    let budget = journal::FactReadBudget::RETAINED;
    let bus =
        Bus::start(journal::Journal::in_memory().expect("fixture journal")).expect("fixture bus");
    let mut seed = write();
    ask(&mut seed, 10, "seed".to_owned());
    let initial = append(&bus, seed);
    let reads = CurrentReads::initialize(&bus, &policy, budget).expect("initial state");
    let reader = &reads.reader;
    let state = &reads.state;
    finish(reader, state, &policy, &bus, initial);
    reads.set_live_page_mode(LivePageMode::Adaptive).unwrap();

    let mut delta = write();
    let first_request = 100;
    // Two full pages each contain one ask and one queue event per request.
    let oversized_request = first_request + u32::try_from(budget.rows()).unwrap();
    for id in first_request..720 {
        let operation = if id == oversized_request {
            "x".repeat(budget.decoded_bytes() / 2)
        } else {
            "competing replay".to_owned()
        };
        ask(&mut delta, id, operation);
    }
    let mut authority = append(&bus, delta);
    let mut through = initial.get();
    let mut page = |rows, authority| {
        through += rows;
        assert!(matches!(
            advance_generation(reader, state).expect("current page advances"),
            Published::Pending { through: Some(cursor), authority: horizon }
                if cursor.get() == through && horizon == authority
        ));
    };
    page(256, authority);
    reader.app_heads().expect("background publication barrier");
    reader.cursor().expect("consent currency barrier");
    page(256, authority);
    reader
        .foreground_app_heads()
        .expect("app subscription barrier");
    page(1, authority);

    let mut extension = write();
    ask(&mut extension, 800, "new authority".to_owned());
    authority = append(&bus, extension);
    reader.foreground_app_heads().expect("app history barrier");
    page(64, authority);
    page(64, authority);
    page(256, authority);

    reader
        .foreground_app_heads()
        .expect("unconsumed interactive work");
    let pin = journal::FactReadBudget::new(7, budget.decoded_bytes()).unwrap();
    reads.set_live_page_mode(LivePageMode::Pinned(pin)).unwrap();
    page(7, authority);
    reader
        .foreground_app_heads()
        .expect("interactive work while pinned");
    page(7, authority);
    reads.set_live_page_mode(LivePageMode::Adaptive).unwrap();
    page(256, authority);
    reader
        .foreground_app_heads()
        .expect("fresh interactive work after unpin");
    page(64, authority);
    finish(reader, state, &policy, &bus, authority);
}

#[test]
fn bounded_replay_resumes_after_an_indivisible_fact_and_tracks_moving_authority() {
    let policy = consent::Policy::new(consent::Answer::Queue, Vec::new()).expect("fixture policy");
    let budget = journal::FactReadBudget::new(2, 1_024).expect("test budget");
    let bus =
        Bus::start(journal::Journal::in_memory().expect("fixture journal")).expect("fixture bus");
    let reader = bus.reader();
    let mut seed = write();
    ask(&mut seed, 10, "a".repeat(2 * budget.decoded_bytes()));
    let seeded = append(&bus, seed);
    let (_, state) = build_initial(&bus, &policy, budget).expect("initial state");
    let state = Arc::new(Mutex::new(state));
    let first = Seq::new(seeded.get() - 1).expect("first ask in the commit");
    assert!(matches!(
        advance_generation(&reader, &state).expect("initial oversized fact advances"),
        Published::Pending { through: Some(through), authority } if through == first && authority == seeded
    ));
    let mut extension = write();
    ask(&mut extension, 11, "initial horizon advanced".to_owned());
    let initial = append(&bus, extension);
    finish(&reader, &state, &policy, &bus, initial);

    let mut delta = write();
    ask(&mut delta, 12, "b".repeat(2 * budget.decoded_bytes()));
    let started = append(&bus, delta);
    assert!(matches!(
        advance_generation(&reader, &state).expect("live oversized delta advances"),
        Published::Pending { through: Some(through), authority }
            if through.get() == initial.get() + 1 && authority == started
    ));
    let mut extension = write();
    ask(&mut extension, 13, "live horizon advanced".to_owned());
    let current = append(&bus, extension);
    finish(&reader, &state, &policy, &bus, current);
    drop(reader);
    bus.shutdown().expect("fixture bus stops");
}

fn finish(
    reader: &BusReader,
    state: &Arc<Mutex<ReadState>>,
    policy: &consent::Policy,
    bus: &Bus,
    authority: Seq,
) {
    for _ in 0..3 {
        match advance_generation(reader, state).expect("replay advances") {
            Published::Pending {
                authority: horizon, ..
            } => assert_eq!(horizon, authority),
            Published::Ready(generation) => {
                assert_eq!(generation.cursor(), authority);
                assert_eq!(generation.consent(), &full_queue(bus, policy));
                return;
            }
            Published::Fault(detail) => panic!("replay fault: {detail}"),
        }
    }
    panic!("replay did not reach the moved authority");
}
