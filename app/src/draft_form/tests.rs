use super::*;
use crate::composer_drafts::{DraftStore, NEW_DRAFT_KEY, QuoteDestination};
use crate::work::tests::task;

fn seq(value: u64) -> wire::Seq {
    wire::Seq::new(value).expect("fixture sequence is positive")
}

fn draft(value: i64) -> BoardTask {
    let mut row = task(value, "/spice/app");
    row.presentation_title = format!("Draft {value}");
    row.workflow.body.phase = wire::Phase::Draft;
    row.statement.body.description = Some("Before".to_owned());
    row.statement.body.term = vec!["One".to_owned(), "Two".to_owned()];
    row
}

/// `row` as a later statement fact at `position` left it.
fn revised(row: &BoardTask, position: u64, revise: impl FnOnce(&mut BoardTask)) -> BoardTask {
    let mut next = row.clone();
    next.statement.position = seq(position);
    revise(&mut next);
    next
}

fn save(form: &DraftForm) -> (TaskEdit, Vec<Witness>) {
    let Ok(mut requests) = form.save(None) else {
        panic!("the form revises its Draft");
    };
    let Some(DraftRequest::Edit { request, expected }) = requests.pop() else {
        panic!("the form revises its Draft");
    };
    (request, expected)
}

fn witness(row: &BoardTask, position: u64) -> Vec<Witness> {
    vec![Witness::Task {
        task: row.statement.body.born.clone(),
        head: seq(position),
    }]
}

#[test]
fn an_opened_form_holds_the_admitted_content_and_saves_nothing_untouched() {
    let row = draft(1);
    let form = DraftForm::open(&row);
    let fields = form.fields();
    assert_eq!(
        [
            DraftField::Title,
            DraftField::Intent,
            DraftField::Description
        ]
        .map(|field| fields.get(field)),
        ["Draft 1", "", "Before"],
    );
    assert!(form.save(None).is_err());
}

#[test]
fn refreshes_that_carry_no_newer_revision_keep_every_typed_field() {
    let row = draft(1);
    let mut form = DraftForm::open(&row);
    form.edit(DraftField::Description, "Typed".to_owned());
    form.edit(DraftField::Title, "Typed title".to_owned());
    let typed = form.fields().clone();

    let mut behind = revised(&row, 1, |row| row.presentation_title = "Older".to_owned());
    behind.workflow.position = seq(1);
    for refresh in [&row, &behind] {
        form.refresh(refresh);
    }

    assert_eq!(form.fields(), &typed);
    let (request, expected) = save(&form);
    assert_eq!(request.title.as_deref(), Some("Typed title"));
    assert_eq!(request.description.as_deref(), Some("Typed"));
    assert_eq!(expected, witness(&row, 1));
}

#[test]
fn a_newer_revision_rebases_disjoint_edits_without_replacing_them() {
    let row = draft(1);
    let mut form = DraftForm::open(&row);
    form.edit(DraftField::Description, "Typed".to_owned());

    form.refresh(&revised(&row, 5, |row| {
        row.presentation_title = "Retitled elsewhere".to_owned();
    }));

    assert_eq!(form.fields().get(DraftField::Title), "Retitled elsewhere");
    assert_eq!(form.fields().get(DraftField::Description), "Typed");
    let (request, expected) = save(&form);
    assert_eq!(request.title, None);
    assert_eq!(request.description.as_deref(), Some("Typed"));
    // The Draft already holds acceptance; this surface never revises it or
    // the flow, so the plan phase keeps owning the contract.
    assert!(request.term.is_none());
    assert_eq!(request.flow, None);
    assert_eq!(expected, witness(&row, 5));
}

