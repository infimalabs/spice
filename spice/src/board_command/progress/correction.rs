use super::*;

/// Admit the one no-construction disposition available to a review-created
/// Plan correction: an existing child of the reviewed Plan was amended to
/// deliver the finding.
pub(super) fn admit_amended_plan_correction(
    snapshot: &ValidatedSnapshot,
    entry: &Entry,
    command: &wire::AdmittedCommand,
    disposition: &body::PlanDisposition,
) -> Option<Result<(), Outcome<CommandAnswer>>> {
    let parent = planning::amended_plan_correction_parent(
        entry.born(),
        entry.statement().intent,
        entry.statement().preparation.as_ref(),
    )?;
    Some((|| {
        if !planning::planning_deliverable(entry)
            || entry.workflow().phase.as_str() != "plan"
            || !planning::declares_plan(entry.statement().intent, &entry.workflow().flow)
        {
            return Err(refusal(
                "task::correction-disposition-refused",
                Some(entry.handle().to_string()),
                "record the correction cover only while completing the Plan correction's own \
                 plan phase",
            ));
        }
        let constructed = snapshot.answer.tasks.iter().find(|task| {
            task.workflow.body.status.is_pending()
                && task
                    .statement
                    .body
                    .preparation
                    .as_ref()
                    .is_some_and(|preparation| preparation.parent == *entry.born())
        });
        let linked = planning::plan_outputs(entry.born(), snapshot.answer.tasks.iter());
        if let Some(output) = constructed.or(linked.first().copied()) {
            return Err(refusal(
                "task::disposition-beside-output",
                Some(output.statement.body.handle.to_string()),
                "a Plan correction with live or linked constructed work completes through that \
                 work; settle, unlink, or delete it before recording the amended parent cover",
            ));
        }
        let body::PlanDisposition::Covered {
            cover: body::DispositionCover::Task(cover),
        } = disposition
        else {
            return Err(refusal(
                "task::correction-disposition-refused",
                Some(entry.handle().to_string()),
                "a Plan correction delivered by an amended child records `--disposition covered \
                 --cover HANDLE`",
            ));
        };
        let parent = planning::visible_task(snapshot, parent)?;
        planning::require_expected(command, &statement_witness(parent))?;
        planning::require_expected(command, &workflow_witness(parent))?;
        if parent.statement.body.intent != Some(wire::TaskIntent::Plan)
            || !parent.workflow.body.status.is_pending()
            || !parent.statement.body.dependencies.contains(entry.born())
        {
            return Err(refusal(
                "task::correction-context-invalid",
                Some(entry.handle().to_string()),
                "complete only a pending correction linked by its reviewed parent Plan",
            ));
        }
        let cover = planning::visible_task(snapshot, cover)?;
        planning::require_expected(command, &statement_witness(cover))?;
        planning::require_expected(command, &workflow_witness(cover))?;
        if cover
            .statement
            .body
            .preparation
            .as_ref()
            .is_none_or(|preparation| {
                preparation.parent != parent.statement.body.born
                    || preparation.construction != cover.statement.body.born
            })
        {
            return Err(refusal(
                "task::correction-cover-unrelated",
                Some(cover.statement.body.handle.to_string()),
                "cover the correction with an existing child constructed under its parent Plan",
            ));
        }
        let carries_acceptance =
            planning::plan_outputs(&parent.statement.body.born, snapshot.answer.tasks.iter())
                .iter()
                .any(|output| output.statement.body.born == cover.statement.body.born);
        if !carries_acceptance {
            return Err(refusal(
                "task::correction-cover-acceptance-missing",
                Some(cover.statement.body.handle.to_string()),
                "cover the correction with a pending or accepted child carrying substantive \
                 acceptance",
            ));
        }
        if cover.statement.body.topic_origin >= entry.statement().topic_origin
            || cover.statement.body.revision <= entry.statement().topic_origin
        {
            return Err(refusal(
                "task::correction-cover-stale",
                Some(cover.statement.body.handle.to_string()),
                "cover the correction with a parent child that existed before the correction and \
                 was amended after it opened",
            ));
        }
        Ok(())
    })())
}
