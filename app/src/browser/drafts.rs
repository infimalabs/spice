//! The operator's editable prospective work, with an optional saved topic.
//! Author-held Drafts stay off allocation until explicit hand-off. Submitted
//! uncontrolled Drafts may be triaged; only the shared phase-zero validator
//! activates them for execution.
//!
//! A Draft's context is authored in the lane composer's own draft state under
//! a Draft key, so its text, image chooser, paste and drop, preview,
//! annotation, removal, bounds, and refusals are the lane composer's. Its text
//! is the description; its images are the Draft's image artifacts.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use wasm_bindgen::{JsCast, JsValue};
use wire::intent::{BoardTask, DraftAcceptance, TaskAnswer, TaskFile};
use wire::{CommandKind, TaskIntent, TaskStamp, Witness};
use yew::prelude::*;

use super::sender::{SenderHandle, admit_action};
use super::toast;
use super::watchband::{
    ComposerAction, ComposerDrafts, ComposerTextarea, clear_composer, current_composer_draft,
    drop_images, focus_after_render, paste_images, primary_textarea_id, quote_textarea_id,
    render_image_indicators, render_quote_shards,
};
use crate::AppRuntime;
use crate::client_action::{ClientAction, DraftRequest};
use crate::composer_drafts::{ComposerDraft, NEW_DRAFT_KEY};
use crate::draft_form::{
    DraftCreation, DraftField, DraftFields, DraftForm, NewDraft, composed_statement, creation,
    media_request, prepare_context,
};

mod entry;
pub(super) use entry::ComposeEntry;

thread_local! {
    static LAST_DRAFT_MICROS: Cell<i64> = const { Cell::new(0) };
}

/// The submit button value that files the Draft instead of saving it.
const FILE_SUBMITTER: &str = "file";

/// One Draft-off hand-off between its admitted Draft row and confirmed board
/// disposition.
#[derive(Clone, PartialEq, Eq)]
enum AutomaticFiling {
    Attaching(TaskStamp),
    Waiting(TaskStamp),
    Sending(TaskStamp),
}

impl AutomaticFiling {
    fn task(&self) -> &TaskStamp {
        match self {
            Self::Attaching(task) | Self::Waiting(task) | Self::Sending(task) => task,
        }
    }
}

/// The composer key of one open Draft's context.
fn editor_key(born: &TaskStamp) -> String {
    format!("spice-draft:{born}")
}

#[derive(Clone)]
pub(super) struct Controls {
    /// Where every Draft control and composer send reports its progress and
    /// outcome: the root toast, so no result adds a line to the surface that
    /// issued it.
    results: toast::Toaster,
    /// The composer state every lane composer shares, which holds each
    /// Draft's context under its own key.
    composer: UseReducerHandle<ComposerDrafts>,
    /// A composer Create with Draft off stays read-only from the admitted
    /// Draft row through its confirmed board hand-off. `Attaching` holds it
    /// while its images land, `Waiting` needs the row's heads, and `Sending`
    /// prevents a second hand-off until the board confirms its disposition.
    file_on_arrival: UseStateHandle<Option<AutomaticFiling>>,
    /// Kept across editor close/reopen until the whole Save settles.
    saving: Rc<std::cell::RefCell<BTreeSet<TaskStamp>>>,
}

#[hook]
pub(super) fn use_controls(composer: UseReducerHandle<ComposerDrafts>) -> Controls {
    Controls {
        results: toast::use_toaster(),
        composer,
        file_on_arrival: use_state(|| None),
        saving: use_mut_ref(BTreeSet::new),
    }
}

impl Controls {
    /// Send one Draft mutation and report both durable settlement and local
    /// admission, so the creator can hold its exact composition in place.
    fn send_settled(
        &self,
        sender: &SenderHandle,
        request: DraftRequest,
        landed: Callback<TaskAnswer>,
        settled: Callback<bool>,
    ) -> bool {
        let results = self.results.clone();
        let response_settled = settled.clone();
        let respond = std::rc::Rc::new(move |result: Result<TaskAnswer, String>| {
            response_settled.emit(result.is_ok());
            match result {
                Ok(answer) => landed.emit(answer),
                Err(error) => results.settled(error),
            }
        });
        let request = Box::new(request);
        if !admit_action(sender, ClientAction::Draft { request, respond }) {
            settled.emit(false);
            self.results.settled("The task change could not be queued.");
            return false;
        }
        true
    }

