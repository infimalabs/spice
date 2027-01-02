use super::*;
use crate::numeric_option;
use wire::principal::PrincipalDirectory;

mod detail;
use detail::{
    TaskShowDetailRow, TaskShowDetailSection, bounded_detail_lines, task_show_continuation,
};
mod environment;
use environment::{environment_status, requirement_lines};
mod list;
pub(super) use list::actor_route_matches;
#[cfg(test)]
pub(in crate::board_command) use list::{
    TaskListOptions, TaskListStatus, task_list, task_list_answer,
};
use list::{TaskListPageOptions, task_list_page};
mod nets;
use nets::{design_net_lines, task_show_maturity};
mod review_validation;
use review_validation::preceding_validation_lines;
mod room;
pub(in crate::board_command) use room::{TaskShowRoom, claim_room_context};
use room::{resumes_in_room, task_show_room};

pub(super) fn client_status(repository: Host<'_>) -> Outcome<CommandAnswer> {
    let board = match current_board(repository, OPEN_BOARD) {
        Ok(board) => board,
        Err(outcome) => return outcome,
    };
    match task_status(&board) {
        Ok(text) => text_reply(
            &board,
            format!(
                "{text}\n{}",
                bound_debt_line(repository.repository.common_dir())
            ),
        ),
        Err(outcome) => outcome,
    }
}

/// One rendered read answered at its board snapshot.
fn text_reply(board: &BoardAnswer, text: String) -> Outcome<CommandAnswer> {
    Outcome::Reply(Reply {
        position: ReplyPosition::Snapshot(board.cursor),
        body: CommandAnswer::Text(TextAnswer { text }),
    })
}

/// The gate ledger's advisory bound debt beside the board's own counts.
///
/// The ledger lives outside the journal the board reads, so an unreadable one
/// reads unknown instead of refusing status; the count never gates anything.
fn bound_debt_line(common_git_directory: &std::path::Path) -> String {
    crate::gate_command::LatchDebtView::read(common_git_directory).map_or_else(
        |_| "bound-debt unknown".to_owned(),
        |debt| format!("bound-debt {debt}"),
    )
}

pub(super) fn client_list(repository: Host<'_>, matches: &ArgMatches) -> Outcome<CommandAnswer> {
    let options = match TaskListPageOptions::from_matches(matches) {
        Ok(options) => options,
        Err(outcome) => return outcome,
    };
    // Only a list that can show settled rows pages through retained history.
    let board = if options.shows_terminal() {
        retained_board(repository)
    } else {
        current_board(repository, OPEN_BOARD)
    };
    let board = match board {
        Ok(board) => board,
        Err(outcome) => return outcome,
    };
    match task_list_page(&board, &options) {
        Ok(answer) => Outcome::Reply(Reply {
            position: ReplyPosition::Snapshot(board.cursor),
            body: CommandAnswer::TaskList(Box::new(answer)),
        }),
        Err(outcome) => outcome,
    }
}

pub(super) fn client_show(
    repository: Host<'_>,
    contract: &Contract,
    matches: &ArgMatches,
) -> Outcome<CommandAnswer> {
    let task = match required(matches, "HANDLE").parse::<TaskHandle>() {
        Ok(task) => task,
        Err(error) => {
            return refusal(
                "task::show-handle",
                matches.get_one::<String>("HANDLE").cloned(),
                error.to_string(),
            );
        }
    };
    let options = match TaskShowOptions::from_matches(matches) {
        Ok(options) => options,
        Err(outcome) => return outcome,
    };
    match crate::command_client::execute_typed(
        repository,
        contract,
        CommandKind::BoardRead,
        Vec::new(),
        &BoardRead::Tasks {
            tasks: vec![
                task.born()
                    .expect("a parsed handle carries a canonical task stamp"),
            ],
            dependencies: true,
            claims: false,
            // Both collapsed and full reads need workflow history: collapsed
            // output counts it, while full detail shows the validation for
            // the current review or pending Design proposal.
            history: true,
        },
    ) {
        Outcome::Reply(Reply {
            position,
            body: CommandAnswer::Board(board),
        }) => {
            let task = match named_task_heads(&board, &task) {
                Ok(task) => task,
                Err(outcome) => return outcome,
            };
            let artifacts = match task_show_artifacts(repository, task) {
                Ok(artifacts) => artifacts,
                Err(outcome) => return outcome,
            };
            let maturity = match task_show_maturity(repository, task) {
                Ok(maturity) => maturity,
                Err(outcome) => return outcome,
            };
            let principals = if options.history {
                match task_show_principals(repository) {
                    Ok(principals) => Some(principals),
                    Err(outcome) => return outcome,
                }
            } else {
                None
            };
            let room = if options.context || options.history {
                match task_show_room(repository, task, &options) {
                    Ok(room) => Some(room),
                    Err(outcome) => return outcome,
                }
            } else {
                None
            };
            let history = TaskShowHistory::of(&board, task, principals.as_ref());
            let origin_context = if options.context {
                match task_show_origin_context(
                    repository,
                    &task_acknowledgment_keys(
                        &task.statement.body.provenance,
                        history.acknowledgments,
                    ),
                ) {
                    Ok(context) => context,
                    Err(outcome) => return outcome,
                }
            } else {
                None
            };
            let answer = match task_show_bounded(
                &board,
                task,
                &artifacts,
                history,
                origin_context.as_deref(),
                TaskShowLocal {
                    maturity: maturity.as_ref(),
                    room,
                },
                &options,
            ) {
                Ok(answer) => answer,
                Err(outcome) => return outcome,
            };
            Outcome::Reply(Reply {
                position,
                body: CommandAnswer::TaskShow(Box::new(answer)),
            })
        }
        Outcome::Reply(_) => protocol_fault(
            "task::show-answer",
            "task show board read returned another answer shape",
        ),
        Outcome::Refusal(refusal) => Outcome::Refusal(refusal),
        Outcome::Fault(fault) => Outcome::Fault(fault),
    }
}

