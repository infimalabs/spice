use std::{collections::HashSet, fmt, num::NonZeroU64};

use gate::{
    CargoExecutableEnd, CargoExecutableObservation, CargoPrebuildObservation, CargoTestTiming,
};
use serde::Serialize;
use wire::{CanonicalUuid, Digest};

use super::{ActionKey, Reading, ReceiptId, Recorded, Row};

#[derive(Default)]
pub(super) struct Overlap {
    pub(super) exact: Option<u64>,
    pub(super) witness: Option<Witness>,
}

#[derive(Serialize)]
pub(super) struct Witness {
    producer_run: CanonicalUuid,
    appliance_revision: Option<Digest>,
    target: Option<String>,
    profile: Option<String>,
    duration_us: NonZeroU64,
    receipt_ids: Vec<ReceiptId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Basis<'a> {
    revision: &'a Option<Digest>,
    target: &'a Option<String>,
    profile: &'a Option<String>,
}

impl<'a> From<&'a Recorded> for Basis<'a> {
    fn from(record: &'a Recorded) -> Self {
        Self {
            revision: &record.appliance_revision,
            target: &record.target,
            profile: &record.profile,
        }
    }
}

#[derive(Default)]
struct Inputs<'a> {
    receipts: HashSet<&'a ReceiptId>,
    actions: HashSet<&'a str>,
    action_keys: HashSet<&'a ActionKey>,
    basis: Option<Basis<'a>>,
    owner_end: Option<u64>,
    first_non_owner_ready: Option<u64>,
    endpoints: Vec<Endpoint>,
    launchers: Vec<Launcher<'a>>,
}

impl<'a> Inputs<'a> {
    // None is a contradiction in the named run, not a missing observation.
    fn include(&mut self, row: &'a Row, run: CanonicalUuid) -> Option<bool> {
        if !self.receipts.insert(&row.receipt) {
            return Some(true);
        }
        let Reading::Recorded(record) = &row.reading else {
            return Some(false);
        };
        if record.producer_run != Some(run) {
            return Some(false);
        }
        let Some(timing) = &record.cargo_test_v1 else {
            return Some(false);
        };
        let Some(ready) = ready_at(timing.prebuild) else {
            return Some(false);
        };
        self.admit_action(record)?;
        self.admit_ready(timing.prebuild, ready)?;
        let first = self.endpoints.len();
        if collect_endpoints(timing, ready, self.launchers.len(), &mut self.endpoints).is_none() {
            self.endpoints.truncate(first);
            return Some(false);
        }
        self.launchers.push(Launcher {
            receipt: &row.receipt,
            overlap_at_start: 0,
            witnessed: false,
        });
        Some(true)
    }

    fn admit_action(&mut self, record: &'a Recorded) -> Option<()> {
        let basis = Basis::from(record);
        // The versioned capture uses one shared Cargo clock per producer run.
        let consistent = *self.basis.get_or_insert(basis) == basis;
        (consistent
            && self.actions.insert(record.action.as_deref()?)
            && self.action_keys.insert(&record.action_key))
        .then_some(())
    }

    fn admit_ready(&mut self, prebuild: CargoPrebuildObservation, ready: u64) -> Option<()> {
        if matches!(prebuild, CargoPrebuildObservation::Owner { .. }) {
            if self.owner_end.replace(ready).is_some() {
                return None;
            }
        } else {
            self.first_non_owner_ready =
                Some(self.first_non_owner_ready.map_or(ready, |at| at.min(ready)));
        }
        match self.owner_end.zip(self.first_non_owner_ready) {
            Some((end, at)) if end > at => None,
            _ => Some(()),
        }
    }

    fn witness(self, run: CanonicalUuid, duration: u64) -> Option<Witness> {
        let duration_us = NonZeroU64::new(duration)?;
        let basis = self.basis?;
        Some(Witness {
            producer_run: run,
            appliance_revision: basis.revision.clone(),
            target: basis.target.clone(),
            profile: basis.profile.clone(),
            duration_us,
            receipt_ids: self
                .launchers
                .into_iter()
                .filter(|launcher| launcher.witnessed)
                .map(|launcher| launcher.receipt.clone())
                .collect(),
        })
    }
}

pub(super) fn overlap(rows: &[Row], run: Option<CanonicalUuid>) -> Overlap {
    let Some(run) = run else {
        return Overlap::default();
    };
    let mut input = Inputs::default();
    let mut complete = true;
    for row in rows {
        let Some(included) = input.include(row, run) else {
            return Overlap::default();
        };
        complete &= included;
    }
    if input.launchers.len() < 2 {
        return Overlap::default();
    }
    let duration = covered_twice(&mut input.endpoints, &mut input.launchers);
    if complete {
        Overlap {
            exact: Some(duration),
            witness: None,
        }
    } else {
        Overlap {
            exact: None,
            witness: input.witness(run, duration),
        }
    }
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
    launcher: usize,
    endpoints: &mut Vec<Endpoint>,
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
            endpoints.push((interval.start_us, true, launcher));
            endpoints.push((through, false, launcher));
        }
    }
    Some(())
}

type Endpoint = (u64, bool, usize);

struct Launcher<'a> {
    receipt: &'a ReceiptId,
    overlap_at_start: u64,
    witnessed: bool,
}

fn covered_twice(endpoints: &mut [Endpoint], launchers: &mut [Launcher<'_>]) -> u64 {
    // Calls from one action are serial. Ends sort before starts at equal offsets;
    // skipped zero-length calls cannot create a false active action.
    endpoints.sort_unstable();
    let (mut through, mut active, mut overlap) = (0, 0, 0);
    for &(at, start, launcher) in &*endpoints {
        if active >= 2 {
            overlap += at - through;
        }
        if start {
            launchers[launcher].overlap_at_start = overlap;
            active += 1;
        } else {
            // An increase during this call proves that its receipt contributed.
            let launcher = &mut launchers[launcher];
            launcher.witnessed |= overlap > launcher.overlap_at_start;
            active -= 1;
        }
        through = at;
    }
    overlap
}

impl fmt::Display for Witness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "observed test launcher overlap (µs): at least {}",
            self.duration_us
        )?;
        write!(
            f,
            "\n  producer run: {}; appliance revision: ",
            self.producer_run
        )?;
        match &self.appliance_revision {
            Some(revision) => write!(f, "{revision}")?,
            None => f.write_str("unknown")?,
        }
        write!(
            f,
            "; target: {}; profile: {}\n  receipts:",
            self.target.as_deref().unwrap_or("unknown"),
            self.profile.as_deref().unwrap_or("unknown"),
        )?;
        for receipt in &self.receipt_ids {
            write!(f, " {receipt}")?;
        }
        Ok(())
    }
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