    /// Send `requests` in order, each once the one before it landed, so a
    /// refusal stops the rest and is the result reported.
    fn send_each(
        &self,
        sender: &SenderHandle,
        mut requests: Vec<DraftRequest>,
        landed: Callback<TaskAnswer>,
        settled: Callback<bool>,
        edited: Callback<()>,
    ) {
        let first = requests.remove(0);
        let is_edit = matches!(&first, DraftRequest::Edit { .. });
        if requests.is_empty() {
            let landed = Callback::from(move |answer| {
                if is_edit {
                    edited.emit(());
                }
                landed.emit(answer);
            });
            self.send_settled(sender, first, landed, settled);
            return;
        }
        let controls = self.clone();
        let next = sender.clone();
        let rest_settled = settled.clone();
        self.send_settled(
            sender,
            first,
            Callback::from(move |_: TaskAnswer| {
                if is_edit {
                    edited.emit(());
                }
                controls.send_each(
                    &next,
                    requests.clone(),
                    landed.clone(),
                    rest_settled.clone(),
                    edited.clone(),
                );
            }),
            Callback::from(move |accepted: bool| {
                if !accepted {
                    settled.emit(false);
                }
            }),
        );
    }
}

/// Whether the form was submitted by its File control rather than Save.
fn files(event: &SubmitEvent) -> bool {
    event
        .submitter()
        .is_some_and(|button| button.get_attribute("value").as_deref() == Some(FILE_SUBMITTER))
}

/// Send a new Draft's creation, then its images once it lands. The creator
/// empties as soon as the Draft exists and transfers its exact context to that
/// Draft. Draft-on creation exposes the editor immediately. Draft-off creation
/// keeps it hidden through image attachment and board hand-off; a transport
/// refusal releases the complete Draft for another Save or Create.
fn create(
    controls: &Controls,
    sender: &SenderHandle,
    created: DraftCreation,
    form: web_sys::HtmlFormElement,
    open: &Callback<TaskStamp>,
    filed: bool,
    sending: UseStateHandle<bool>,
) {
    let DraftCreation {
        create,
        media,
        description,
    } = created;
    let controls_after = controls.clone();
    let sender_after = sender.clone();
    let open = open.clone();
    let file_on_arrival = controls.file_on_arrival.clone();
    let landed = Callback::from(move |answer: TaskAnswer| {
        let controls = &controls_after;
        form.reset();
        clear_composer(NEW_DRAFT_KEY, &controls.composer);
        if filed {
            controls
                .results
                .pending(format!("Creating {}…", answer.task));
        } else {
            controls
                .results
                .settled(format!("Recorded Draft {}.", answer.task));
        }
        let Ok(born) = answer.task.born() else {
            return;
        };
        if filed {
            let state = if media.is_empty() {
                AutomaticFiling::Waiting(born.clone())
            } else {
                AutomaticFiling::Attaching(born.clone())
            };
            file_on_arrival.set(Some(state));
        }
        controls.composer.dispatch(ComposerAction::SeedDraft {
            lane: editor_key(&born),
            body: description.clone(),
            media: media.clone(),
        });
        open.emit(born.clone());
        if media.is_empty() {
            return;
        }
        match media_request(&answer.task, Vec::new(), media.clone()) {
            Ok(request) => {
                let results = controls.results.clone();
                let count = media.len();
                let automatic = file_on_arrival.clone();
                let attached = Callback::from(move |answer: TaskAnswer| {
                    let images = if count == 1 { "image" } else { "images" };
                    if filed {
                        results.pending(format!("Creating {} with {count} {images}…", answer.task));
                    } else {
                        results.settled(format!(
                            "Recorded Draft {} with {count} {images}.",
                            answer.task
                        ));
                    }
                    if filed {
                        automatic.set(Some(AutomaticFiling::Waiting(born.clone())));
                    }
                });
                let automatic = file_on_arrival.clone();
                let settled = Callback::from(move |accepted: bool| {
                    if filed && !accepted {
                        automatic.set(None);
                    }
                });
                controls.send_settled(&sender_after, request, attached, settled);
            }
            Err(problem) => {
                if filed {
                    file_on_arrival.set(None);
                }
                controls.results.settled(problem);
            }
        }
    });
    let pending = sending.clone();
    let settled = Callback::from(move |accepted: bool| {
        pending.set(false);
        if !accepted {
            entry::refocus_if_open();
        }
    });
    if controls.send_settled(sender, create, landed, settled) {
        sending.set(true);
    }
}

