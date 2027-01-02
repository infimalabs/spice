//! Compare two runs from an already retained writer trial, not the live journal.

mod capture;

use std::fmt;
use std::path::Path;

use kens::evidence::Evidence;
use serde::{Deserialize, Serialize};
use wire::rooms::GitObjectId;
use wire::{Digest, Domain, Outcome, ReplyPosition};

use self::capture::{Counts, Policy, Run, Timing};
use super::{Failure, reply};

pub(crate) fn run(matches: &clap::ArgMatches) -> Outcome<Comparison> {
    match inspect(matches) {
        Ok(answer) => reply(ReplyPosition::Direct {}, answer),
        Err(error) => error.outcome(),
    }
}

fn inspect(matches: &clap::ArgMatches) -> Result<Comparison, Failure> {
    let required = |id| matches.get_one::<String>(id).expect("required argument");
    let expected: Digest = required("DIGEST")
        .parse()
        .map_err(|error| invalid("a canonical retained payload digest", format!("{error}")))?;
    let path = Path::new(required("TRACE"));
    let bytes = artifact::read_source(path).map_err(|error| {
        invalid(
            "a readable retained capture within the artifact limit",
            error.to_string(),
        )
    })?;
    compare(&bytes, expected, required("PAIR"))
        .map_err(|error| invalid("one exact, readable writer-accounting capture", error))
}

fn invalid(expected: &str, observed: String) -> Failure {
    Failure::refusal(
        "journal::writer-capture-invalid",
        expected,
        observed,
        "use the exported artifact's payload digest and an exact matched pair ID",
    )
}

#[derive(Deserialize)]
struct PairBinding<'a> {
    matched: &'a str,
}

fn compare(bytes: &[u8], expected: Digest, pair: &str) -> Result<Comparison, String> {
    let observed = Digest::compute(Domain::TaskArtifactPayload, bytes);
    if observed != expected {
        return Err(format!("expected payload {expected}, observed {observed}"));
    }
    let (mut adaptive, mut pin) = (None, None);
    for (index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let line = line.strip_prefix(b"accounting,").unwrap_or(line);
        let context = |error| format!("capture line {}: {error}", index + 1);
        let binding: PairBinding<'_> = serde_json::from_slice(line).map_err(context)?;
        if binding.matched != pair {
            continue;
        }
        let run: Run = serde_json::from_slice(line).map_err(context)?;
        let mode = run.policy;
        let slot = match mode {
            Policy::Adaptive => &mut adaptive,
            Policy::Pin => &mut pin,
        };
        if slot.replace(run).is_some() {
            return Err(format!("multiple {} runs for {pair}", mode.name()));
        }
    }
    Ok(compare_runs(adaptive, pin, expected, pair))
}

#[derive(Serialize)]
pub(crate) struct Comparison {
    artifact: Digest,
    pair: String,
    comparison: Verdict,
    reason: Option<&'static str>,
    adaptive: Option<Observation>,
    pin: Option<Observation>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum Verdict {
    SameWrites,
    DifferentWrites,
    Unknown,
}

fn compare_runs(
    adaptive: Option<Run>,
    pin: Option<Run>,
    artifact: Digest,
    pair: &str,
) -> Comparison {
    let left = adaptive.as_ref().map(|run| run.measure(pair));
    let right = pin.as_ref().map(|run| run.measure(pair));
    let reason = left
        .as_ref()
        .and_then(|measured| measured.as_ref().err().copied())
        .or_else(|| {
            right
                .as_ref()
                .and_then(|measured| measured.as_ref().err().copied())
        });
    let (parity, reason) = match (adaptive.as_ref(), pin.as_ref(), reason) {
        (_, _, Some(reason)) => (Evidence::Unavailable, Some(reason)),
        (Some(a), Some(p), None) if a.source != p.source => {
            (Evidence::Unavailable, Some("source revisions differ"))
        }
        (Some(a), Some(p), None) if !a.same_workload(p) => {
            (Evidence::Unavailable, Some("offered workloads differ"))
        }
        (Some(a), Some(p), None) => (Evidence::Exact(a.same_writes(p)), None),
        _ => (
            Evidence::Unavailable,
            Some("one or both policy runs not recorded"),
        ),
    };
    let comparison = match parity {
        Evidence::Exact(true) => Verdict::SameWrites,
        Evidence::Exact(false) => Verdict::DifferentWrites,
        Evidence::Bounded { .. } | Evidence::Unavailable => Verdict::Unknown,
    };
    Comparison {
        artifact,
        pair: pair.to_owned(),
        comparison,
        reason,
        adaptive: adaptive
            .zip(left)
            .map(|(run, measured)| Observation::new(run, measured)),
        pin: pin
            .zip(right)
            .map(|(run, measured)| Observation::new(run, measured)),
    }
}

#[derive(Serialize)]
struct Observation {
    run: String,
    source_revision: GitObjectId,
    policy: Policy,
    reason: Option<&'static str>,
    counts: Option<Counts>,
    timing: Option<Timing>,
}

impl Observation {
    fn new(run: Run, measured: Result<(Counts, Timing), &'static str>) -> Self {
        let (reason, counts, timing) = match measured {
            Ok((counts, timing)) => (None, Some(counts), Some(timing)),
            Err(reason) => (Some(reason), None, None),
        };
        Self {
            run: run.run,
            source_revision: run.source,
            policy: run.policy,
            reason,
            counts,
            timing,
        }
    }
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{} (capture {})", self.pair, self.artifact)?;
        match self.comparison {
            Verdict::SameWrites => writeln!(f, "Same guarded writes in both captured runs")?,
            Verdict::DifferentWrites => writeln!(f, "Guarded writes differ between captured runs")?,
            Verdict::Unknown => writeln!(
                f,
                "Guarded-write parity unknown: {}",
                self.reason.unwrap_or("unavailable")
            )?,
        }
        for (policy, observation) in [(Policy::Adaptive, &self.adaptive), (Policy::Pin, &self.pin)]
        {
            if let Some(observation) = observation {
                observation.fmt(f)?;
            } else {
                writeln!(f, "{}: not recorded", policy.name())?;
            }
        }
        Ok(())
    }
}

