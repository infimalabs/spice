use super::super::{
    BoardProjectionMode, BusReader, REQUEST_CAPACITY, ReplayPage, Request, TransactionCompletion,
    run_writer, writer_requests,
};
use super::*;
use journal::crossing::{Actor, Producer, Seq, TrustHead, TrustState, body};
use journal::{FactCause, FactPageStart, FactReadBudget, GuardError, Journal, JournalWrite};
use std::sync::mpsc::{self, Receiver};

#[test]
fn arrival_during_service_charges_only_the_remaining_page_time() {
    let observer = Arc::new(ReplayObserver::default());
    let start = Instant::now();
    observer.begin(|| start);
    let first = observer.arrive(|| start + Duration::from_millis(2));
    let later = observer.arrive(|| panic!("the longest wait is already determined"));
    let turn = observer.finish(start + Duration::from_millis(8));
    assert_eq!(turn.service, Duration::from_millis(8));
    assert_eq!(turn.foreground_wait, Duration::from_millis(6));
    drop((first, later));
    assert_eq!(observer.measure(|| ()).1.foreground_wait, Duration::ZERO);
}

#[test]
fn a_late_arrival_does_not_extend_the_completed_page() {
    let observer = Arc::new(ReplayObserver::default());
    let start = Instant::now();
    let completed = start + Duration::from_millis(2);
    let next = completed + Duration::from_millis(1);
    observer.begin(|| start);
    let waiting = observer.arrive(|| next);
    assert_eq!(observer.finish(completed).foreground_wait, Duration::ZERO);

    // The request is still waiting when the next page starts.
    observer.begin(|| next);
    let turn = observer.finish(next + Duration::from_millis(2));
    assert_eq!(turn.foreground_wait, turn.service);
    drop(waiting);
}

#[test]
fn writer_attributes_replay_to_waiting_heads_in_dispatch_order() {
    let journal = retained_fact();
    std::thread::scope(|scope| {
        let (requests, receiver) = writer_requests::channel(REQUEST_CAPACITY);
        let (broadcasts, _) = tokio::sync::broadcast::channel(1);
        let replay = Arc::new(ReplayObserver::default());
        let reader = BusReader {
            requests,
            broadcasts: broadcasts.clone(),
            replay: Arc::clone(&replay),
        };
        let cold = enqueue_page(&reader);
        let cold_heads = reader.enqueue_app_heads(true).unwrap();
        scope.spawn(move || {
            run_writer(
                journal,
                receiver,
                broadcasts,
                replay,
                BoardProjectionMode::Pinned,
            )
        });

        let (first_page, first_turn) = cold.recv().unwrap().unwrap();
        assert_eq!(first_page.rows[0].seq, Seq::FIRST);
        assert!(first_turn.is_none(), "projecting board is not a quiet turn");
        assert_eq!(cold_heads.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));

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
        assert_eq!(turn.unwrap().foreground_wait, Duration::ZERO);
        assert_eq!(unchanged.rows, first_page.rows);
        admit.send(()).unwrap();
        assert_eq!(foreground.join().unwrap().cursor, Some(Seq::FIRST));

        assert_eq!(ahead.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));
        let (busy_page, busy_turn) = busy.recv().unwrap().unwrap();
        let busy_turn = busy_turn.unwrap();
        assert!(!busy_turn.service.is_zero());
        assert_eq!(busy_turn.foreground_wait, busy_turn.service);
        assert_eq!(behind.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));
        let (quiet_page, quiet_turn) = quiet.recv().unwrap().unwrap();
        assert_eq!(quiet_turn.unwrap().foreground_wait, Duration::ZERO);
        assert_eq!(background.recv().unwrap().unwrap().cursor, Some(Seq::FIRST));
        assert_eq!(busy_page.rows, first_page.rows);
        assert_eq!(quiet_page.rows, first_page.rows);
    });
}

fn enqueue_page(reader: &BusReader) -> Receiver<Result<ReplayPage, GuardError>> {
    let (answer, receiver) = mpsc::sync_channel(1);
    reader
        .requests
        .send(Request::ObservedReplay {
            start: FactPageStart::At(Seq::FIRST),
            horizon: Seq::FIRST,
            budget: FactReadBudget::RETAINED,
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
