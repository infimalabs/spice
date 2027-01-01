//! Select a reading for a finite decision, not for reconstructing the source.
//!
//! A case is one possible situation with an owner-supplied action. A question
//! describes which cases each answer would leave possible, including overlap or
//! unavailability. No probabilities are inferred and nothing acquires a reading
//! or applies an action here.

/// A set of at most 64 indexed cases. The owner fixes the index for a scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cases(u64);

impl Cases {
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    fn indices(self) -> impl Iterator<Item = usize> {
        let mut bits = self.0;
        core::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let index = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(index)
        })
    }

    const fn within(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// The key and feasible answer sets describe an offered reading at its source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Offer<'a, S, Q> {
    pub scope: &'a S,
    pub key: Q,
    /// In the same owner-defined units as the question budget.
    pub cost: u32,
    /// One supported case set per distinguishable reply, in owner order.
    pub answers: &'a [Cases],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reply<'a, S, Q> {
    pub scope: &'a S,
    pub key: &'a Q,
    pub answer: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Cases,
    Stale,
    WrongQuestion,
    UnlistedAnswer,
    IncompatibleAnswer,
}

impl<S: Eq, Q: Eq> Offer<'_, S, Q> {
    /// Apply only an answer acquired for this offer in the still-current scope.
    pub fn refine(
        &self,
        scope: &S,
        possible: Cases,
        reply: Reply<'_, S, Q>,
    ) -> Result<Cases, Invalid> {
        if self.scope != scope || reply.scope != scope {
            return Err(Invalid::Stale);
        }
        if reply.key != &self.key {
            return Err(Invalid::WrongQuestion);
        }
        let remaining = self
            .answers
            .get(reply.answer)
            .ok_or(Invalid::UnlistedAnswer)?
            .within(possible);
        if remaining.0 == 0 {
            return Err(Invalid::IncompatibleAnswer);
        }
        Ok(remaining)
    }
}

/// Two still-possible cases which need different actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Distinction {
    pub left: usize,
    pub right: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next<'a, A, Q> {
    Settled(&'a A),
    /// The question is advice; the owner handles acquisition and spending.
    Ask {
        key: &'a Q,
        cost: u32,
    },
    /// Cost of the cheapest useful offer, not a promised cost to settle.
    Unaffordable {
        cost: u32,
        distinction: Distinction,
    },
    Unresolved(Distinction),
}

/// Each action is the choice the owner would make for the case at that index.
///
/// Prefer shrinking the action menu on every possible reply, then lower cost,
/// then fewer remaining actions. Ties preserve the offered order. A question
/// that only separates cases with the same action earns no attention.
///
/// If some replies leave the action menu unchanged, possible improvement may
/// still be worth one offer within budget. It does not promise settlement. The
/// owner spends the budget and retires a consumed offer. Include every case in
/// at least one answer; an incomplete description is not a sound offer.
pub fn select<'a, S: Eq, A: Eq, Q>(
    scope: &S,
    possible: Cases,
    actions: &'a [A],
    offers: &'a [Offer<'_, S, Q>],
    budget: u32,
) -> Result<Next<'a, A, Q>, Invalid> {
    if possible.0 == 0
        || actions.len() > u64::BITS as usize
        || (possible.0.ilog2() as usize) >= actions.len()
    {
        return Err(Invalid::Cases);
    }
    let mut live = possible.indices();
    let left = live.next().ok_or(Invalid::Cases)?;
    let Some(right) = live.find(|&index| actions[index] != actions[left]) else {
        return Ok(Next::Settled(&actions[left]));
    };
    let distinction = Distinction { left, right };
    let width = action_count(possible, actions);
    let mut choice = None;
    let mut unaffordable = None;
    for offer in offers.iter().filter(|offer| offer.scope == scope) {
        let Some(rank) = rank(possible, actions, width, offer.answers, offer.cost) else {
            continue;
        };
        if offer.cost > budget {
            unaffordable = Some(unaffordable.map_or(offer.cost, |cost: u32| cost.min(offer.cost)));
        } else if choice.as_ref().is_none_or(|(previous, _)| rank < *previous) {
            choice = Some((rank, offer));
        }
    }
    Ok(if let Some((_, offer)) = choice {
        Next::Ask {
            key: &offer.key,
            cost: offer.cost,
        }
    } else if let Some(cost) = unaffordable {
        Next::Unaffordable { cost, distinction }
    } else {
        Next::Unresolved(distinction)
    })
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    can_leave_unchanged: bool,
    cost: u32,
    worst: usize,
    best: usize,
}

fn rank<A: Eq>(
    possible: Cases,
    actions: &[A],
    width: usize,
    answers: &[Cases],
    cost: u32,
) -> Option<Rank> {
    let mut covered = 0;
    let mut best = width;
    let mut worst = 0;
    for answer in answers {
        let remaining = answer.within(possible);
        if remaining.0 == 0 {
            continue;
        }
        covered |= remaining.0;
        let count = action_count(remaining, actions);
        best = best.min(count);
        worst = worst.max(count);
    }
    (covered == possible.0 && best < width).then_some(Rank {
        can_leave_unchanged: worst == width,
        cost,
        worst,
        best,
    })
}

fn action_count<A: Eq>(cases: Cases, actions: &[A]) -> usize {
    let mut representatives = Cases(0);
    for index in cases.indices() {
        if !representatives
            .indices()
            .any(|previous| actions[previous] == actions[index])
        {
            representatives.0 |= 1 << index;
        }
    }
    representatives.0.count_ones() as usize
}

#[cfg(test)]
mod tests;
