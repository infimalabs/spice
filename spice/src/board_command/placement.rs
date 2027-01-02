//! Read-only forecast of an existing task's automatic placement.

use std::sync::Arc;

use wire::intent::{TaskPlace, TaskPlaceAnswer, TaskRoute};

use super::*;

pub(super) fn run(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    request: &TaskPlace,
    repository: Option<Host<'_>>,
) -> Outcome<CommandAnswer> {
    let snapshot = match validated_working_snapshot(
        bus,
        repository.map(|host| host.repository),
        command.actor().clone(),
        std::slice::from_ref(&request.task),
    ) {
        Ok(snapshot) => snapshot,
        Err(outcome) => return outcome,
    };
    let Some(entry) = task_entry(&snapshot.entries, &request.task) else {
        return refusal(
            "task::unknown",
            Some(request.task.to_string()),
            "read board and name one current task handle",
        );
    };
    if !entry.workflow().status.is_pending() {
        return refusal(
            "task::settled",
            Some(entry.handle().to_string()),
            "place a task only while it is pending",
        );
    }
    if entry
        .statement()
        .intent
        .is_some_and(wire::TaskIntent::is_opportunistic_design)
    {
        return refusal(
            "task::oops-design-internal",
            Some(entry.handle().to_string()),
            "the OOPS Design keeps its fixed topic; task file can activate its saved Draft",
        );
    }
    match prepare(bus, &snapshot, entry, command.actor()) {
        Ok(answer) => Outcome::Reply(Reply {
            position: ReplyPosition::Snapshot(snapshot.cursor),
            body: CommandAnswer::TaskPlace(Box::new(answer)),
        }),
        Err(outcome) => outcome,
    }
}

fn prepare(
    bus: &Bus,
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    actor: &Actor,
) -> Result<TaskPlaceAnswer, Outcome<CommandAnswer>> {
    let phase = if entry.is_draft() {
        entry
            .workflow()
            .flow
            .get(1)
            .copied()
            .unwrap_or(entry.workflow().phase)
    } else {
        entry.workflow().phase
    };
    let routing = routing::Capture::new_for_team(
        bus,
        snapshot,
        entry.creator_team(),
        routing::Statement::task(entry.statement(), &phase),
        routing::OriginView::of(bus, &entry.statement().provenance)?,
    )?;
    let restricted = routing.restricted();
    let route = route_answer(&restricted);
    let admission = drive::Admission::capture(
        actor,
        &snapshot.answer.residency,
        Arc::clone(&snapshot.policy),
    )?;
    let mut answer = TaskPlaceAnswer {
        task: entry.handle().clone(),
        from: entry.topic().cloned(),
        route,
        ownership: None,
        phase: entry.workflow().phase,
        drive_refusal: None,
        preview: None,
        applied: false,
        next: None,
    };
    let topic = restricted
        .ok()
        .map(|routed| routed.topic)
        .filter(|topic| topic.path.is_some());
    if let Some(topic) = &topic {
        let decision = admission.decide(topic.path.as_ref(), &phase, entry.creator_team());
        answer.drive_refusal = decision.refusal;
        let owners = snapshot
            .owners
            .owners_for(topic, &phase, entry.creator_team());
        answer.ownership = Some(wire::intent::TaskOwnership {
            teams: owners.teams.clone(),
            reserved: owners.reserved,
        });
    }
    Ok(answer)
}

fn route_answer(route: &Result<routing::Routed, board::routing::RouteError>) -> TaskRoute {
    match route {
        Ok(routed) => routed.route.clone(),
        Err(error) => TaskRoute::Unavailable {
            reason: error.reason().to_owned(),
            detail: error.to_string(),
        },
    }
}
