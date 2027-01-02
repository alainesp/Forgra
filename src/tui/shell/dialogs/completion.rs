use super::*;
use crate::artifacts::{StepExecutionRecord, validate_json};
use crate::path_containment::ContainmentRoots;
use crate::workflows::types::{CommitMessage, validate_commit_message_contract};

fn shows_step_preview_history(step_id: &str) -> bool {
    matches!(
        crate::artifacts::configuration_id(step_id),
        "implement" | "review" | "refactor"
    )
}

pub(super) fn commit_message_body_text(message: &CommitMessage) -> Text<'static> {
    let mut text = Text::from(Line::from(Span::styled(
        message.subject.clone(),
        Modifier::BOLD,
    )));
    if let Some(body) = &message.body {
        text.push_line(Line::default());
        text.extend(Text::from(body.clone()));
    }
    text
}

pub(super) fn result_title(step_id: &str) -> String {
    if let Some(n) = step_id.strip_prefix("rework-") {
        return format!("Rework #{n} · cumulative");
    }
    match step_id {
        "ask" => "Ask",
        "plan" => "Plan",
        "replan" => "Replan",
        "implement" => "Implement",
        "refactor" => "Refactor",
        "review" => "Review",
        "git" => GIT_COMMIT_MESSAGE_TITLE,
        _ => step_display_name(step_id),
    }
    .to_owned()
}

pub(super) fn implementation_presentation_for_execution(
    metadata: &crate::artifacts::TaskMetadata,
    step_id: &str,
    execution: Option<&StepExecutionRecord>,
) -> ImplementationPresentation {
    let configured_step = metadata
        .graph
        .as_ref()
        .and_then(|graph| graph.step(crate::artifacts::configuration_id(step_id)));
    let refactor = step_id == "refactor"
        || configured_step.is_some_and(|step| step.harness_role == Some(HarnessRole::Refactor))
        || execution.is_some_and(|execution| {
            execution.step_id == "refactor" || execution.role == Some(HarnessRole::Refactor)
        });
    if !refactor {
        return ImplementationPresentation::Cumulative;
    }
    let Some(execution) = execution else {
        return ImplementationPresentation::Refactor(ImplementationBaseline::Unknown);
    };
    let baseline = metadata
        .step_executions
        .iter()
        .filter(|candidate| {
            candidate.sequence < execution.sequence
                && (candidate.step_id == "implement"
                    || crate::artifacts::rework_number(&candidate.step_id).is_some())
        })
        .max_by_key(|candidate| candidate.sequence)
        .map_or(
            ImplementationBaseline::Unknown,
            |candidate| match crate::artifacts::rework_number(&candidate.step_id) {
                Some(number) => ImplementationBaseline::Rework(number),
                None => ImplementationBaseline::Implement,
            },
        );
    ImplementationPresentation::Refactor(baseline)
}

pub(super) fn is_tests_result(
    step: Option<&Step>,
    step_id: &str,
    output_schema_title: Option<&str>,
) -> bool {
    match step {
        Some(step) => {
            matches!(step.tool_spec(), Some(ToolSpec::RunTests { .. }))
                || step.output_type_title() == Some("RunTestsResult")
        }
        None => output_schema_title == Some("RunTestsResult") || step_id == "tests",
    }
}

impl TestsDialogResult {
    pub(super) fn text(&self, palette: ThemePalette) -> Text<'static> {
        match self {
            Self::Available(result) => tests_result_body_text(result, palette),
            Self::Unavailable(message) => Text::from(message.clone()),
        }
    }
}

pub(super) fn tests_checkpoint_text(
    question: &str,
    result: &TestsDialogResult,
    palette: ThemePalette,
) -> Text<'static> {
    let mut text = result.text(palette);
    if let Some(notice) = crate::task_tests::tests_checkpoint_notice(question) {
        text.push_line(Line::default());
        text.push_line(Line::from(Span::styled(
            notice.to_owned(),
            palette.muted_style(),
        )));
    }
    text
}

