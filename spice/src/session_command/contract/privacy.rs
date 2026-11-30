use super::*;

const FIRST_REASONING: &str = "private reasoning from the older window";
const REASONING_SUMMARY: &str = "private summary of the model reasoning";
const SECOND_REASONING: &str = "private reasoning from the newer window";
const OPAQUE_REASONING: &str = "private opaque provider reasoning";

fn assistant_with_reasoning(
    timestamp: &str,
    id: &str,
    reasoning: &str,
    text: &str,
    stop: &str,
) -> Value {
    omp_assistant(
        timestamp,
        id,
        json!([
            {"type": "thinking", "thinking": reasoning},
            {"type": "redactedThinking", "data": OPAQUE_REASONING},
            {"type": "text", "text": text},
        ]),
        stop,
    )
}

fn one_row_detail(page: &Value) -> Value {
    let mut command: Vec<String> = serde_json::from_value(page["rows"][0]["detail"].clone())
        .expect("a sweep row carries its exact turns command");
    command.extend(["--view".to_owned(), "full".to_owned()]);
    reply_forms(&command, &[], "turns")
}

fn dialogue(detail: &Value) -> Vec<String> {
    detail["rows"][0]["dialogue"]
        .as_array()
        .expect("one turn carries typed dialogue")
        .iter()
        .map(|line| {
            line["text"]["text"]
                .as_str()
                .expect("dialogue text is present")
                .to_owned()
        })
        .collect()
}

fn assert_private_reasoning_absent(value: &Value) {
    let rendered = serde_json::to_string(value).expect("the projected page serializes");
    for private in [
        FIRST_REASONING,
        REASONING_SUMMARY,
        SECOND_REASONING,
        OPAQUE_REASONING,
    ] {
        assert!(
            !rendered.contains(private),
            "private reasoning leaked: {private}"
        );
    }
}

#[test]
fn sweep_pages_exclude_reasoning_without_dropping_safe_turn_records() {
    let scratch = Scratch::new("session-sweep-private-reasoning");
    let transcript = scratch.path().join("mixed.jsonl");
    write_jsonl(
        &transcript,
        &[
            omp_header(THREAD, "2026-02-03T00:00:00.000Z"),
            omp_compaction(
                "2026-02-03T00:00:01Z",
                "c1",
                "## Goal\nKeep the older safe turn.",
                "older",
            ),
            omp_user("2026-02-03T00:00:02Z", "u1", "Older operator direction."),
            omp_assistant(
                "2026-02-03T00:00:03Z",
                "a1",
                json!([
                    {"type": "thinking", "thinking": FIRST_REASONING},
                    {"type": "redacted_thinking", "data": OPAQUE_REASONING},
                    {"type": "text", "text": "Older visible progress."},
                    {"type": "toolCall", "id": "call-1", "name": "bash", "arguments": {"command": "cat safe.txt"}},
                ]),
                "toolUse",
            ),
            omp_result("2026-02-03T00:00:04Z", "r1", "call-1", "bash", Some(0)),
            assistant_with_reasoning(
                "2026-02-03T00:00:05Z",
                "a2",
                REASONING_SUMMARY,
                "Older safe final.",
                "stop",
            ),
            omp_compaction(
                "2026-02-03T00:01:00Z",
                "c2",
                "## Goal\nKeep the newer safe turn.",
                "newer",
            ),
            omp_user(
                "2026-02-03T00:01:01Z",
                "u2",
                "<system-notice>Newer safe notice.</system-notice>",
            ),
            assistant_with_reasoning(
                "2026-02-03T00:01:02Z",
                "a3",
                SECOND_REASONING,
                "Newer safe final.",
                "stop",
            ),
        ],
    );
    let input = transcript.to_string_lossy().into_owned();

    let newest = reply_forms(
        &strings(&["session", "sweep", &input, "--limit", "1"]),
        &[],
        "sweep",
    );
    assert_private_reasoning_absent(&newest);
    assert_eq!(
        newest["rows"][0]["latest_final"]["text"],
        "Newer safe final."
    );
    assert_eq!(
        dialogue(&one_row_detail(&newest)),
        [
            "<system-notice>Newer safe notice.</system-notice>",
            "Newer safe final."
        ]
    );

    let continuation: Vec<String> =
        serde_json::from_value(newest["omission"]["continuation"].clone())
            .expect("the first page names its exact continuation");
    let older = reply_forms(&continuation, &[], "sweep");
    assert_private_reasoning_absent(&older);
    assert_eq!(
        older["rows"][0]["latest_final"]["text"],
        "Older safe final."
    );
    assert_eq!(older["rows"][0]["activity"]["commands"], 1);
    assert_eq!(
        dialogue(&one_row_detail(&older)),
        [
            "Older operator direction.",
            "Older visible progress.",
            "Older safe final."
        ]
    );

    scratch.remove();
}
