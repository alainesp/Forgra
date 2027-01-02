use super::*;

const TASK_TITLE_DISPLAY_WIDTH: usize = 60;
pub(in crate::tui) const SUGGEST_FEATURES_EMPTY_TASK_TITLE: &str = "Forgra Suggest Features";

pub(in crate::tui) fn task_display_name(run: &RecentTask) -> String {
    task_title_display(&task_full_title(run))
}

pub(in crate::tui) fn task_full_title(run: &RecentTask) -> String {
    task_title_with_artifact(run, artifact_title(run).as_deref())
}

pub(super) fn artifact_title(run: &RecentTask) -> Option<String> {
    commit_subject_for_task(run).or_else(|| plan_title_for_task(run))
}

impl TuiApp {
    pub(super) fn projected_task_display_name(&self, run: &RecentTask) -> String {
        task_title_display(&self.projected_task_full_title(run))
    }

    pub(super) fn projected_task_full_title(&self, run: &RecentTask) -> String {
        let title = self
            .dashboard_task_projections
            .get(&run.metadata.id)
            .and_then(|projection| projection.artifact_title.as_deref());
        task_title_with_artifact(run, title)
    }
}

fn task_title_with_artifact(run: &RecentTask, title: Option<&str>) -> String {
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
    composed_task_display_name(prompt, title, None)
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct TaskLabelChip {
    pub(in crate::tui) label: String,
    pub(in crate::tui) text: String,
    pub(in crate::tui) style: Style,
    pub(in crate::tui) padded: bool,
}

pub(in crate::tui) fn task_label_chips(
    labels: &[String],
    definitions: &[ConfiguredLabel<Color>],
    label_colors: &std::collections::BTreeMap<String, String>,
    palette: ThemePalette,
) -> Vec<TaskLabelChip> {
    let mut chips = Vec::new();
    for label in labels {
        let normalized = task_label_text(label);
        let display = sanitize_plain_text(&normalized);
        if display.is_empty() {
            continue;
        }
        let (style, padded) =
            task_label_presentation(&normalized, definitions, label_colors, palette);
        let text = if padded {
            format!(" {display} ")
        } else {
            display.clone()
        };
        chips.push(TaskLabelChip {
            label: display,
            text,
            style,
            padded,
        });
    }
    chips
}

pub(in crate::tui) fn task_label_spans(
    labels: &[String],
    definitions: &[ConfiguredLabel<Color>],
    label_colors: &std::collections::BTreeMap<String, String>,
    palette: ThemePalette,
) -> Vec<Span<'static>> {
    let chips = task_label_chips(labels, definitions, label_colors, palette);
    let mut spans = Vec::with_capacity(chips.len().saturating_mul(2).saturating_sub(1));
    for chip in chips {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(chip.text, chip.style));
    }
    spans
}

fn relative_luminance_channel(channel: u8) -> f64 {
    let srgb = f64::from(channel) / 255.0;
    if srgb <= 0.03928 {
        srgb / 12.92
    } else {
        ((srgb + 0.055) / 1.055).powf(2.4)
    }
}

pub(in crate::tui) fn contrasting_rgb_foreground(r: u8, g: u8, b: u8) -> Color {
    let luminance = 0.2126 * relative_luminance_channel(r)
        + 0.7152 * relative_luminance_channel(g)
        + 0.0722 * relative_luminance_channel(b);
    if luminance > 0.179_128_78 {
        Color::Rgb(0, 0, 0)
    } else {
        Color::Rgb(255, 255, 255)
    }
}

fn task_label_text(label: &str) -> String {
    normalize_label(label).unwrap_or_else(|_| {
        let trimmed = label.trim();
        trimmed.strip_prefix('#').unwrap_or(trimmed).to_owned()
    })
}

fn task_label_presentation(
    label: &str,
    definitions: &[ConfiguredLabel<Color>],
    label_colors: &std::collections::BTreeMap<String, String>,
    palette: ThemePalette,
) -> (Style, bool) {
    if let Some(&color) = configured_label_color(definitions, label) {
        return match color {
            Color::Reset => (
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
                false,
            ),
            Color::Rgb(r, g, b) => (
                Style::default()
                    .fg(contrasting_rgb_foreground(r, g, b))
                    .bg(Color::Rgb(r, g, b))
                    .add_modifier(Modifier::BOLD),
                true,
            ),
            color => (
                Style::default()
                    .fg(palette.text)
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
                true,
            ),
        };
    }
    if let Some((r, g, b)) = crate::connectors::lookup_label_color_rgb(label_colors, label) {
        return (
            Style::default()
                .fg(contrasting_rgb_foreground(r, g, b))
                .bg(Color::Rgb(r, g, b))
                .add_modifier(Modifier::BOLD),
            true,
        );
    }
    (palette.muted_style(), false)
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
    graph_step_ids(run, |step| {
        step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan)
    })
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
    graph_step_ids(run, |step| step.harness_role == Some(HarnessRole::Git))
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

fn graph_step_ids(
    run: &RecentTask,
    graph_matches: impl Fn(&crate::workflows::types::Step) -> bool,
) -> Vec<String> {
    run.metadata
        .graph
        .iter()
        .flat_map(|graph| {
            graph
                .steps()
                .iter()
                .filter(|step| graph_matches(step))
                .map(|step| step.id.clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
