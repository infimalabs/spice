use std::time::Instant;

use serde::{Deserialize, Serialize};
use sill::Completion;

use super::{ACTIVE, record};

// Keep diagnostic work and encoded evidence bounded regardless of target count.
const EXECUTABLE_LIMIT: usize = 16;

/// Microseconds on the monotonic clock shared by one proof run's Cargo shards.
/// Offsets from different producer runs are not comparable.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CargoTestInterval {
    pub start_us: u64,
    pub end_us: u64,
}

/// What this shard observed about shared prebuild availability.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "role", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CargoPrebuildObservation {
    /// Brackets the shared Cargo call on its owning worker.
    Owner {
        interval: CargoTestInterval,
        ready: bool,
    },
    /// The result was unavailable on entry. Brackets acquisition, not CPU idle time.
    Awaiting {
        interval: CargoTestInterval,
        ready: bool,
    },
    /// The shared result already existed when the worker checked it.
    Available { at_us: u64, ready: bool },
}

/// Observed end of a test launcher call. Launch/wait are not CPU intervals.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CargoExecutableEnd {
    Passed,
    Failed,
    TimedOut,
    Cancelled,
}

/// Attempt observations in the action's canonical target order.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CargoExecutableObservation {
    LaunchRefused {
        at_us: u64,
    },
    ReturnUnavailable {
        start_us: u64,
    },
    Returned {
        interval: CargoTestInterval,
        end: CargoExecutableEnd,
    },
}

/// Version-one observations for one Cargo test action. The receipt's producer
/// identifies the action and run; this record never supplies launch authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CargoTestTiming {
    pub prebuild: CargoPrebuildObservation,
    /// Known only once the executables for this action have been resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_executables: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub executables: Vec<CargoExecutableObservation>,
    /// A later attempt existed but could not be retained under the bound.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl CargoTestTiming {
    pub(crate) fn exceeds_capture_bound(&self) -> bool {
        self.executables.len() > EXECUTABLE_LIMIT
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CargoTestClock(Instant);

impl CargoTestClock {
    pub(crate) fn observed(origin: Instant) -> Option<Self> {
        ACTIVE.with_borrow(|active| active.is_some().then_some(Self(origin)))
    }

    pub(crate) fn offset(self) -> u64 {
        u64::try_from(self.0.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    pub(crate) fn interval(self, start_us: u64) -> CargoTestInterval {
        CargoTestInterval {
            start_us,
            end_us: self.offset(),
        }
    }

    pub(crate) fn prebuild(self, prebuild: CargoPrebuildObservation) {
        record(|diagnostics| {
            diagnostics.cargo_test_v1 = Some(CargoTestTiming {
                prebuild,
                available_executables: None,
                executables: Vec::new(),
                truncated: false,
            });
        });
    }

    pub(crate) fn available_executables(self, count: usize) {
        record(|diagnostics| {
            if let Some(timing) = &mut diagnostics.cargo_test_v1 {
                timing.available_executables = Some(count);
            }
        });
    }

    pub(crate) fn executable(self, start_us: u64, result: Option<Result<&Completion, ()>>) {
        record(|diagnostics| {
            let Some(timing) = &mut diagnostics.cargo_test_v1 else {
                return;
            };
            if timing.executables.len() == EXECUTABLE_LIMIT {
                timing.truncated = true;
                return;
            }
            let observation = match result {
                None => CargoExecutableObservation::LaunchRefused { at_us: start_us },
                Some(Err(())) => CargoExecutableObservation::ReturnUnavailable { start_us },
                Some(Ok(completion)) => CargoExecutableObservation::Returned {
                    interval: self.interval(start_us),
                    end: match completion {
                        Completion::Exited(status) if status.success() => {
                            CargoExecutableEnd::Passed
                        }
                        Completion::Exited(_) => CargoExecutableEnd::Failed,
                        Completion::TimedOut(_) => CargoExecutableEnd::TimedOut,
                        Completion::Cancelled(_) => CargoExecutableEnd::Cancelled,
                    },
                },
            };
            timing.executables.push(observation);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe_execution;

    #[test]
    fn an_unobserved_return_and_omitted_attempts_do_not_become_completed_intervals() {
        let origin = Instant::now();
        let ((), observed) = observe_execution(|| {
            let clock = CargoTestClock::observed(origin).unwrap();
            clock.prebuild(CargoPrebuildObservation::Available {
                at_us: 0,
                ready: true,
            });
            clock.available_executables(EXECUTABLE_LIMIT + 2);
            let passed = Completion::Exited(std::process::ExitStatus::default());
            for _ in 0..EXECUTABLE_LIMIT - 1 {
                clock.executable(clock.offset(), Some(Ok(&passed)));
            }
            clock.executable(clock.offset(), Some(Err(())));
            clock.executable(clock.offset(), None);
        });
        let timing = observed.cargo_test_v1.unwrap();
        assert_eq!(timing.available_executables, Some(EXECUTABLE_LIMIT + 2));
        assert!(timing.truncated && !timing.exceeds_capture_bound());
        assert!(matches!(
            timing.executables.last(),
            Some(CargoExecutableObservation::ReturnUnavailable { .. })
        ));
    }
}