impl fmt::Display for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{} (source {})", self.run, self.source_revision)?;
        match (&self.counts, &self.timing) {
            (Some(counts), Some(timing)) => {
                writeln!(
                    f,
                    "  {} transactions, {} facts, ordered groups {:?}",
                    counts.transactions, counts.facts, counts.group_sizes
                )?;
                write!(
                    f,
                    "  peak {} commits per 5 ms; last commit ",
                    timing.burst_5ms
                )?;
                optional_micros(f, timing.last_commit_us)?;
                f.write_str("; write p95 ")?;
                optional_micros(f, timing.write_p95_us)?;
                f.write_str("; foreground p95 ")?;
                optional_micros(f, timing.foreground_p95_us)?;
                writeln!(f, "; board current {} us", timing.board_current_us)
            }
            _ => writeln!(f, "  unknown: {}", self.reason.unwrap_or("unavailable")),
        }
    }
}

fn optional_micros(f: &mut fmt::Formatter<'_>, time: Option<u64>) -> fmt::Result {
    match time {
        Some(time) => write!(f, "{time} us"),
        None => f.write_str("unknown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_durable_span_without_its_matching_reply_does_not_establish_parity() {
        let trial = |mode: &str, answer_us: u64| {
            json!({
                "matched": "pair", "run": format!("pair-{mode}"), "policy": mode,
                "cohort": "paced", "source": "a".repeat(40), "facts_digest": "a".repeat(64),
                "baseline": 40, "authority": 42, "foreground": [],
                "board_current_us": 80, "consent_current_us": 70,
                "offered": [{"kind": "write", "n": 1, "pairs": 1, "target_us": 5,
                             "offer_us": 10, "enqueue_return_us": 12}],
                "durable": [{"first": 41, "last": 42, "at_us": 30}],
                "writes": [{"n": 1, "answer_us": answer_us, "outcome": "committed",
                            "reason": null, "span": [41, 42]}]
            })
        };
        let adaptive = trial("adaptive", 40);
        let mut pin = trial("pin", 60);
        let report = |pin: &serde_json::Value| {
            let bytes = format!("{adaptive}\n{pin}\n");
            let digest = Digest::compute(Domain::TaskArtifactPayload, bytes.as_bytes());
            compare(bytes.as_bytes(), digest, "pair").unwrap()
        };
        let complete = report(&pin);
        assert!(matches!(complete.comparison, Verdict::SameWrites));
        let a = complete.adaptive.unwrap();
        let p = complete.pin.unwrap();
        assert_eq!(a.counts.unwrap().group_sizes, [2]);
        assert_eq!(a.timing.unwrap().write_p95_us, Some(30));
        assert_eq!(p.timing.unwrap().write_p95_us, Some(50));

        pin["writes"] = json!([]);
        let incomplete = report(&pin);
        assert!(matches!(incomplete.comparison, Verdict::Unknown));
        assert!(incomplete.pin.unwrap().counts.is_none());
    }
}
