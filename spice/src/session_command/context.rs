use super::*;
use model::ContextRecord;
use spice::repository::Repository;

/// Tape bytes read on each side of the boundary; the page covers every
/// complete record inside them.
const WINDOW_BYTES: u64 = 256 * 1024;

pub(super) fn build(
    matches: &ArgMatches,
    path: &[&str],
    environment: &Environment,
) -> Result<Report, Refusal> {
    let page = crate::read_page::Page::from_matches(matches, path)?;
    let session = required(matches, "SESSION")?;
    let lane = parse::<wire::CanonicalUuid>(matches, "lane")?;
    let vendor = parse::<wire::Name>(matches, "vendor")?;
    let stream = required(matches, "stream")?;
    let source = parse::<wire::CanonicalUuid>(matches, "source")?;
    let member = parse::<u64>(matches, "member")?;
    let offset = parse::<u64>(matches, "offset")?;
    if stream != wire::body::TASK_CREATION_CONTEXT_STREAM {
        return Err(refusal(
            "session::context-stream-unregistered",
            Some(stream),
            "use the selected accounted stream retained by task creation context",
        ));
    }
    refuse_own_live_session(&session, environment)?;
    let dialect = spice::extension::VENDORS
        .iter()
        .find(|entry| entry.vendor.name() == vendor.as_str())
        .map(|entry| entry.vendor.dialect())
        .ok_or_else(|| {
            refusal(
                "session::context-vendor-unknown",
                Some(vendor.to_string()),
                "run the unmodified command rendered by task show or task next",
            )
        })?;

    let current = environment.cwd.as_deref().ok_or_else(|| {
        refusal(
            "session::context-repository-unavailable",
            None,
            "run the retained command from the task repository",
        )
    })?;
    let repository = Repository::discover(current).map_err(|error| {
        refusal(
            spice::repository::ResolveError::REASON,
            Some(error.to_string()),
            "run the retained command from the task repository",
        )
    })?;
    let state = repository.admit_state().map_err(|error| {
        refusal(
            "session::context-repository-unavailable",
            Some(error.to_string()),
            "restore the repository-owned Spice state before rehydrating task context",
        )
    })?;
    let root = state.lane_tape(lane).join(vendor.as_str());
    let tape = retained_tape(&root, source)?;
    let (extents, boundary_index) = retained_boundary(&tape, member, offset)?;

    let before = records_before(&tape, &extents, boundary_index, offset)?;
    let after = records_after(&tape, &extents, boundary_index, offset)?;
    let page = match context_page(page, &before, &after, |record| withheld(dialect, record))? {
        crate::read_page::Paged::Shown(page) => page,
        crate::read_page::Paged::Exported(export) => return Ok(Report::Exported { export }),
    };
    Ok(Report::Context {
        identity: session,
        lane: lane.to_string(),
        vendor: vendor.to_string(),
        stream,
        source: source.to_string(),
        member,
        offset,
        page,
    })
}

/// What a record reads when it cannot be shown free of reasoning.
const WITHHELD_RECORD: &str = "[record withheld: not a structured vendor record]";

/// Records as another model may read them.
///
/// The reply lands in a model's context, and a provider refuses a request
/// that carries another session's reasoning, so every reasoning payload is
/// withheld and a record that cannot be shown free of it is withheld whole.
fn withheld(dialect: listen::Dialect, record: &str) -> String {
    listen::withhold_reasoning(dialect, record).unwrap_or_else(|| WITHHELD_RECORD.to_owned())
}