fn tests_result_body_text(result: &RunTestsResult, palette: ThemePalette) -> Text<'static> {
    let outcome = |passed| {
        if passed {
            Span::styled("Passed", palette.success)
        } else {
            Span::styled("Failed", palette.error)
        }
    };
    let mut text = Text::from(Line::from(outcome(result.passed)));
    text.extend(Text::from(result.summary.clone()));
    for command in &result.commands {
        let status = command.status_code.map_or_else(
            || " (no exit code)".to_owned(),
            |code| format!(" (exit {code})"),
        );
        text.push_line(Line::from(vec![
            outcome(command.success),
            Span::raw(status),
            Span::raw(format!("  {}", run_test_command_display(&command.command))),
        ]));
    }
    text
}

fn validate_result_value(value: &serde_json::Value, step: Option<&Step>) -> Result<()> {
    if let Some(step) = step
        && !step.output_schema.is_null()
    {
        validate_json(value, &step.output_schema)
            .map_err(|_| anyhow!("The result does not match the saved step schema."))?;
    }
    Ok(())
}

fn parse_tests_value(value: serde_json::Value, step: Option<&Step>) -> Result<RunTestsResult> {
    validate_result_value(&value, step)?;
    Ok(serde_json::from_value(value)?)
}

pub(super) fn load_tests_result(
    run: &RecentTask,
    execution: Option<&StepExecutionRecord>,
) -> Result<RunTestsResult> {
    let execution = execution.context("No execution was recorded for this step.")?;
    let id = execution.step_id.as_str();
    let step = run
        .metadata
        .graph
        .as_ref()
        .and_then(|graph| graph.step(crate::artifacts::configuration_id(id)));
    let relative = Utf8Path::new(&execution.execution_dir).join("output.json");
    let roots = ContainmentRoots::from_existing_dirs([(run.task_dir.as_path(), "task directory")])?;
    let path = roots.resolve_existing_relative_file(&run.task_dir, &relative, "result artifact")?;
    let text = fs::read_to_string(path)
        .with_context(|| format!("Could not read result artifact '{relative}'"))?;
    if text.trim().is_empty() {
        bail!("Result artifact '{relative}' is empty.");
    }
    let result = (|| -> Result<RunTestsResult> {
        let value = serde_json::from_str(&text)?;
        parse_tests_value(value, step)
    })();
    result.with_context(|| format!("Invalid result artifact '{relative}'"))
}

impl CompletionResultDialog {
    #[allow(dead_code)]
    pub(in crate::tui) fn for_step(
        run: &RecentTask,
        step_id: &str,
        execution: Option<&StepExecutionRecord>,
        origin: Option<TaskCardDialogOwner>,
    ) -> Self {
        Self::for_step_with_usage(
            run,
            step_id,
            execution,
            origin,
            &std::collections::BTreeMap::new(),
        )
    }

    pub(in crate::tui) fn for_step_with_usage(
        run: &RecentTask,
        step_id: &str,
        execution: Option<&StepExecutionRecord>,
        origin: Option<TaskCardDialogOwner>,
        usage: &std::collections::BTreeMap<u32, crate::tui::task_cost::AttemptUsage>,
    ) -> Self {
        let title = result_title(step_id);
        let execution = execution.filter(|record| record.step_id == step_id);
        let result = execution
            .context("No execution was recorded for this step.")
            .and_then(|execution| CompletionResult::load(run, execution))
            .unwrap_or_else(|error| {
                let message = format!("Result unavailable. {error:#}");
                let step = run.metadata.graph.as_ref().and_then(|g| g.step(step_id));
                if is_tests_result(step, step_id, None) {
                    CompletionResult::Tests(TestsDialogResult::Unavailable(message))
                } else {
                    CompletionResult::Unavailable(message)
                }
            });
        let show_history = origin.is_some() && shows_step_preview_history(step_id);
        let ui_preview_summary = execution
            .and_then(|record| record.ui_preview.as_ref())
            .map(|preview_ref| GitStepUiPreviewSummary::from_ref(&run.task_dir, preview_ref));
        Self {
            fix_approval: None,
            fix_origin: None,
            history: if show_history {
                model_execution::StepHistory::capture_with_usage(&run.metadata, step_id, usage)
                    .map(std::sync::Arc::new)
            } else {
                None
            },
            task_id: run.metadata.id,
            step_id: step_id.to_owned(),
            execution: execution.map(|e| e.sequence),
            origin,
            preview_available: run
                .metadata
                .steps
                .iter()
                .any(|step| step.worktree.is_some() || step.patch.is_some())
                || run.metadata.git_commit.is_some()
                || !run.metadata.previous_deliveries.is_empty(),
            ui_preview_summary,
            title,
            difficulty: None,
            result,
            plan_reading: PlanReading::default(),
            body_scroll: 0,
        }
    }

