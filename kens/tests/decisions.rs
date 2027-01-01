use core::time::Duration;
use kens::decision::{Decision, HoldReason, Refusal, Sample, Tracker, Transition, Unsettled};
use kens::evidence::{Criterion, Evidence, Gap, Invalid};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Width {
    One,
    Two,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Revisit {
    Dispatch,
    PageCompletion,
}

const PROOF_WAVE: &str = "eligible proof wave";

fn proof_sample(sequence: u64, evidence: Evidence<f64>) -> Sample<'static, &'static str, f64> {
    Sample {
        scope: &PROOF_WAVE,
        sequence,
        evidence,
    }
}

fn widen_proof() -> Transition<Width, f64, Revisit> {
    Transition {
        target: Width::Two,
        criterion: Criterion::Below(2.0),
        on_overlap: Unsettled::Recheck(Revisit::Dispatch),
        on_unavailable: Unsettled::Hold,
    }
}

#[test]
fn proof_widens_only_when_the_whole_load_reading_is_below_its_limit() {
    let mut proof = Tracker::new(PROOF_WAVE);
    let transition = widen_proof();
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(0, Evidence::Unavailable),
            transition
        ),
        Ok(Decision::Hold(HoldReason::Unsettled(Gap::Unavailable))),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(1, Evidence::Exact(2.0)),
            transition
        ),
        Ok(Decision::Hold(HoldReason::NotReached)),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(
                2,
                Evidence::Bounded {
                    lower: 1.0,
                    upper: 2.0,
                },
            ),
            transition,
        ),
        Ok(Decision::Recheck {
            gap: Gap::Overlap,
            at: Revisit::Dispatch,
        }),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(3, Evidence::Exact(0.0)),
            transition
        ),
        Ok(Decision::Propose(Width::Two)),
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JournalPage {
    Small,
    Normal,
}

#[test]
fn journal_changes_only_the_next_page_when_service_time_settles_the_choice() {
    let initial_horizon = 320;
    let target = Duration::from_millis(12);
    let mut journal = Tracker::new(initial_horizon);
    let sample = |sequence, evidence| Sample {
        scope: &initial_horizon,
        sequence,
        evidence,
    };
    let reduce = Transition {
        target: JournalPage::Small,
        criterion: Criterion::AtLeast(target),
        on_overlap: Unsettled::Recheck(Revisit::PageCompletion),
        on_unavailable: Unsettled::Recheck(Revisit::PageCompletion),
    };
    let observed = Evidence::Bounded {
        lower: target,
        upper: Duration::from_millis(15),
    };
    assert_eq!(
        journal.decide(&JournalPage::Normal, sample(0, observed), reduce),
        Ok(Decision::Propose(JournalPage::Small)),
    );

    let recovery = Duration::from_millis(8);
    let restore = Transition {
        target: JournalPage::Normal,
        criterion: Criterion::AtMost(recovery),
        on_overlap: Unsettled::Hold,
        on_unavailable: Unsettled::Recheck(Revisit::PageCompletion),
    };
    assert_eq!(
        journal.decide(
            &JournalPage::Small,
            sample(1, Evidence::Unavailable),
            restore
        ),
        Ok(Decision::Recheck {
            gap: Gap::Unavailable,
            at: Revisit::PageCompletion,
        }),
    );
    assert_eq!(
        journal.decide(
            &JournalPage::Small,
            sample(2, Evidence::Exact(recovery)),
            restore
        ),
        Ok(Decision::Propose(JournalPage::Normal)),
    );
}

#[test]
fn repeated_events_do_not_reissue_a_proposal_and_ignored_proposals_do_not_apply() {
    let mut proof = Tracker::new(PROOF_WAVE);
    let mut applied = Width::One;
    let observed = proof_sample(0, Evidence::Exact(1.0));
    assert_eq!(
        proof.decide(&applied, observed, widen_proof()),
        Ok(Decision::Propose(Width::Two)),
    );
    assert_eq!(
        proof.decide(&applied, observed, widen_proof()),
        Ok(Decision::Hold(HoldReason::Duplicate)),
    );
    let Decision::Propose(value) = proof
        .decide(&applied, proof_sample(1, observed.evidence), widen_proof())
        .unwrap()
    else {
        panic!("a fresh reading must be able to propose the previously unaccepted change");
    };
    applied = value;
    assert_eq!(
        proof.decide(&applied, proof_sample(2, observed.evidence), widen_proof()),
        Err(Refusal::AlreadyApplied),
    );
    assert_eq!(
        proof.decide(
            &applied,
            proof_sample(2, Evidence::Exact(4.0)),
            Transition {
                target: Width::One,
                criterion: Criterion::Above(3.0),
                ..widen_proof()
            },
        ),
        Ok(Decision::Propose(Width::One)),
    );
}

#[test]
fn refused_evidence_cannot_displace_valid_progress() {
    let mut proof = Tracker::new(PROOF_WAVE);
    let sequence = 10;
    let foreign = Sample {
        scope: &"another proof wave",
        ..proof_sample(sequence, Evidence::Exact(1.0))
    };
    assert_eq!(
        proof.decide(&Width::One, foreign, widen_proof()),
        Err(Refusal::WrongScope),
    );
    let reversed = Evidence::Bounded {
        lower: 2.0,
        upper: 1.0,
    };
    assert_eq!(
        proof.decide(&Width::One, proof_sample(sequence, reversed), widen_proof()),
        Err(Refusal::Invalid(Invalid::ReversedBounds)),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(sequence, Evidence::Exact(f64::NAN)),
            widen_proof(),
        ),
        Err(Refusal::Invalid(Invalid::UnorderedEvidence)),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(sequence, Evidence::Unavailable),
            Transition {
                on_unavailable: Unsettled::Refuse,
                ..widen_proof()
            },
        ),
        Err(Refusal::RequiredEvidence(Gap::Unavailable)),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(1, Evidence::Exact(1.0)),
            widen_proof(),
        ),
        Ok(Decision::Propose(Width::Two)),
    );
    assert_eq!(
        proof.decide(
            &Width::One,
            proof_sample(0, Evidence::Exact(1.0)),
            widen_proof(),
        ),
        Err(Refusal::OlderSample),
    );
}
