//! Bounded advisory maturity for one Design.
//!
//! The accumulator consumes admitted Design requests and typed contributions
//! in journal order. It retains exact detail for a fixed recent statement window,
//! folds older heads into one aggregate, and caps every retained lane set. Each
//! charged question item keeps one fixed-size series keyed by its text
//! identity, so steeping is judged per item against the Design's current
//! statement. The resulting evidence never changes task, claim, group,
//! decision, or execution authority.

use serde::{Deserialize, Serialize};

use super::{
    DesignAsk, DesignNoticed, RoomCharge, RoomContributed, RoomContributionKind, RoomLeft,
    StatementItem,
};
use crate::{CanonicalUuid, Seq};

mod coverage;
mod cutoff;
mod nets;

pub use coverage::DesignCoverage;
pub use cutoff::design_heard_required;
pub use nets::{DesignNets, DesignRegime, TermNet};

/// Statement heads retained individually in one maturity projection.
pub const DESIGN_MATURITY_HEAD_LIMIT: usize = 4;
/// Lane identities retained in each bounded maturity set.
pub const DESIGN_MATURITY_LANE_LIMIT: usize = 64;
/// Question items whose charge series one Design retains; beyond it the least
/// recently charged item's series is dropped.
pub const DESIGN_MATURITY_ITEM_LIMIT: usize = 32;

/// Where one question item stands by each charging lane's latest sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesignItemState {
    /// No charge has weighed the item.
    Quiet,
    /// Every charging lane's latest charge is positive, short of the
    /// agreement floor.
    UnopposedFor,
    /// Every charging lane's latest charge is negative, short of the
    /// agreement floor.
    UnopposedAgainst,
    /// Charging lanes' latest charges disagree in sign.
    Contested,
    /// Every charging lane's latest charge shares one sign, from three lanes,
    /// or two with a strength-2 charge since the item's sign last changed.
    Concurred,
}

impl DesignItemState {
    /// Operator-facing name of this state.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::UnopposedFor | Self::UnopposedAgainst => "unopposed",
            Self::Contested => "contested",
            Self::Concurred => "concurred",
        }
    }
}

/// The input that would move one question item toward concurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesignItemInput {
    /// No charge has weighed the item.
    AnyCharge,
    /// Every lane charged positive, short of three lanes or two with a +2
    /// charge: more positive lanes.
    PositiveLanes,
    /// Every lane charged negative, short of three lanes or two with a -2
    /// charge: more negative lanes.
    NegativeLanes,
    /// Lanes disagree and positive lanes lead, or tie after a positive
    /// charge: a positive charge from a lane whose latest charge is negative.
    PositiveAgreement,
    /// Lanes disagree and negative lanes lead, or tie after a negative
    /// charge: a negative charge from a lane whose latest charge is positive.
    NegativeAgreement,
}

impl DesignItemInput {
    /// Operator-facing words for this input.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AnyCharge => "any charge",
            Self::PositiveLanes => "more positive lanes",
            Self::NegativeLanes => "more negative lanes",
            Self::PositiveAgreement => {
                "a positive charge from a lane whose latest charge is negative"
            }
            Self::NegativeAgreement => {
                "a negative charge from a lane whose latest charge is positive"
            }
        }
    }
}

/// One lane's latest charge sign on one item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignItemLane {
    /// The charging lane.
    pub lane: CanonicalUuid,
    /// Its latest charge on the item was positive.
    pub positive: bool,
}

/// Fixed-size fold of one question item's charged posts in journal order.
///
/// Each retained lane's latest sign decides where the item stands, the same
/// evidence its term net reads; the trailing same-sign run supplies only the
/// strength-2 floor and the tie direction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignItemSeries {
    /// The item's text identity.
    pub item: StatementItem,
    /// Charged posts on the item.
    pub charges: u64,
    /// The latest charge was positive.
    pub suffix_positive: bool,
    /// Some charge since the sign last changed had strength 2.
    pub suffix_strong: bool,
    /// Each lane's latest sign, sorted by lane.
    pub lanes: Vec<DesignItemLane>,
    /// More distinct lanes charged than `lanes` retains; an unretained lane's
    /// sign is unknown and moves no standing.
    pub lanes_truncated: bool,
}

impl DesignItemSeries {
    fn new(item: StatementItem) -> Self {
        Self {
            item,
            charges: 0,
            suffix_positive: false,
            suffix_strong: false,
            lanes: Vec::new(),
            lanes_truncated: false,
        }
    }