/// Build the page only after both raw windows have been validated.
fn context_page(
    page: crate::read_page::Page,
    before: &[String],
    after: &[String],
    mut redact: impl FnMut(&str) -> String,
) -> Result<crate::read_page::Paged<ContextRecord>, Refusal> {
    let resumed = match page.after() {
        Some(cursor) => resume_at(cursor, before.len(), after.len()).ok_or_else(|| {
            refusal(
                "session::cursor-invalid",
                Some(cursor.to_owned()),
                "pass the --after cursor exactly as a continuation named it",
            )
        })?,
        None => 0,
    };
    let max_text = page.limits().text;
    let rows = (0..before.len().max(after.len()))
        .flat_map(|index| {
            [
                before
                    .iter()
                    .rev()
                    .nth(index)
                    .map(|text| ("before", index + 1, text)),
                after.get(index).map(|text| ("after", index + 1, text)),
            ]
            .into_iter()
            .flatten()
        })
        .skip(resumed)
        .map(|(side, distance, text)| {
            let text = crate::read_page::clip(&redact(text), max_text);
            (
                ContextRecord {
                    side,
                    distance,
                    text,
                },
                format!("{side}-{distance}"),
            )
        });
    page.admit(rows, before.len() + after.len() - resumed)
}

/// The record counts on each side can differ; distance never changes sides.
fn resume_at(cursor: &str, before: usize, after: usize) -> Option<usize> {
    let (side, raw_distance) = cursor.split_once('-')?;
    let distance = raw_distance.parse::<usize>().ok()?;
    let index = distance.checked_sub(1)?;
    if distance.to_string() != raw_distance {
        return None;
    }
    let nearer = before.min(index) + after.min(index);
    match side {
        "before" if index < before => Some(nearer),
        "after" if index < after => Some(nearer + usize::from(index < before)),
        _ => None,
    }
}

fn retained_tape(
    root: &std::path::Path,
    source: wire::CanonicalUuid,
) -> Result<tape::Tape, Refusal> {
    let tape = tape::Tape::open_existing(root).map_err(|error| {
        refusal(
            "session::context-source-missing",
            Some(format!("{}: {error}", root.display())),
            "restore the exact repository-owned lane/vendor tape",
        )
    })?;
    let observed = tape.source_id().map_err(|error| {
        refusal(
            "session::context-source-missing",
            Some(error.to_string()),
            "restore the tape source identity retained by the task",
        )
    })?;
    if observed.as_str() != source.to_string() {
        return Err(refusal(
            "session::context-source-replaced",
            Some(format!("expected={source} observed={observed}")),
            "restore the exact tape generation retained by the task",
        ));
    }
    Ok(tape)
}

fn retained_boundary(
    tape: &tape::Tape,
    member: u64,
    offset: u64,
) -> Result<(Vec<tape::Extent>, usize), Refusal> {
    let extents = tape.extents().map_err(|error| {
        refusal(
            "session::context-source-unreadable",
            Some(error.to_string()),
            "repair or restore the retained tape generation",
        )
    })?;
    let boundary_index = extents
        .iter()
        .position(|extent| extent.member == member)
        .ok_or_else(|| {
            refusal(
                "session::context-source-truncated",
                Some(format!("member={member} offset={offset}")),
                "restore the tape member carrying the retained boundary",
            )
        })?;
    let extent = extents[boundary_index];
    if offset > extent.length {
        return Err(refusal(
            "session::context-source-truncated",
            Some(format!(
                "member={member} offset={offset} length={}",
                extent.length
            )),
            "restore the complete tape bytes through the retained boundary",
        ));
    }
    if !matches!(
        preceding_byte(tape, &extents, boundary_index, offset)?,
        None | Some(b'\n')
    ) {
        return Err(refusal(
            "session::context-non-boundary",
            Some(format!("member={member} offset={offset}")),
            "use the next complete-record member and offset retained by task authority",
        ));
    }

    Ok((extents, boundary_index))
}

fn preceding_byte(
    tape: &tape::Tape,
    extents: &[tape::Extent],
    index: usize,
    offset: u64,
) -> Result<Option<u8>, Refusal> {
    let position = if offset > 0 {
        Some((extents[index].member, offset - 1))
    } else {
        extents[..index]
            .iter()
            .rfind(|extent| extent.length > 0)
            .map(|extent| (extent.member, extent.length - 1))
    };
    let Some((member, offset)) = position else {
        return Ok(None);
    };
    let bytes = tape
        .read(tape::Locus::new(member, offset, 1))
        .map_err(|error| source_read_refusal(member, offset, error))?;
    Ok(bytes.first().copied())
}