/// The editor an unheld open Draft's task detail carries: save revises its
/// content, and file validates it as complete ordinary work and files it
/// atomically.
pub(super) fn render_editor(
    runtime: Option<&AppRuntime>,
    controls: &Controls,
    sender: &SenderHandle,
    row: &BoardTask,
    detail: &Rc<wire::intent::TaskDetailAnswer>,
) -> Html {
    if controls
        .file_on_arrival
        .as_ref()
        .is_some_and(|filing| filing.task() == &row.statement.body.born)
        || !editable_draft(row)
    {
        return Html::default();
    }
    html! {
        <DraftEditor
            key={row.statement.body.born.to_string()}
            row={row.clone()}
            detail={detail.clone()}
            current={detail.task.statement.position == row.statement.position
                && detail.task.workflow.position == row.workflow.position
                && runtime.is_some_and(|runtime| matches!(
                    runtime.task_detail(&row.statement.body.born),
                    Some(crate::runtime::TaskDetailState::Available(_))
                ))}
            edits={runtime.is_some_and(|runtime| runtime.offers(CommandKind::TaskEdit))}
            files={runtime.is_some_and(|runtime| runtime.offers(CommandKind::TaskFile))}
            controls={controls.clone()}
            sender={sender.clone()}
        />
    }
}

#[derive(Properties)]
struct EditorProps {
    row: BoardTask,
    /// One admitted detail receipt owns both media and its image basis.
    detail: Rc<wire::intent::TaskDetailAnswer>,
    edits: bool,
    files: bool,
    /// The admitted image set belongs to the displayed statement, and is
    /// not being replaced by a pending detail read after a save.
    current: bool,
    controls: Controls,
    sender: SenderHandle,
}

impl PartialEq for EditorProps {
    fn eq(&self, other: &Self) -> bool {
        self.row == other.row
            && Rc::ptr_eq(&self.detail, &other.detail)
            && self.edits == other.edits
            && self.files == other.files
            && self.current == other.current
            && self.controls.composer == other.controls.composer
            && Rc::ptr_eq(&self.sender.queue, &other.sender.queue)
    }
}

