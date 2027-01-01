use core::num::NonZeroU32;

use kens::evidence::{Assessment, Evidence, Gap, Invalid};
use kens::repo_shape::{Advice, Focus, Lines, Refusal, Shape, Station, advise};

fn file(applied: u32, proposed: u32) -> Shape {
    Shape {
        base: NonZeroU32::new(1_000).unwrap(),
        active: Lines(1_500),
        applied: Lines(applied),
        incumbent_room: Lines(70),
        structure: Evidence::Exact(Lines(applied)),
        proposal: Evidence::Exact(Lines(proposed)),
    }
}

#[test]
fn exploration_and_tradeoff_have_different_local_room() {
    let Advice::Local(golden) = advise(file(600, 1_100)).unwrap() else {
        panic!("the measured shape supports one station");
    };
    assert_eq!(golden.station, Station::Golden);
    assert_eq!(golden.focus, Focus::Explore);
    assert_eq!(golden.proposed_room, Lines(113));
    assert_eq!(golden.fit, Assessment::Reached);

    let Advice::Local(plastic) = advise(file(740, 1_100)).unwrap() else {
        panic!("the measured shape supports one station");
    };
    assert_eq!(plastic.station, Station::Plastic);
    assert_eq!(plastic.focus, Focus::PlanTradeoffs);
    assert_eq!(plastic.proposed_room, Lines(92));
    assert_eq!(plastic.fit, Assessment::NotReached);
}

#[test]
fn a_bounded_reading_can_keep_a_station_but_cannot_pick_across_unity() {
    let mut shape = file(1_011, 1_040);
    shape.structure = Evidence::Bounded {
        lower: Lines(970),
        upper: Lines(1_025),
    };
    assert_eq!(
        advise(shape),
        Ok(Advice::Recheck {
            gap: Gap::Overlap,
            current_debt: Lines(11),
        })
    );
    shape.structure = Evidence::Bounded {
        lower: Lines(970),
        upper: Lines(1_000),
    };
    let Advice::Local(unity) = advise(shape).unwrap() else {
        panic!("both ends support comparison without a move");
    };
    assert_eq!(unity.focus, Focus::Compare);
    assert_eq!(unity.proposed_room, Lines(70));
    assert_eq!(unity.fit, Assessment::Reached);
}

#[test]
fn zero_room_keeps_actual_debt_until_repayment_is_applied() {
    let mut shape = file(1_020, 1_001);
    shape.active = Lines(1_000);
    let Advice::Local(owing) = advise(shape).unwrap() else {
        panic!("the active bound requires full contraction");
    };
    assert_eq!(owing.focus, Focus::ClearDebt);
    assert_eq!(owing.proposed_room, Lines(0));
    assert_eq!(owing.current_debt, Lines(20));
    assert_eq!(owing.fit, Assessment::NotReached);
    shape.proposal = Evidence::Exact(Lines(995));
    let Advice::Local(proposed) = advise(shape).unwrap() else {
        panic!("the repayment can be measured independently of admission");
    };
    assert_eq!(proposed.current_debt, Lines(20));
    assert_eq!(proposed.fit, Assessment::Reached);
    shape.applied = Lines(995);
    assert_eq!(
        advise(shape),
        Ok(Advice::Local(kens::repo_shape::Review {
            current_debt: Lines(0),
            ..proposed
        }))
    );
}

#[test]
fn invalid_forecast_refuses_even_when_the_structure_is_unavailable() {
    let mut shape = file(900, 910);
    shape.structure = Evidence::Unavailable;
    shape.proposal = Evidence::Bounded {
        lower: Lines(930),
        upper: Lines(920),
    };
    assert_eq!(
        advise(shape),
        Err(Refusal::InvalidEvidence(Invalid::ReversedBounds))
    );
}

#[test]
fn all_cubic_actions_select_distinct_structural_bands_and_local_room() {
    let measured = [2_100, 1_500, 1_370, 1_250, 950, 740, 670, 600, 420];
    let expected_room = [0, 43, 47, 52, 70, 92, 102, 113, 154];
    for ((applied, station), room) in measured.into_iter().zip(Station::ALL).zip(expected_room) {
        let Advice::Local(decision) = advise(file(applied, 1_000)).unwrap() else {
            panic!("an exact structural reading selects a single station");
        };
        assert_eq!(decision.station, station, "{applied} lines");
        assert_eq!(decision.proposed_room, Lines(room), "{station:?}");
    }
}

#[test]
fn contraction_preserves_lawful_work_but_cannot_refill_overdrawn_room() {
    let Advice::Local(retained) = advise(file(1_250, 1_250)).unwrap() else {
        panic!("the current layout has a measured station");
    };
    assert_eq!(retained.focus, Focus::KeepEstablished);
    assert_eq!(retained.proposed_room, Lines(52));
    assert_eq!(retained.fit, Assessment::Reached);

    let mut overdrawn = file(1_250, 1_201);
    overdrawn.active = Lines(1_200);
    let Advice::Local(reduced) = advise(overdrawn).unwrap() else {
        panic!("the current layout has a measured station");
    };
    assert_eq!(reduced.current_debt, Lines(250));
    assert_eq!(reduced.fit, Assessment::NotReached);
}