#[test]
fn a_conflict_blocks_saving_and_handoff_until_its_displayed_value_is_resolved() {
    let row = draft(1);
    let mut form = DraftForm::open(&row);
    form.edit(DraftField::Description, "My description".to_owned());
    form.edit(DraftField::Title, "My title".to_owned());
    let peer = revised(&row, 5, |row| {
        row.statement.body.description = Some("Peer description".to_owned());
        row.presentation_title = "Peer title".to_owned();
    });
    form.refresh(&peer);
    assert_eq!(
        form.conflicts().collect::<Vec<_>>(),
        vec![
            (DraftField::Title, "Peer title"),
            (DraftField::Description, "Peer description"),
        ]
    );
    assert_eq!(form.fields().get(DraftField::Description), "My description");
    assert_eq!(form.fields().get(DraftField::Title), "My title");
    assert!(form.save(None).is_err());
    let saved_context = prepare_context(composed("Peer description", &[])).unwrap();
    form.edit(DraftField::Title, "Peer title".to_owned());
    assert!(!form.matches_admitted(&saved_context, &[]));

    let latest = revised(&peer, 7, |row| {
        row.statement.body.description = Some("Newer description".to_owned());
    });
    form.refresh(&latest);
    assert!(!form.resolve(DraftField::Description, "Peer description", true));
    assert!(form.save(None).is_err());
    assert!(form.resolve(DraftField::Description, "Newer description", true));
    let (request, expected) = save(&form);
    assert_eq!(request.description.as_deref(), Some("My description"));
    assert_eq!(request.title, None);
    assert_eq!(expected, witness(&row, 7));

    let another = revised(&latest, 9, |row| {
        row.statement.body.description = Some("Different again".to_owned());
    });
    form.refresh(&another);
    assert!(form.save(None).is_err());
    assert!(form.resolve(DraftField::Description, "Different again", false));
    let saved_context = prepare_context(composed("Different again", &[])).unwrap();
    assert!(form.matches_admitted(&saved_context, &[]));
}

#[test]
fn a_landed_save_does_not_conflict_with_typing_after_submission() {
    let row = draft(1);
    let mut form = DraftForm::open(&row);
    form.edit(DraftField::Description, "Submitted".to_owned());
    let sent = form.fields().clone();
    form.edit(DraftField::Description, "Continuing to type".to_owned());
    form.refresh(&revised(&row, 5, |row| {
        row.statement.body.description = Some("Submitted".to_owned());
    }));
    form.saved(sent, row.statement.position);
    let (request, expected) = save(&form);
    assert_eq!(request.description.as_deref(), Some("Continuing to type"));
    assert_eq!(expected, witness(&row, 5));
}

#[test]
fn reopening_a_locally_edited_description_does_not_authorize_overwriting_a_peer() {
    let row = draft(1);
    let key = "draft";
    let mut store = DraftStore::default();
    store.hydrate(key.to_owned(), "Before".to_owned(), Vec::new());
    let peer = revised(&row, 5, |row| {
        row.statement.body.description = Some("Peer description".to_owned());
    });
    let mut form = DraftForm::open(&peer);
    form.restore_description("Before", store.drawn_body(key));
    assert_eq!(
        form.fields().get(DraftField::Description),
        "Peer description"
    );
    store.keep_detached(key.to_owned(), None, "Before", "Stored locally".to_owned());
    form.restore_description(&store.get(key).unwrap().body, store.drawn_body(key));
    assert_eq!(form.fields().get(DraftField::Description), "Stored locally");
    assert!(form.save(None).is_err());
    assert!(form.resolve(DraftField::Description, "Peer description", true));
    store.rebase_body(key.to_owned(), "Peer description".to_owned(), true);
    let mut reopened = DraftForm::open(&peer);
    reopened.restore_description(&store.get(key).unwrap().body, store.drawn_body(key));
    let (request, expected) = save(&reopened);
    assert_eq!(request.description.as_deref(), Some("Stored locally"));
    assert_eq!(expected, witness(&row, 5));
}

#[test]
fn only_a_landed_save_adopts_the_admitted_spelling_of_what_it_sent() {
    let row = draft(1);
    let admitted = revised(&row, 5, |row| {
        row.presentation_title = "Retitled".to_owned();
    });
    let typing = |form: &mut DraftForm| {
        form.edit(DraftField::Title, "  Retitled ".to_owned());
        let sent = form.fields().clone();
        form.edit(DraftField::Description, "Typed after Save".to_owned());
        sent
    };

    let mut landed = DraftForm::open(&row);
    let sent = typing(&mut landed);
    landed.saved(sent, row.statement.position);
    landed.refresh(&admitted);
    assert_eq!(landed.fields().get(DraftField::Title), "Retitled");
    assert_eq!(
        landed.fields().get(DraftField::Description),
        "Typed after Save"
    );

    let mut refused = DraftForm::open(&row);
    typing(&mut refused);
    refused.refresh(&admitted);
    assert_eq!(refused.fields().get(DraftField::Title), "  Retitled ");
    assert_eq!(
        refused.fields().get(DraftField::Description),
        "Typed after Save"
    );

    for form in [&landed, &refused] {
        let (request, expected) = save(form);
        assert_eq!(request.title, None);
        assert_eq!(request.description.as_deref(), Some("Typed after Save"));
        assert_eq!(expected, witness(&row, 5));
    }
}