/// One open Draft's editor. Its fields are its own: each render only rebases
/// them onto a newer admitted revision, so live refreshes never take what the
/// operator typed, and its key reopens it for another Draft. Its context
/// composer is drawn from the Draft's admitted description and images unless
/// the operator already holds a draft of it.
#[function_component]
fn DraftEditor(props: &EditorProps) -> Html {
    let key = editor_key(&props.row.statement.body.born);
    let form = use_mut_ref(|| {
        let mut form = DraftForm::open(&props.row);
        if let Some(kept) = props.controls.composer.get(&key) {
            form.restore_description(&kept.body, props.controls.composer.store().drawn_body(&key));
        }
        form
    });
    let redraw = use_force_update();
    form.borrow_mut().refresh(&props.row);
    let description = form
        .borrow()
        .fields()
        .get(DraftField::Description)
        .to_owned();
    use_context_composer(&key, props, &description);
    let edit = {
        let form = form.clone();
        Callback::from(move |(field, value): (DraftField, String)| {
            form.borrow_mut().edit(field, value);
            redraw.force_update();
        })
    };
    let described = {
        let form = form.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(textarea) = event.target_dyn_into::<web_sys::HtmlTextAreaElement>() {
                form.borrow_mut()
                    .edit(DraftField::Description, textarea.value());
            }
        })
    };
    let image_issue = props
        .current
        .then(|| {
            props
                .controls
                .composer
                .image_edit_basis(&key, props.detail.image_basis.as_deref())
                .err()
        })
        .flatten();
    let submit = editor_submit(props, &key, &form);
    let context = render_context(
        &key,
        &props.controls.composer,
        "3",
        Some((described, &description)),
        "Description",
        (
            "Write here. Paste, drop, or attach images.",
            "Why this source matters to the work.",
        ),
        true,
    );
    let fields = form.borrow();
    let conflicted = fields.has_conflicts();
    let preparation = props.row.statement.body.preparation.as_ref();
    let controlled = preparation.is_some();
    let parked = preparation.is_some_and(|scope| scope.is_parked(&props.row.workflow.body));
    let guidance = if parked {
        "Saved under a Plan or Design. File Candidate includes this Draft in the parent’s next submission without activating it."
    } else if controlled {
        "Filed under a Plan or Design. Save revises its statement; only the parent can release it."
    } else if props.row.statement.body.is_termless_design() {
        "Create opens Design preparation. Before submitting a pass, file a direct Plan or nested Design with substantive acceptance."
    } else {
        "Private to the operator and its origin thread. Save revises it; Create files it as ordinary work under current policy, or submits it for triage when something is missing."
    };
    let create = (!controlled || parked).then(|| {
        html! {
            <button type="submit" class="app-compact-control" value={FILE_SUBMITTER} disabled={!props.files || conflicted}>
                {if parked { "File Candidate" } else { "Create" }}
            </button>
        }
    });
    html! {
        <section class="app-sheet-section" data-draft-editor={props.row.statement.body.handle.to_string()}>
            <h3>{if controlled { "Controlled Draft" } else { "Draft" }}</h3>
            <p class="muted">{guidance}</p>
            if let Some(acceptance) = &props.detail.filing_acceptance {
                <p class="muted">{format!("Acceptance from {}.", acceptance.child)}</p>
            }
            <form class="draft-form" onsubmit={submit}>
                {content_fields(fields.fields(), &edit, context)}
                {field_conflicts(props, &key, &form, &fields, &edit)}
                <div class="draft-actions">
                    if let Some(issue) = image_issue {
                        <p role="status">{issue}
                            <button type="button" class="app-compact-control"
                                onclick={discard_local_images(props, &key)}>
                                {"Use saved images"}
                            </button>
                        </p>
                    }
                    <button type="submit" class="app-compact-control" disabled={!props.edits || conflicted}>{"Save Draft"}</button>
                    {create}
                </div>
            </form>
        </section>
    }
}

fn field_conflicts(
    props: &EditorProps,
    key: &str,
    form: &Rc<std::cell::RefCell<DraftForm>>,
    fields: &DraftForm,
    edit: &Callback<(DraftField, String)>,
) -> Html {
    html! { for fields.conflicts().map(|(field, saved)| {
        let label = match field {
            DraftField::Title => "title",
            DraftField::Pitch => "pitch",
            DraftField::Intent => "kind",
            DraftField::Description => "description",
        };
        let shown = match (field, saved) {
            (DraftField::Intent, "") => "Task",
            (_, "") => "(empty)",
            (_, value) => value,
        }.to_owned();
        let saved: Rc<str> = Rc::from(saved);
        let choose = |keep_local| {
            let (form, edit) = (form.clone(), edit.clone());
            let composer = props.controls.composer.clone();
            let (key, saved) = (key.to_owned(), saved.clone());
            Callback::from(move |_: MouseEvent| {
                let mut draft = form.borrow_mut();
                if !draft.resolve(field, &saved, keep_local) {
                    return;
                }
                let value = draft.fields().get(field).to_owned();
                drop(draft);
                if field == DraftField::Description {
                    composer.dispatch(ComposerAction::RebaseDraftBody(
                        key.clone(),
                        saved.to_string(),
                        keep_local,
                    ));
                }
                edit.emit((field, value));
            })
        };
        html! {
            <fieldset class="draft-conflict">
                <legend>{format!("Your {label} and the saved {label} differ")}</legend>
                <p>{"Saved value: "}{shown}</p>
                <div class="draft-actions">
                    <button type="button" class="app-compact-control" onclick={choose(true)}>
                        {format!("Keep my {label}")}
                    </button>
                    <button type="button" class="app-compact-control" onclick={choose(false)}>
                        {format!("Use saved {label}")}
                    </button>
                </div>
            </fieldset>
        }
    }) }
}