fn records_before(
    tape: &tape::Tape,
    extents: &[tape::Extent],
    boundary_index: usize,
    offset: u64,
) -> Result<Vec<String>, Refusal> {
    let mut chunks = Vec::new();
    let mut start = None;
    let mut remaining = WINDOW_BYTES;
    for index in (0..=boundary_index).rev() {
        if remaining == 0 {
            break;
        }
        let extent = extents[index];
        let end = if index == boundary_index {
            offset
        } else {
            extent.length
        };
        let length = end.min(remaining);
        if length == 0 {
            continue;
        }
        let offset = end - length;
        let bytes = tape
            .read(tape::Locus::new(extent.member, offset, length))
            .map_err(|error| source_read_refusal(extent.member, offset, error))?;
        chunks.push(bytes);
        start = Some((index, offset));
        remaining -= length;
    }
    chunks.reverse();
    let bytes = chunks.concat();
    let starts_at_boundary = match start {
        Some((index, offset)) => matches!(
            preceding_byte(tape, extents, index, offset)?,
            None | Some(b'\n')
        ),
        None => true,
    };
    complete_records(&bytes, starts_at_boundary, true)
}

fn records_after(
    tape: &tape::Tape,
    extents: &[tape::Extent],
    boundary_index: usize,
    offset: u64,
) -> Result<Vec<String>, Refusal> {
    let mut bytes = Vec::new();
    let mut remaining = WINDOW_BYTES;
    for (index, extent) in extents.iter().copied().enumerate().skip(boundary_index) {
        if remaining == 0 {
            break;
        }
        let start = if index == boundary_index { offset } else { 0 };
        let length = extent.length.saturating_sub(start).min(remaining);
        if length == 0 {
            continue;
        }
        let chunk = tape
            .read(tape::Locus::new(extent.member, start, length))
            .map_err(|error| source_read_refusal(extent.member, start, error))?;
        bytes.extend(chunk);
        remaining -= length;
    }
    complete_records(&bytes, true, false)
}

fn complete_records(
    bytes: &[u8],
    starts_at_boundary: bool,
    ends_at_boundary: bool,
) -> Result<Vec<String>, Refusal> {
    let start = if starts_at_boundary {
        0
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |position| position + 1)
    };
    let end = if ends_at_boundary {
        bytes.len()
    } else {
        bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(start, |position| position + 1)
    };
    let text = std::str::from_utf8(&bytes[start..end]).map_err(|error| {
        refusal(
            "session::context-source-undecodable",
            Some(error.to_string()),
            "restore the original UTF-8 vendor transcript bytes",
        )
    })?;
    Ok(text
        .split_inclusive('\n')
        .map(|row| row.trim_end_matches('\n').to_owned())
        .collect())
}

fn required(matches: &ArgMatches, name: &str) -> Result<String, Refusal> {
    matches.get_one::<String>(name).cloned().ok_or_else(|| {
        refusal(
            "session::context-coordinate-missing",
            Some(name.to_owned()),
            "run the complete command rendered by task show or task next",
        )
    })
}

fn parse<T>(matches: &ArgMatches, name: &str) -> Result<T, Refusal>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let value = required(matches, name)?;
    value.parse().map_err(|error| {
        refusal(
            "session::context-coordinate-invalid",
            Some(format!("{name}={value}: {error}")),
            "run the unmodified command rendered by task show or task next",
        )
    })
}

/// Refuse to hand a live session its own transcript.
///
/// The retained context command names the session whose tape it reads. When
/// that name is the caller's own live vendor identity, every assistant record
/// the reply would carry was produced by the model reading it, and feeding
/// its own words back poisons each later turn of the same session. The
/// caller's identity is whatever a vendor put in the process environment; a
/// match on either the canonical form or the raw text refuses before any tape
/// is opened.
fn refuse_own_live_session(session: &str, environment: &Environment) -> Result<(), Refusal> {
    let requested = source::canonical_thread(session);
    for row in &environment.vendors {
        let Some(identity) = row.identity.as_deref() else {
            continue;
        };
        let raw = identity.to_string_lossy();
        let same_text = raw.trim() == session.trim();
        let same_thread = requested.is_some() && source::canonical_thread(&raw) == requested;
        if !(same_text || same_thread) {
            continue;
        }
        return Err(refusal(
            "session::context-live-session-self",
            Some(format!(
                "{} names the requested session",
                row.vendor.thread_id_environment()
            )),
            "a live session never reads its own context; rehydrate from a different session or read the task transcript after this session ends",
        ));
    }
    Ok(())
}

