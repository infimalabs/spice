use super::*;

#[test]
fn restart_defers_lanes_past_the_eager_budget_without_losing_history() {
    let (root, paths) = resident_fixture("message-backlog-deferred");
    let bus = Bus::start(journal::Journal::in_memory().expect("backlog authority opens"))
        .expect("backlog bus starts");
    let epoch = test_uuid(4);
    let lanes = (20..31).map(test_uuid).collect::<Vec<_>>();
    let [.., ninth, unreadable, empty] = lanes.as_slice() else {
        unreachable!("fixture has eleven lanes");
    };
    seat_backlog_lanes(
        &bus,
        epoch,
        lanes.iter().map(|&lane| {
            (
                lane,
                if lane <= *ninth {
                    lanes[0]
                } else {
                    *unreadable
                },
            )
        }),
        test_uuid(6),
        &root,
    );
    let page_limit = serve::stream::MESSAGE_HISTORY_PAGE_LIMIT;
    let durable_count = page_limit + 3;
    for (index, &lane) in lanes[..9].iter().enumerate() {
        let count = if lane == *ninth { durable_count } else { 1 };
        write_transcript(&paths, lane, index, count);
    }
    let broken_path = paths.lane_tape(*unreadable).join("omp");
    fs::create_dir_all(broken_path.parent().expect("tape parent")).expect("tape parent opens");
    fs::write(&broken_path, "not a tape").expect("unreadable tape fixture");

    let source = message_source(bus.reader(), epoch);
    let residency = current_residency(&bus, epoch).expect("residency reads");
    let mut diagnostic = Vec::new();
    message_surface::restore_agent_messages_indexed(
        &bus.reader(),
        &paths,
        residency.body(),
        &source.message_publisher(),
        &mut message_surface::BacklogReader::indexed(),
        &mut diagnostic,
    )
    .expect("restart restores the eager lanes");
    assert!(
        diagnostic.is_empty(),
        "startup did not touch the damaged tape"
    );
    let accepted = operator_session(epoch);
    let initial = message_snapshot(&source, &accepted, epoch, test_uuid(51));
    assert_eq!(
        initial
            .messages
            .iter()
            .map(|row| row.lane)
            .collect::<Vec<_>>(),
        lanes[..8]
    );
    let cold = history_cursors(&initial)
        .into_iter()
        .filter(|cursor| cursor.before.is_none())
        .collect::<Vec<_>>();
    assert_eq!(
        cold.iter().map(|cursor| cursor.lane).collect::<Vec<_>>(),
        lanes[8..]
    );

    let page = read_chat_history(&source, &accepted, 52, cold);
    assert_eq!(
        page.faults
            .iter()
            .map(|fault| fault.lane)
            .collect::<Vec<_>>(),
        [*unreadable]
    );
    assert!(
        page.frontiers
            .iter()
            .any(|row| { row.lane == *empty && row.state == wire::TranscriptLaneState::Complete })
    );
    assert_eq!(page.messages.len(), page_limit / 3);
    assert_eq!(
        page.messages
            .last()
            .expect("the newest card is present")
            .text,
        format!("lane 8 message {}", durable_count - 1)
    );
    let cursors = history_cursors(&page);
    let [cursor] = cursors.as_slice() else {
        panic!("expected one advancing lane");
    };
    assert_eq!(cursor.lane, *ninth);
    assert_eq!(cursor.before, Some(page.messages[0].locus));
    let older = read_chat_history(&source, &accepted, 53, vec![*cursor]);
    assert!(older.faults.is_empty());
    assert!(
        history_cursors(&older).is_empty(),
        "the durable interval finishes"
    );
    assert_eq!(
        older
            .messages
            .into_iter()
            .chain(page.messages)
            .map(|row| (row.lane, row.text))
            .collect::<Vec<_>>(),
        (0..durable_count)
            .map(|index| (*ninth, format!("lane 8 message {index}")))
            .collect::<Vec<_>>()
    );

    drop(source);
    bus.shutdown().expect("backlog bus stops");
    fs::remove_dir_all(root).expect("backlog fixture cleanup");
}

fn read_chat_history(
    source: &serve::stream::Source,
    accepted: &wire::Accepted,
    id: u8,
    frontiers: Vec<wire::MessageHistoryCursor>,
) -> wire::TranscriptGeneration {
    let frame = source
        .message_history(
            accepted,
            &wire::StreamRequest::MessageHistory {
                v: wire::WireVersion::CURRENT,
                id: test_uuid(id),
                epoch: accepted.epoch,
                frontiers,
            },
        )
        .expect("ordinary Chat history read answers");
    let wire::StreamFrame::MessageHistory { generation, .. } = frame else {
        panic!("expected a history interval");
    };
    generation
}

fn write_transcript(paths: &RuntimePaths, lane: CanonicalUuid, index: usize, count: usize) {
    use std::fmt::Write as _;

    let mut transcript = String::new();
    for number in 0..count {
        writeln!(transcript, r#"{{"timestamp":"2030-04-12T18:{:02}:{:02}.000Z","type":"message_end","message":{{"role":"assistant","content":[{{"type":"text","text":"lane {index} message {number}"}}]}}}}"#, number / 60, number % 60)
            .expect("message encodes");
    }
    let tape = tape::Tape::open(paths.lane_tape(lane).join("omp")).expect("tape opens");
    let mut bytes = transcript.into_bytes();
    bytes.extend_from_slice(PROMPT_RESULT);
    tape.tee(&bytes).expect("transcript is captured");
}
