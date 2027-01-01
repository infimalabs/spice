use super::*;
use crate::runtime::JournalRead;
use journal::crossing::{Actor, Digest, Producer, TrustHead, TrustState, body};
use journal::{FactCause, JournalWrite};
use std::sync::mpsc;

fn multi_page_authority() -> Journal {
    let mut journal = Journal::in_memory().unwrap();
    let mut seed = JournalWrite::new(
        Actor::TEST_PRINCIPAL,
        "repo:genesis".parse().unwrap(),
        "2030-04-12T18:44:09.271Z".parse().unwrap(),
        Producer::CommandDoor,
    );
    for index in 1..=RETAINED.rows() / 2 + 1 {
        let digest: Digest = format!("{index:064x}").parse().unwrap();
        let pending = seed
            .fact(
                body::TrustPended {
                    surface: format!("board-turn-{index}"),
                    digest: digest.clone(),
                    worktree: None,
                    previous: None,
                    documents: None,
                },
                FactCause::Root,
            )
            .unwrap();
        seed.trust_head(pending, move |_| TrustHead {
            digest,
            state: TrustState::Pended,
            worktree: None,
        });
    }
    journal.apply(seed).unwrap();
    journal
}

#[test]
fn runnable_read_gets_an_earlier_turn_only_under_adaptive_projection() {
    let journal = multi_page_authority();
    for (mode, finishes_fact_replay) in [
        (BoardProjectionMode::Adaptive, false),
        (BoardProjectionMode::Pinned, true),
    ] {
        let mut projection = BoardProjection::new(mode);
        let (send, requests) = writer_requests::channel(2);
        let (answer, _result) = mpsc::sync_channel(1);
        send.send(Request::Read(JournalRead::Cursor { answer }))
            .unwrap();
        let mut state = TaskSnapshotState::default();
        assert!(matches!(
            projection.next_request(&journal, &requests, &mut state),
            Some(Request::Read(JournalRead::Cursor { .. }))
        ));
        assert_eq!(
            matches!(state.page_phase(), Some(PagePhase::ColdTaskHeads)),
            finishes_fact_replay,
        );
        assert!(state.current().is_err(), "no partial board is published");
    }
}

#[test]
fn board_readers_do_not_make_each_other_wait_for_smaller_pages() {
    let journal = multi_page_authority();
    let mut projection = BoardProjection::new(BoardProjectionMode::Adaptive);
    let (send, requests) = writer_requests::channel(2);
    let (answer, _result) = mpsc::sync_channel(1);
    send.send(Request::Tasks { answer }).unwrap();
    let mut state = TaskSnapshotState::default();
    assert!(matches!(
        projection.next_request(&journal, &requests, &mut state),
        Some(Request::Tasks { .. })
    ));
    assert!(matches!(state.page_phase(), Some(PagePhase::ColdTaskHeads)));
}
