//! The resolution of a completed pass's offered outputs, decided without
//! leaving its Work row.

use super::*;

pub(super) fn render(context: &Context<'_>, offered: &[OutputRevision], detail: Html) -> Html {
    let (design, pass) = (context.design, context.pass);
    let empty = DecisionDraft::new(design.clone(), pass);
    let composer = &context.controls.decision.0;
    let draft = composer.draft(design, pass).unwrap_or(&empty);
    let waiting = draft.is_pending() || matches!(draft.notice(), Some(DraftNotice::Recorded(_)));
    let locked = composer.is_pending() || waiting || !context.interactive();
    let current = |revision: &OutputRevision| {
        context
            .task(&revision.task)
            .filter(|row| crate::preparation_decision::matches_revision(row, revision))
    };
    let invalid = crate::preparation_decision::invalid_design_output(
        design,
        offered.iter().filter_map(current),
    );
    let revised = context
        .controller
        .design_proposal
        .as_ref()
        .is_some_and(|pass| pass.statement != context.controller.statement.position)
        || offered.iter().any(|revision| current(revision).is_none());
    let return_only = invalid.is_some() || revised;
    let count = |verdict| {
        offered
            .iter()
            .filter(|output| draft.verdict(&output.task) == Some(verdict))
            .count()
    };
    let (accepted, rejected) = (
        count(OutputVerdict::Accepted),
        count(OutputVerdict::Rejected),
    );
    let total = offered.len();
    let tally = if accepted + rejected == 0 {
        "undecided".to_owned()
    } else {
        format!("{accepted} of {total} accepted · {rejected} of {total} rejected")
    };
    let label = if accepted == total {
        "Accept every output".to_owned()
    } else if rejected == total {
        "Reject every output".to_owned()
    } else {
        format!("Record {accepted} accepted, {rejected} rejected")
    };
    let edit = editor(context);
    let resolve = send_prepared(
        context,
        &prepare_submission(context, draft, Choice::Resolve),
    );
    let return_to_room =
        send_prepared(context, &prepare_submission(context, draft, Choice::Return));
    let fact = SequenceCode::new(pass.get()).to_string();
    html! {
        <section class="work-decision" data-pass={fact.clone()} aria-label={context.heading()}>
            <header class="work-decision-heading">
                <strong>{context.heading()}{" · Pass "}<code>{fact.clone()}</code></strong>
                <span data-decision-tally="">{tally}{if draft.comment().trim().is_empty() { "" } else { " · with comment" }}</span>
            </header>
            {context.approval_note()}
            {render_term_nets(context)}
            {render_final_word(context, false)}
            if let Some(output) = invalid {
                <p class="work-decision-return-note">
                    {format!("{} is not a direct Plan or Design. Return this pass to research.", output.statement.body.handle)}
                </p>
            }
            if revised {
                <p class="work-decision-return-note">
                    {"The submitted revisions changed. Return this pass to research to submit the new revisions."}
                </p>
            }
            <div class="work-decision-outputs">
                <ol aria-label="Offered outputs">
                    {for offered.iter().enumerate().map(|(index, output)| render_output(context, total, output, index, draft, locked, return_only))}
                </ol>
            </div>
            if total > 1 && !return_only {
                {render_every_output_verdict(&offered.iter().map(|revision| revision.task.clone()).collect::<Vec<_>>(), locked, &edit)}
            }
            <label class="work-decision-comment">
                <span>{"Comment"}</span>
                <textarea
                    rows="3"
                    value={draft.comment().to_owned()}
                    oninput={draft_text(context, DecisionDraft::set_comment)}
                    disabled={locked}
                    placeholder="Optional on a decision. Required to return to the room."
                />
            </label>
            <p class="work-decision-return-note">{"Returning includes all item comments without accepting or rejecting any output."}</p>
            if waiting {
                <p class="work-decision-sending" role="status" aria-busy="true" data-decision-pending="">
                    {format!("Sending your decision on {fact}… the row moves when the board shows it.")}
                </p>
            }
            {render_notice(draft.notice())}
            <div class="work-decision-actions">
                <button type="button" class="app-compact-control" onclick={return_to_room} disabled={locked || draft.comment().trim().is_empty()}>{context.action_label("Return to the room").into_owned()}</button>
                if !return_only {
                    <button type="button" class="app-compact-control work-decision-verdict" onclick={resolve} disabled={locked || accepted + rejected != total}>
                        {if waiting { "Sending…".to_owned() } else { context.action_label(label).into_owned() }}
                    </button>
                }
            </div>
            <div class="work-decision-links">
                <details class="work-decision-context">
                    <summary>{"Room · questions · description · facts"}</summary>
                    {detail}
                </details>
            </div>
        </section>
    }
}

