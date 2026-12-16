use super::super::super::{Outcome, SessionProofError, await_session};
use super::super::test_support::{InertProbes, LaunchFixture};
use super::super::{LaunchProbes, canonical, occupant_launch, omp_sessions, session_temp};
use super::*;

const ORIGINAL: &str = "018f7777-7777-7444-8888-999999999999";
const COPY: &str = "018f7777-7777-7444-8888-99999999999a";
const LATER: &str = "018f7777-7777-7444-8888-99999999999b";
const FORK: &str = "018f7777-7777-7444-8888-99999999999c";
const FIRST: &str = "{\"type\":\"message\",\"id\":\"first\",\"parentId\":null}\n";
const SECOND: &str = "{\"type\":\"message\",\"id\":\"second\",\"parentId\":\"first\"}\n";
const THIRD: &str = "{\"type\":\"message\",\"id\":\"third\",\"parentId\":\"second\"}\n";

fn directory(fixture: &LaunchFixture) -> PathBuf {
    let probes = InertProbes::within(&fixture.paths);
    let home = PathBuf::from(probes.variable("HOME").unwrap());
    omp_sessions(&home).join(vendor::omp::session_paths::session_directory(
        Some(&canonical(&home)),
        Some(&canonical(&session_temp(&probes).unwrap())),
        &fixture.root,
    ))
}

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
    let directory = directory(fixture);
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("2026-12-16T19-38-{second:02}-827Z_{id}.jsonl"));
    fs::write(&path, format!("{{\"type\":\"title\"}}\n{header}\n{body}")).unwrap();
    path
}

fn selected(fixture: &LaunchFixture) -> io::Result<Option<CanonicalUuid>> {
    select(
        &directory(fixture),
        &fixture.root,
        ORIGINAL.parse().unwrap(),
        || false,
    )
    .map(|transcript| transcript.map(|t| t.id))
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
        &format!("{FIRST}{SECOND}{THIRD}"),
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
fn duplicate_id_blocks_wake_until_the_unique_proved_file_can_declare() {
    let fixture = LaunchFixture::new();
    let original = write_session(&fixture, ORIGINAL, 1, None, FIRST);
    let proved = write_session(
        &fixture,
        COPY,
        2,
        Some(ORIGINAL),
        &format!("{FIRST}{SECOND}"),
    );
    let competing = directory(&fixture).join("recovered-copy.jsonl");
    fs::rename(write_session(&fixture, COPY, 3, None, THIRD), &competing).unwrap();
    let later =
        fs::metadata(&proved).unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
    fs::OpenOptions::new()
        .write(true)
        .open(&competing)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(later))
        .unwrap();
    let before = [&original, &proved, &competing].map(|path| fs::read(path).unwrap());
    let launch = || {
        occupant_launch(
            &fixture.paths,
            fixture.request(vendor::Resume::Session(
                vendor::SessionId::new(ORIGINAL).unwrap(),
            )),
            fixture.reporter(),
            &InertProbes::within(&fixture.paths),
        )
    };
    let Err(Outcome::Fault(fault)) = launch() else {
        panic!("two transcripts with the same ID did not block startup");
    };
    assert_eq!(fault.reason, "lane::session-continuation-unproved");
    assert_eq!(
        [&original, &proved, &competing].map(|path| fs::read(path).unwrap()),
        before
    );
    fs::remove_file(&competing).unwrap();

    let reply = |file: Option<&Path>| {
        serde_json::to_vec(&serde_json::json!({
            "id": "spice-state", "type": "response", "command": "get_state", "success": true,
            "data": { "sessionId": COPY, "sessionFile": file },
        }))
        .unwrap()
    };
    let proved = canonical(&proved);
    for file in [Some(competing.as_path()), None] {
        let launch = launch().unwrap();
        assert!(launch.capture.replay(&reply(file)).is_err());
        assert!(
            matches!(await_session(launch.session), Err(SessionProofError::FileMismatched {
            expected, observed
        }) if expected == proved && observed.as_deref() == file)
        );
    }

    let launch = launch().unwrap();
    assert!(
        launch
            .spec
            .argv
            .arguments()
            .windows(2)
            .any(|pair| { pair[0] == "--resume" && pair[1] == proved.as_os_str() })
    );
    launch.capture.replay(&reply(Some(&proved))).unwrap();
    assert_eq!(await_session(launch.session).unwrap().identity, COPY);
    assert_eq!(fs::read(&original).unwrap(), before[0]);
    assert_eq!(fs::read(&proved).unwrap(), before[1]);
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

#[test]
fn rejects_a_copied_transcript_that_resumes_behind_the_retained_leaf() {
    let fixture = LaunchFixture::new();
    let predecessor = format!("{FIRST}{SECOND}");
    let original = write_session(&fixture, ORIGINAL, 1, None, &predecessor);
    let before = fs::read(&original).unwrap();
    let branch = "{\"type\":\"branch_summary\",\"id\":\"branch\",\"parentId\":\"first\"}\n";
    let copy = write_session(
        &fixture,
        COPY,
        2,
        Some(ORIGINAL),
        &format!("{predecessor}{branch}"),
    );
    let candidate = fs::read(&copy).unwrap();
    assert_eq!(
        selected(&fixture).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(&original).unwrap(), before);
    assert_eq!(fs::read(&copy).unwrap(), candidate);

    write_session(
        &fixture,
        COPY,
        2,
        Some(ORIGINAL),
        &format!("{predecessor}{THIRD}"),
    );
    assert_eq!(selected(&fixture).unwrap(), Some(COPY.parse().unwrap()));
}

#[test]
fn resolves_active_leaf_pins_in_both_transcripts() {
    let fixture = LaunchFixture::new();
    let late = "{\"type\":\"model_usage\",\"id\":\"late\",\"parentId\":\"first\",\"activeLeafId\":\"second\"}\n";
    let predecessor = format!("{FIRST}{SECOND}{late}");
    write_session(&fixture, ORIGINAL, 1, None, &predecessor);
    let admitted = Some(COPY.parse().unwrap());
    for (leaf, expected) in [
        ("\"third\"", admitted),
        ("\"missing\"", admitted), // OMP falls back to the last self-selected leaf.
        ("null", None),
        ("\"first\"", None),
    ] {
        let tail = format!(
            "{{\"type\":\"model_usage\",\"id\":\"tail\",\"parentId\":\"first\",\"activeLeafId\":{leaf}}}\n"
        );
        write_session(
            &fixture,
            COPY,
            2,
            Some(ORIGINAL),
            &format!("{predecessor}{THIRD}{tail}"),
        );
        match expected {
            Some(_) => assert_eq!(selected(&fixture).unwrap(), expected),
            None => assert_eq!(
                selected(&fixture).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            ),
        }
    }
}

#[test]
fn rejects_a_new_conversation_or_unprovable_active_parents() {
    let fixture = LaunchFixture::new();
    write_session(&fixture, ORIGINAL, 1, None, FIRST);
    for tail in [
        "{\"type\":\"reset_boundary\",\"id\":\"clear\",\"parentId\":\"first\"}\n",
        "{\"type\":\"message\",\"id\":\"second\",\"parentId\":\"missing\"}\n",
        "{\"type\":\"message\",\"id\":\"second\",\"parentId\":\"second\"}\n",
    ] {
        write_session(&fixture, COPY, 2, Some(ORIGINAL), &format!("{FIRST}{tail}"));
        assert_eq!(
            selected(&fixture).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