/// Hand off a Draft-off creation exactly once after its images and admitted row
/// arrive, keeping its transient Draft editor hidden through attachment and
/// filing. A request refusal releases the editor. A successful hand-off remains
/// hidden after the refreshed board proves it submitted or ordinary work.
#[hook]
pub(super) fn use_file_on_arrival(
    runtime: Option<&AppRuntime>,
    controls: &Controls,
    sender: &SenderHandle,
) {
    let filing = controls.file_on_arrival.as_ref().cloned();
    let row = runtime
        .filter(|runtime| runtime.offers(CommandKind::TaskFile))
        .and_then(AppRuntime::board)
        .and_then(|board| {
            filing.as_ref().and_then(|filing| {
                board
                    .tasks
                    .iter()
                    .find(|row| &row.statement.body.born == filing.task())
            })
        })
        .cloned();
    let controls = controls.clone();
    let sender = sender.clone();
    use_effect_with((filing, row), move |(filing, row)| match (filing, row) {
        (Some(AutomaticFiling::Waiting(_)), Some(row)) => {
            controls.file_on_arrival.set(Some(AutomaticFiling::Sending(
                row.statement.body.born.clone(),
            )));
            let automatic = controls.file_on_arrival.clone();
            let settled = Callback::from(move |accepted: bool| {
                if !accepted {
                    automatic.set(None);
                }
            });
            send_filing(&controls, &sender, row, None, settled);
        }
        (Some(AutomaticFiling::Sending(_)), Some(row))
            if !row.workflow.body.is_draft() || row.workflow.body.is_submitted_draft() =>
        {
            controls.file_on_arrival.set(None);
        }
        _ => {}
    });
}

/// File `row` under its current heads. The board's disposition is
/// authoritative: activated work is created, while work without acceptance is
/// submitted for triage.
fn send_filing(
    controls: &Controls,
    sender: &SenderHandle,
    row: &BoardTask,
    acceptance: Option<&DraftAcceptance>,
    settled: Callback<bool>,
) {
    let results = controls.results.clone();
    let landed = Callback::from(move |answer: TaskAnswer| {
        if answer.status == "candidate" {
            results.settled(format!(
                "Filed Draft {} as a planning candidate.",
                answer.task
            ));
        } else if answer.status == "submitted" {
            results.settled(format!("Submitted Draft {} for triage.", answer.task));
        } else {
            results.settled(format!("Created {}.", answer.task));
        }
    });
    controls.send_settled(sender, filing_request(row, acceptance), landed, settled);
}

/// Draw the editor's context composer once from the Draft's admitted
/// content, and redraw its text when a newer admitted description rebased the
/// form's `description`, which the operator had not changed. Both follow only
/// admitted text, so a local edit never becomes what the composer was drawn as.
#[hook]
fn use_context_composer(key: &str, props: &EditorProps, description: &str) {
    let admitted = props
        .row
        .statement
        .body
        .description
        .clone()
        .unwrap_or_default();
    {
        let composer = props.controls.composer.clone();
        let body = admitted.clone();
        use_effect_with(key.to_owned(), move |key| {
            composer.dispatch(ComposerAction::Hydrate {
                lane: key.clone(),
                body,
            });
        });
    }
    let composer = props.controls.composer.clone();
    use_effect_with(
        (key.to_owned(), props.current, props.detail.clone()),
        move |(key, current, detail)| {
            if *current {
                composer.dispatch(ComposerAction::RefreshDraftImages {
                    lane: key.clone(),
                    detail: detail.clone(),
                    discard: false,
                });
            }
        },
    );
    let composer = props.controls.composer.clone();
    let key = key.to_owned();
    let rebased = description == admitted;
    use_effect_with((admitted, rebased), move |(admitted, rebased)| {
        if *rebased && composer.store().drawn_body(&key) != Some(admitted.as_str()) {
            composer.dispatch(ComposerAction::RebaseDraftBody(
                key,
                admitted.clone(),
                false,
            ));
        }
    });
}