    /// Fold one nonzero charge by `lane`.
    fn observe(&mut self, lane: CanonicalUuid, charge: RoomCharge) {
        let positive = charge.get() > 0;
        if self.charges == 0 || positive != self.suffix_positive {
            self.suffix_positive = positive;
            self.suffix_strong = false;
        }
        self.charges = self.charges.saturating_add(1);
        self.suffix_strong |= charge.get().unsigned_abs() == 2;
        match self.lanes.binary_search_by_key(&lane, |known| known.lane) {
            Ok(index) => self.lanes[index].positive = positive,
            Err(index) if self.lanes.len() < DESIGN_MATURITY_LANE_LIMIT => {
                self.lanes.insert(index, DesignItemLane { lane, positive });
            }
            Err(_) => self.lanes_truncated = true,
        }
    }

    /// Retained lanes whose latest charge is positive, then negative.
    fn signs(&self) -> (usize, usize) {
        let positive = self.lanes.iter().filter(|lane| lane.positive).count();
        (positive, self.lanes.len() - positive)
    }

    /// Where the item stands.
    #[must_use]
    pub fn state(&self) -> DesignItemState {
        match self.signs() {
            (0, 0) => DesignItemState::Quiet,
            (agreeing, 0) | (0, agreeing)
                if agreeing >= 3 || (agreeing >= 2 && self.suffix_strong) =>
            {
                DesignItemState::Concurred
            }
            (_, 0) => DesignItemState::UnopposedFor,
            (0, _) => DesignItemState::UnopposedAgainst,
            _ => DesignItemState::Contested,
        }
    }

    /// The input that would move the item toward concurrence; none once it
    /// concurs. A contested item needs a lane on the trailing side to join
    /// the leading one.
    #[must_use]
    pub fn needs(&self) -> Option<DesignItemInput> {
        let (positive, negative) = self.signs();
        Some(match self.state() {
            DesignItemState::Quiet => DesignItemInput::AnyCharge,
            DesignItemState::UnopposedFor => DesignItemInput::PositiveLanes,
            DesignItemState::UnopposedAgainst => DesignItemInput::NegativeLanes,
            DesignItemState::Contested
                if positive > negative || (positive == negative && self.suffix_positive) =>
            {
                DesignItemInput::PositiveAgreement
            }
            DesignItemState::Contested => DesignItemInput::NegativeAgreement,
            DesignItemState::Concurred => return None,
        })
    }

    /// Distinct lanes that charged the item, as retained.
    #[must_use]
    pub fn lanes(&self) -> usize {
        self.lanes.len()
    }
}

/// Every charged question item's series, least recently charged first.
///
/// Only nonzero charges naming an item enter a series; questions and zero
/// charges never do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DesignItems(Vec<DesignItemSeries>);

impl DesignItems {
    /// Fold one admitted contribution.
    pub fn observe(&mut self, contribution: &RoomContributed) {
        let (RoomContributionKind::Charge(charge), Some(item)) =
            (contribution.contribution, &contribution.item)
        else {
            return;
        };
        if charge.get() == 0 {
            return;
        }
        let mut series = match self.0.iter().position(|series| &series.item == item) {
            Some(index) => self.0.remove(index),
            None => {
                if self.0.len() == DESIGN_MATURITY_ITEM_LIMIT {
                    self.0.remove(0);
                }
                DesignItemSeries::new(item.clone())
            }
        };
        series.observe(contribution.lane, charge);
        self.0.push(series);
    }

    /// The series of `item`, if a charge weighed it.
    #[must_use]
    pub fn series(&self, item: &StatementItem) -> Option<&DesignItemSeries> {
        self.0.iter().find(|series| &series.item == item)
    }

    /// Each item of `term`, the Design's current statement, with its
    /// state, in statement order. An item no longer in the statement leaves
    /// the gate.
    #[must_use]
    pub fn states(&self, term: &[String]) -> Vec<DesignItemState> {
        StatementItem::each(term)
            .map(|item| {
                self.series(&item)
                    .map_or(DesignItemState::Quiet, DesignItemSeries::state)
            })
            .collect()
    }

    /// Whether enough current items have been heard and at least one has
    /// drawn either concurrence or opposing charges.
    #[must_use]
    pub fn steeped(&self, term: &[String]) -> bool {
        steeping(&self.states(term)) != Steeping::Gathering
    }

    /// Whether whole-Design invitations can narrow. A dispute still benefits
    /// from outside evidence even after the Design is ready for research.
    #[must_use]
    pub fn narrows_outreach(&self, term: &[String]) -> bool {
        steeping(&self.states(term)) == Steeping::Uncontested
    }