pub(in crate::board_command) fn task_show_answer(
    task: &BoardTask,
    text: String,
    history: Option<Vec<wire::intent::TaskDetailStep>>,
) -> wire::intent::TaskShowAnswer {
    wire::intent::TaskShowAnswer {
        text,
        handle: task.statement.body.handle.clone(),
        title: task.presentation_title().to_owned(),
        phase: task.workflow.body.phase,
        status: task.status_word().to_owned(),
        claim: task
            .active_claims()
            .map(|held| held.claim.body.actor.clone())
            .collect(),
        terms: task.statement.body.term.clone(),
        history,
    }
}

/// What one `task show` prints beyond the statement head. Without `full`, the
/// description, terms, and unrequested history each collapse to one line
/// naming its count and the `spice://` resource that expands exactly it.
#[derive(Clone)]
pub(in crate::board_command) struct TaskShowOptions {
    pub(in crate::board_command) full: bool,
    pub(in crate::board_command) context: bool,
    pub(in crate::board_command) history: bool,
    pub(in crate::board_command) limit: Option<usize>,
    pub(in crate::board_command) max_bytes: Option<usize>,
    pub(in crate::board_command) max_text: Option<usize>,
    pub(in crate::board_command) after: Option<String>,
}

impl TaskShowOptions {
    fn from_matches(matches: &ArgMatches) -> Result<Self, Outcome<CommandAnswer>> {
        let full = matches.get_flag("full");
        let context = matches.get_flag("context");
        let history = matches.get_flag("history");
        let limit = numeric_option(matches, "limit", "task::show-limit")?;
        let max_bytes = numeric_option(matches, "max-bytes", "task::show-max-bytes")?;
        let max_text = numeric_option(matches, "max-text", "task::show-max-text")?;
        let _ = read_budget(limit, max_bytes, max_text, "task::show-limits")?;
        let after = matches
            .get_one::<String>("after")
            .map(|written| written.trim())
            .filter(|written| !written.is_empty())
            .map(str::to_owned);
        if matches.contains_id("after") && after.is_none() {
            return Err(refusal(
                "task::show-after",
                matches.get_one::<String>("after").cloned(),
                "name the exact detail cursor after --after",
            ));
        }
        if (limit.is_some() || after.is_some()) && !(context || history) {
            return Err(refusal(
                "task::show-detail-required",
                None,
                "add --context or --history when paging detail rows",
            ));
        }
        if (max_bytes.is_some() || max_text.is_some()) && !(context || history) {
            return Err(refusal(
                "task::show-detail-required",
                None,
                "add --context or --history when raising detail limits",
            ));
        }
        Ok(Self {
            full,
            context,
            history,
            limit,
            max_bytes,
            max_text,
            after,
        })
    }

    fn budget(&self) -> wire::output::Budget {
        read_budget(
            self.limit,
            self.max_bytes,
            self.max_text,
            "task::show-limits",
        )
        .expect("CLI parsing admits task show limits")
    }
}

fn read_budget(
    rows: Option<usize>,
    bytes: Option<usize>,
    text: Option<usize>,
    reason: &str,
) -> Result<wire::output::Budget, Outcome<CommandAnswer>> {
    wire::output::INTERACTIVE
        .budget(wire::output::Request { rows, bytes, text })
        .map_err(|error| {
            let detail = error.to_string();
            refusal(reason, Some(detail.clone()), detail)
        })
}

fn task_show_artifacts(
    repository: Host<'_>,
    task: &BoardTask,
) -> Result<Vec<artifact::Artifact>, Outcome<CommandAnswer>> {
    let state = repository
        .admit_state()
        .map_err(|error| repository_state_failure(&error))?;
    let store = artifact::Store::new(state.artifacts(), state.artifacts_lock())
        .with_journal(state.journal());
    store
        .list(&task.statement.body.born)
        .map_err(artifact_operation_failure)
}

