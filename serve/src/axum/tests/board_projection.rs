use super::*;
use wire::intent::{
    BoardProjectionAnswer, BoardProjectionPage, BoardProjectionProgress, BoardProjectionRead,
    BoardProjectionReason, BoardProjectionStatus,
};

#[tokio::test(flavor = "current_thread")]
async fn only_the_authenticated_operator_reads_the_page_without_the_writer() {
    let bus = Arc::new(bus::Bus::start(journal::Journal::in_memory().unwrap()).unwrap());
    let commit = commit_stream(&bus, false);
    assert_eq!(
        bus.task_snapshot().unwrap().cursor(),
        commit.cursor().position()
    );
    let capabilities = operator_capabilities();
    let lane = identity(0x4a);
    let lane_capability = identity(0x4b);
    capabilities
        .insert(lane_capability, wire::Actor::Lane(lane))
        .unwrap();
    let app = TestApp::new();
    let (server, _control) = Server::bind_test_streaming(
        Binding::new(LOOPBACK_EPHEMERAL, Access::local()),
        generation(&app, capabilities),
        bus.reader(),
        1,
    )
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let (shutdown, stopped) = oneshot::channel();
    let serving = tokio::spawn(server.up_until(async {
        let _ = stopped.await;
    }));
    let (mut operator_socket, _) = authenticate(address, operator(), epoch()).await;
    let (mut lane_socket, _) = authenticate(address, lane_capability, epoch()).await;

    let (entered, busy) = oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let writer = Arc::clone(&bus);
    let blocked = tokio::task::spawn_blocking(move || {
        writer.transact(move |_| {
            entered.send(()).unwrap();
            let _ = released.recv_timeout(testing::DEADLOCK_GUARD);
            bus::JournalTransaction::settled(())
        })
    });
    fixture_completion(busy).await.unwrap();

    let allowed = read_page(&mut operator_socket, identity(0x4c)).await;
    let denied = read_page(&mut lane_socket, identity(0x4d)).await;
    release
        .send(())
        .expect("both replies precede release of the writer");
    blocked.await.unwrap().unwrap();

    assert_eq!(
        allowed,
        wire::Outcome::Reply(wire::Reply {
            position: wire::ReplyPosition::Direct {},
            body: BoardProjectionAnswer {
                resident: epoch(),
                projection: BoardProjectionStatus::Completed {
                    page: BoardProjectionPage {
                        target: commit.cursor().position(),
                        progress: BoardProjectionProgress::TrustHeads {
                            before: 0,
                            through: 0
                        },
                        budget_rows: journal::FactReadBudget::RETAINED.rows(),
                        next_budget_rows: None,
                        reason: BoardProjectionReason::Incumbent,
                    },
                },
            },
        })
    );
    assert!(
        matches!(denied, wire::Outcome::Refusal(refusal) if refusal.reason() == "command::authority")
    );
    drop((operator_socket, lane_socket));
    shutdown.send(()).unwrap();
    fixture_completion(serving).await.unwrap().unwrap();
}

async fn read_page(
    socket: &mut ClientSocket,
    id: wire::CanonicalUuid,
) -> wire::Outcome<BoardProjectionAnswer> {
    send_client(
        socket,
        &wire::Command {
            v: wire::WireVersion::CURRENT,
            id,
            epoch: epoch(),
            kind: wire::CommandKind::BoardProjectionRead,
            expected: Vec::new(),
            body: BoardProjectionRead {},
        },
    )
    .await;
    let bytes = fixture_completion(next_frame(socket)).await;
    let reply: wire::Response<BoardProjectionAnswer> = wire::decode(&bytes).unwrap();
    assert_eq!((reply.id, reply.epoch), (id, epoch()));
    reply.outcome
}
