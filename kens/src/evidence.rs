//! Exact and bounded observations of one local quantity.

use core::cmp::Ordering;

/// An observation does not assert a probability distribution within its bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence<T> {
    Exact(T),
    /// Both endpoints are included.
    Bounded {
        lower: T,
        upper: T,
    },
    Unavailable,
}

/// Switching conditions, with equality explicitly admitted or excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Criterion<T> {
    Below(T),
    AtMost(T),
    AtLeast(T),
    Above(T),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assessment {
    Reached,
    NotReached,
    Unsettled(Gap),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// The bounds admit values on both sides of the condition.
    Overlap,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    ReversedBounds,
    /// The criterion's limit does not compare equal to itself.
    UnorderedLimit,
    /// An observation or endpoint could not be ordered.
    UnorderedEvidence,
}

impl<T: PartialOrd> Criterion<T> {
    /// Classify the entire closed observation, not a midpoint or a forecast.
    /// The caller still owns scope, freshness, and domain-specific validity.
    pub fn assess(&self, evidence: &Evidence<T>) -> Result<Assessment, Invalid> {
        let limit = match self {
            Self::Below(limit)
            | Self::AtMost(limit)
            | Self::AtLeast(limit)
            | Self::Above(limit) => limit,
        };
        if limit.partial_cmp(limit) != Some(Ordering::Equal) {
            return Err(Invalid::UnorderedLimit);
        }
        match evidence {
            Evidence::Unavailable => Ok(Assessment::Unsettled(Gap::Unavailable)),
            Evidence::Exact(value) => {
                let reaches = self.reaches(compare(value, limit)?);
                Ok(if reaches {
                    Assessment::Reached
                } else {
                    Assessment::NotReached
                })
            }
            Evidence::Bounded { lower, upper } => {
                if compare(lower, upper)?.is_gt() {
                    return Err(Invalid::ReversedBounds);
                }
                let lower = self.reaches(compare(lower, limit)?);
                let upper = self.reaches(compare(upper, limit)?);
                Ok(match (lower, upper) {
                    (true, true) => Assessment::Reached,
                    (false, false) => Assessment::NotReached,
                    _ => Assessment::Unsettled(Gap::Overlap),
                })
            }
        }
    }
}

impl<T> Criterion<T> {
    fn reaches(&self, order: Ordering) -> bool {
        match self {
            Self::Below(_) => order.is_lt(),
            Self::AtMost(_) => order.is_le(),
            Self::AtLeast(_) => order.is_ge(),
            Self::Above(_) => order.is_gt(),
        }
    }
}

fn compare<T: PartialOrd>(left: &T, right: &T) -> Result<Ordering, Invalid> {
    left.partial_cmp(right).ok_or(Invalid::UnorderedEvidence)
}
