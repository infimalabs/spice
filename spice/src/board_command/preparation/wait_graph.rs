//! Release and dependency edits must not close a cycle through preparation waits.

use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map};

use super::*;

pub(super) fn require_release(
    entries: &[Entry],
    releasing: &[&Entry],
    settling: &[TaskHandle],
) -> Result<(), Outcome<CommandAnswer>> {
    if releasing.is_empty() {
        return Ok(());
    }
    let mut graph = WaitGraph::new(entries, settling, releasing);
    let mut added = Vec::with_capacity(releasing.len());
    for &output in releasing {
        if let Some(design) = graph.add_output(output) {
            added.push((design, output.born()));
        }
    }
    // Include all releases before testing any edge; a batch can close a loop together.
    for (design, output) in added {
        graph.require_acyclic_edge(design, output)?;
    }
    Ok(())
}

pub(in crate::board_command) fn require_dependency_additions(
    entries: &[Entry],
    entry: &Entry,
    statement: &TaskHead,
) -> Result<(), Outcome<CommandAnswer>> {
    // These edits either add edges or remove them, never both.
    if statement.dependencies.len() <= entry.statement().dependencies.len() {
        return Ok(());
    }
    let graph = WaitGraph::new(entries, &[], &[]);
    for prerequisite in &statement.dependencies {
        if !entry.statement().dependencies.contains(prerequisite) {
            graph.require_acyclic_edge(entry.born(), prerequisite)?;
        }
    }
    Ok(())
}

struct WaitGraph<'a> {
    entries: BTreeMap<&'a TaskStamp, &'a Entry>,
    settling: &'a [TaskHandle],
    releasing: BTreeSet<&'a TaskStamp>,
    outputs: BTreeMap<&'a TaskStamp, Vec<&'a TaskStamp>>,
}

impl<'a> WaitGraph<'a> {
    fn new(entries: &'a [Entry], settling: &'a [TaskHandle], releasing: &[&'a Entry]) -> Self {
        let mut graph = Self {
            entries: entries.iter().map(|entry| (entry.born(), entry)).collect(),
            settling,
            releasing: releasing.iter().map(|entry| entry.born()).collect(),
            outputs: BTreeMap::new(),
        };
        for entry in entries {
            if entry.is_activated() && graph.pending(entry) {
                graph.add_output(entry);
            }
        }
        graph
    }

    fn pending(&self, entry: &Entry) -> bool {
        entry.workflow().status.is_pending() && !self.settling.contains(entry.handle())
    }

    fn add_output(&mut self, output: &'a Entry) -> Option<&'a TaskStamp> {
        let preparation = output.statement().preparation.as_ref()?;
        let design = board::control::released_work_design(preparation, |stamp| {
            self.entries
                .get(stamp)
                .map(|entry| (entry.statement(), entry.workflow()))
        })?;
        let owner = self.entries.get(design)?;
        if !self.pending(owner)
            || !wire::intent::is_open_design(owner.statement().intent, owner.workflow())
        {
            return None;
        }
        self.outputs.entry(design).or_default().push(output.born());
        Some(design)
    }

    fn waits_for(&self, entry: &'a Entry) -> impl Iterator<Item = &'a TaskStamp> + '_ {
        // Drafts activated by this transaction no longer wait for preparation.
        let gate = board::control::pending_preparation_parent(entry)
            .filter(|_| !self.releasing.contains(entry.born()));
        entry.statement().dependencies.iter().chain(gate).chain(
            self.outputs
                .get(entry.born())
                .into_iter()
                .flatten()
                .copied(),
        )
    }

    fn require_acyclic_edge(
        &self,
        from: &'a TaskStamp,
        to: &'a TaskStamp,
    ) -> Result<(), Outcome<CommandAnswer>> {
        if !self
            .entries
            .get(from)
            .is_some_and(|entry| self.pending(entry))
        {
            return Ok(());
        }
        if from != to
            && !self
                .entries
                .get(to)
                .is_some_and(|entry| self.pending(entry) && self.waits_for(entry).next().is_some())
        {
            return Ok(());
        }
        let mut previous = BTreeMap::from([(to, from)]);
        let mut pending = VecDeque::from([to]);
        while let Some(task) = pending.pop_front() {
            if task == from {
                return Err(self.cycle_refusal(from, to, &previous));
            }
            let Some(entry) = self.entries.get(task).filter(|entry| self.pending(entry)) else {
                continue;
            };
            for next in self.waits_for(entry) {
                if let btree_map::Entry::Vacant(slot) = previous.entry(next) {
                    slot.insert(task);
                    pending.push_back(next);
                }
            }
        }
        Ok(())
    }

    fn cycle_refusal(
        &self,
        from: &TaskStamp,
        to: &TaskStamp,
        previous: &BTreeMap<&TaskStamp, &TaskStamp>,
    ) -> Outcome<CommandAnswer> {
        let handle = |task: &TaskStamp| self.entries[task].handle().to_string();
        let mut cycle = vec![handle(from)];
        let mut task = from;
        while task != to {
            task = previous[task];
            cycle.push(handle(task));
        }
        cycle.push(handle(from));
        cycle.reverse();
        refusal(
            "preparation::wait-cycle",
            Some(cycle.join(" waits for ")),
            "remove or redirect a prerequisite on this path; a controlled Draft needs release, and a Design waits for its released work to settle",
        )
    }
}