/// Resolve every steering key on one task record inside one journal snapshot.
fn task_show_origin_context(
    repository: Host<'_>,
    keys: &[&str],
) -> Result<Option<Box<str>>, Outcome<CommandAnswer>> {
    if keys.is_empty() {
        return Ok(None);
    }
    let state = repository
        .admit_state()
        .map_err(|error| repository_state_failure(&error))?;
    let reader = journal::JournalReader::open(state.journal()).map_err(|error| {
        store_fault(
            "task::steering-journal-unreadable",
            format!(
                "cannot inspect steering origins {}: {error}",
                keys.join(" ")
            ),
        )
    })?;
    let blocks = reader
        .read(|read| {
            keys.iter()
                .map(|key| {
                    read_steering_provenance(read, key)
                        .map(|provenance| render_task_steering_origin(key, provenance.as_ref()))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| {
            store_fault(
                "task::steering-index-unreadable",
                format!(
                    "cannot inspect steering origins {}: {error}",
                    keys.join(" ")
                ),
            )
        })?;
    Ok(Some(blocks.join("\n").into_boxed_str()))
}

/// Every born principal's recorded name, read from the local journal, so a
/// task's history names its human authors.
fn task_show_principals(
    repository: Host<'_>,
) -> Result<PrincipalDirectory, Outcome<CommandAnswer>> {
    let state = repository
        .admit_state()
        .map_err(|error| repository_state_failure(&error))?;
    let unreadable = |error: &dyn std::fmt::Display| {
        store_fault(
            "task::principal-names-unreadable",
            format!("cannot read principal names: {error}"),
        )
    };
    let reader =
        journal::JournalReader::open(state.journal()).map_err(|error| unreadable(&error))?;
    reader
        .read(|read| read.principal_roles())
        .map(|roles| PrincipalDirectory::codes(&roles))
        .map_err(|error| unreadable(&error))
}

/// Durable history shown with one task: its closure, its workflow steps, every
/// acknowledged steering key on its record, and the principal names its human
/// authors read under. Its conversation is its room.
#[derive(Clone, Copy, Default)]
pub(in crate::board_command) struct TaskShowHistory<'a> {
    pub(in crate::board_command) acknowledgments: &'a [wire::intent::TaskAcknowledgment],
    pub(in crate::board_command) closure: Option<&'a wire::intent::TaskDetailClosure>,
    pub(in crate::board_command) steps: &'a [wire::intent::TaskDetailStep],
    pub(in crate::board_command) principals: Option<&'a PrincipalDirectory>,
}

impl<'a> TaskShowHistory<'a> {
    /// `task`'s history as a history-bearing `board` read carries it, with
    /// `principals` naming its human authors when they were read.
    pub(in crate::board_command) fn of(
        board: &'a BoardAnswer,
        task: &BoardTask,
        principals: Option<&'a PrincipalDirectory>,
    ) -> Self {
        let born = &task.statement.body.born;
        Self {
            acknowledgments: board.acknowledgments.get(born).map_or(&[], Vec::as_slice),
            closure: board.closures.get(born),
            steps: board.steps.get(born).map_or(&[], Vec::as_slice),
            principals,
        }
    }
}

/// The history `spice task show HANDLE --history` prints, collapsed to one
/// line: its closure and workflow steps counted, with the resource that
/// expands exactly it.
fn collapsed_history(handle: &TaskHandle, history: TaskShowHistory<'_>) -> String {
    match history.steps.len() + usize::from(history.closure.is_some()) {
        0 => "history: -".to_owned(),
        1 => format!("history: 1 step spice://task/{handle}/history"),
        steps => format!("history: {steps} steps spice://task/{handle}/history"),
    }
}

/// The description and terms (a Design's questions) whole, each line
/// indented under its label, as `task show --full` prints them.
fn push_full_statement(lines: &mut Vec<String>, statement: &wire::intent::BoardStatement) {
    lines.push("description:".to_owned());
    match statement
        .description
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        Some(text) => lines.extend(text.lines().map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("  {line}")
            }
        })),
        None => lines.push("  -".to_owned()),
    }
    lines.push(format!("{}:", task_items_label(statement)));
    if !substantive_term(&statement.term) {
        lines.push("  -".to_owned());
        return;
    }
    let items = wire::StatementItem::each(&statement.term).collect::<Vec<_>>();
    for (offset, item) in statement.term.iter().enumerate() {
        if item.trim().is_empty() {
            continue;
        }
        let digest = &items[offset];
        push_bulleted(lines, &format!("{} {item}", digest.handle(&items)));
    }
}

fn push_proposal(
    lines: &mut Vec<String>,
    board: &BoardAnswer,
    task: &BoardTask,
    steps: &[wire::intent::TaskDetailStep],
) {
    let (Some(pass), Some(fact)) = (&task.design_proposal, task.design_cycle.pass) else {
        return;
    };
    let code = wire::SequenceCode::new(fact.get());
    lines.push(format!(
        "proposal pass {code} · statement {}",
        pass.statement
    ));
    lines.extend(pass.outputs.iter().map(|output| {
        format!(
            "offered {} · statement {} · workflow {}",
            stamp_name(board, &output.task),
            output.statement,
            output.workflow
        )
    }));
    if pass.outputs.is_empty()
        && let Some(finish) = super::super::read_guard::pass_finish(steps, fact)
        && let wire::intent::TaskStep::Done { validation, .. } = &finish.step
    {
        lines.push("finishing validation:".to_owned());
        lines.extend(validation.lines().map(|line| format!("  {line}")));
    }
}

fn task_flow_line(flow: &[wire::Phase]) -> String {
    let phase_bytes = flow.iter().map(|phase| phase.as_str().len()).sum::<usize>();
    let mut line =
        String::with_capacity("flow ".len() + phase_bytes + flow.len().saturating_sub(1));
    line.push_str("flow ");
    for (index, phase) in flow.iter().enumerate() {
        if index != 0 {
            line.push(',');
        }
        line.push_str(phase.as_str());
    }
    line
}

#[cfg(test)]
pub(in crate::board_command) fn task_show(
    board: &BoardAnswer,
    task: &BoardTask,
    artifacts: &[artifact::Artifact],
) -> String {
    task_show_with_origin(board, task, artifacts, TaskShowHistory::default(), None)
}

#[cfg(test)]
pub(in crate::board_command) fn task_show_with_origin(
    board: &BoardAnswer,
    task: &BoardTask,
    artifacts: &[artifact::Artifact],
    history: TaskShowHistory<'_>,
    origin_context: Option<&str>,
) -> String {
    let maximum = wire::output::INTERACTIVE.maximum();
    task_show_bounded(
        board,
        task,
        artifacts,
        history,
        origin_context,
        TaskShowLocal::default(),
        &TaskShowOptions {
            full: true,
            context: true,
            history: true,
            limit: Some(maximum.rows),
            max_bytes: Some(maximum.bytes),
            max_text: Some(maximum.text),
            after: None,
        },
    )
    .expect("unpaged task detail has no unknown cursor")
    .text
}

