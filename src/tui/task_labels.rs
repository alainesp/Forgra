use super::*;

const TASK_TITLE_DISPLAY_WIDTH: usize = 60;
pub(in crate::tui) const SUGGEST_FEATURES_EMPTY_TASK_TITLE: &str = "Forgra Suggest Features";

pub(in crate::tui) fn task_display_name(run: &RecentTask) -> String {
    task_title_display(&task_full_title(run))
}

pub(in crate::tui) fn task_full_title(run: &RecentTask) -> String {
    if let TaskKind::SubtaskGroup { title } = &run.metadata.kind {
        return sanitize_plain_text(title);
    }
    let prompt = title_prompt_source(
        &run.metadata.workflow_id,
        run.metadata
            .input
            .as_ref()
            .map(|input| input.user_prompt.as_str()),
        None,
    );
    composed_task_display_name(
        prompt,
        plan_title_for_task(run).as_deref(),
        commit_subject_for_task(run).as_deref(),
    )
}

pub(in crate::tui) fn active_task_display_name(
    active: &ActiveTask,
    run: Option<&RecentTask>,
) -> String {
    task_title_display(&active_task_full_title(active, run))
}

pub(in crate::tui) fn active_task_full_title(
    active: &ActiveTask,
    run: Option<&RecentTask>,
) -> String {
    if let Some(run) = run {
        return task_full_title(run);
    }
    let prompt = title_prompt_source(
        &active.workflow_id,
        active.prompt.as_deref(),
        Some(active.workflow_id.as_str()),
    );
    prompt_display_name(prompt)
}

pub(in crate::tui) fn task_title_display(text: &str) -> String {
    truncate_display_width(&compact_display_name(text), TASK_TITLE_DISPLAY_WIDTH)
}

pub(in crate::tui) fn task_label_spans(
    labels: &[String],
    definitions: &[ConfiguredLabel<Color>],
    palette: ThemePalette,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(" "));
        }
        let display = sanitize_plain_text(&display_label(label));
        spans.push(Span::styled(
            display,
            task_label_style(label, definitions, palette),
        ));
    }
    spans
}

pub(in crate::tui) fn task_labels_line(
    labels: &[String],
    definitions: &[ConfiguredLabel<Color>],
    palette: ThemePalette,
) -> Line<'static> {
    if labels.is_empty() {
        return Line::from(Span::styled("labels: none", palette.muted_style()));
    }
    let mut spans = vec![Span::styled("labels: ", palette.muted_style())];
    spans.extend(task_label_spans(labels, definitions, palette));
    Line::from(spans)
}

fn task_label_style(
    label: &str,
    definitions: &[ConfiguredLabel<Color>],
    palette: ThemePalette,
) -> Style {
    configured_label_color(definitions, label).map_or_else(
        || palette.muted_style(),
        |color| Style::default().fg(*color).add_modifier(Modifier::BOLD),
    )
}

pub(in crate::tui) fn composed_task_display_name(
    prompt: &str,
    plan: Option<&str>,
    commit: Option<&str>,
) -> String {
    if let Some(title) = crate::task_titles::first_title_candidate([commit, plan]) {
        return compact_display_name(title);
    }
    prompt_display_name(prompt)
}

pub(in crate::tui) fn plan_title_from_markdown(markdown: &str) -> Option<String> {
    crate::task_titles::plan_title_from_markdown(markdown)
}

fn compact_display_name(text: &str) -> String {
    let sanitized = sanitize_plain_text(text);
    crate::task_titles::compact_title(&sanitized).unwrap_or_else(|| "untitled".to_owned())
}

fn prompt_display_name(prompt: &str) -> String {
    crate::task_titles::prompt_title_from_markdown(prompt).map_or_else(
        || compact_display_name(prompt),
        |title| compact_display_name(&title),
    )
}

fn title_prompt_source<'a>(
    workflow_id: &'a str,
    prompt: Option<&'a str>,
    blank_prompt_fallback: Option<&'a str>,
) -> &'a str {
    if workflow_id == SUGGEST_FEATURES_WORKFLOW_ID && prompt.map(str::trim).unwrap_or("").is_empty()
    {
        return SUGGEST_FEATURES_EMPTY_TASK_TITLE;
    }
    match prompt {
        Some(prompt) if prompt.trim().is_empty() => blank_prompt_fallback.unwrap_or(prompt),
        Some(prompt) => prompt,
        None => workflow_id,
    }
}