fn discard_local_images(props: &EditorProps, key: &str) -> Callback<MouseEvent> {
    let controls = props.controls.clone();
    let task = props.row.statement.body.born.clone();
    let key = key.to_owned();
    let detail = props.detail.clone();
    Callback::from(move |_| {
        if !controls.saving.borrow().contains(&task) {
            controls
                .composer
                .dispatch(ComposerAction::RefreshDraftImages {
                    lane: key.clone(),
                    detail: detail.clone(),
                    discard: true,
                });
        }
    })
}

/// Save persists changes. Both handoff buttons use the same clean-editor gate
/// before sending the native request against the displayed row.
fn editor_submit(
    props: &EditorProps,
    key: &str,
    form: &Rc<std::cell::RefCell<DraftForm>>,
) -> Callback<SubmitEvent> {
    let form = form.clone();
    let controls = props.controls.clone();
    let sender = props.sender.clone();
    let row = props.row.clone();
    let detail = props.detail.clone();
    let current_detail = props.current;
    let key = key.to_owned();
    Callback::from(move |event: SubmitEvent| {
        event.prevent_default();
        let results = &controls.results;
        let task = &row.statement.body.born;
        if controls.saving.borrow().contains(task) || !current_detail {
            results.settled("Wait for the saved Draft to refresh.");
            return;
        }
        if form.borrow().has_conflicts() {
            results.settled("Resolve overlapping Draft edits before saving or handing off.");
            return;
        }
        let Some(dom) = submitted_form(&event) else {
            return;
        };
        for (field_kind, name) in [
            (DraftField::Title, "title"),
            (DraftField::Pitch, "pitch"),
            (DraftField::Intent, "intent"),
        ] {
            form.borrow_mut().edit(field_kind, field(&dom, name));
        }
        let context = match prepare_context(current_composer_draft(&key, &controls.composer)) {
            Ok(context) => context,
            Err(problem) => {
                results.settled(problem);
                return;
            }
        };
        let image_basis = match controls
            .composer
            .image_edit_basis(&key, detail.image_basis.as_deref())
        {
            Ok(basis) => basis,
            Err(problem) => {
                results.settled(problem);
                return;
            }
        };
        if files(&event) {
            if form.borrow().matches_admitted(&context, &detail.media) {
                send_filing(
                    &controls,
                    &sender,
                    &row,
                    detail.filing_acceptance.as_ref(),
                    Callback::noop(),
                );
            } else {
                results.settled("Save Draft before handing off these changes.");
            }
            return;
        }
        save_editor(&controls, &sender, &form, task, &key, context, image_basis);
    })
}

fn save_editor(
    controls: &Controls,
    sender: &SenderHandle,
    form: &Rc<std::cell::RefCell<DraftForm>>,
    task: &TaskStamp,
    key: &str,
    context: crate::composer_drafts::PreparedSubmission,
    image_basis: Option<&[String]>,
) {
    form.borrow_mut()
        .edit(DraftField::Description, context.message);
    let images_saved = image_basis.is_some();
    let requests = form
        .borrow()
        .save(image_basis.map(|basis| (basis.to_vec(), context.attachments)));
    let requests = match requests {
        Ok(requests) => requests,
        Err(problem) => {
            controls.results.settled(problem);
            return;
        }
    };
    let based_on = requests.iter().find_map(|request| match request {
        DraftRequest::Edit { expected, .. } => expected.iter().find_map(|witness| match witness {
            Witness::Task { head, .. } => Some(*head),
            _ => None,
        }),
        _ => None,
    });
    let draft = context.snapshot;
    controls.saving.borrow_mut().insert(task.clone());
    controls.results.pending("Saving Draft…");
    let edited = if let Some(based_on) = based_on {
        let sent = form.borrow().fields().clone();
        let form = form.clone();
        Callback::from(move |()| form.borrow_mut().saved(sent.clone(), based_on))
    } else {
        Callback::noop()
    };
    let composer = controls.composer.clone();
    let results = controls.results.clone();
    let key = key.to_owned();
    let landed = Callback::from(move |answer: TaskAnswer| {
        composer.dispatch(ComposerAction::Saved {
            lane: key.clone(),
            draft: draft.clone(),
            images_saved,
        });
        results.settled(format!("Saved Draft {}.", answer.task));
    });
    let saving = controls.saving.clone();
    let task = task.clone();
    let settled = Callback::from(move |_: bool| {
        saving.borrow_mut().remove(&task);
    });
    controls.send_each(sender, requests, landed, settled, edited);
}

