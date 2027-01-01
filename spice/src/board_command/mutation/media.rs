use std::collections::BTreeSet;

use super::*;
use crate::board_command::read_guard::guard_refusal;

use crate::task_artifact_command::cited_digests;

/// Replace a pending Draft's visible images without touching other artifacts.
pub(in crate::board_command) fn task_media(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    media: &wire::intent::TaskMedia,
    repository: Option<Host<'_>>,
) -> Outcome<CommandAnswer> {
    match replace(bus, command, media, repository) {
        Ok(reply) => Outcome::Reply(reply),
        Err(outcome) => outcome,
    }
}

fn replace(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    media: &wire::intent::TaskMedia,
    repository: Option<Host<'_>>,
) -> Result<Reply<CommandAnswer>, Outcome<CommandAnswer>> {
    let repository = repository.ok_or_else(no_repository)?;
    let desired = admitted_images(&media.media)?;
    let snapshot = validated_working_snapshot(
        bus,
        Some(repository.repository),
        command.actor().clone(),
        std::slice::from_ref(&media.task),
    )?;
    let entry = task_entry(&snapshot.entries, &media.task).ok_or_else(|| missing(&media.task))?;
    if !entry.is_draft() || !entry.workflow().status.is_pending() {
        return Err(refusal(
            "task::media-draft-only",
            Some(entry.handle().to_string()),
            "replace images on a pending Draft; attach individual artifacts with spice task artifact add",
        ));
    }
    let store = artifact_store(repository)?;
    let task = entry.born();
    let at = current_instant()?;
    let (cited, room) = image_citations(bus, task)?;
    let workflow = entry.workflow().clone();
    let mut write = image_write(command, task, at)?;
    snapshot.guard_ownership(&mut write);
    guard_media_context(&mut write, task, workflow, room);
    let images = desired
        .iter()
        .map(|(media, bytes)| artifact::ImageBytes {
            bytes,
            name: &media.name,
            media_type: &media.content_type,
            retention: artifact::Retention::Permanent,
        })
        .collect::<Vec<_>>();
    let (_, position) = publish_images(bus, task, write, |publication| {
        store.replace_images_publishing(
            artifact::ReplaceImagesRequest {
                task,
                expected_images: &media.expected_images,
                images: &images,
                cited: &cited,
                created_at: at,
            },
            publication,
        )
    })?;
    Ok(Reply {
        position: position.unwrap_or(ReplyPosition::Snapshot(snapshot.cursor)),
        body: CommandAnswer::Task(Box::new(wire::intent::TaskAnswer {
            diagnostic: None,
            duplicates: Vec::new(),
            duplicates_omitted: 0,
            ownership: Some(snapshot.ownership(entry)),
            placement: None,
            created: Default::default(),
            taste: None,
            completion_contract: None,
            task: entry.handle().clone(),
            status: "pending".to_owned(),
            completion: None,
            claim: None,
            closed: Vec::new(),
            next: None,
        })),
    })
}

fn admitted_images(
    media: &[wire::Media],
) -> Result<Vec<(&wire::Media, Vec<u8>)>, Outcome<CommandAnswer>> {
    let refused = |error: wire::media::MediaError| {
        refusal(
            "task::media-refused",
            Some(error.to_string()),
            "attach recognized images within the shared count and size bounds",
        )
    };
    wire::media::admit_media(media).map_err(refused)?;
    media
        .iter()
        .map(|item| Ok((item, item.decoded_bytes().map_err(refused)?)))
        .collect()
}

pub(super) fn no_repository() -> Outcome<CommandAnswer> {
    refusal(
        "task::media-repository-required",
        None,
        "attach artifacts through a resident serving one repository",
    )
}

pub(super) fn missing(task: &TaskHandle) -> Outcome<CommandAnswer> {
    refusal(
        "task::unknown",
        Some(task.to_string()),
        "read board and name one current task handle",
    )
}

