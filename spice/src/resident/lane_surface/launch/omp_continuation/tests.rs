use super::super::test_support::LaunchFixture;
use super::*;

const ORIGINAL: &str = "018f7777-7777-7444-8888-999999999999";
const COPY: &str = "018f7777-7777-7444-8888-99999999999a";
const LATER: &str = "018f7777-7777-7444-8888-99999999999b";
const FORK: &str = "018f7777-7777-7444-8888-99999999999c";
const FIRST: &str = "{\"type\":\"message\",\"id\":\"first\"}\n";
const SECOND: &str = "{\"type\":\"message\",\"id\":\"second\"}\n";

fn write_session(
    fixture: &LaunchFixture,
    id: &str,
    second: u8,
    of: Option<&str>,
    body: &str,
) -> PathBuf {
    let header = serde_json::json!({
        "type": "session", "version": 3, "id": id, "cwd": fixture.root, "continuationOf": of,
    });
    let path = fixture
        .root
        .join(format!("2026-12-16T19-38-{second:02}-827Z_{id}.jsonl"));
    fs::write(&path, format!("{{\"type\":\"title\"}}\n{header}\n{body}")).unwrap();
    path
}

fn selected(fixture: &LaunchFixture) -> io::Result<Option<CanonicalUuid>> {
    select(
        &fixture.root,
        &fixture.root,
        ORIGINAL.parse().unwrap(),
        || false,
    )
}

#[test]
fn extends_every_retained_record_and_ignores_a_newer_unrelated_session() {
    let fixture = LaunchFixture::new();
    write_session(&fixture, ORIGINAL, 1, None, FIRST);
    write_session(
        &fixture,
        COPY,
        2,
        Some(ORIGINAL),
        &format!("{FIRST}{SECOND}"),
    );
    write_session(
        &fixture,
        LATER,
        3,
        Some(COPY),
        &format!("{FIRST}{SECOND}{FIRST}"),
    );
    write_session(&fixture, FORK, 4, None, &format!("{FIRST}{SECOND}"));
    assert_eq!(selected(&fixture).unwrap(), Some(LATER.parse().unwrap()));
}

#[test]
fn refuses_forks_in_the_continuation_chain_then_retries_from_the_same_transcript() {
    let fixture = LaunchFixture::new();
    let original = write_session(&fixture, ORIGINAL, 1, None, FIRST);
    let contents = fs::read(&original).unwrap();
    write_session(
        &fixture,
        COPY,
        2,
        Some(ORIGINAL),
        &format!("{FIRST}{SECOND}"),
    );
    let other = write_session(&fixture, LATER, 3, Some(ORIGINAL), FIRST);
    assert_eq!(
        selected(&fixture).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(&original).unwrap(), contents);
    fs::remove_file(other).unwrap();
    assert_eq!(selected(&fixture).unwrap(), Some(COPY.parse().unwrap()));
}

#[test]
fn refuses_missing_or_changed_records_even_when_the_header_claims_descent() {
    let fixture = LaunchFixture::new();
    write_session(&fixture, ORIGINAL, 1, None, &format!("{FIRST}{SECOND}"));
    for body in [FIRST, SECOND] {
        write_session(&fixture, COPY, 2, Some(ORIGINAL), body);
        assert_eq!(
            selected(&fixture).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