/// A pending author-held Draft no lane claims. Submitted Drafts have already
/// left the operator's hands for triage, so they remain read-only even when
/// phase-zero validation leaves them at the Draft index.
fn editable_draft(task: &BoardTask) -> bool {
    task.workflow.body.is_draft()
        && (!task.workflow.body.is_submitted_draft() || task.statement.body.preparation.is_some())
        && task.workflow.body.status.is_pending()
        && task.active_claims().next().is_none()
}

/// An open Draft's editable statement fields around its shared context.
fn content_fields(
    fields: &DraftFields,
    edit: &Callback<(DraftField, String)>,
    context: Html,
) -> Html {
    let value = |field: DraftField| fields.get(field).to_owned();
    let typed =
        |field: DraftField| edit.reform(move |event: InputEvent| (field, event_value(&event)));
    let chosen = edit.reform(|event: Event| (DraftField::Intent, event_value(&event)));
    let intent = fields.intent().ok().flatten();
    html! {
        <>
            <label class="draft-field-kind">
                <span>{"Kind"}</span>
                <select name="intent" onchange={chosen}>
                    <option value="" selected={intent.is_none()}>{"Task"}</option>
                    {for TaskIntent::ALL.into_iter().map(|choice| html! {
                        <option value={choice.as_str()} selected={intent == Some(choice)}>
                            {if choice == TaskIntent::Plan { "Plan" } else { "Design" }}
                        </option>
                    })}
                </select>
            </label>
            <label class="draft-field-title"><span>{"Title"}</span><input name="title" type="text" required=true value={value(DraftField::Title)} oninput={typed(DraftField::Title)} /></label>
            <label class="draft-field-pitch"><span>{"Pitch"}</span><input name="pitch" type="text" required=true maxlength="240" placeholder="One plain sentence saying why this work matters" value={value(DraftField::Pitch)} oninput={typed(DraftField::Pitch)} /></label>
            {context}
        </>
    }
}

/// A Draft's context composer: the lane composer's textarea with its image
/// chooser, previews, paste, and drop, held under `key`. Command-Enter submits
/// the form around it, as it sends from a lane. The global creator keeps its
/// quotes and images in its shared longer-context field instead.
///
/// An editor passes its description field: the handler that hears its text
/// and the text it holds. Until the store draws `key`, the textarea shows that
/// text, so its first mount never reports an empty description as an edit.
/// The placeholder pair guides the primary text, then each quoted source's note.
fn render_context(
    key: &str,
    composer: &UseReducerHandle<ComposerDrafts>,
    rows: &'static str,
    description: Option<(Callback<InputEvent>, &str)>,
    label: &'static str,
    (placeholder, quote_placeholder): (&str, &str),
    attached: bool,
) -> Html {
    let (oninput, described) = description.unzip();
    let draft = composer.get(key).cloned().unwrap_or_else(|| ComposerDraft {
        body: described.unwrap_or_default().to_owned(),
        ..ComposerDraft::default()
    });
    let placeholder = placeholder.to_owned();
    let ondragover = Callback::from(|event: DragEvent| event.prevent_default());
    html! {
        <div
            class="draft-field-description draft-context"
            data-draft-context={key.to_owned()}
            {oninput}
            {ondragover}
            ondrop={drop_images(key.to_owned(), composer.clone())}
        >
            if attached && key != NEW_DRAFT_KEY {
                <div class="draft-context-heading">
                    <span>{label}</span>
                    {render_image_indicators(key, &draft.attachments, None, composer, false)}
                </div>
            }
            <div class="draft-context-stack agent-composer-stack">
                if attached && !draft.quotes.is_empty() {
                    {render_quote_shards(
                        key,
                        &draft,
                        None,
                        composer,
                        Callback::from(submit_on_command_enter),
                        quote_placeholder,
                        false,
                    )}
                }
                <div class="draft-context-editor">
                    <ComposerTextarea
                        key={draft.body.clone()}
                        id={primary_textarea_id(key)}
                        lane={key.to_owned()}
                        drafts={composer.dispatcher()}
                        label={label.to_owned()}
                        body={draft.body.clone()}
                        {placeholder}
                        rows={rows}
                        primary_target={None::<String>}
                        quote_identity={None::<String>}
                        broadcast_help={(key == NEW_DRAFT_KEY && attached).then(|| entry::BROADCAST_HELP_ID.to_owned())}
                        onkeydown={Callback::from(submit_on_command_enter)}
                        onpaste={paste_images(key.to_owned(), None, composer.clone())}
                    />
                    if attached && key == NEW_DRAFT_KEY {
                        {render_image_indicators(key, &draft.attachments, None, composer, false)}
                    }
                </div>
            </div>
        </div>
    }
}

