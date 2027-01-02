use serde::{Deserialize, Serialize};
use wire::Digest;
use wire::rooms::GitObjectId;

#[derive(Deserialize)]
pub(super) struct Run {
    pub(super) run: String,
    pub(super) cohort: String,
    pub(super) source: GitObjectId,
    pub(super) policy: Policy,
    baseline: u64,
    authority: u64,
    facts_digest: Digest,
    offered: Vec<Offer>,
    durable: Vec<Commit>,
    writes: Vec<WriteReply>,
    foreground: Vec<ReadReply>,
    consent_current_us: u64,
    board_current_us: u64,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Policy {
    Adaptive,
    Pin,
}

impl Policy {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Adaptive => "adaptive",
            Self::Pin => "pin",
        }
    }
}

#[derive(Deserialize)]
struct Offer {
    kind: Operation,
    n: u64,
    pairs: Option<u64>,
    target_us: u64,
    offer_us: u64,
    enqueue_return_us: u64,
}

impl Offer {
    fn identity(&self) -> (Operation, u64, Option<u64>, u64) {
        (self.kind, self.n, self.pairs, self.target_us)
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Operation {
    Write,
    Foreground,
}

#[derive(Deserialize)]
struct Commit {
    first: u64,
    last: u64,
    at_us: u64,
}

#[derive(Deserialize)]
struct WriteReply {
    n: u64,
    answer_us: u64,
    outcome: WriteOutcome,
    reason: Option<String>,
    span: Option<[u64; 2]>,
}

impl WriteReply {
    fn effect(&self) -> (u64, WriteOutcome, Option<&str>, Option<[u64; 2]>) {
        (self.n, self.outcome, self.reason.as_deref(), self.span)
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum WriteOutcome {
    Committed,
    Empty,
    GuardRefused,
}

#[derive(Deserialize)]
struct ReadReply {
    n: u64,
    answer_us: u64,
    cursor: u64,
}

#[derive(Serialize)]
pub(super) struct Counts {
    pub(super) transactions: usize,
    pub(super) facts: u64,
    pub(super) group_sizes: Vec<u64>,
}

#[derive(Serialize)]
pub(super) struct Timing {
    pub(super) last_commit_us: Option<u64>,
    pub(super) write_p95_us: Option<u64>,
    pub(super) foreground_p95_us: Option<u64>,
    pub(super) burst_5ms: usize,
    offer_lateness_p95_us: Option<u64>,
    offer_lateness_max_us: Option<u64>,
    enqueue_return_max_us: Option<u64>,
    consent_current_us: u64,
    pub(super) board_current_us: u64,
}

impl Run {
    pub(super) fn same_workload(&self, other: &Self) -> bool {
        self.cohort == other.cohort
            && self.baseline == other.baseline
            && self
                .offered
                .iter()
                .map(Offer::identity)
                .eq(other.offered.iter().map(Offer::identity))
    }

    pub(super) fn same_writes(&self, other: &Self) -> bool {
        self.authority == other.authority
            && self.facts_digest == other.facts_digest
            && self
                .writes
                .iter()
                .map(WriteReply::effect)
                .eq(other.writes.iter().map(WriteReply::effect))
    }

    pub(super) fn measure(&self, pair: &str) -> Result<(Counts, Timing), &'static str> {
        if self
            .run
            .strip_prefix(pair)
            .and_then(|suffix| suffix.strip_prefix('-'))
            != Some(self.policy.name())
        {
            return Err("run identity does not match the selected pair and policy");
        }
        if self.writes.windows(2).any(|pair| pair[0].n >= pair[1].n)
            || self
                .foreground
                .windows(2)
                .any(|pair| pair[0].n >= pair[1].n)
        {
            return Err("duplicate or out-of-order offer replies");
        }
        let mut writes = self.writes.iter();
        let mut foreground = self.foreground.iter();
        let mut commits = self.durable.iter();
        let mut progress = Progress {
            cursor: self.baseline,
            last_commit: None,
            group_sizes: Vec::with_capacity(self.durable.len()),
        };
        let mut timing = Samples::default();
        for offer in &self.offered {
            timing.record_offer(offer)?;
            match offer.kind {
                Operation::Write => {
                    let reply = writes
                        .next()
                        .filter(|reply| reply.n == offer.n)
                        .ok_or("write offer has no matching reply")?;
                    timing.write.push(latency(offer, reply.answer_us)?);
                    if reply.outcome == WriteOutcome::Committed {
                        let commit = commits.next().ok_or("missing durable boundary")?;
                        progress.commit(offer, reply, commit)?;
                    } else if reply.span.is_some() {
                        return Err("non-committed reply has a durable span");
                    }
                }
                Operation::Foreground => {
                    let reply = foreground
                        .next()
                        .filter(|reply| reply.n == offer.n)
                        .ok_or("foreground offer has no matching reply")?;
                    timing.foreground.push(latency(offer, reply.answer_us)?);
                    if reply.cursor != self.baseline
                        && self
                            .durable
                            .binary_search_by_key(&reply.cursor, |commit| commit.last)
                            .is_err()
                    {
                        return Err("foreground reply has no durable cursor boundary");
                    }
                }
            }
        }
        if writes.next().is_some() || foreground.next().is_some() || commits.next().is_some() {
            return Err("unmatched replies or durable boundaries");
        }
        if self.offered.is_empty()
            || progress.cursor != self.authority
            || progress
                .last_commit
                .is_some_and(|last| last > self.consent_current_us)
            || self.consent_current_us > self.board_current_us
        {
            return Err("capture does not establish a completed drain");
        }
        Ok((
            Counts {
                transactions: progress.group_sizes.len(),
                facts: progress.cursor - self.baseline,
                group_sizes: progress.group_sizes,
            },
            timing.finish(self, progress.last_commit),
        ))
    }
}

struct Progress {
    cursor: u64,
    last_commit: Option<u64>,
    group_sizes: Vec<u64>,
}

impl Progress {
    fn commit(
        &mut self,
        offer: &Offer,
        reply: &WriteReply,
        commit: &Commit,
    ) -> Result<(), &'static str> {
        if self.cursor.checked_add(1) != Some(commit.first)
            || commit.first > commit.last
            || reply.span != Some([commit.first, commit.last])
        {
            return Err("durable spans do not exactly cover the committed replies");
        }
        if commit.at_us < offer.offer_us
            || commit.at_us > reply.answer_us
            || self.last_commit.is_some_and(|last| last > commit.at_us)
        {
            return Err("incompatible durable timing boundaries");
        }
        self.group_sizes.push(commit.last - self.cursor);
        self.cursor = commit.last;
        self.last_commit = Some(commit.at_us);
        Ok(())
    }
}

#[derive(Default)]
struct Samples {
    write: Vec<u64>,
    foreground: Vec<u64>,
    offer_lateness: Vec<u64>,
    enqueue_return_max_us: Option<u64>,
}

impl Samples {
    fn record_offer(&mut self, offer: &Offer) -> Result<(), &'static str> {
        let lateness = offer
            .offer_us
            .checked_sub(offer.target_us)
            .ok_or("offer precedes its scheduled target")?;
        let enqueue = offer
            .enqueue_return_us
            .checked_sub(offer.offer_us)
            .ok_or("enqueue return precedes the offer")?;
        self.offer_lateness.push(lateness);
        self.enqueue_return_max_us = self.enqueue_return_max_us.max(Some(enqueue));
        Ok(())
    }

    fn finish(mut self, run: &Run, last_commit_us: Option<u64>) -> Timing {
        let offer_lateness_max_us = self.offer_lateness.iter().copied().max();
        Timing {
            last_commit_us,
            write_p95_us: p95(&mut self.write),
            foreground_p95_us: p95(&mut self.foreground),
            burst_5ms: burst(&run.durable),
            offer_lateness_p95_us: p95(&mut self.offer_lateness),
            offer_lateness_max_us,
            enqueue_return_max_us: self.enqueue_return_max_us,
            consent_current_us: run.consent_current_us,
            board_current_us: run.board_current_us,
        }
    }
}

fn latency(offer: &Offer, answered: u64) -> Result<u64, &'static str> {
    answered
        .checked_sub(offer.offer_us)
        .ok_or("reply precedes its offer")
}

fn p95(samples: &mut [u64]) -> Option<u64> {
    const TAIL_DIVISOR: usize = 20;
    let rank = samples.len() - samples.len() / TAIL_DIVISOR;
    Some(*samples.select_nth_unstable(rank.checked_sub(1)?).1)
}

fn burst(commits: &[Commit]) -> usize {
    const WINDOW_US: u64 = 5_000;
    let (mut end, mut peak) = (0, 0);
    for (start, first) in commits.iter().enumerate() {
        while commits
            .get(end)
            .is_some_and(|last| last.at_us - first.at_us < WINDOW_US)
        {
            end += 1;
        }
        peak = peak.max(end - start);
    }
    peak
}