#[test]
fn handoff_requires_admitted_fields_and_context() {
    let row = draft(1);
    let admitted = [image("saved.png")];
    let context = |text, media: &[Media]| prepare_context(composed(text, media)).unwrap();
    let saved = context("Before", &admitted);
    let mut form = DraftForm::open(&row);
    assert!(form.matches_admitted(&saved, &admitted));

    for (field, value) in [
        (DraftField::Title, "Revised title"),
        (DraftField::Pitch, "A different pitch."),
        (DraftField::Intent, "plan"),
    ] {
        let mut changed = form.clone();
        changed.edit(field, value.to_owned());
        assert!(!changed.matches_admitted(&saved, &admitted));
    }
    let edited = context("After editing", &admitted);
    assert!(!form.matches_admitted(&edited, &admitted));
    assert!(!form.matches_admitted(&context("Before", &[]), &admitted));

    form.edit(DraftField::Title, "Revised title".to_owned());
    form.saved(form.fields().clone(), row.statement.position);
    assert!(!form.matches_admitted(&edited, &admitted));
    let updated = revised(&row, 5, |row| {
        row.presentation_title = "Revised title".to_owned();
        row.statement.body.description = Some("After editing".to_owned());
    });
    form.refresh(&updated);
    assert!(form.matches_admitted(&edited, &admitted));
}

#[test]
fn another_task_reopens_the_form_on_its_own_latest_content() {
    let first = draft(1);
    let second = draft(2);
    let mut form = DraftForm::open(&first);
    form.edit(DraftField::Title, "Typed into the first".to_owned());

    form.refresh(&second);
    assert_eq!(form.fields(), DraftForm::open(&second).fields());

    let latest = revised(&first, 7, |row| {
        row.presentation_title = "First, revised".to_owned();
    });
    form.edit(DraftField::Description, "Typed into the second".to_owned());
    form.refresh(&latest);
    assert_eq!(form.fields().get(DraftField::Title), "First, revised");
    assert_eq!(form.fields().get(DraftField::Description), "Before");
    assert!(form.save(None).is_err());
}

fn image(name: &str) -> Media {
    Media::from_base64(name, "image/png", "iVBORw0KGgo=").expect("fixture media")
}

/// A Draft composer holding `body` and `media`, as the lane composer's state
/// holds them.
fn composed(body: &str, media: &[Media]) -> ComposerDraft {
    let mut store = DraftStore::default();
    store.hydrate(NEW_DRAFT_KEY.to_owned(), body.to_owned(), media.to_vec());
    store
        .get(NEW_DRAFT_KEY)
        .cloned()
        .expect("the composer holds the draft")
}

fn born() -> TaskStamp {
    TaskStamp::for_micros(1_700_000_000_000_000).expect("fixture stamp")
}

fn new_draft(intent: &str) -> NewDraft {
    NewDraft {
        intent: intent.to_owned(),
    }
}