    /// Whether the statement names at least one item and every current item
    /// concurs, leaving nothing for an outside lane to weigh.
    #[must_use]
    pub fn all_concurred(&self, term: &[String]) -> bool {
        let states = self.states(term);
        !states.is_empty()
            && states
                .iter()
                .all(|state| *state == DesignItemState::Concurred)
    }

    /// Each current item's standing, in statement order.
    #[must_use]
    pub fn standings(&self, term: &[String]) -> Vec<DesignItemStanding> {
        StatementItem::each(term)
            .map(|item| {
                let series = self.series(&item);
                DesignItemStanding {
                    state: series.map_or(DesignItemState::Quiet, DesignItemSeries::state),
                    charges: series.map_or(0, |series| series.charges),
                    lanes: series.map_or(0, DesignItemSeries::lanes),
                    item,
                }
            })
            .collect()
    }

    /// Each current item of `term` as an ask with its state, in
    /// statement order.
    #[must_use]
    pub fn current(&self, term: &[String]) -> Vec<DesignAsk> {
        StatementItem::each(term)
            .map(|item| DesignAsk {
                state: self
                    .series(&item)
                    .map_or(DesignItemState::Quiet, DesignItemSeries::state),
                item,
                support: None,
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Steeping {
    Gathering,
    Contested,
    Uncontested,
}

fn steeping(states: &[DesignItemState]) -> Steeping {
    let mut heard = 0;
    let mut concurred = false;
    let mut contested = false;
    for state in states {
        if *state != DesignItemState::Quiet {
            heard += 1;
        }
        concurred |= *state == DesignItemState::Concurred;
        contested |= *state == DesignItemState::Contested;
    }
    if heard < design_heard_required(states.len()) || !(concurred || contested) {
        Steeping::Gathering
    } else if contested {
        Steeping::Contested
    } else {
        Steeping::Uncontested
    }
}

/// One recent statement head's request and contribution evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignMaturityHead {
    /// Exact Design statement head shared by these records.
    pub statement: Seq,
    /// Request records at this head, including repeat lanes.
    pub requests: u64,
    /// Distinct requested lanes retained in sorted order.
    pub requested_lanes: Vec<CanonicalUuid>,
    /// More distinct requested lanes existed than the retained bound.
    pub requested_lanes_truncated: bool,
    /// Contribution records at this head, including repeat lanes.
    pub contributions: u64,
    /// Distinct contributing lanes retained in sorted order.
    pub contributing_lanes: Vec<CanonicalUuid>,
    /// More distinct contributing lanes existed than the retained bound.
    pub contributing_lanes_truncated: bool,
    /// Lanes asked at this head that then left the room, in sorted order.
    pub declining_lanes: Vec<CanonicalUuid>,
    /// More distinct declining lanes existed than the retained bound.
    pub declining_lanes_truncated: bool,
}

impl DesignMaturityHead {
    fn new(statement: Seq) -> Self {
        Self {
            statement,
            requests: 0,
            requested_lanes: Vec::new(),
            requested_lanes_truncated: false,
            contributions: 0,
            contributing_lanes: Vec::new(),
            contributing_lanes_truncated: false,
            declining_lanes: Vec::new(),
            declining_lanes_truncated: false,
        }
    }

    /// Number of retained lanes both requested and contributing at this head.
    #[must_use]
    pub fn requested_contributors(&self) -> usize {
        intersection_count(&self.requested_lanes, &self.contributing_lanes)
    }

    /// Asked lanes that left the room without contributing at this head.
    #[must_use]
    pub fn requested_decliners(&self) -> usize {
        self.declining_lanes.len()
            - intersection_count(&self.declining_lanes, &self.contributing_lanes)
    }

    /// Asked lanes that have neither contributed nor declined at this head.
    #[must_use]
    pub fn requested_unanswered(&self) -> usize {
        self.requested_lanes
            .len()
            .saturating_sub(self.requested_contributors() + self.requested_decliners())
    }

    /// Whether the displayed counts may omit lanes beyond a bound.
    #[must_use]
    pub const fn yield_truncated(&self) -> bool {
        self.requested_lanes_truncated
            || self.contributing_lanes_truncated
            || self.declining_lanes_truncated
    }
}

/// Evidence folded from statement heads older than the exact recent window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignMaturityOlder {
    /// Distinct statement heads folded here.
    pub statement_heads: u64,
    /// Request records across those heads.
    pub requests: u64,
    /// Sum of each head's distinct requested lanes.
    pub requested_lane_heads: u64,
    /// Contribution records across those heads.
    pub contributions: u64,
    /// Sum of each head's distinct contributing lanes.
    pub contributing_lane_heads: u64,
    /// Sum of each head's requested/contributing lane intersection.
    pub requested_contributor_lane_heads: u64,
    /// Sum of each head's asked lanes that declined without contributing.
    pub requested_decliner_lane_heads: u64,
    /// At least one folded head exceeded a retained lane bound.
    pub truncated: bool,
}

/// One Design's bounded, advisory maturity evidence.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignMaturity {
    /// Contribution records of every kind.
    pub contributions: u64,
    /// Each charged question item's series.
    pub items: DesignItems,
    /// Distinct contributing lanes retained in sorted order.
    pub contributing_lanes: Vec<CanonicalUuid>,
    /// More distinct contributing lanes existed than the retained bound.
    pub contributing_lanes_truncated: bool,
    /// Request records across all statement heads.
    pub requests: u64,
    /// Distinct requested lanes retained in sorted order.
    pub requested_lanes: Vec<CanonicalUuid>,
    /// More distinct requested lanes existed than the retained bound.
    pub requested_lanes_truncated: bool,
    /// Exact recent statement heads, oldest first.
    pub recent_heads: Vec<DesignMaturityHead>,
    /// Fixed-size aggregate of older statement heads.
    pub older_heads: DesignMaturityOlder,
}

/// One current question item the Design still needs input on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignItemNeed {
    /// The item's text identity.
    pub item: StatementItem,
    /// Where it stands.
    pub state: DesignItemState,
    /// The input that would move it toward concurrence.
    pub needs: DesignItemInput,
}

