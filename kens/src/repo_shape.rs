//! Advisory room for a single file's line-count debt. The caller owns the
//! file identity, legal bound, observations, and every applied edit.

use core::num::NonZeroU32;

use crate::evidence::{Assessment, Criterion, Evidence, Gap, Invalid};

mod station;
pub use station::Station;

/// Local file lines. This balance cannot be exchanged with bytes or branches.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Lines(pub u32);

/// One scope at the time of the decision. A caller must not reuse a reply as
/// evidence for different proposal bytes, limits, or file identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shape {
    pub base: NonZeroU32,
    pub active: Lines,
    pub applied: Lines,
    /// Discretionary over-base room at the applied setting, not permission.
    pub incumbent_room: Lines,
    /// A size reading for the established structure, excluding the proposal.
    pub structure: Evidence<Lines>,
    pub proposal: Evidence<Lines>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Advice {
    Recheck { gap: Gap, current_debt: Lines },
    Local(Review),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Review {
    pub station: Station,
    pub focus: Focus,
    pub current_debt: Lines,
    /// Station-scaled discretionary room before considering established work.
    pub proposed_room: Lines,
    /// Effective fit: preserve lawful existing debt outside strong contraction.
    /// This does not admit the edit.
    pub fit: Assessment,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Focus {
    Explore,
    PlanTradeoffs,
    Compare,
    KeepEstablished,
    ClearDebt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    ActiveBelowBase,
    InvalidEvidence(Invalid),
}

/// Propose the largest station compatible with the whole structural reading.
/// If its possible ends land in different stations, get better evidence rather
/// than moving on a midpoint. A base-only active bound has no leniency to lend.
///
/// # Errors
///
/// Refuses reversed evidence bounds or an active limit below the base.
pub fn advise(shape: Shape) -> Result<Advice, Refusal> {
    let base = shape.base.get();
    validate(shape.structure)?;
    validate(shape.proposal)?;
    let available = shape
        .active
        .0
        .checked_sub(base)
        .ok_or(Refusal::ActiveBelowBase)?;
    let current_debt = Lines(shape.applied.0.saturating_sub(base));
    let station = if available == 0 {
        Station::InverseSupersilver
    } else {
        match shape.structure {
            Evidence::Exact(lines) => classify(base, lines),
            Evidence::Bounded { lower, upper } => {
                let station = classify(base, upper);
                if station != classify(base, lower) {
                    return Ok(Advice::Recheck {
                        gap: Gap::Overlap,
                        current_debt,
                    });
                }
                station
            }
            Evidence::Unavailable => {
                return Ok(Advice::Recheck {
                    gap: Gap::Unavailable,
                    current_debt,
                });
            }
        }
    };
    let focus = match station {
        Station::Supersilver | Station::Golden => Focus::Explore,
        Station::Plastic | Station::Supergolden => Focus::PlanTradeoffs,
        Station::Unity => Focus::Compare,
        Station::InversePlastic | Station::InverseSupergolden | Station::InverseGolden => {
            Focus::KeepEstablished
        }
        Station::InverseSupersilver => Focus::ClearDebt,
    };
    let (room, effective_room) = if focus == Focus::ClearDebt {
        (0, 0)
    } else {
        let room = station.apply(shape.incumbent_room.0.min(available), available);
        (room, room.max(current_debt.0.min(available)))
    };
    let fit = Criterion::AtMost(Lines(base + effective_room))
        .assess(&shape.proposal)
        .map_err(Refusal::InvalidEvidence)?;
    Ok(Advice::Local(Review {
        station,
        focus,
        current_debt,
        proposed_room: Lines(room),
        fit,
    }))
}

fn validate(reading: Evidence<Lines>) -> Result<(), Refusal> {
    if let Evidence::Bounded { lower, upper } = reading
        && lower > upper
    {
        return Err(Refusal::InvalidEvidence(Invalid::ReversedBounds));
    }
    Ok(())
}

fn classify(base: u32, Lines(structure): Lines) -> Station {
    Station::ALL
        .into_iter()
        .rev()
        .find(|station| station.fits(base, structure))
        .unwrap_or(Station::InverseSupersilver)
}
