//! Changes to release, prerequisites and preparation must not close a wait cycle.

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
    let settling = settling
        .iter()
        .map(|handle| handle.born().expect("staged settlement names a task"))
        .collect::<Vec<_>>();
    let mut graph = WaitGraph::new(
        entries.iter().map(entry_heads),
        &settling,
        releasing,
        |_| None,
    );
    let mut added = Vec::with_capacity(releasing.len());
    for &output in releasing {
        if let Some(design) = graph.output_owner(output.statement(), |_| None) {
            graph.outputs.entry(design).or_default().push(output.born());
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
    let graph = WaitGraph::new(entries.iter().map(entry_heads), &[], &[], |_| None);
    for prerequisite in &statement.dependencies {
        if !entry.statement().dependencies.contains(prerequisite) {
            graph.require_acyclic_edge(entry.born(), prerequisite)?;
        }
    }
    Ok(())
}

pub(super) fn require_adoption(
    snapshot: &bus::TaskSnapshot,
    draft: &TaskStamp,
    parent: &TaskStamp,
) -> Result<(), Outcome<CommandAnswer>> {
    WaitGraph::new(
        snapshot.allocation_frontier().map(snapshot_heads),
        &[],
        &[],
        |stamp| snapshot.task_heads(stamp).map(snapshot_heads),
    )
    .require_acyclic_edge(draft, parent)
}

type Heads<'a> = (&'a TaskHead, &'a WorkflowHead);

fn entry_heads(entry: &Entry) -> Heads<'_> {
    (entry.statement(), entry.workflow())
}

fn snapshot_heads(task: &journal::TaskHeads) -> Heads<'_> {
    (task.statement().body(), task.workflow().body())
}

struct WaitGraph<'a> {
    entries: BTreeMap<&'a TaskStamp, Heads<'a>>,
    settling: &'a [TaskStamp],
    releasing: BTreeSet<&'a TaskStamp>,
    outputs: BTreeMap<&'a TaskStamp, Vec<&'a TaskStamp>>,
}

impl<'a> WaitGraph<'a> {
    fn new(
        entries: impl Iterator<Item = Heads<'a>>,
        settling: &'a [TaskStamp],
        releasing: &[&'a Entry],
        retained: impl Fn(&TaskStamp) -> Option<Heads<'a>>,
    ) -> Self {
        let mut graph = Self {
            entries: entries.map(|heads| (&heads.0.born, heads)).collect(),
            settling,
            releasing: releasing.iter().map(|entry| entry.born()).collect(),
            outputs: BTreeMap::new(),
        };
        for (&output, &heads) in &graph.entries {
            if heads.1.is_activated()
                && graph.pending(heads)
                && let Some(design) = graph.output_owner(heads.0, &retained)
            {
                graph.outputs.entry(design).or_default().push(output);
            }
        }
        graph
    }

    fn pending(&self, (statement, workflow): Heads<'_>) -> bool {
        workflow.status.is_pending() && !self.settling.contains(&statement.born)
    }

    fn output_owner(
        &self,
        output: &'a TaskHead,
        retained: impl Fn(&TaskStamp) -> Option<Heads<'a>>,
    ) -> Option<&'a TaskStamp> {
        let preparation = output.preparation.as_ref()?;
        let design = board::control::released_work_design(preparation, |stamp| {
            self.entries.get(stamp).copied().or_else(|| retained(stamp))
        })?;
        let &(statement, workflow) = self.entries.get(design)?;
        (self.pending((statement, workflow))
            && wire::intent::is_open_design(statement.intent, workflow))
        .then_some(design)
    }

    fn waits_for(
        &self,
        (statement, workflow): Heads<'a>,
    ) -> impl Iterator<Item = &'a TaskStamp> + '_ {
        // Drafts activated by this transaction no longer wait for preparation.
        let gate = board::control::pending_preparation_parent(statement, workflow)
            .filter(|_| !self.releasing.contains(&statement.born));
        statement.dependencies.iter().chain(gate).chain(
            self.outputs
                .get(&statement.born)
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
            .is_some_and(|&heads| self.pending(heads))
        {
            return Ok(());
        }
        if from != to
            && !self
                .entries
                .get(to)
                .is_some_and(|&heads| self.pending(heads) && self.waits_for(heads).next().is_some())
        {
            return Ok(());
        }
        let mut previous = BTreeMap::from([(to, from)]);
        let mut pending = VecDeque::from([to]);
        while let Some(task) = pending.pop_front() {
            if task == from {
                return Err(self.cycle_refusal(from, to, &previous));
            }
            let Some(heads) = self
                .entries
                .get(task)
                .copied()
                .filter(|&heads| self.pending(heads))
            else {
                continue;
            };
            for next in self.waits_for(heads) {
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
        let handle = |task: &TaskStamp| {
            let (statement, workflow) = self.entries[task];
            statement.handle(workflow.phase).to_string()
        };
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