    pub(super) fn same_result(&self, other: &Self) -> bool {
        self.task_id == other.task_id
            && self.step_id == other.step_id
            && self.execution == other.execution
    }
}

impl CompletionResult {
    fn load(run: &RecentTask, execution: &StepExecutionRecord) -> Result<Self> {
        // A step's current artifact pointer can belong to a different Review cycle.
        let id = execution.step_id.as_str();
        let step = run
            .metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(crate::artifacts::configuration_id(id)));
        let markdown_name = match id {
            "plan" => "plan.md",
            "replan" => "replan.md",
            _ => "output.md",
        };
        let markdown = step.map_or_else(
            || {
                matches!(id, "ask" | "plan")
                    || run
                        .task_dir
                        .join(Utf8Path::new(&execution.execution_dir))
                        .join(markdown_name)
                        .is_file()
            },
            |step| step.artifact_format == StepArtifactFormat::Markdown,
        );
        if !markdown && is_tests_result(step, id, None) {
            let result = load_tests_result(run, Some(execution))?;
            return Ok(Self::Tests(TestsDialogResult::Available(result)));
        }
        let dir = Utf8Path::new(&execution.execution_dir);
        let relative = dir.join(if markdown {
            markdown_name
        } else {
            "output.json"
        });
        let roots =
            ContainmentRoots::from_existing_dirs([(run.task_dir.as_path(), "task directory")])?;
        let path =
            roots.resolve_existing_relative_file(&run.task_dir, &relative, "result artifact")?;
        let text = fs::read_to_string(path)
            .with_context(|| format!("Could not read result artifact '{relative}'"))?;
        if text.trim().is_empty() {
            bail!("Result artifact '{relative}' is empty.");
        }
        if markdown && matches!(id, "plan" | "replan") {
            if id == "replan" {
                let plan_execution = run.metadata.latest_step_execution("plan");
                let original = plan_execution.and_then(|plan| {
                    let plan_relative = Utf8Path::new(&plan.execution_dir).join("plan.md");
                    let plan_path = roots
                        .resolve_existing_relative_file(
                            &run.task_dir,
                            &plan_relative,
                            "plan artifact",
                        )
                        .ok()?;
                    fs::read_to_string(plan_path).ok()
                });
                return Ok(Self::Plan(PlanDocument::for_replan(
                    text,
                    plan_execution,
                    original,
                )));
            }
            return Ok(Self::Plan(PlanDocument::new(text, Some(execution))));
        }
        if markdown {
            return Ok(Self::Markdown(text));
        }
        Self::parse_json(
            &text,
            step,
            id,
            crate::task_options::review_minimum(&run.metadata),
            implementation_presentation_for_execution(&run.metadata, id, Some(execution)),
        )
        .with_context(|| format!("Invalid result artifact '{relative}'"))
    }

    fn parse_json(
        text: &str,
        step: Option<&Step>,
        id: &str,
        minimum: crate::workflows::types::ReviewMinimum,
        presentation: ImplementationPresentation,
    ) -> Result<Self> {
        let value = serde_json::from_str(text)?;
        if is_tests_result(step, id, None) {
            let result = parse_tests_value(value, step)?;
            return Ok(Self::Tests(TestsDialogResult::Available(result)));
        }
        validate_result_value(&value, step)?;
        let title = match step {
            Some(step) => step.output_type_title(),
            None => match id {
                "implement" | "refactor" => Some("ImplementationResult"),
                "tests" => Some("RunTestsResult"),
                "review" => Some("ReviewResultV3"),
                "git" => Some("CommitMessage"),
                _ => None,
            },
        };
        Ok(match title {
            Some("ImplementationResult") => {
                let result: ImplementationResult = serde_json::from_value(value)?;
                if result.summary.trim().is_empty() || result.validation_summary.trim().is_empty() {
                    bail!("Implementation and validation summaries must be non-empty.");
                }
                Self::Implementation(result, presentation)
            }
            Some("RunTestsResult") => Self::Tests(TestsDialogResult::Available(parse_tests_value(
                value, step,
            )?)),
            Some("ReviewResultV3") => Self::Review(
                match step {
                    Some(step) => parse_review_artifact(step, value)?,
                    None => serde_json::from_value(value)?,
                },
                minimum,
            ),
            Some("CommitMessage") => {
                let message = serde_json::from_value(value)?;
                validate_commit_message_contract(&message).map_err(anyhow::Error::msg)?;
                Self::Git(message)
            }
            _ => Self::Json(serde_json::to_string_pretty(&value)?),
        })
    }

    pub(super) fn body(
        &self,
        width: u16,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) -> SelectableDialogBody {
        let text = match self {
            Self::Plan(plan) => return plan.body(width, palette, icon_mode),
            Self::Difficulty(reason, forecast) => {
                return difficulty_body(true, reason, forecast, width, palette, icon_mode);
            }
            Self::Markdown(markdown) => {
                return completion_markdown_body(markdown, width, palette, icon_mode);
            }
            Self::Implementation(result, presentation) => {
                return implementation_checkpoint_body(
                    result,
                    *presentation,
                    width,
                    palette,
                    icon_mode,
                );
            }
            Self::Tests(result) => result.text(palette),
            Self::Review(review, _) => {
                let rows = review.checklist();
                if rows.is_empty() {
                    Text::from(Line::from(Span::styled(
                        "No findings.",
                        palette.muted_style(),
                    )))
                } else {
                    let mut documents = vec![];
                    let mut text = Text::default();
                    for (index, row) in rows.into_iter().enumerate() {
                        if index > 0 {
                            text.push_line(Line::default());
                        }
                        if crate::tui::image_history::has_image(row.issue) {
                            let prefix = Line::styled(
                                format!("[{}] ", row.impact.label()),
                                review_severity_color(row.impact, palette),
                            );
                            let mut doc = prefixed_assistant_preview(
                                row.issue.trim(),
                                prefix,
                                width,
                                palette,
                            );
                            let line = text.lines.len();
                            text.lines.append(&mut doc.text.lines);
                            documents.push((line, doc));
                            continue;
                        }
                        let mut issue = row.issue.trim().lines();
                        text.push_line(Line::from(vec![
                            Span::styled(
                                format!("[{}]", row.impact.label()),
                                review_severity_color(row.impact, palette),
                            ),
                            Span::raw(format!(" {}", issue.next().unwrap_or_default())),
                        ]));
                        text.extend(issue.map(|line| Line::from(line.to_owned())));
                    }
                    let mut body = SelectableDialogBody::from_exact_text(text, usize::from(width));
                    for (line, doc) in documents {
                        body.attach_markdown(line, doc);
                    }
                    return body;
                }
            }
            Self::Git(message) => commit_message_body_text(message),
            Self::Json(text)
                if text
                    .lines()
                    .any(|line| crate::tui::image_history::json_image_field(line).is_some()) =>
            {
                let mut body = CheckpointBuilder::empty(width, palette, icon_mode);
                for line in text.lines() {
                    if let Some((label, field)) = crate::tui::image_history::json_image_field(line)
                    {
                        body.push(Line::raw(format!("{label}:")));
                        body.field(&field, "");
                    } else {
                        body.push(Line::raw(line.to_owned()));
                    }
                }
                return body.finish_exact();
            }
            Self::Json(text) | Self::Unavailable(text) => Text::from(text.clone()),
        };
        SelectableDialogBody::from_exact_text(text, usize::from(width))
    }
}
