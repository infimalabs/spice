use super::*;

pub(crate) fn assert_design_decision_wake(
    snapshot: &bus::TaskSnapshot,
    first: CanonicalUuid,
    second: Option<CanonicalUuid>,
) {
    let now = instant(50);
    let mut projection = Projection::new();
    projection.advance(snapshot).unwrap();
    let mut holds = Holds::new(3);
    let targets = |holds: &Holds| {
        project_targets(
            snapshot,
            &projection,
            now,
            holds,
            &board::NextConfig::default(),
            None,
            &owners(snapshot),
        )
        .unwrap()
    };
    let wake = |lane| Resolution::Attempt {
        trigger: Trigger::DesignDecision,
        lane,
    };
    let mut backoff = Backoff::default();
    let vacant = targets(&holds);
    assert_eq!(resolve(&vacant, &backoff, now), wake(first));

    let Some(second) = second else { return };

    backoff.timed.insert(first, instant(55));
    assert_eq!(resolve(&vacant, &backoff, now), wake(second));
    backoff.timed.clear();
    backoff.parked.insert(first, Trigger::DesignDecision);
    assert_eq!(resolve(&vacant, &backoff, now), wake(second));

    holds.absorb_held(&body::LaneHeld {
        lane: first,
        evidence: "startup hold".to_owned(),
        until: instant(55),
        vendor_failure: None,
    });
    assert_eq!(
        resolve(&targets(&holds), &Backoff::default(), now),
        wake(second)
    );
}
