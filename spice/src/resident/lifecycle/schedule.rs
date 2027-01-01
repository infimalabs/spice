use super::*;

impl Target<'_> {
    fn wake(&self) -> (Trigger, Available) {
        if self.pending_inbox {
            (Trigger::PendingInbox, Available::Ready)
        } else if self.held_claim != Available::None {
            (Trigger::HeldClaim, self.held_claim)
        } else if self.design_decision {
            (Trigger::DesignDecision, Available::Ready)
        } else if self.loose_worktree {
            (Trigger::LooseWorktree, Available::Ready)
        } else {
            (Trigger::DrainQueue, self.drain_queue)
        }
    }
}

/// An admitted wake keeps the assertion through ordinary settling and handoff,
/// not through a launch backoff or a held claim's finite-job park. A fresh
/// wake that outranks the park remains eligible.
pub(super) fn dispatchable<'a>(
    targets: impl IntoIterator<Item = &'a Target<'a>>,
    backoff: &Backoff,
    now: Instant,
) -> bool {
    targets.into_iter().any(|target| {
        let (trigger, availability) = target.wake();
        availability != Available::None
            && !(trigger == Trigger::HeldClaim
                && matches!(target.park, Some(wire::body::LanePark::Job { .. })))
            && backoff.due(target.lane, trigger, now) == Some(now)
    })
}

/// An attempt may consume its lane's pending work. Keep other admitted lanes
/// independent of that outcome so failed launches cannot interrupt their hold.
pub(super) fn other_dispatches(
    resolution: Resolution,
    targets: &[Target],
    backoff: &Backoff,
    now: Instant,
) -> bool {
    let selected = match resolution {
        Resolution::Attempt { lane, .. } => Some(lane),
        _ => None,
    };
    cfg!(target_os = "macos")
        && dispatchable(
            targets
                .iter()
                .filter(|target| Some(target.lane) != selected),
            backoff,
            now,
        )
}

/// Choose the highest-precedence due trigger, then the best lane for that
/// trigger. If nothing is due, the same rank settles which lane a wait names.
pub(super) fn resolve(targets: &[Target], backoff: &Backoff, now: Instant) -> Resolution {
    let mut candidates = Vec::new();
    for target in targets {
        let (trigger, available) = target.wake();
        let eligible_at = match available {
            Available::None => continue,
            Available::At(deadline) if deadline > now => deadline,
            Available::At(_) | Available::Ready => now,
        };
        let Some(due) = backoff.due(target.lane, trigger, eligible_at) else {
            continue;
        };
        candidates.push((trigger, target, due));
    }
    for trigger in [
        Trigger::PendingInbox,
        Trigger::HeldClaim,
        Trigger::DesignDecision,
        Trigger::LooseWorktree,
        Trigger::DrainQueue,
    ] {
        if let Some((_, target, _)) = candidates
            .iter()
            .filter(|(candidate, _, due)| *candidate == trigger && *due <= now)
            .min_by(|(_, left, _), (_, right, _)| wake_rank((trigger, left), (trigger, right)))
        {
            return Resolution::Attempt {
                trigger,
                lane: target.lane,
            };
        }
    }
    candidates
        .into_iter()
        .min_by(
            |(left_trigger, left, left_due), (right_trigger, right, right_due)| {
                left_due
                    .cmp(right_due)
                    .then_with(|| wake_rank((*left_trigger, left), (*right_trigger, right)))
                    .then_with(|| (*left_trigger as u8).cmp(&(*right_trigger as u8)))
            },
        )
        .map_or(Resolution::Idle, |(trigger, target, deadline)| {
            Resolution::Wait {
                trigger,
                lane: target.lane,
                deadline,
            }
        })
}

/// Prefer ordinary work, then higher match for work, then newest durable
/// claim, then lane id. Inbox and held-claim wakes carry no match.
fn wake_rank(
    (left_trigger, left): (Trigger, &Target),
    (right_trigger, right): (Trigger, &Target),
) -> std::cmp::Ordering {
    let work = |trigger| trigger == Trigger::DrainQueue;
    let last_resort = |trigger, target: &Target| work(trigger) && target.last_resort;
    let matched = if left_trigger == right_trigger && work(left_trigger) {
        // Cosines are never negative, so an unscored lane ranks below all.
        let score = |target: &Target| target.matched.unwrap_or(f64::NEG_INFINITY);
        score(right).total_cmp(&score(left))
    } else {
        std::cmp::Ordering::Equal
    };
    last_resort(left_trigger, left)
        .cmp(&last_resort(right_trigger, right))
        .then(matched)
        // Reversed, `None` sorts last: a lane that never claimed is the coldest.
        .then_with(|| right.last_claim.cmp(&left.last_claim))
        .then_with(|| left.lane.cmp(&right.lane))
}