fn render_output(
    context: &Context<'_>,
    total: usize,
    revision: &OutputRevision,
    index: usize,
    draft: &DecisionDraft,
    locked: bool,
    return_only: bool,
) -> Html {
    let output = &revision.task;
    let verdict = |verdict| {
        let output = output.clone();
        let change = editor(context)(Rc::new(move |draft| {
            draft.set_output_verdict(output.clone(), verdict)
        }));
        Callback::from(move |_: MouseEvent| change())
    };
    let comment = {
        let output = output.clone();
        draft_text(context, move |draft, text| {
            draft.set_output_comment(output.clone(), text)
        })
    };
    let task = context.task(output);
    let handle = task.map_or_else(
        || output.to_string(),
        |task| task.statement.body.handle.to_string(),
    );
    let comment_id = yew::AttrValue::from(format!("output-comment-{}-{output}", context.design));
    let identity = task.map_or_else(
        || html! { <code>{output.to_string()}</code> },
        |task| task_handle_link(context.open_task, output, &task.statement.body.handle),
    );
    let current = task.filter(|task| crate::preparation_decision::matches_revision(task, revision));
    let title = current.map(|task| task.presentation_title().to_owned());
    html! {
        <li class="work-decision-output" key={output.to_string()} data-approval-output={output.to_string()}>
            <div class="work-decision-output-heading">
                <span>{format!("Output {} of {total}", index + 1)}</span>
                <span>
                    {identity}
                    if let Some(title) = title {
                        {" · "}
                        {crate::browser::task_detail::render_task_title(
                            &title,
                            &crate::composer_markdown::inline::LineControls::Nested,
                        )}
                    }
                </span>
                {current.map_or_else(Html::default, |task| html! { <span>{output_kind(task).into_owned()}</span> })}
            </div>
            if let Some(task) = current {
                <p>{task.statement.body.pitch.as_str()}</p>
                <div class="work-decision-output-acceptance" aria-label={format!("Acceptance for {handle}")}>
                    {render_term(context, task)}
                </div>
            } else {
                <p>{format!("Submitted statement {} · workflow {}. That revision is not on the current board.", revision.statement, revision.workflow)}</p>
            }
            <div class="work-decision-output-comment">
                <label for={comment_id.clone()}>{"Comment (optional)"}</label>
                <div class="work-decision-output-decision">
                    <textarea id={comment_id} rows="3" value={draft.output_comment(output).to_owned()} oninput={comment} disabled={locked} />
                    if !return_only {
                        <div class="work-decision-output-verdict" role="group" aria-label={format!("Verdict for {handle}")}>
                            <button type="button" class="app-compact-control" aria-pressed={(draft.verdict(output) == Some(OutputVerdict::Accepted)).to_string()} onclick={verdict(OutputVerdict::Accepted)} disabled={locked}>{"Accept"}</button>
                            <button type="button" class="app-compact-control" aria-pressed={(draft.verdict(output) == Some(OutputVerdict::Rejected)).to_string()} onclick={verdict(OutputVerdict::Rejected)} disabled={locked}>{"Reject"}</button>
                        </div>
                    }
                </div>
            </div>
        </li>
    }
}

fn render_term(context: &Context<'_>, task: &BoardTask) -> Html {
    let output = &task.statement.body.born;
    let items = wire::StatementItem::each(&task.statement.body.term).collect::<Vec<_>>();
    html! {
        <>
            <strong>{"Acceptance · "}{task_handle_link(context.open_task, output, &task.statement.body.handle)}</strong>
            <ul>
                {for task.statement.body.term.iter().zip(&items).map(|(text, item)| html! {
                    <li>
                        <code>{item.handle(&items).to_owned()}</code>
                        {" "}
                        {crate::browser::task_detail::render_task_text(
                            text,
                            &[],
                            "work-decision-criterion",
                            |_| false,
                        )}
                    </li>
                })}
            </ul>
        </>
    }
}
