use super::{
    BoardProjection, BoardProjectionMode, Bus, BusReader, REQUEST_CAPACITY, ReplayPage, Request,
    TransactionCompletion, run_writer, writer_requests,
};
use journal::crossing::{Actor, Producer, Seq, TrustHead, TrustState, body};
use journal::{FactCause, FactPageStart, FactReadBudget, GuardError, Journal, JournalWrite};
use kens::contention::Evidence;
use std::sync::mpsc::{self, Receiver};

#[test]
fn writer_attributes_replay_to_waiting_heads_in_dispatch_order() {
    let journal = retained_fact();
    std::thread::scope(|scope| {
        let (requests, receiver) = writer_requests::channel(REQUEST_CAPACITY);
        let (broadcasts, _) = tokio::sync::broadcast::channel(1);
        let reader = BusReader {
            requests,
            broadcasts: broadcasts.clone(),
            projection_diagnostics: None,
        };
        reader.set_replay_observation(true);
        let cold = enqueue_page(&reader);
        let cold_heads = reader.enqueue_app_heads(true).unwrap();
        scope.spawn(move || {
            run_writer(
                journal,
                receiver,
                broadcasts,
                BoardProjection::new(BoardProjectionMode::Pinned),
            );
        });

        let (first_page, first_turn) = cold.recv().unwrap().unwrap();
        assert_eq!(first_page.rows[0].seq, Seq::FIRST);
        assert!(first_turn.is_none(), "projecting board is not a quiet turn");
        assert_eq!(cold_heads.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));

        let release = hold_writer(&reader);
        let ahead = reader.enqueue_app_heads(true).unwrap();
        let busy = enqueue_page(&reader);
        let behind = reader.enqueue_app_heads(true).unwrap();
        let quiet = enqueue_page(&reader);
        let background = reader.enqueue_app_heads(false).unwrap();
        release.send(()).unwrap();

        let (approaching, before_admit) = mpsc::channel();
        let (admit, can_admit) = mpsc::channel();
        let producer = reader.clone();
        let foreground = scope.spawn(move || {
            approaching.send(()).unwrap();
            can_admit.recv().unwrap();
            producer.foreground_app_heads().unwrap()
        });
        before_admit.recv().unwrap();
        let before_admission = enqueue_page(&reader);
        let (unchanged, turn) = before_admission.recv().unwrap().unwrap();
        assert_eq!(turn.unwrap().evidence, Evidence::Quiet);
        assert_eq!(unchanged.rows, first_page.rows);
        admit.send(()).unwrap();
        assert_eq!(foreground.join().unwrap().cursor, Some(Seq::FIRST));

        assert_eq!(ahead.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));
        let (busy_page, busy_turn) = busy.recv().unwrap().unwrap();
        let busy_turn = busy_turn.unwrap();
        assert!(!busy_turn.elapsed.is_zero());
        assert_eq!(busy_turn.evidence, Evidence::Contended(busy_turn.elapsed));
        assert_eq!(behind.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));
        let (quiet_page, quiet_turn) = quiet.recv().unwrap().unwrap();
        assert_eq!(quiet_turn.unwrap().evidence, Evidence::Quiet);
        assert_eq!(background.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));
        assert_eq!(busy_page.rows, first_page.rows);
        assert_eq!(quiet_page.rows, first_page.rows);
    });
}

#[test]
fn queued_replay_keeps_exact_rows_when_its_observation_scope_is_retired() {
    let bus = Bus::start(retained_fact()).unwrap();
    let reader = bus.reader();
    assert_eq!(reader.task_snapshot().unwrap().cursor(), Some(Seq::FIRST));

    let release = hold_writer(&reader);
    reader.set_replay_observation(true);
    let retired = enqueue_page(&reader);
    reader.set_replay_observation(false);
    let pinned = enqueue_page(&reader);
    reader.set_replay_observation(true);
    let live = enqueue_page(&reader);
    let behind = reader.enqueue_app_heads(true).unwrap();
    release.send(()).unwrap();

    let (observed, reading) = live.recv().unwrap().unwrap();
    let reading = reading.unwrap();
    assert_eq!(reading.evidence, Evidence::Contended(reading.elapsed));
    for request in [retired, pinned] {
        let (page, reading) = request.recv().unwrap().unwrap();
        assert_eq!(page.rows, observed.rows);
        assert!(reading.is_none());
    }
    assert_eq!(behind.recv().unwrap().unwrap().cursor(), Some(Seq::FIRST));
    bus.shutdown().unwrap();
}

fn hold_writer(reader: &BusReader) -> mpsc::Sender<()> {
    let (entered, at_gate) = mpsc::channel();
    let (release, released) = mpsc::channel();
    reader
        .requests
        .send(Request::Transaction {
            transaction: Box::new(move |_| {
                entered.send(()).unwrap();
                let _ = released.recv();
                TransactionCompletion {
                    commit: None,
                    respond: Box::new(|| {}),
                }
            }),
        })
        .unwrap();
    at_gate.recv().unwrap();
    release
}

fn enqueue_page(reader: &BusReader) -> Receiver<Result<ReplayPage, GuardError>> {
    let (answer, receiver) = mpsc::sync_channel(1);
    reader
        .requests
        .send_with(|observer| Request::ObservedReplay {
            start: FactPageStart::At(Seq::FIRST),
            horizon: Seq::FIRST,
            budget: FactReadBudget::RETAINED,
            scope: observer.cloned(),
            answer,
        })
        .unwrap();
    receiver
}

fn retained_fact() -> Journal {
    let mut journal = Journal::in_memory().unwrap();
    let digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        .parse::<journal::crossing::Digest>()
        .unwrap();
    let mut write = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        "repo:genesis".parse().unwrap(),
        "2030-04-12T18:44:09.271Z".parse().unwrap(),
        Producer::CommandDoor,
    );
    let pending = write
        .fact(
            body::TrustPended {
                surface: "spice".to_owned(),
                digest: digest.clone(),
                worktree: None,
                previous: None,
                documents: None,
            },
            FactCause::Root,
        )
        .unwrap();
    write.trust_head(pending, move |_| TrustHead {
        digest,
        state: TrustState::Pended,
        worktree: None,
    });
    journal.apply(write).unwrap();
    journal
}