/// Advisory state judged per current question item.
///
/// Steeped iff at least [`design_heard_required`] of the current items have
/// been charged and some item is concurred or contested. Unopposed items
/// count as heard. Only uncontested steeping narrows invitation reach.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum DesignMaturityState {
    /// No contribution exists.
    Fresh,
    /// Too few items are heard, or none drew concurrence or opposing charges.
    Steeping {
        /// The first missing charge when below the heard cutoff; otherwise
        /// the first unopposed item. None when the statement has no items.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<DesignItemNeed>,
        /// Current items no charge has weighed.
        quiet: usize,
    },
    /// Enough current items are heard and some item is concurred or contested.
    Steeped,
}

impl DesignMaturityState {
    /// One-line operator summary of where the Design stands.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Fresh => "fresh: no contribution yet".to_owned(),
            Self::Steeped => "steeped".to_owned(),
            Self::Steeping {
                next: Some(need),
                quiet,
            } => format!(
                "steeping; item {} is {} and needs {}; {} quiet",
                need.item.handle(&[]),
                need.state.label(),
                need.needs.label(),
                quiet_items(*quiet),
            ),
            Self::Steeping { next: None, .. } => {
                "steeping; the statement names no question item".to_owned()
            }
        }
    }
}

fn quiet_items(quiet: usize) -> String {
    match quiet {
        1 => "1 item".to_owned(),
        count => format!("{count} items"),
    }
}

/// One current question item's standing in its charge series.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignItemStanding {
    /// The item's text identity.
    pub item: StatementItem,
    /// Where it stands.
    pub state: DesignItemState,
    /// Nonzero charges its series has seen.
    pub charges: u64,
    /// Distinct lanes that charged it, bounded.
    pub lanes: usize,
}

impl DesignMaturity {
    /// Fold one admitted Design request.
    pub fn observe_request(&mut self, notice: &DesignNoticed) {
        self.requests = self.requests.saturating_add(1);
        insert_bounded(
            &mut self.requested_lanes,
            &mut self.requested_lanes_truncated,
            notice.lane,
        );
        self.observe_head(notice.statement, |head| {
            head.requests = head.requests.saturating_add(1);
            insert_bounded(
                &mut head.requested_lanes,
                &mut head.requested_lanes_truncated,
                notice.lane,
            );
        });
    }

    /// Fold one admitted contribution.
    pub fn observe_contribution(&mut self, contribution: &RoomContributed) {
        self.contributions = self.contributions.saturating_add(1);
        self.items.observe(contribution);
        insert_bounded(
            &mut self.contributing_lanes,
            &mut self.contributing_lanes_truncated,
            contribution.lane,
        );
        self.observe_head(contribution.statement, |head| {
            head.contributions = head.contributions.saturating_add(1);
            insert_bounded(
                &mut head.contributing_lanes,
                &mut head.contributing_lanes_truncated,
                contribution.lane,
            );
        });
    }

