use std::collections::BTreeSet;

use journal::{GuardError, JournalRead};
use serde::{Deserialize, Serialize};
use wire::rooms::{ProposalApproval, ProposalDuty};
use wire::{Actor, CanonicalUuid, Phase, Seq, TaskHead, TaskStamp};

use super::{duty, pass_approval, pending, team_member};

/// A launch reason, not a claim or permission to decide. The supervisor reads
/// the current authority before telling the occupant about this exact pass.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DesignDecisionWake {
    design: TaskStamp,
    pass: Seq,
}

impl DesignDecisionWake {
    pub(crate) fn select(snapshot: &bus::TaskSnapshot, lane: CanonicalUuid) -> Option<Self> {
        let mut best = None;
        visit(snapshot, |statement, pass, last_resort, candidate| {
            let rank = (last_resort, pass);
            if candidate == lane && best.is_none_or(|(previous, _)| rank < previous) {
                best = Some((rank, &statement.born));
            }
        });
        best.map(|((_, pass), design)| Self {
            design: design.clone(),
            pass,
        })
    }

    pub(crate) fn notice(
        &self,
        read: &JournalRead<'_>,
        lane: CanonicalUuid,
        occupant: CanonicalUuid,
    ) -> Result<Option<String>, GuardError> {
        let Some(residency) = read.residency_head()? else {
            return Ok(None);
        };
        let actor = Actor::Lane(lane);
        if !residency
            .body()
            .lanes
            .iter()
            .any(|row| row.lane == lane && row.occupant == Some(occupant))
            || read.pending_design_pass(&self.design)? != Some(self.pass)
            || read.active_claim_for_actor(&actor)?.is_some()
        {
            return Ok(None);
        }
        let Some(heads) = read.task_heads_for(&self.design)? else {
            return Ok(None);
        };
        let statement = heads.statement().body();
        if !wire::intent::is_open_design(statement.intent, heads.workflow().body()) {
            return Ok(None);
        }
        let approval = pass_approval(read, &self.design, self.pass)?;
        let ProposalApproval::Team { team, .. } = &approval else {
            return Ok(None);
        };
        let mut held = BTreeSet::new();
        for row in residency
            .body()
            .lanes
            .iter()
            .filter(|row| team_member(row, *team))
        {
            if read.current_lane_hold(row.lane)?.is_some() {
                held.insert(row.lane);
            }
        }
        if !matches!(
            duty(&approval, &actor, false, residency.body(), |lane| held
                .contains(&lane)),
            ProposalDuty::Peer | ProposalDuty::LastResort
        ) {
            return Ok(None);
        }
        let task = statement.handle(Phase::Design);
        let pass = wire::SequenceCode::new(self.pass.get());
        Ok(Some(format!(
            "<system-notice>\nDesign `{task}` has a pending decision for pass `{pass}`. \
             Run `spice task next` to read the current offer and decision commands. \
             No task claim was assigned for this decision.\n</system-notice>"
        )))
    }
}

/// Wake independent peers first, otherwise eligible authors. Lifecycle applies
/// its normal launch gates and backoff; no seat is reserved here.
pub(crate) fn vacant_deciders(snapshot: &bus::TaskSnapshot) -> BTreeSet<CanonicalUuid> {
    let mut candidates = BTreeSet::new();
    visit(snapshot, |_, _, _, lane| {
        candidates.insert(lane);
    });
    candidates
}

fn visit<'a>(
    snapshot: &'a bus::TaskSnapshot,
    mut candidate: impl FnMut(&'a TaskHead, Seq, bool, CanonicalUuid),
) {
    let Some(residency) = snapshot.residency() else {
        return;
    };
    for (statement, pass, proposal) in pending(snapshot) {
        let Some(ProposalApproval::Team { team, authors }) = proposal.approval.as_ref() else {
            continue;
        };
        let eligible = residency
            .body()
            .lanes
            .iter()
            .filter(|row| team_member(row, *team) && !snapshot.facts().lane_held(row.lane));
        let has_peer = eligible.clone().any(|row| !authors.contains(&row.lane));
        let preferred = eligible.filter(|row| !has_peer || !authors.contains(&row.lane));
        if !preferred.clone().any(|row| row.occupant.is_some()) {
            for row in preferred {
                candidate(statement, pass, !has_peer, row.lane);
            }
        }
    }
}
