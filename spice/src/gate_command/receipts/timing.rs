use std::{collections::HashSet, fmt};

use gate::{
    CargoExecutableEnd, CargoExecutableObservation, CargoPrebuildObservation, CargoTestTiming,
};
use wire::CanonicalUuid;

use super::{Reading, Row};

pub(super) fn overlap(rows: &[Row], run: Option<CanonicalUuid>) -> Option<u64> {
    let run = run?;
    let mut receipts = HashSet::new();
    let mut actions = HashSet::new();
    let mut action_keys = HashSet::new();
    let mut basis = None;
    let mut owner_end = None;
    let mut first_non_owner_ready = None;
    let mut endpoints = Vec::new();
    for row in rows {
        if !receipts.insert(&row.receipt) {
            continue;
        }
        let Reading::Recorded(record) = &row.reading else {
            return None;
        };
        if record.producer_run != Some(run)
            || !actions.insert(record.action.as_deref()?)
            || !action_keys.insert(&record.action_key)
        {
            return None;
        }
        // The versioned capture uses one shared Cargo clock per producer run.
        // A conflicting appliance binding cannot establish that clock.
        let source = (&record.appliance_revision, &record.target, &record.profile);
        if basis.replace(source).is_some_and(|basis| basis != source) {
            return None;
        }
        let timing = record.cargo_test_v1.as_ref()?;
        let ready = ready_at(timing.prebuild)?;
        if matches!(timing.prebuild, CargoPrebuildObservation::Owner { .. }) {
            if owner_end.replace(ready).is_some() {
                return None;
            }
        } else {
            first_non_owner_ready =
                Some(first_non_owner_ready.map_or(ready, |at: u64| at.min(ready)));
        }
        collect_endpoints(timing, ready, &mut endpoints)?;
    }
    if actions.len() < 2
        || owner_end
            .zip(first_non_owner_ready)
            .is_some_and(|(end, at)| end > at)
    {
        return None;
    }
    Some(covered_twice(&mut endpoints))
}

fn ready_at(prebuild: CargoPrebuildObservation) -> Option<u64> {
    match prebuild {
        CargoPrebuildObservation::Owner {
            interval,
            ready: true,
        }
        | CargoPrebuildObservation::Awaiting {
            interval,
            ready: true,
        } if interval.start_us <= interval.end_us => Some(interval.end_us),
        CargoPrebuildObservation::Available { at_us, ready: true } => Some(at_us),
        _ => None,
    }
}

fn collect_endpoints(
    timing: &CargoTestTiming,
    mut through: u64,
    endpoints: &mut Vec<(u64, bool)>,
) -> Option<()> {
    if timing.truncated || timing.available_executables != Some(timing.executables.len()) {
        return None;
    }
    for observation in &timing.executables {
        let CargoExecutableObservation::Returned {
            interval,
            end: CargoExecutableEnd::Passed,
        } = observation
        else {
            return None;
        };
        if interval.start_us < through || interval.end_us < interval.start_us {
            return None;
        }
        through = interval.end_us;
        if interval.start_us < through {
            endpoints.push((interval.start_us, true));
            endpoints.push((through, false));
        }
    }
    Some(())
}

fn covered_twice(endpoints: &mut [(u64, bool)]) -> u64 {
    // Calls from one action are serial. Ends sort before starts at equal offsets;
    // skipped zero-length calls cannot create a false active action.
    endpoints.sort_unstable();
    let (mut through, mut active, mut overlap) = (0, 0, 0);
    for &(at, start) in &*endpoints {
        if active >= 2 {
            overlap += at - through;
        }
        if start {
            active += 1;
        } else {
            active -= 1;
        }
        through = at;
    }
    overlap
}

pub(super) fn display(timing: &CargoTestTiming, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match timing.prebuild {
        CargoPrebuildObservation::Owner { interval, ready } => write!(
            f,
            "shared build owner={}..{} µs ready={ready}",
            interval.start_us, interval.end_us,
        )?,
        CargoPrebuildObservation::Awaiting { interval, ready } => write!(
            f,
            "awaited shared build={}..{} µs ready={ready}",
            interval.start_us, interval.end_us,
        )?,
        CargoPrebuildObservation::Available { at_us, ready } => {
            write!(
                f,
                "shared build already available at {at_us} µs ready={ready}"
            )?;
        }
    }
    let available =
        super::Measurement::observed(timing.available_executables.map(|count| count as u64));
    let returned = timing
        .executables
        .iter()
        .filter(|entry| matches!(entry, CargoExecutableObservation::Returned { .. }))
        .count();
    write!(f, "; {returned}/{available} launcher returns recorded")?;
    if timing.truncated {
        write!(f, " (truncated)")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