    /// Fold one room leave. Only a lane asked at a retained statement head
    /// declines, at the newest head that asked it; any other leave is not an
    /// answer to a request and leaves maturity unchanged. A decline never
    /// changes [`Self::state`].
    pub fn observe_leave(&mut self, leave: &RoomLeft) {
        let Some(head) = self
            .recent_heads
            .iter_mut()
            .rev()
            .find(|head| head.requested_lanes.binary_search(&leave.lane).is_ok())
        else {
            return;
        };
        insert_bounded(
            &mut head.declining_lanes,
            &mut head.declining_lanes_truncated,
            leave.lane,
        );
    }

    /// Current advisory maturity state against `term`, the Design's
    /// current statement items. Requested reach, questions, and zero charges
    /// never move an item.
    #[must_use]
    pub fn state(&self, term: &[String]) -> DesignMaturityState {
        if self.contributions == 0 {
            return DesignMaturityState::Fresh;
        }
        let states = self.items.states(term);
        let quiet = states
            .iter()
            .filter(|state| **state == DesignItemState::Quiet)
            .count();
        if steeping(&states) != Steeping::Gathering {
            return DesignMaturityState::Steeped;
        }
        let lowest = |wanted: fn(&DesignItemState) -> bool| states.iter().position(wanted);
        let next = if states.len() - quiet < design_heard_required(states.len()) {
            lowest(|state| *state == DesignItemState::Quiet)
        } else {
            lowest(|state| {
                matches!(
                    state,
                    DesignItemState::UnopposedFor | DesignItemState::UnopposedAgainst
                )
            })
        };
        let next = next.and_then(|offset| {
            let item = StatementItem::of(&term[offset]);
            let needs = self
                .items
                .series(&item)
                .map_or(Some(DesignItemInput::AnyCharge), DesignItemSeries::needs)?;
            Some(DesignItemNeed {
                item,
                state: states[offset],
                needs,
            })
        });
        DesignMaturityState::Steeping { next, quiet }
    }

    fn observe_head(&mut self, statement: Seq, observe: impl FnOnce(&mut DesignMaturityHead)) {
        let index = match self
            .recent_heads
            .binary_search_by_key(&statement, |head| head.statement)
        {
            Ok(index) => index,
            Err(index) => {
                self.recent_heads
                    .insert(index, DesignMaturityHead::new(statement));
                index
            }
        };
        observe(&mut self.recent_heads[index]);
        if self.recent_heads.len() > DESIGN_MATURITY_HEAD_LIMIT {
            let older = self.recent_heads.remove(0);
            self.fold_older(older);
        }
    }

    fn fold_older(&mut self, head: DesignMaturityHead) {
        let older = &mut self.older_heads;
        older.statement_heads = older.statement_heads.saturating_add(1);
        older.requests = older.requests.saturating_add(head.requests);
        older.requested_lane_heads = older
            .requested_lane_heads
            .saturating_add(head.requested_lanes.len() as u64);
        older.contributions = older.contributions.saturating_add(head.contributions);
        older.contributing_lane_heads = older
            .contributing_lane_heads
            .saturating_add(head.contributing_lanes.len() as u64);
        older.requested_contributor_lane_heads = older
            .requested_contributor_lane_heads
            .saturating_add(head.requested_contributors() as u64);
        older.requested_decliner_lane_heads = older
            .requested_decliner_lane_heads
            .saturating_add(head.requested_decliners() as u64);
        older.truncated |= head.yield_truncated();
    }
}

fn insert_bounded(lanes: &mut Vec<CanonicalUuid>, truncated: &mut bool, lane: CanonicalUuid) {
    match lanes.binary_search(&lane) {
        Ok(_) => {}
        Err(index) if lanes.len() < DESIGN_MATURITY_LANE_LIMIT => lanes.insert(index, lane),
        Err(_) => *truncated = true,
    }
}

fn intersection_count(left: &[CanonicalUuid], right: &[CanonicalUuid]) -> usize {
    let (mut left_index, mut right_index, mut matched) = (0, 0, 0);
    while left_index < left.len() && right_index < right.len() {
        match left[left_index].cmp(&right[right_index]) {
            std::cmp::Ordering::Less => left_index += 1,
            std::cmp::Ordering::Greater => right_index += 1,
            std::cmp::Ordering::Equal => {
                matched += 1;
                left_index += 1;
                right_index += 1;
            }
        }
    }
    matched
}

#[cfg(test)]
mod tests;
