use base64::Engine as _;
use wire::intent::{ArtifactEdit, ArtifactEditAnswer, TaskArtifactEdit};

use super::{media, *};

pub(in crate::board_command) fn task_artifact_edit(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    edit: &TaskArtifactEdit,
    repository: Option<Host<'_>>,
) -> Outcome<CommandAnswer> {
    match apply(bus, command, edit, repository) {
        Ok(reply) => Outcome::Reply(reply),
        Err(outcome) => outcome,
    }
}

fn apply(
    bus: &Bus,
    command: &wire::AdmittedCommand,
    edit: &TaskArtifactEdit,
    repository: Option<Host<'_>>,
) -> Result<Reply<CommandAnswer>, Outcome<CommandAnswer>> {
    let repository = repository.ok_or_else(media::no_repository)?;
    let task = edit.task.born().map_err(|_| media::missing(&edit.task))?;
    let heads_task = task.clone();
    let (cursor, statement, workflow) = bus
        .read(move |read| {
            Ok((
                read.cursor()?,
                read.task_head(&heads_task)?,
                read.workflow_head(&heads_task)?,
            ))
        })
        .map_err(|error| store_fault("artifact::task-unreadable", error.to_string()))?;
    let (Some(cursor), Some(statement), Some(workflow)) = (cursor, statement, workflow) else {
        return Err(media::missing(&edit.task));
    };
    let workflow = workflow.body();
    let handle = statement.body().handle(workflow.phase);
    let store = media::artifact_store(repository)?;
    let at = current_instant()?;
    let mut write = media::image_write(command, &task, at)?;
    let ((artifact, budget), position) = match &edit.change {
        ArtifactEdit::Add {
            name,
            media_type,
            prunable,
            base64,
        } => {
            let bytes = decode_payload(base64)?;
            media::publish_images(bus, &task, write, |publication| {
                store.add_bytes_publishing(
                    artifact::AddBytesRequest {
                        task: &task,
                        bytes: &bytes,
                        name,
                        media_type: media_type.as_deref(),
                        retention: if *prunable {
                            artifact::Retention::Prunable
                        } else {
                            artifact::Retention::Permanent
                        },
                        created_at: at,
                    },
                    publication,
                )
            })?
        }
        ArtifactEdit::Remove { id } => {
            if !workflow.status.is_pending() {
                return Err(refusal(
                    "artifact::task-settled",
                    Some(handle.to_string()),
                    "settled evidence stays; prune removes expired prunable artifacts",
                ));
            }
            let (cited, room) = media::image_citations(bus, &task)?;
            media::guard_media_context(&mut write, &task, workflow.clone(), room);
            media::publish_images(bus, &task, write, |publication| {
                store.remove_publishing(&task, id, &cited, publication)
            })?
        }
    };
    Ok(Reply {
        position: position.unwrap_or(ReplyPosition::Snapshot(cursor)),
        body: CommandAnswer::ArtifactEdit(Box::new(ArtifactEditAnswer {
            task: handle,
            id: artifact.id,
            name: artifact.name,
            digest: artifact.digest,
            media_type: artifact.media_type.to_string(),
            bytes: artifact.bytes,
            created_at: artifact.created_at,
            source: artifact.source,
            prunable: artifact.retention == artifact::Retention::Prunable,
            count: budget.count,
        })),
    })
}

fn decode_payload(base64: &str) -> Result<Vec<u8>, Outcome<CommandAnswer>> {
    let refuse = || {
        refusal(
            "artifact::payload-invalid",
            None,
            "supply a base64 artifact within the artifact size limit",
        )
    };
    if base64.len() > artifact::MAX_ARTIFACT_BYTES.div_ceil(3) * 4 {
        return Err(refuse());
    }
    base64::engine::general_purpose::STANDARD
        .decode(base64)
        .map_err(|_| refuse())
}