pub(super) fn guard_media_context(
    write: &mut JournalWrite,
    task: &wire::TaskStamp,
    workflow: wire::WorkflowHead,
    room: Option<Seq>,
) {
    let task = task.clone();
    write.guard(JournalGuard::new(move |read| {
        if read
            .workflow_head(&task)?
            .is_none_or(|current| current.body() != &workflow)
            || read.room_publication_head(&task)? != room
        {
            return Err(GuardError::refused("task::media-context-moved"));
        }
        Ok(())
    }));
}

pub(super) fn image_citations(
    bus: &Bus,
    task: &wire::TaskStamp,
) -> Result<(BTreeSet<wire::Digest>, Option<Seq>), Outcome<CommandAnswer>> {
    let room = task.clone();
    let (rows, more, head) = bus
        .read(move |read| {
            let (rows, more) =
                crate::board_command::room::read_room_publications(read, &room, None)?;
            Ok((rows, more, read.room_publication_head(&room)?))
        })
        .map_err(|error| store_fault("room::publications-unreadable", error.to_string()))?;
    if more {
        return Err(refusal(
            "room::attention-budget",
            Some(task.to_string()),
            "cannot remove artifacts without reading their citations",
        ));
    }
    Ok((cited_digests(&rows), head))
}

pub(super) fn artifact_store(
    repository: Host<'_>,
) -> Result<artifact::Store, Outcome<CommandAnswer>> {
    let state = repository
        .admit_state()
        .map_err(|error| repository_state_failure(&error))?;
    Ok(
        artifact::Store::new(state.artifacts(), state.artifacts_lock())
            .with_journal(state.journal()),
    )
}

pub(super) fn image_write(
    command: &wire::AdmittedCommand,
    task: &wire::TaskStamp,
    at: Instant,
) -> Result<JournalWrite, Outcome<CommandAnswer>> {
    if !matches!(command.expected(), [Witness::Existence { task: named }] if named == task) {
        return Err(refusal(
            "task::media-witness-missing",
            Some(task.to_string()),
            "witness the task named by the artifact edit",
        ));
    }
    let mut write = JournalWrite::new(
        command.actor().clone(),
        task_origin(task)?,
        at,
        Producer::CommandDoor,
    );
    guard(&mut write, command.expected().to_vec());
    Ok(write)
}

pub(super) fn publish_images<T>(
    bus: &Bus,
    task: &wire::TaskStamp,
    mut write: JournalWrite,
    publish: impl FnOnce(artifact::ImagePublication<'_>) -> Result<T, artifact::Error>,
) -> Result<(T, Option<ReplyPosition>), Outcome<CommandAnswer>> {
    let token = wire::CanonicalUuid::new(uuid::Uuid::new_v4());
    write
        .fact(
            wire::rooms::TaskImagesChanged {
                task: task.clone(),
                publication: token,
            },
            FactCause::Root,
        )
        .map_err(|error| store_fault("artifact::publication-build", error.to_string()))?;
    let mut write = Some(write);
    let mut admission = Ok(None);
    let result = publish(artifact::ImagePublication {
        token,
        admit: &mut || {
            admission = match bus.commit(write.take().expect("artifact publication admits once")) {
                Ok(CommitOutcome::Committed(commit)) => {
                    Ok(Some(ReplyPosition::Committed(SeqRange {
                        first: seq(commit.first()),
                        last: seq(commit.last()),
                    })))
                }
                Ok(CommitOutcome::Refused(rejected)) => Err(guard_refusal(rejected)),
                Ok(CommitOutcome::Fault(error)) => {
                    Err(store_fault("artifact::publication-failed", error.detail()))
                }
                Err(error) => Err(store_fault(
                    "artifact::publication-failed",
                    error.to_string(),
                )),
            };
            admission
                .as_ref()
                .map(|_| ())
                .map_err(|_| artifact::Error::publication_refused())
        },
    });
    let position = admission?;
    let value = result.map_err(|error| match error.subject() {
        "draft image revision" => {
            refusal("task::media-moved", Some(task.to_string()), error.detail())
        }
        _ => artifact_operation_failure(error),
    })?;
    Ok((value, position))
}