#[test]
fn task_plan_and_design_drafts_share_lane_preparation_without_embedding_artifact_media() {
    let media = [image("one.png"), image("two.png")];
    let mut lane = DraftStore::default();
    lane.hydrate(
        "lane".to_owned(),
        "Title\n\nIt matters.\n\nContext\n\nin detail".to_owned(),
        media.to_vec(),
    );
    let lane_prepared = lane
        .prepare("lane")
        .expect("the lane media admits")
        .expect("the lane submission prepares");
    assert_eq!(lane_prepared.attachments, media);
    assert!(lane_prepared.message.contains("(attachment:"));
    let context = lane_prepared.snapshot;
    let mut created = Vec::new();
    for (kind, intent) in [
        ("", None),
        ("plan", Some(TaskIntent::Plan)),
        ("design", Some(TaskIntent::Design)),
    ] {
        let creation =
            creation(&new_draft(kind), context.clone(), born()).expect("the Draft is created");
        assert_eq!(creation.media, media);
        assert_eq!(creation.description, "Context\n\nin detail");
        let DraftRequest::Create {
            mut request,
            expected,
        } = creation.create
        else {
            panic!("a new Draft is created");
        };
        assert_eq!(expected, vec![Witness::Absence { task: born() }]);
        assert_eq!(request.title, "Title");
        assert_eq!(request.pitch, "It matters.");
        assert_eq!(request.intent, intent);
        assert_eq!(request.description.as_deref(), Some("Context\n\nin detail"));
        assert!(request.term.is_empty(), "{kind:?} authors no contract");
        assert_eq!(
            request.flow, None,
            "{kind:?} leaves the route to board policy"
        );
        assert!(
            !request
                .description
                .as_deref()
                .is_some_and(|description| description.contains("(attachment:"))
        );
        assert!(request.draft);
        request.intent = None;
        created.push(request);
    }
    assert!(created.windows(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn one_primary_text_decodes_title_pitch_and_description() {
    for (body, pitch, description) in [
        (
            "\n  Ship it  \n\n  Because it matters.  ",
            "Because it matters.",
            None,
        ),
        (
            "Ship it\n\nWhy now\n\n  Typed in details \n\nMore",
            "Why now",
            Some("Typed in details \n\nMore"),
        ),
    ] {
        let creation =
            creation(&new_draft(""), composed(body, &[]), born()).expect("the Draft is created");
        let DraftRequest::Create { request, .. } = creation.create else {
            panic!("a new Draft is created");
        };
        assert_eq!(request.title, "Ship it", "{body:?}");
        assert_eq!(request.pitch, pitch, "{body:?}");
        assert_eq!(request.description.as_deref(), description, "{body:?}");
        assert_eq!(request.topic, None, "{body:?}");
    }
    for body in ["", "Title", "Title\n\n"] {
        assert!(creation(&new_draft(""), composed(body, &[]), born()).is_err());
    }
}

#[test]
fn quotes_sent_to_the_creator_compose_into_the_draft_description_in_source_order() {
    let steering = |key: &str| wire::QuoteTarget::Steering {
        key: key.to_owned(),
        digest: wire::QuoteTarget::text_digest(key),
    };
    let (earlier, later, own) = (steering("earlier"), steering("later"), steering("own"));
    let mut store = DraftStore::default();
    for (destination, target, order) in [
        (QuoteDestination::NewDraft, later.clone(), 2),
        (QuoteDestination::Composer, own.clone(), 3),
        (QuoteDestination::NewDraft, earlier.clone(), 1),
    ] {
        let key = destination.key("lane").to_owned();
        store.add_quote(
            key,
            target,
            "card".to_owned(),
            order,
            0,
            "preview".to_owned(),
        );
    }
    let lane = store
        .get("lane")
        .expect("the lane composer holds its own quote");
    assert_eq!(
        lane.quotes
            .iter()
            .map(|quote| quote.identity.clone())
            .collect::<Vec<_>>(),
        [own.to_string()]
    );
    store.set_quote_body(
        NEW_DRAFT_KEY.to_owned(),
        &earlier.to_string(),
        "Why".to_owned(),
    );
    store.set_body(
        NEW_DRAFT_KEY.to_owned(),
        "Title\n\nIt matters.\n\nPrimary".to_owned(),
    );
    let context = store
        .get(NEW_DRAFT_KEY)
        .cloned()
        .expect("the creator holds the routed quotes");

    let creation = creation(&new_draft("design"), context, born()).expect("the Draft is created");

    let expected = format!(
        "{}\n\nWhy\n\n{}\n\nPrimary",
        earlier.markdown(),
        later.markdown()
    );
    assert_eq!(creation.description, expected);
    let DraftRequest::Create { request, .. } = creation.create else {
        panic!("a new Draft is created");
    };
    assert_eq!(request.title, "Title");
    assert_eq!(request.pitch, "It matters.");
    assert_eq!(request.intent, Some(TaskIntent::Design));
    assert!(request.term.is_empty());
    assert_eq!(request.description, Some(expected));
}

#[test]
fn a_context_media_admission_refuses_sends_no_creation() {
    let over_count = (0..=wire::media::MAX_MEDIA_ITEMS)
        .map(|index| image(&format!("{index}.png")))
        .collect::<Vec<_>>();
    let mut unrecognized = image("unrecognized.png");
    unrecognized.data_url = "data:image/png;base64,AAAAAAAAAAAA".to_owned();
    for media in [over_count, vec![unrecognized]] {
        let context = composed("Title\n\nIt matters.", &media);
        for kind in ["", "plan", "design"] {
            assert!(creation(&new_draft(kind), context.clone(), born()).is_err());
        }
    }
}

#[test]
fn a_reopened_draft_rehydrates_its_images_and_saves_only_a_changed_set() {
    let row = draft(1);
    let admitted = vec![image("one.png"), image("two.png")];
    let key = "spice-draft:1".to_owned();
    let mut store = DraftStore::default();
    store.hydrate(key.clone(), "Before".to_owned(), admitted.clone());
    let prepared = |store: &DraftStore| {
        prepare_context(
            store
                .get(&key)
                .expect("the composer holds the Draft")
                .clone(),
        )
        .expect("the admitted set prepares")
    };
    let context = prepared(&store);
    assert_eq!(context.attachments, admitted);
    assert_eq!(context.message, "Before");
    let snapshot = context.snapshot.clone();
    let form = DraftForm::open(&row);
    assert!(form.save(None).is_err());

    store.hydrate(key.clone(), String::new(), Vec::new());
    let rehydrated = prepared(&store);
    assert_eq!(rehydrated.message, context.message);
    assert_eq!(rehydrated.attachments, context.attachments);
    assert_eq!(rehydrated.snapshot, snapshot);

    let basis = vec!["A1".to_owned(), "A2".to_owned()];
    store.refresh_images(key.clone(), Some(&basis), &admitted, false);
    store.draft_mut(key.clone()).attachments.remove(0);
    let edit_basis = store.image_edit_basis(&key, Some(&basis)).unwrap().unwrap();
    let Ok(mut requests) = form.save(Some((edit_basis.to_vec(), prepared(&store).attachments)))
    else {
        panic!("a changed image set saves");
    };
    let (Some(DraftRequest::Media { request, expected }), true) =
        (requests.pop(), requests.is_empty())
    else {
        panic!("only the image set is saved");
    };
    assert_eq!(request.task, row.statement.body.handle);
    assert_eq!(request.expected_images, basis);
    assert_eq!(request.media, vec![admitted[1].clone()]);
    assert_eq!(
        expected,
        vec![Witness::Existence {
            task: row.statement.body.born.clone()
        }]
    );
}

#[test]
fn a_title_edit_rebases_clean_images_but_a_media_edit_requires_resolution() {
    let row = draft(1);
    let mut form = DraftForm::open(&row);
    let mut store = DraftStore::default();
    let key = "spice-draft:1";
    store.hydrate(key.to_owned(), "Before".to_owned(), Vec::new());
    store.refresh_images(key.to_owned(), Some(&[]), &[], false);
    store.draft_mut(key.to_owned()).body = "Local description".to_owned();
    form.edit(DraftField::Title, "My title".to_owned());
    let text_only_sent = store.get(key).unwrap().clone();
    let saved = vec![image("peer.png")];
    let first = vec!["A1".to_owned()];
    store.refresh_images(key.to_owned(), Some(&first), &saved, false);
    store.saved(key.to_owned(), text_only_sent, false);
    let after = prepare_context(store.get(key).unwrap().clone()).unwrap();
    assert_eq!(after.message, "Local description");
    assert_eq!(after.attachments, saved);
    assert_eq!(store.image_edit_basis(key, Some(&first)), Ok(None));
    let (edit, _) = save(&form);
    assert_eq!(edit.title.as_deref(), Some("My title"));

    store.draft_mut(key.to_owned()).attachments.clear();
    let second = vec!["A2".to_owned()];
    let newer = vec![image("newer.png")];
    store.refresh_images(key.to_owned(), Some(&second), &newer, false);
    assert!(store.get(key).unwrap().attachments.is_empty());
    assert!(store.image_edit_basis(key, Some(&second)).is_err());
    store.refresh_images(key.to_owned(), Some(&second), &newer, true);
    let after = prepare_context(store.get(key).unwrap().clone()).unwrap();
    assert_eq!(after.attachments, newer);
    assert_eq!(after.message, "Local description");
    assert_eq!(store.image_edit_basis(key, Some(&second)), Ok(None));

    store.draft_mut(key.to_owned()).attachments.clear();
    assert_eq!(
        store.image_edit_basis(key, Some(&second)),
        Ok(Some(second.as_slice()))
    );
    assert!(store.image_edit_basis(key, None).is_err());
}

#[test]
fn a_new_draft_keeps_unpublished_images_until_they_are_admitted() {
    let key = "spice-draft:1";
    let mut store = DraftStore::default();
    let media = vec![image("pending.png")];
    store.seed_draft(key.to_owned(), "New description".to_owned(), media.clone());
    store.refresh_images(key.to_owned(), Some(&[]), &[], false);
    let retry = prepare_context(store.get(key).unwrap().clone()).unwrap();
    assert_eq!(retry.message, "New description");
    assert_eq!(retry.attachments, media);
    assert_eq!(
        store.image_edit_basis(key, Some(&[])),
        Ok(Some([].as_slice()))
    );

    let landed = ["A1".to_owned()];
    store.refresh_images(key.to_owned(), Some(&landed), &media, false);
    assert_eq!(store.image_edit_basis(key, Some(&landed)), Ok(None));
}