fn plan_title_for_task(run: &RecentTask) -> Option<String> {
    first_title_from_candidate_steps(run, plan_step_ids(run), |path| {
        let markdown = fs::read_to_string(path).ok()?;
        plan_title_from_markdown(&markdown)
    })
}

fn plan_step_ids(run: &RecentTask) -> Vec<String> {
    graph_then_legacy_step_ids(
        run,
        |step| step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan),
        legacy_plan_step_ids,
    )
}

fn commit_subject_for_task(run: &RecentTask) -> Option<String> {
    first_title_from_candidate_steps(run, commit_step_ids(run), |path| {
        read_json::<crate::workflows::types::CommitMessage>(path)
            .ok()
            .and_then(|message| {
                crate::task_titles::first_title_candidate([Some(message.subject.as_str())])
                    .map(str::to_owned)
            })
    })
}

fn commit_step_ids(run: &RecentTask) -> Vec<String> {
    graph_then_legacy_step_ids(
        run,
        |step| step.harness_role == Some(HarnessRole::Git),
        |run| {
            legacy_artifact_step_ids(run, ".json", |id| {
                let id = id.to_lowercase();
                id.contains("commit") || id == "git"
            })
        },
    )
}

fn first_title_from_candidate_steps(
    run: &RecentTask,
    step_ids: impl IntoIterator<Item = String>,
    mut extract_title: impl FnMut(&Utf8Path) -> Option<String>,
) -> Option<String> {
    step_ids.into_iter().find_map(|step_id| {
        let step = run.metadata.step(&step_id)?;
        let artifact = step.artifact.as_ref()?;
        let path = run.task_dir.join(artifact);
        extract_title(&path)
    })
}

fn graph_then_legacy_step_ids(
    run: &RecentTask,
    graph_matches: impl Fn(&crate::workflows::types::Step) -> bool,
    legacy_step_ids: impl FnOnce(&RecentTask) -> Vec<String>,
) -> Vec<String> {
    if let Some(graph) = &run.metadata.graph {
        let ids = graph
            .steps()
            .iter()
            .filter(|step| graph_matches(step))
            .map(|step| step.id.clone())
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            return ids;
        }
    }
    legacy_step_ids(run)
}

fn legacy_plan_step_ids(run: &RecentTask) -> Vec<String> {
    let ids = legacy_artifact_step_ids(run, ".md", |id| id.to_lowercase().contains("plan"));
    if ids.is_empty() {
        legacy_artifact_step_ids(run, ".md", |_| true)
    } else {
        ids
    }
}

fn legacy_artifact_step_ids(
    run: &RecentTask,
    artifact_extension: &str,
    mut include_step_id: impl FnMut(&str) -> bool,
) -> Vec<String> {
    run.metadata
        .steps
        .iter()
        .filter(|step| {
            step.artifact
                .as_deref()
                .is_some_and(|artifact| artifact.ends_with(artifact_extension))
        })
        .filter(|step| include_step_id(&step.id))
        .map(|step| step.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_task_display_name_uses_prompt_markdown_title() {
        assert_eq!(
            composed_task_display_name("# Fix **task** cards. Then update docs.", None, None),
            "Fix task cards"
        );
        assert_eq!(
            composed_task_display_name("- Queue `backlog` item? Then update docs.", None, None),
            "Queue backlog item"
        );
        assert_eq!(
            composed_task_display_name(
                "First rendered block\n\nSecond rendered block. Hidden.",
                None,
                None,
            ),
            "First rendered block"
        );
    }

    #[test]
    fn composed_task_display_name_keeps_plan_and_commit_precedence() {
        assert_eq!(
            composed_task_display_name(
                "# Prompt title. Then update docs.",
                Some("Checkpoint plan title"),
                None,
            ),
            "Checkpoint plan title"
        );
        assert_eq!(
            composed_task_display_name(
                "# Prompt title. Then update docs.",
                Some("Checkpoint plan title"),
                Some("Commit subject title"),
            ),
            "Commit subject title"
        );
    }

    #[test]
    fn active_task_display_name_without_metadata_uses_prompt_markdown_title() {
        let active = ActiveTask::queued(
            Uuid::new_v4(),
            Utf8PathBuf::from("."),
            "ask".to_owned(),
            Some("## Active **task** title! Then update docs.".to_owned()),
            None,
            HarnessTerminalSize::default(),
            false,
        );

        assert_eq!(active_task_display_name(&active, None), "Active task title");
    }
}