/// Command- or Control-Enter submits the form the composer sits in.
fn submit_on_command_enter(event: KeyboardEvent) {
    if event.key() != "Enter" || !(event.meta_key() || event.ctrl_key()) || event.shift_key() {
        return;
    }
    let form = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
        .and_then(|element| element.closest("form").ok().flatten())
        .and_then(|form| form.dyn_into::<web_sys::HtmlFormElement>().ok());
    if let Some(form) = form {
        event.prevent_default();
        let _ = form.request_submit();
    }
}

/// The value of the control an event fired on.
fn event_value(event: &Event) -> String {
    event
        .target()
        .and_then(|target| js_sys::Reflect::get(&target, &JsValue::from_str("value")).ok())
        .and_then(|value| value.as_string())
        .unwrap_or_default()
}

fn submitted_form(event: &SubmitEvent) -> Option<web_sys::HtmlFormElement> {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlFormElement>().ok())
}

/// One named control's current value.
fn field(form: &web_sys::HtmlFormElement, name: &str) -> String {
    form.query_selector(&format!("[name=\"{name}\"]"))
        .ok()
        .flatten()
        .and_then(|element| js_sys::Reflect::get(&element, &JsValue::from_str("value")).ok())
        .and_then(|value| value.as_string())
        .unwrap_or_default()
}

/// The creator's non-text choice; its one visible composer carries the
/// statement fields.
fn new_draft(form: &web_sys::HtmlFormElement) -> NewDraft {
    NewDraft {
        intent: field(form, "intent"),
    }
}

/// The guarded file transition for `row`: the advance out of draft, placed by
/// the validator from the saved topic, the router or the team's destination.
fn filing_request(row: &BoardTask, acceptance: Option<&DraftAcceptance>) -> DraftRequest {
    let task = row.statement.body.born.clone();
    let mut expected = vec![
        Witness::Task {
            task: task.clone(),
            head: row.statement.position,
        },
        Witness::Workflow {
            task: task.clone(),
            head: row.workflow.position,
            phase: row.workflow.body.phase,
        },
        Witness::Deferral {
            task,
            head: row.workflow.position,
            deferred: row.workflow.body.deferral.is_some(),
        },
    ];
    if let Some(acceptance) = acceptance {
        expected.extend_from_slice(&acceptance.expected);
    }
    DraftRequest::File {
        request: TaskFile {
            task: row.statement.body.handle.clone(),
            topic: None,
            claim: false,
            recover: false,
        },
        expected,
    }
}

/// A batch-ordered birth stamp after this page's high-water and absent from its
/// current tasks.
fn mint_stamp<'a>(taken: impl Iterator<Item = &'a TaskStamp> + Clone) -> Result<TaskStamp, String> {
    let now = (js_sys::Date::now() * 1_000.0) as i64;
    let page_high_water = taken.clone().map(TaskStamp::micros).max().unwrap_or(0);
    LAST_DRAFT_MICROS.with(|last| {
        let high_water = page_high_water.max(last.get());
        let start = now.max(high_water.saturating_add(1));
        let stamp = TaskStamp::allocate(start, 1, taken)
            .map_err(|error| error.to_string())?
            .pop()
            .expect("one requested task stamp is allocated");
        last.set(stamp.micros());
        Ok(stamp)
    })
}