/// Local journal evidence that enriches one task detail beyond board heads.
#[derive(Default)]
pub(in crate::board_command) struct TaskShowLocal<'a> {
    pub(in crate::board_command) maturity: Option<&'a wire::rooms::DesignMaturity>,
    pub(in crate::board_command) room: Option<TaskShowRoom>,
}

impl TaskShowLocal<'_> {
    fn net_lines(&self, statement: &wire::intent::BoardStatement) -> Vec<String> {
        self.maturity
            .map_or_else(Vec::new, |maturity| design_net_lines(maturity, statement))
    }
}

fn task_items_label(statement: &wire::intent::BoardStatement) -> &'static str {
    match statement.intent {
        Some(wire::TaskIntent::Design) => "questions",
        _ => "terms",
    }
}

fn task_header_lines(board: &BoardAnswer, task: &BoardTask) -> Vec<String> {
    let statement = &task.statement.body;
    let workflow = &task.workflow.body;
    vec![
        format!("handle {}", statement.handle),
        format!("title {}", task.presentation_title()),
        format!("pitch: {}", statement.pitch),
        topic_line(&statement.topic),
        format!(
            "priority {}",
            statement.priority.map_or("-", wire::TaskPriority::as_str)
        ),
        format!(
            "intent {}",
            statement.intent.map_or("-", wire::TaskIntent::as_str)
        ),
        format!("phase {}", workflow.phase),
        format!("status {}", task.status_word()),
        format!("round {}", round_line(board, task)),
        format!("claim {}", claim_line(board, task)),
        completion_contract(
            &statement.term,
            &statement.born,
            statement.intent,
            board.tasks.iter(),
        ),
    ]
}

/// The task's current topic, then the router's pick and the exact input it
/// was named with when either was recorded.
fn topic_line(topic: &wire::TaskTopic) -> String {
    let mut line = format!("topic {}", wire::topic_label(topic.path.as_ref()));
    if let Some(placed) = &topic.placed {
        line.push_str(&format!(" placed {placed}"));
    }
    if let Some(named) = &topic.named {
        line.push_str(&format!(" named {}", named.as_str()));
    }
    line
}

pub(in crate::board_command) fn task_show_bounded(
    board: &BoardAnswer,
    task: &BoardTask,
    artifacts: &[artifact::Artifact],
    history: TaskShowHistory<'_>,
    origin_context: Option<&str>,
    local: TaskShowLocal<'_>,
    options: &TaskShowOptions,
) -> Result<wire::intent::TaskShowAnswer, Outcome<CommandAnswer>> {
    let statement = &task.statement.body;
    let environment = board.environment();
    let mut lines = task_header_lines(board, task);
    lines.extend(invitation_lines(board, task));
    lines.extend(handoff_lines(task));
    lines.extend(
        task.design_standing()
            .map(|standing| format!("standing {standing}")),
    );
    lines.extend(design_cycle(board, task).map_or_else(Vec::new, |cycle| cycle.lines()));
    lines.extend(local.net_lines(statement));
    if let Some(preparation) = &statement.preparation {
        lines.extend([
            format!("preparation {}", stamp_name(board, &preparation.parent)),
            format!("controller {}", stamp_name(board, &preparation.controller)),
            format!(
                "construction {}",
                stamp_name(board, &preparation.construction)
            ),
        ]);
    }
    if let Some(parent) = &statement.construction_parent {
        lines.push(format!("construction parent {}", stamp_name(board, parent)));
    }
    if let Some(hold) = &statement.taste {
        // Settlement admits no rewording, so a settled statement's match is
        // retained evidence rather than a review the task still owes.
        lines.push(if task.workflow.body.status.is_pending() {
            "taste_review required".to_owned()
        } else {
            "taste_review historical".to_owned()
        });
        lines.extend(hold.matches.iter().map(taste_match_line));
    }
    lines.extend(requirement_lines(board, statement, &environment));
    let configured_resources = statement.resources.iter().all(|(required, _)| {
        environment
            .resource_pools()
            .any(|(configured, _)| configured == required)
    });
    let environment_state = if !statement
        .requirements
        .without_resources()
        .are_satisfied_by(&environment)
        || !configured_resources
    {
        "blocked"
    } else if !statement.resources.are_satisfied_by(&environment) {
        "waiting"
    } else {
        "satisfied"
    };
    lines.push(format!("environment {environment_state}"));
    if options.full {
        push_full_statement(&mut lines, statement);
        push_proposal(&mut lines, board, task, history.steps);
    } else {
        lines.push(crate::board_command::collapsed_description(
            &statement.handle,
            statement.description.as_deref(),
        ));
        lines.push(crate::board_command::collapsed_term(
            &statement.handle,
            task_items_label(statement),
            &statement.term,
        ));
        if !options.history {
            lines.push(collapsed_history(&statement.handle, history));
        }
    }
    lines.extend(edge_lines(board, task));
    if options.full {
        lines.extend(preceding_validation_lines(task, history));
    }
    lines.extend(artifact_lines(&statement.handle, artifacts));
    let mut steps = Vec::new();
    if options.context || options.history {
        let (detail, admitted) = bounded_detail_lines(
            board,
            task,
            history,
            origin_context,
            local.room,
            options,
            options.budget(),
        )?;
        lines.extend(detail);
        steps = admitted;
    }
    lines.extend(phase_guidance_lines(task));
    lines.push(next_command_line(board, task)?);
    Ok(task_show_answer(
        task,
        lines.join("\n"),
        options.history.then_some(steps),
    ))
}