fn source_read_refusal(member: u64, offset: u64, error: tape::Error) -> Refusal {
    refusal(
        "session::context-source-truncated",
        Some(format!("member={member} offset={offset}: {error}")),
        "restore the exact retained tape generation and member bytes",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "spice-session-context-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).expect("context scratch root is unique");
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).expect("context scratch is removed");
        }
    }

    fn source(tape: &tape::Tape) -> wire::CanonicalUuid {
        tape.source_id()
            .expect("fixture source reads")
            .as_str()
            .parse()
            .expect("tape source is canonical")
    }

    #[test]
    fn retained_context_reads_a_bounded_complete_record_window_from_a_real_tape() {
        let scratch = Scratch::new();
        let tape = tape::Tape::open(&scratch.0).expect("fixture tape opens");
        let complete = (0..21)
            .map(|index| format!("record-{index:02}\n"))
            .collect::<String>();
        let boundary = (0..11)
            .map(|index| format!("record-{index:02}\n").len() as u64)
            .sum::<u64>();
        tape.tee(format!("{complete}partial-tail").as_bytes())
            .expect("fixture transcript appends");

        let admitted = retained_tape(&scratch.0, source(&tape)).expect("exact source admits");
        let (extents, index) =
            retained_boundary(&admitted, 1, boundary).expect("complete boundary admits");
        assert_eq!(
            records_before(&admitted, &extents, index, boundary).expect("before window reads"),
            (0..11)
                .map(|index| format!("record-{index:02}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            records_after(&admitted, &extents, index, boundary).expect("after window reads"),
            (11..21)
                .map(|index| format!("record-{index:02}"))
                .collect::<Vec<_>>(),
            "the window carries complete records and omits an unterminated tail"
        );
    }

    #[test]
    fn retained_context_refuses_missing_replaced_truncated_and_non_boundary_sources() {
        let scratch = Scratch::new();
        let tape = tape::Tape::open(&scratch.0).expect("fixture tape opens");
        tape.tee(b"first\nsecond\n")
            .expect("fixture transcript appends");
        let actual = source(&tape);
        let absent = scratch.0.join("absent");
        let expected = [
            "018f82d4-6f59-7d06-92e3-bce9131163c2",
            "018f82d4-6f59-7d06-92e3-bce9131163c3",
        ]
        .into_iter()
        .map(|value| value.parse().expect("fixture UUID"))
        .find(|candidate| candidate != &actual)
        .expect("one fixture UUID differs from the tape source");

        assert_eq!(
            retained_tape(&absent, actual)
                .expect_err("missing tape refuses")
                .reason(),
            "session::context-source-missing"
        );
        assert_eq!(
            retained_tape(&scratch.0, expected)
                .expect_err("another source generation refuses")
                .reason(),
            "session::context-source-replaced"
        );
        assert_eq!(
            retained_boundary(&tape, 2, 0)
                .expect_err("missing member refuses")
                .reason(),
            "session::context-source-truncated"
        );
        assert_eq!(
            retained_boundary(&tape, 1, 99)
                .expect_err("missing bytes refuse")
                .reason(),
            "session::context-source-truncated"
        );
        assert_eq!(
            retained_boundary(&tape, 1, 2)
                .expect_err("mid-record coordinate refuses")
                .reason(),
            "session::context-non-boundary"
        );
    }

    #[test]
    fn retained_context_joins_records_across_members_and_checks_the_member_edge() {
        let scratch = Scratch::new();
        let tape = tape::Tape::open(&scratch.0).expect("fixture tape opens");
        tape.tee(b"joined-").expect("record prefix appends");
        tape.seal().expect("record prefix seals");
        tape.tee(b"record\nnext\n").expect("record suffix appends");

        assert_eq!(
            retained_boundary(&tape, 2, 0)
                .expect_err("a member split is not a record boundary")
                .reason(),
            "session::context-non-boundary"
        );
        let (extents, index) =
            retained_boundary(&tape, 2, 7).expect("complete cross-member record admits");
        assert_eq!(
            records_before(&tape, &extents, index, 7).expect("cross-member window reads"),
            ["joined-record"]
        );
        assert_eq!(
            records_after(&tape, &extents, index, 7).expect("following window reads"),
            ["next"]
        );
    }

    #[test]
    fn record_decoding_discards_clipped_codepoints_but_refuses_invalid_complete_records() {
        assert_eq!(
            complete_records(&[0x82, 0xac, b'\n', b'o', b'k', b'\n'], false, true)
                .expect("clipped UTF-8 belongs to the discarded partial record"),
            ["ok"]
        );
        assert_eq!(
            complete_records(&[0xff, b'\n'], true, true)
                .expect_err("invalid complete record refuses")
                .reason(),
            "session::context-source-undecodable"
        );
    }

    const LIVE_SESSION: &str = "2bf7ba62-0002-4434-83a6-12065e5fa058";
    const OTHER_SESSION: &str = "018f82d4-6f59-7d06-92e3-bce9131163c2";

    fn live_environment(identity: &str) -> Environment {
        Environment::new(
            vec![VendorEnvironment::new(
                &spice::extension::OMP,
                Some(std::ffi::OsString::from(identity)),
            )],
            None,
            None,
            None,
        )
    }

    fn context_matches(session: &str, options: &[&str]) -> ArgMatches {
        crate::cli::command()
            .try_get_matches_from(
                [
                    "spice",
                    "session",
                    "context",
                    session,
                    "--lane",
                    "47f8b187-f5ec-4644-a2bd-11e077408d0e",
                    "--vendor",
                    "omp",
                    "--stream",
                    wire::body::TASK_CREATION_CONTEXT_STREAM,
                    "--source",
                    OTHER_SESSION,
                    "--member",
                    "1",
                    "--offset",
                    "0",
                ]
                .into_iter()
                .chain(options.iter().copied()),
            )
            .expect("context syntax parses")
    }

    #[test]
    fn retained_context_projects_only_from_the_cursor_through_the_priced_record() {
        use crate::read_page::Paged;

        let scratch = Scratch::new();
        let tape = tape::Tape::open(&scratch.0).unwrap();
        let before =
            "{\"marker\":3}\n{\"marker\":2}\n{\"type\":\"thinking\",\"thinking\":\"hidden\"}\n";
        let after = "malformed\n{\"marker\":4}\n";
        tape.tee(format!("{before}{after}").as_bytes()).unwrap();
        let projections = std::cell::Cell::new(0);
        let run = |options: &[&str]| {
            let tape = retained_tape(&scratch.0, source(&tape)).unwrap();
            let offset = before.len() as u64;
            let (extents, index) = retained_boundary(&tape, 1, offset).unwrap();
            let before = records_before(&tape, &extents, index, offset).unwrap();
            let after = records_after(&tape, &extents, index, offset).unwrap();
            let matches = context_matches(OTHER_SESSION, options);
            let page = crate::read_page::Page::from_matches(
                crate::cli::selected_matches(&matches),
                &["session", "context"],
            )
            .unwrap();
            context_page(page, &before, &after, |row| {
                projections.set(projections.get() + 1);
                withheld(listen::Dialect::Omp, row)
            })
        };
        let shown = |options: &[&str]| match run(options).unwrap() {
            Paged::Shown(page) => page,
            Paged::Exported(_) => panic!("expected shown context"),
        };
        let full = shown(&[]);
        assert_eq!(projections.replace(0), 5);
        assert_eq!(
            full.rows
                .iter()
                .map(|row| (row.side, row.distance))
                .collect::<Vec<_>>(),
            [
                ("before", 1),
                ("after", 1),
                ("before", 2),
                ("after", 2),
                ("before", 3)
            ]
        );
        let encoded = serde_json::to_string(&full).unwrap();
        assert!(encoded.contains(listen::WITHHELD_REASONING) && !encoded.contains("hidden"));
        assert!(encoded.contains(WITHHELD_RECORD));

        let priced = shown(&["--max-bytes", "1"]);
        assert_eq!(projections.replace(0), 1);
        let omitted = priced.omission.unwrap();
        assert!(priced.rows.is_empty());
        assert_eq!(omitted.population, 5);
        assert_eq!(
            omitted.next_bytes,
            wire::encoded_len(&full.rows[0]).unwrap()
        );
        let from_continuation = omitted
            .continuation
            .arguments()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let matches = crate::cli::command()
            .try_get_matches_from(std::iter::once("spice").chain(from_continuation))
            .unwrap();
        let leaf = crate::cli::selected_matches(&matches);
        let limit = leaf.get_one::<String>("max-bytes").unwrap();
        let after = leaf.get_one::<String>("after").unwrap();
        assert_eq!(
            shown(&["--max-bytes", limit, "--after", after]).rows,
            full.rows[..1]
        );
        assert_eq!(projections.replace(0), 2);

        let resumed = shown(&["--after", "after-1", "--limit", "2"]);
        assert_eq!(resumed.rows, full.rows[1..3]);
        assert_eq!(resumed.omission.unwrap().population, 4);
        assert_eq!(projections.replace(0), 3);
        for wrong in ["after-3", "before-03", "before-0"] {
            assert_eq!(
                run(&["--after", wrong]).err().unwrap().reason(),
                "session::cursor-invalid"
            );
        }
        assert_eq!(projections.get(), 0);

        let output = scratch.0.join("context-export.json");
        let Paged::Exported(export) =
            run(&["--after", "before-3", "--export", output.to_str().unwrap()]).unwrap()
        else {
            panic!("expected exact export");
        };
        let expected = wire::encode(&wire::output::Bounded::<_, wire::SpiceCommand> {
            rows: full.rows[4..].to_vec(),
            omission: None,
        })
        .unwrap();
        assert_eq!(std::fs::read(output).unwrap(), expected);
        assert_eq!(
            export.digest,
            wire::Digest::compute(wire::Domain::CliExport, &expected)
        );
        assert_eq!(projections.get(), 1);
    }

    #[test]
    fn a_live_session_never_reads_its_own_context() {
        let environment = live_environment(LIVE_SESSION);
        let matches = context_matches(LIVE_SESSION, &[]);
        let leaf = crate::cli::selected_matches(&matches);
        let refused = build(leaf, &["session", "context"], &environment)
            .expect_err("the caller's own session refuses");
        assert_eq!(refused.reason(), "session::context-live-session-self");
        assert_eq!(
            refused
                .diagnostic()
                .and_then(wire::RefusalDiagnostic::observed),
            Some("SPICE_SESSION names the requested session")
        );

        let dashless = LIVE_SESSION.replace('-', "").to_ascii_uppercase();
        assert_eq!(
            refuse_own_live_session(&dashless, &environment)
                .expect_err("the same thread in another spelling refuses")
                .reason(),
            "session::context-live-session-self"
        );
        let trimmed = live_environment(&format!(" {LIVE_SESSION}\n"));
        assert_eq!(
            refuse_own_live_session(LIVE_SESSION, &trimmed)
                .expect_err("surrounding whitespace in the identity still names the session")
                .reason(),
            "session::context-live-session-self"
        );
    }

    #[test]
    fn another_session_and_an_absent_identity_pass_the_self_check() {
        let environment = live_environment(LIVE_SESSION);
        refuse_own_live_session(OTHER_SESSION, &environment)
            .expect("another session is not the caller's own");

        let unnamed = Environment::new(
            vec![VendorEnvironment::new(&spice::extension::OMP, None)],
            None,
            None,
            None,
        );
        refuse_own_live_session(LIVE_SESSION, &unnamed)
            .expect("no live identity means no session is the caller's own");

        let opaque = live_environment("not-a-thread");
        refuse_own_live_session("not-a-thread", &opaque)
            .expect_err("an opaque identity still refuses its own exact text");
        refuse_own_live_session(OTHER_SESSION, &opaque)
            .expect("an opaque identity refuses nothing else");
    }
}
