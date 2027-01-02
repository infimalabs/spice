use super::*;
use crate::runtime::JournalRead;
use journal::crossing::intent::{BoardProjectionProgress, BoardProjectionStatus};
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

#[test]
fn latest_page_reports_retreat_recovery_and_incumbent_without_changing_phase_policy() {
    use BoardProjectionProgress as Progress;
    let journal = multi_page_authority();
    let mut projection = BoardProjection::new(BoardProjectionMode::Adaptive);
    let diagnostic = projection.diagnostics.clone().unwrap();
    assert_eq!(diagnostic.read(), BoardProjectionStatus::NoCompletedPage);
    let (send, requests) = writer_requests::channel(2);
    let (answer, _result) = mpsc::sync_channel(1);
    send.send(Request::Read(JournalRead::Cursor { answer }))
        .unwrap();
    let mut state = TaskSnapshotState::default();
    let last = || match diagnostic.read() {
        BoardProjectionStatus::Completed { page } => page,
        other => panic!("expected a completed page, got {other:?}"),
    };
    let target = journal.read(|read| read.cursor()).unwrap();
    let first_through = journal::crossing::Seq::new(
        journal::crossing::Seq::FIRST.get() + Quantum::Half.budget().rows() as u64 - 1,
    );

    projection.advance(&journal, &requests, &mut state, || || PRESSURE);
    assert_eq!(
        last(),
        BoardProjectionPage {
            target,
            progress: Progress::Facts {
                after: None,
                through: first_through
            },
            budget_rows: Quantum::Half.budget().rows(),
            next_budget_rows: Some(Quantum::Short.budget().rows()),
            reason: BoardProjectionReason::RunnableDemand { elapsed: PRESSURE },
        }
    );

    projection.advance(&journal, &requests, &mut state, || || Duration::ZERO);
    assert_eq!(
        last(),
        BoardProjectionPage {
            target,
            progress: Progress::Facts {
                after: first_through,
                through: target
            },
            budget_rows: Quantum::Short.budget().rows(),
            next_budget_rows: Some(Quantum::Half.budget().rows()),
            reason: BoardProjectionReason::RunnableDemand {
                elapsed: Duration::ZERO
            },
        }
    );

    projection.advance(&journal, &requests, &mut state, || || Duration::ZERO);
    assert_eq!(
        last(),
        BoardProjectionPage {
            target,
            progress: Progress::ColdTaskHeads {
                before: 0,
                through: 0
            },
            budget_rows: Quantum::Half.budget().rows(),
            next_budget_rows: Some(RETAINED.rows()),
            reason: BoardProjectionReason::RunnableDemand {
                elapsed: Duration::ZERO
            },
        }
    );

    let _ = requests.try_recv().unwrap();
    projection.advance(&journal, &requests, &mut state, || -> fn() -> Duration {
        panic!("incumbent pages must not start the clock")
    });
    assert_eq!(
        last(),
        BoardProjectionPage {
            target,
            progress: Progress::TrustHeads {
                before: 0,
                through: 0
            },
            budget_rows: RETAINED.rows(),
            next_budget_rows: None,
            reason: BoardProjectionReason::Incumbent,
        }
    );
    assert_eq!(state.current().unwrap().cursor(), target);
}

#[test]
fn pinned_projection_remains_unobserved_with_a_runnable_request() {
    let journal = multi_page_authority();
    let mut projection = BoardProjection::new(BoardProjectionMode::Pinned);
    let (send, requests) = writer_requests::channel(2);
    let (answer, _result) = mpsc::sync_channel(1);
    send.send(Request::Read(JournalRead::Cursor { answer }))
        .unwrap();
    let mut state = TaskSnapshotState::default();
    projection.advance(&journal, &requests, &mut state, || -> fn() -> Duration {
        panic!("a pinned projector must not start the clock")
    });
    assert!(matches!(state.page_phase(), Some(PagePhase::ColdTaskHeads)));
    assert!(projection.diagnostics.is_none());
}