/// The `depends:` section, then `related:` when the task names relations.
fn edge_lines(board: &BoardAnswer, task: &BoardTask) -> Vec<String> {
    let statement = &task.statement.body;
    let mut lines = vec!["depends:".to_owned()];
    // A Design waits on each construction root it released, so those rows
    // read as prerequisites beside the statement's own edges.
    let released = if wire::intent::is_open_design(statement.intent, &task.workflow.body) {
        board
            .tasks
            .iter()
            .filter(|row| {
                row.workflow.body.status.is_pending()
                    && wire::intent::released_construction_root(
                        &row.statement.body.born,
                        &row.workflow.body,
                        row.statement.body.preparation.as_ref(),
                    ) == Some(&statement.born)
            })
            .map(|row| &row.statement.body.born)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if statement.dependencies.is_empty() && released.is_empty() {
        lines.push("  -".to_owned());
    } else {
        for dependency in &statement.dependencies {
            lines.push(render_dependency(board, dependency));
        }
        for dependency in released {
            lines.push(format!("{} released", render_dependency(board, dependency)));
        }
    }
    if !task.related.is_empty() {
        lines.push("related:".to_owned());
        lines.extend(
            task.related
                .iter()
                .map(|related| format!("  - {} {}", related.task, related.title)),
        );
    }
    lines
}

/// The `artifacts:` section: each artifact with the command that shows it.
fn artifact_lines(handle: &wire::TaskHandle, artifacts: &[artifact::Artifact]) -> Vec<String> {
    if artifacts.is_empty() {
        return vec!["artifacts:".to_owned(), "  -".to_owned()];
    }
    let mut lines = vec!["artifacts:".to_owned()];
    for artifact in artifacts {
        lines.push(format!(
            "  {} {} {} {} B {}",
            artifact.id, artifact.name, artifact.media_type, artifact.bytes, artifact.retention
        ));
        lines.push(format!(
            "     spice task artifact show {handle} {}",
            artifact.id
        ));
    }
    lines
}

/// `actor` as task show text names it: a lane by its roster name before the
/// lane actor, a born principal by its short name when `principals` were read,
/// and anything else, including an unnamed lane, by its identity alone.
fn actor_label(
    board: &BoardAnswer,
    principals: Option<&PrincipalDirectory>,
    actor: &wire::Actor,
) -> String {
    if let wire::Actor::Lane(lane) = actor
        && let Some(name) = board
            .residency
            .body
            .lanes
            .iter()
            .find(|row| row.lane == *lane)
            .and_then(|row| row.name.as_deref())
    {
        return format!("{name} {actor}");
    }
    principals.map_or_else(
        || actor.to_string(),
        |principals| principals.named(actor).to_string(),
    )
}

/// One line per distinct steering key naming every task fact it caused.
fn acknowledgment_lines(
    origin: &wire::TaskProvenance,
    acknowledgments: &[wire::intent::TaskAcknowledgment],
) -> Vec<String> {
    task_acknowledgment_keys(origin, acknowledgments)
        .into_iter()
        .map(|key| {
            let carriers = acknowledgments
                .iter()
                .filter(|row| row.key == key)
                .map(|row| format!(" {}@{}", row.kind, row.position))
                .collect::<String>();
            format!("acknowledgment ack:{key}{carriers}")
        })
        .collect()
}

fn creation_context_lines(statement: &wire::intent::BoardStatement) -> Vec<String> {
    let output = task_creation_context_output(&statement.creation);
    match &statement.creation {
        body::TaskCreationContext::Unavailable { .. } => {
            vec![format!("creation_context {output}")]
        }
        body::TaskCreationContext::Transcript {
            session, boundary, ..
        } => {
            vec![
                format!(
                    "creation_context session={} lane={} vendor={} stream={} source={} member={} offset={}",
                    session,
                    boundary.lane,
                    boundary.vendor,
                    boundary.stream,
                    boundary.source,
                    boundary.next.member,
                    boundary.next.offset,
                ),
                output.into(),
            ]
        }
    }
}

/// One place a taste held the statement: where it sits and which taste, plus
/// what matched and the taste's message when the reader may see them.
fn taste_match_line(found: &wire::TasteMatch) -> String {
    let place = format!(
        "  {} line {} taste {}",
        found.field.as_str(),
        found.line,
        found.taste
    );
    match &found.finding {
        Some(finding) => format!(
            "{place} trigger {:?} column {}: {}",
            finding.trigger, finding.column, finding.message
        ),
        None => place,
    }
}

/// The current round: the phase's completion target and the lanes that
/// already arrived.
fn round_line(board: &BoardAnswer, task: &BoardTask) -> String {
    let completion = &task.completion.body;
    let arrived = completion
        .arrivals
        .iter()
        .map(|arrival| actor_label(board, None, &arrival.actor))
        .collect::<Vec<_>>();
    format!(
        "target {} arrived {}",
        completion.target(&task.workflow.body.phase),
        if arrived.is_empty() {
            "-".to_owned()
        } else {
            arrived.join(", ")
        }
    )
}

/// Every active participant in winning order. A lease is its holder's own
/// concern, read on that holder's surfaces, so peers never see its expiry.
fn claim_line(board: &BoardAnswer, task: &BoardTask) -> String {
    let held = task
        .active_claims()
        .map(|held| actor_label(board, None, &held.claim.body.actor))
        .collect::<Vec<_>>();
    if held.is_empty() {
        "-".to_owned()
    } else {
        held.join(", ")
    }
}

/// One line per invitation into the task: its key, inviter, recipient, bound
/// phase, and state. `invited` is live: the recipient's ACK joins and NAK
/// declines before the directive lapses or the inviter's claim, phase or seat
/// ends; `joined` names a partner claim on the claim line; `declined` and
/// `expired` changed no staffing.
fn invitation_lines(board: &BoardAnswer, task: &BoardTask) -> Vec<String> {
    task.invitations
        .iter()
        .map(|invitation| {
            let mut line = format!(
                "invitation {} {} -> {} phase:{} {}",
                invitation.key,
                actor_label(board, None, &wire::Actor::Lane(invitation.inviter)),
                actor_label(board, None, &wire::Actor::Lane(invitation.recipient)),
                invitation.phase,
                invitation.state.as_str()
            );
            if invitation.state == wire::InvitationState::Invited {
                line.push_str(&format!(" lapses:{}", invitation.expires));
            }
            line
        })
        .collect()
}

fn claim_thread(task: &BoardTask) -> String {
    task.claim_context.as_ref().map_or_else(
        || "-".to_owned(),
        |context| match &context.recovery {
            wire::intent::TaskTranscriptRecovery::Transcript { session } => session.clone(),
            wire::intent::TaskTranscriptRecovery::Unavailable { .. } => "-".to_owned(),
        },
    )
}

fn claim_context_lines(task: &BoardTask) -> Vec<String> {
    let Some(context) = &task.claim_context else {
        return Vec::new();
    };
    let mut lines = vec![format!(
        "claim_context fact={} lane={} occupant={} epoch={}",
        context.claimed, context.lane, context.occupant, context.epoch
    )];
    match &context.source {
        body::SourceBoundary::Proven { heads } if heads.is_empty() => {
            lines.push("claim_source proven empty".to_owned());
        }
        body::SourceBoundary::Proven { heads } => {
            for head in heads {
                lines.push(format!(
                    "claim_source lane={} vendor={} stream={} source={} member={} offset={}",
                    head.lane,
                    head.vendor,
                    head.stream,
                    head.source,
                    head.next.member,
                    head.next.offset,
                ));
            }
        }
    }
    match &context.recovery {
        wire::intent::TaskTranscriptRecovery::Transcript { session } => {
            let body::SourceBoundary::Proven { heads } = &context.source;
            let mut registered = heads
                .iter()
                .filter(|head| head.stream == body::TASK_CREATION_CONTEXT_STREAM);
            let Some(boundary) = registered.next() else {
                lines.push("claim_context unavailable recovery-source-missing".to_owned());
                return lines;
            };
            if registered.next().is_some() {
                lines.push("claim_context unavailable recovery-source-ambiguous".to_owned());
                return lines;
            }
            lines.push(shell_words::join([
                "spice".to_owned(),
                "session".to_owned(),
                "context".to_owned(),
                session.clone(),
                "--lane".to_owned(),
                boundary.lane.to_string(),
                "--vendor".to_owned(),
                boundary.vendor.to_string(),
                "--stream".to_owned(),
                boundary.stream.clone(),
                "--source".to_owned(),
                boundary.source.to_string(),
                "--member".to_owned(),
                boundary.next.member.to_string(),
                "--offset".to_owned(),
                boundary.next.offset.to_string(),
            ]));
        }
        wire::intent::TaskTranscriptRecovery::Unavailable { reason } => {
            lines.push(format!("claim_context unavailable {reason}"));
        }
    }
    lines
}

fn handoff_lines(task: &BoardTask) -> Vec<String> {
    let mut lines = task
        .capture_failures
        .iter()
        .map(|capture| {
            format!(
                "handoff {}: capture failed on claim {} (lane {}, {}): {}",
                capture.lapse,
                capture.claimed,
                capture.lane,
                capture
                    .failure
                    .worktree
                    .as_deref()
                    .unwrap_or("worktree unavailable"),
                capture.failure.reason,
            )
        })
        .collect::<Vec<_>>();
    lines.extend(task.parked_handoffs.iter().map(|handoff| {
        format!(
            "handoff {}: parked snapshot from claim {} (lane {})",
            handoff.lapse, handoff.source.claimed, handoff.source.lane,
        )
    }));
    if task.capture_failures.len() == 1
        && task.parked_handoffs.is_empty()
        && task.parked_commits.is_none()
        && task.workflow.body.status.is_pending()
    {
        lines.push(format!(
            "handoff retry from a different clean lane after repairing the source: {}",
            crate::board_command::parked_restore(&task.statement.body.handle)
        ));
    }
    if !lines.is_empty() {
        lines.push("recover a chosen handoff from a different clean lane: spice task capture DEST --from-handoff LAPSE".to_owned());
    }
    lines
}

fn parked_commit_lines(task: &BoardTask) -> Vec<String> {
    let Some(parked) = &task.parked_commits else {
        return Vec::new();
    };
    let mut lines = vec![
        format!("parked_baseline {}", parked.baseline),
        format!("parked_head {}", parked.head),
        "parked_commits:".to_owned(),
    ];
    lines.extend(parked.commits.iter().map(|commit| format!("  - {commit}")));
    if let Some(snapshot) = &parked.snapshot {
        lines.push(format!("parked_snapshot {snapshot}"));
    }
    lines.push(format!(
        "parked_restore {}",
        crate::board_command::parked_restore(&task.statement.body.handle)
    ));
    lines
}

fn git_context_lines(task: &BoardTask) -> Vec<String> {
    let Some(context) = &task.git_context else {
        return Vec::new();
    };
    let boundary = &context.boundary;
    let mut lines = vec![format!(
        "git_context kind={} fact={} head={} integrated={} local_commits={}",
        context.kind.as_str(),
        context.fact,
        boundary.head,
        boundary.integrated,
        boundary.local_commits,
    )];
    if let Some(upstream) = &boundary.upstream {
        lines.push(format!("git_upstream {upstream}"));
    }
    if let Some(upstream_head) = &boundary.upstream_head {
        lines.push(format!("git_upstream_head {upstream_head}"));
    }
    let mut command = vec!["git".to_owned(), "show".to_owned()];
    if context.kind == wire::intent::TaskGitContextKind::Claim {
        command.extend([
            "--no-patch".to_owned(),
            "--format=fuller".to_owned(),
            "--end-of-options".to_owned(),
        ]);
        command.push(boundary.head.clone());
    } else {
        command.extend([
            "-m".to_owned(),
            "--first-parent".to_owned(),
            "--stat".to_owned(),
            "--patch".to_owned(),
            "--end-of-options".to_owned(),
        ]);
        command.push(boundary.integrated.clone());
    }
    lines.push(shell_words::join(command));
    lines
}

fn push_bulleted(lines: &mut Vec<String>, text: &str) {
    let mut parts = text.lines();
    if let Some(first) = parts.next() {
        lines.push(format!("  - {first}"));
    } else {
        lines.push("  -".to_owned());
        return;
    }
    for continuation in parts {
        lines.push(format!("    {continuation}"));
    }
}

fn phase_guidance_lines(task: &BoardTask) -> Vec<String> {
    let statement = &task.statement.body;
    let workflow = &task.workflow.body;
    if !workflow.is_activated()
        || !workflow.status.is_pending()
        || workflow.phase.as_str() != "plan"
    {
        return Vec::new();
    }
    let substantive = workflow
        .flow
        .iter()
        .filter(|phase| **phase != wire::Phase::Draft)
        .count();
    if substantive == 1 {
        return vec![
            "phase_guidance:".to_owned(),
            "  phase:plan is this task's entire flow past draft.".to_owned(),
            "  Create an accepted output with spice task add \"...\" --term \"...\". Without an explicit origin it is associated with the ambient planning controller and remains a controlled Draft until positive Plan completion; --preparation HANDLE associates it explicitly. A sub-Plan follows the same controlled release. Origin opts out and creates no lifecycle or dependency edge."
                .to_owned(),
            "  Explicit --depends adds ordinary prerequisites. A Design dependency remains an ordinary editable edge. task decide authorizes and releases selected controlled Drafts and closes rejected ones. Retained preparation state, not a dependency edge, keeps the Design waiting until released work settles; dependency graphs show only explicit prerequisites, while the controls relation shows construction."
                .to_owned(),
            "  Planning changes board state, not repository files; do not edit or commit implementation."
                .to_owned(),
            format!(
                "  Record out-of-scope discoveries with spice task note {} \"...\"; then complete the plan phase with spice task done --validation \"...\".",
                statement.handle,
            ),
        ];
    }
    vec![
        "phase_guidance:".to_owned(),
        "  phase:plan makes the execution contract explicit on this task or decomposes it into preparation-linked child tasks, with ordinary dependencies only where execution order requires them."
            .to_owned(),
        "  Ordinary output creation without an explicit origin associates with the ambient controller. Use --preparation HANDLE for explicit association; a preparation Plan may run while its Design is unfinished. Origin alone does not schedule work."
            .to_owned(),
        "  Planning changes board state, not repository files; do not edit or commit implementation."
            .to_owned(),
        format!(
            "  Record out-of-scope discoveries with spice task note {} \"...\"; then advance with spice task done --validation \"...\".",
            statement.handle,
        ),
    ]
}

fn render_dependency(board: &BoardAnswer, dependency: &TaskStamp) -> String {
    match task_heads_by_stamp(board, dependency) {
        Ok(dependency) => {
            let mut state = dependency.status_word().to_owned();
            let holders = dependency
                .active_claims()
                .map(|held| held.claim.body.actor.to_string())
                .collect::<Vec<_>>();
            if !holders.is_empty() {
                state.push_str(" claim=");
                state.push_str(&holders.join(","));
            }
            format!("  after {} {}", dependency.statement.body.handle, state)
        }
        Err(_) => format!("  after {dependency} (missing)"),
    }
}

pub(super) fn next_command_line(
    board: &BoardAnswer,
    task: &BoardTask,
) -> Result<String, Outcome<CommandAnswer>> {
    let entries = actor_entries(board)?;
    let entry = entries
        .iter()
        .find(|entry| entry.born() == &task.statement.body.born)
        .ok_or_else(|| {
            protocol_fault(
                "task::detail-next-missing",
                "task detail is absent from its board",
            )
        })?;
    let transition = accepted_transition(&board.principal, &board.residency.body, &entries, entry);
    let handle = &task.statement.body.handle;
    if transition != NextTransition::File
        && task.statement.body.taste.is_some()
        && task.workflow.body.status.is_pending()
    {
        return Ok(format!("next: spice task modify {handle} --title \"...\""));
    }
    if let Some(cycle) = design_cycle(board, task) {
        return Ok(format!("next: {}", cycle.action));
    }
    Ok(match transition {
        NextTransition::File => format!("next: spice task file {handle}"),
        NextTransition::Review => format!(
            "next: spice task review {handle} --finding clean --note \"description current; ...\""
        ),
        NextTransition::Done => "next: spice task done --validation \"...\"".to_owned(),
        NextTransition::Wake => format!("next: spice task wake {handle}"),
        NextTransition::Next => "next: spice task next".to_owned(),
        NextTransition::Settled | NextTransition::Inert => "next: -".to_owned(),
    })
}

pub(in crate::board_command) fn task_status(
    board: &BoardAnswer,
) -> Result<String, Outcome<CommandAnswer>> {
    let entries = actor_entries(board)?;
    let environment = board.environment();
    let rows = actor_rows(board, &entries);
    let claim = rows
        .iter()
        .copied()
        .find(|entry| entry.claim_of(&board.principal).is_some())
        .map_or_else(|| "-".to_owned(), |entry| actor_claim_lease(board, entry));
    // A taste hold is a statement rewording, not ordinary phase work, and the
    // lane meets status before it reads any one task.
    let holds = rows
        .iter()
        .copied()
        .filter(|entry| entry.statement().taste.is_some())
        .map(|entry| entry.handle().to_string())
        .collect::<Vec<_>>();
    let taste_review = if holds.is_empty() {
        "-".to_owned()
    } else {
        holds.join(" ")
    };
    let unspecified = rows
        .iter()
        .copied()
        .filter(|entry| {
            matches!(
                project_term(
                    &entry.statement().term,
                    entry.born(),
                    entry.statement().intent,
                    entries.iter(),
                ),
                Term::Missing
            )
        })
        .map(|entry| entry.handle().to_string())
        .collect::<Vec<_>>();
    let unspecified = if unspecified.is_empty() {
        "-".to_owned()
    } else {
        unspecified.join(" ")
    };
    // The parked split is shared with the empty-drain readout so the two
    // surfaces cannot disagree on a count.
    let satisfied = board::resolved_tasks(&entries);
    let execution_rows = rows
        .iter()
        .copied()
        .filter(|entry| !satisfied.speculative_design_work(entry.statement(), entry.workflow()))
        .collect::<Vec<_>>();
    let parked = ParkedCounts::measure(board, &entries, &execution_rows, &rows);
    let review = execution_rows
        .iter()
        .copied()
        .filter(|entry| {
            entry.workflow().phase.as_str() == "review"
                && !entry.is_held()
                && !board.awaiting_selection(entry.born())
        })
        .count();
    let status = environment_status(&execution_rows, &environment);
    let ready = execution_rows
        .iter()
        .copied()
        .filter(|entry| {
            entry.workflow().phase.as_str() != "review"
                && board::eligible_entry(&satisfied, entry, &board.principal, &environment)
        })
        .count();
    let designs = wire::rooms::DesignCycle::ALL
        .iter()
        .map(|cycle| format!(" {}={}", cycle.key(), parked.designs.get(*cycle)))
        .collect::<String>();
    Ok(format!(
        "claim {claim}\ntaste-review {taste_review}\ncompletion-unspecified {unspecified}\nactor {}\n\
         active {active}\nready {ready}\n\
         review {review}\nblocked {blocked}\n\
         waiting {workflow_waiting}\ndeferred {deferred}\n\
         designs{designs}\n\
         environment journal-schema required={} observed={} \
         trust-grant required={} observed={} satisfied={} \
         appliance-version after={} observed={} \
         resource-pool required={} \
         satisfied={} blocked={}\n\
         stale {stale}\ndrafts {drafts}",
        board.actor_route.actor,
        status.schemas,
        board.schema,
        status.trust,
        status.trust_observed,
        status.trust_satisfied,
        status.appliance,
        board.appliance,
        status.resources,
        status.satisfied,
        status.blocked,
        active = parked.active,
        blocked = parked.blocked,
        workflow_waiting = parked.workflow_waiting,
        deferred = parked.deferred,
        stale = parked.stale,
        drafts = actor_drafts(board, &entries),
    ))
}

/// Name the actor's own claim with the phase it holds and the lease posture.
///
/// The phase is what decides the lane's next action, and a lane that resumed,
/// compacted, or lost its assignment answer reads status before it reads any
/// one task. A lease the resident rolls while this occupant stays seated needs
/// no manual action, so the posture is the actionable part of the line, not
/// the expiry.
fn actor_claim_lease(board: &BoardAnswer, entry: &Entry) -> String {
    let handle = entry.handle();
    let phase = entry.workflow().phase.as_str();
    let Some(held) = entry.claim_of(&board.principal) else {
        return format!("{handle} phase:{phase}");
    };
    let Some(lease) = held.lease() else {
        return format!("{handle} phase:{phase}");
    };
    let rolling = resident_rolls_lease(board, held.claim(), lease);
    let posture = if rolling { "rolling until" } else { "until" };
    format!("{handle} phase:{phase} {posture} {}", lease.expiry)
}

/// Whether the resident renews this lease on its own rolling horizon.
///
/// This mirrors the resident's renewal eligibility: a live epoch-matched claim
/// held by a lane's current occupant, excluding a lease iced on the canonical
/// indefinite horizon.
fn resident_rolls_lease(board: &BoardAnswer, claim: &ClaimHead, lease: &LeaseHead) -> bool {
    let residency = &board.residency.body;
    residency.state == wire::ResidentState::Seated
        && claim.epoch == residency.epoch
        && !spice::claim_lease::is_indefinite(lease)
        && residency
            .lanes
            .iter()
            .any(|lane| lane.lane == claim.lane && lane.occupant == Some(claim.occupant))
}
