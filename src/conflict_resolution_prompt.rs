use std::collections::BTreeSet;
use std::fmt::Write as _;

use anyhow::Result;
use camino::Utf8Path;
use serde_json::Value;

use crate::artifacts::{ArtifactStore, TaskMetadata};
use crate::git::{GitCommandOutput, run_git_raw_at};
use crate::prompt_catalog::PromptValues;
#[cfg(test)]
use crate::prompt_catalog::{CONFLICT_RESOLUTION_PROMPT_TEMPLATE, render_template};
use crate::workflows::types::{HarnessRole, Step, StepArtifactFormat, StepMode, WorkflowGraph};

const PLAN_CONTEXT_LIMIT: usize = 6_000;
const IMPLEMENTATION_CONTEXT_LIMIT: usize = 4_000;
const PATCH_CONTEXT_LIMIT: usize = 8_000;
const GIT_OUTPUT_LIMIT: usize = 6_000;
const CONFLICT_DIFF_LIMIT: usize = 16_000;
#[derive(Debug, Clone)]
pub(crate) struct ConflictTaskContext {
    pub(crate) task_id: String,
    pub(crate) workflow_id: String,
    pub(crate) original_user_request: String,
    pub(crate) approved_plan_excerpt: Option<String>,
    pub(crate) implementation_context_body: Option<String>,
    pub(crate) patch_touched_paths: BTreeSet<String>,
    pub(crate) task_patch_excerpt: Option<String>,
}

pub(crate) struct ConflictResolutionPromptInput<'a> {
    pub(crate) title: &'a str,
    pub(crate) scope: &'a str,
    pub(crate) source_context: Option<&'a str>,
    pub(crate) task_context: Option<&'a ConflictTaskContext>,
    pub(crate) target_head: &'a str,
    pub(crate) conflicted_paths: &'a [String],
    pub(crate) git_output: &'a str,
}

pub(crate) fn task_conflict_context(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: Option<&WorkflowGraph>,
    patch_touched_paths: &BTreeSet<String>,
    task_patch: Option<&str>,
) -> ConflictTaskContext {
    let approved_plan_excerpt = graph
        .and_then(plan_context_step)
        .and_then(|step| render_step_artifact(store, step).ok())
        .map(|text| truncate_for_prompt(&text, PLAN_CONTEXT_LIMIT, "plan truncated"));

    let implementation_context_body = graph
        .and_then(implementation_context_step)
        .and_then(|step| render_implementation_context(store, step));

    ConflictTaskContext {
        task_id: metadata.id.to_string(),
        workflow_id: metadata.workflow_id.clone(),
        original_user_request: metadata
            .input
            .as_ref()
            .map(|input| input.user_prompt.clone())
            .unwrap_or_else(|| metadata.prompt.clone()),
        approved_plan_excerpt,
        implementation_context_body,
        patch_touched_paths: patch_touched_paths.clone(),
        task_patch_excerpt: task_patch
            .filter(|patch| !patch.trim().is_empty())
            .map(|patch| truncate_for_prompt(patch, PATCH_CONTEXT_LIMIT, "patch truncated")),
    }
}

#[cfg(test)]
pub(crate) fn build_conflict_resolution_prompt(
    cwd: &Utf8Path,
    input: ConflictResolutionPromptInput<'_>,
) -> Result<String> {
    let values = conflict_resolution_prompt_values(cwd, input)?;
    let allowed = values.0.keys().cloned().collect();
    render_template(
        CONFLICT_RESOLUTION_PROMPT_TEMPLATE,
        &allowed,
        &values,
        &Default::default(),
    )
}

pub(crate) fn conflict_resolution_prompt_values(
    cwd: &Utf8Path,
    input: ConflictResolutionPromptInput<'_>,
) -> Result<PromptValues> {
    let allowed_paths = allowed_edit_paths(input.conflicted_paths, input.task_context);
    let conflict_diff = conflict_diff_context(cwd, input.conflicted_paths)?;
    let task_id = input
        .task_context
        .map(|context| context.task_id.as_str())
        .unwrap_or_default();
    let workflow_id = input
        .task_context
        .map(|context| context.workflow_id.as_str())
        .unwrap_or_default();
    let user_prompt = input
        .task_context
        .map(|context| context.original_user_request.trim())
        .unwrap_or_default();
    let plan = input
        .task_context
        .and_then(|context| context.approved_plan_excerpt.as_deref())
        .unwrap_or_default();
    let implementation_context = input
        .task_context
        .and_then(|context| context.implementation_context_body.as_deref())
        .unwrap_or_default();
    let source_patch = input
        .task_context
        .and_then(|context| context.task_patch_excerpt.as_deref())
        .unwrap_or_default();
    let patch_touched_paths = input
        .task_context
        .map(|context| format_path_list(context.patch_touched_paths.iter()))
        .unwrap_or_default();

    // Simplification evidence: the previous two population phases seeded and then overwrote
    // seven task-context variables; this single phase assigns every variable exactly once.
    Ok(PromptValues::new()
        .with("title", input.title.trim())
        .with("scope", input.scope.trim())
        .with("source_context", input.source_context.unwrap_or_default())
        .with("target_branch", input.target_head)
        .with(
            "conflicted_paths",
            format_path_list(input.conflicted_paths.iter()),
        )
        .with("allowed_edit_paths", format_path_list(allowed_paths.iter()))
        .with(
            "git_output",
            truncate_for_prompt(
                input.git_output.trim(),
                GIT_OUTPUT_LIMIT,
                "git output truncated",
            ),
        )
        .with(
            "conflict_diff",
            truncate_for_prompt(
                &conflict_diff,
                CONFLICT_DIFF_LIMIT,
                "conflict diff truncated",
            ),
        )
        .with("task_id", task_id)
        .with("workflow_id", workflow_id)
        .with("user_prompt", user_prompt)
        .with("plan", plan)
        .with("implementation_context", implementation_context)
        .with("source_patch", source_patch)
        .with("patch_touched_paths", patch_touched_paths))
}

fn render_implementation_context(store: &ArtifactStore, step: &Step) -> Option<String> {
    let value = store.read_artifact(&step.id).ok()?;
    let mut body = String::new();
    let _ = writeln!(body, "Step: {}", step.id);

    if let Some(summary) = value.get("summary").and_then(Value::as_str) {
        let _ = writeln!(body, "Summary: {}", summary.trim());
    }
    if let Some(validation_summary) = value.get("validation_summary").and_then(Value::as_str) {
        let _ = writeln!(body, "Validation summary: {}", validation_summary.trim());
    }
    let changed_files = value
        .get("changed_files")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !changed_files.is_empty() {
        let _ = write!(
            body,
            "Changed files:\n{}\n",
            format_path_list(changed_files.iter())
        );
    }
    if let Some(patch_artifact) = value.get("patch_artifact").and_then(Value::as_str) {
        let _ = writeln!(body, "Patch artifact: {patch_artifact}");
    }
    if let Some(excerpt) = serde_json::to_string_pretty(&value).ok().map(|text| {
        truncate_for_prompt(
            &text,
            IMPLEMENTATION_CONTEXT_LIMIT,
            "implementation artifact truncated",
        )
    }) {
        let _ = write!(
            body,
            "\nImplementation artifact excerpt:\n{}\n",
            excerpt.trim()
        );
    }

    Some(body)
}

fn plan_context_step(graph: &WorkflowGraph) -> Option<&Step> {
    graph
        .steps()
        .iter()
        .find(|step| step.harness_role == Some(HarnessRole::WorkflowPlan))
        .or_else(|| graph.step("plan"))
}

fn implementation_context_step(graph: &WorkflowGraph) -> Option<&Step> {
    graph
        .steps()
        .iter()
        .find(|step| step.harness_role == Some(HarnessRole::WorkflowImplement))
        .or_else(|| {
            graph.steps().iter().find(|step| {
                step.mode == StepMode::Mutating
                    && step
                        .output_schema
                        .get("title")
                        .and_then(Value::as_str)
                        .is_some_and(|title| title == "ImplementationResult")
            })
        })
        .or_else(|| graph.step("implement"))
}

fn render_step_artifact(store: &ArtifactStore, step: &Step) -> Result<String> {
    match step.artifact_format {
        StepArtifactFormat::Json => {
            let value = store.read_artifact(&step.id)?;
            Ok(serde_json::to_string_pretty(&value)?)
        }
        StepArtifactFormat::Markdown => store.read_markdown_artifact(&step.id),
    }
}

fn conflict_diff_context(cwd: &Utf8Path, conflicted_paths: &[String]) -> Result<String> {
    let mut args = vec!["diff".to_owned(), "--cc".to_owned(), "--".to_owned()];
    args.extend(conflicted_paths.iter().cloned());
    let output = run_git_raw_at(cwd, &args)?;
    Ok(format_conflict_diff_output(&output))
}

fn format_conflict_diff_output(output: &GitCommandOutput) -> String {
    let mut text = output.stdout.trim().to_owned();
    if !output.success && !output.stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push_str("\n\nstderr:\n");
        }
        text.push_str(output.stderr.trim());
    }
    if text.trim().is_empty() {
        "[no git diff --cc output]".to_owned()
    } else {
        text
    }
}

fn allowed_edit_paths(
    conflicted_paths: &[String],
    task_context: Option<&ConflictTaskContext>,
) -> Vec<String> {
    let mut allowed = conflicted_paths.iter().cloned().collect::<BTreeSet<_>>();
    if let Some(task_context) = task_context {
        allowed.extend(task_context.patch_touched_paths.iter().cloned());
    }
    allowed.into_iter().collect()
}

fn format_path_list<'a, I>(paths: I) -> String
where
    I: IntoIterator<Item = &'a String>,
{
    let paths = paths
        .into_iter()
        .map(|path| format!("- {path}"))
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return "(none)".to_owned();
    }
    paths.join("\n")
}

fn truncate_for_prompt(text: &str, limit: usize, marker: &str) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut truncated = text
        .char_indices()
        .take_while(|(index, _)| *index < limit)
        .map(|(_, ch)| ch)
        .collect::<String>();
    let _ = write!(truncated, "\n\n[{marker}]");
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_git_repo;

    fn test_context(patch_touched_paths: &[&str]) -> ConflictTaskContext {
        ConflictTaskContext {
            task_id: "task-1".to_owned(),
            workflow_id: "plan_implement_review".to_owned(),
            original_user_request: "Update the README conflict behavior.".to_owned(),
            approved_plan_excerpt: Some("- Keep the prompt wording stable.".to_owned()),
            implementation_context_body: Some(
                "Step: implement\nSummary: Updated conflict handling.".to_owned(),
            ),
            patch_touched_paths: patch_touched_paths
                .iter()
                .map(|path| (*path).to_owned())
                .collect(),
            task_patch_excerpt: Some("diff --git a/README.md b/README.md".to_owned()),
        }
    }

    fn render_test_prompt(
        cwd: &Utf8Path,
        source_context: Option<&str>,
        task_context: Option<&ConflictTaskContext>,
        conflicted_paths: &[String],
    ) -> String {
        build_conflict_resolution_prompt(
            cwd,
            ConflictResolutionPromptInput {
                title: "Resolve conflicts.",
                scope: "Only edit the listed paths.",
                source_context,
                task_context,
                target_head: "target-head",
                conflicted_paths,
                git_output: "CONFLICT (content): Merge conflict in README.md",
            },
        )
        .expect("conflict resolution prompt")
    }

    #[test]
    fn prompt_values_include_every_value_with_complete_task_context() {
        let (_temp, cwd) = temp_git_repo();
        let context = test_context(&["src/z.rs", "README.md", "src/a.rs"]);
        let conflicted_paths = vec!["src/m.rs".to_owned(), "README.md".to_owned()];

        let values = conflict_resolution_prompt_values(
            &cwd,
            ConflictResolutionPromptInput {
                title: "  Resolve conflicts.  ",
                scope: "  Only edit the listed paths.  ",
                source_context: Some("Queue item recovery for a task patch."),
                task_context: Some(&context),
                target_head: "target-head",
                conflicted_paths: &conflicted_paths,
                git_output: "  CONFLICT (content): Merge conflict in README.md  ",
            },
        )
        .expect("conflict resolution prompt values");

        assert_eq!(values.0.len(), 15);
        for (name, expected) in [
            ("title", "Resolve conflicts."),
            ("scope", "Only edit the listed paths."),
            ("source_context", "Queue item recovery for a task patch."),
            ("target_branch", "target-head"),
            ("conflicted_paths", "- src/m.rs\n- README.md"),
            (
                "allowed_edit_paths",
                "- README.md\n- src/a.rs\n- src/m.rs\n- src/z.rs",
            ),
            (
                "git_output",
                "CONFLICT (content): Merge conflict in README.md",
            ),
            ("conflict_diff", "[no git diff --cc output]"),
            ("task_id", "task-1"),
            ("workflow_id", "plan_implement_review"),
            ("user_prompt", "Update the README conflict behavior."),
            ("plan", "- Keep the prompt wording stable."),
            (
                "implementation_context",
                "Step: implement\nSummary: Updated conflict handling.",
            ),
            ("source_patch", "diff --git a/README.md b/README.md"),
            ("patch_touched_paths", "- README.md\n- src/a.rs\n- src/z.rs"),
        ] {
            assert_eq!(values.get(name), Some(expected), "unexpected {name}");
        }
    }

    #[test]
    fn successful_conflict_diff_ignores_git_warnings() {
        let output = GitCommandOutput {
            status_code: Some(0),
            stdout: String::new(),
            stderr: "warning: deprecated Git configuration".to_owned(),
            success: true,
        };

        assert_eq!(
            format_conflict_diff_output(&output),
            "[no git diff --cc output]"
        );
    }

    #[test]
    fn failed_conflict_diff_retains_stderr() {
        let output = GitCommandOutput {
            status_code: Some(128),
            stdout: String::new(),
            stderr: "fatal: invalid pathspec".to_owned(),
            success: false,
        };

        assert_eq!(
            format_conflict_diff_output(&output),
            "fatal: invalid pathspec"
        );
    }

    #[test]
    fn prompt_values_use_empty_task_values_without_task_context() {
        let (_temp, cwd) = temp_git_repo();
        let values = conflict_resolution_prompt_values(
            &cwd,
            ConflictResolutionPromptInput {
                title: "Resolve conflicts.",
                scope: "Only edit the listed paths.",
                source_context: None,
                task_context: None,
                target_head: "target-head",
                conflicted_paths: &[],
                git_output: "",
            },
        )
        .expect("conflict resolution prompt values");

        for name in [
            "task_id",
            "workflow_id",
            "user_prompt",
            "plan",
            "implementation_context",
            "source_patch",
            "patch_touched_paths",
        ] {
            assert_eq!(values.get(name), Some(""), "unexpected {name}");
        }
    }

    #[test]
    fn prompt_contains_core_conflict_resolution_sections() {
        let (_temp, cwd) = temp_git_repo();
        let context = test_context(&["README.md"]);
        let conflicted_paths = vec!["README.md".to_owned()];

        let prompt = render_test_prompt(
            &cwd,
            Some("Queue item recovery for a task patch."),
            Some(&context),
            &conflicted_paths,
        );

        for fragment in [
            "## Objective",
            "## Authoritative Context",
            "Task intent:",
            "## Evidence/Data Context",
            "Source context:",
            "Scope:",
            "Git output:",
            "Conflict diff:",
            "## Constraints",
            "## Uncertainty",
            "## Output Contract",
        ] {
            assert!(prompt.contains(fragment), "missing {fragment}\n{prompt}");
        }
        assert!(prompt.contains("Task: task-1"));
        assert!(prompt.contains("Queue item recovery for a task patch."));
        assert!(prompt.contains("[no git diff --cc output]"));
    }

    #[test]
    fn allowed_edit_paths_merge_conflicted_and_patch_touched_paths_sorted() {
        let (_temp, cwd) = temp_git_repo();
        let context = test_context(&["src/z.rs", "README.md", "src/a.rs"]);
        let conflicted_paths = vec![
            "README.md".to_owned(),
            "src/m.rs".to_owned(),
            "README.md".to_owned(),
        ];

        let prompt = render_test_prompt(&cwd, None, Some(&context), &conflicted_paths);

        assert!(
            prompt.contains("Allowed edit paths:\n- README.md\n- src/a.rs\n- src/m.rs\n- src/z.rs")
        );
        assert!(prompt.contains("Patch-touched paths:\n- README.md\n- src/a.rs\n- src/z.rs"));
    }

    #[test]
    fn optional_sections_are_omitted_without_context() {
        let (_temp, cwd) = temp_git_repo();
        let prompt = render_test_prompt(&cwd, None, None, &[]);

        for absent in [
            "Task intent:",
            "Source context:",
            "Approved plan:",
            "Implementation result:",
            "Task patch:",
            "Patch-touched paths:",
        ] {
            assert!(!prompt.contains(absent), "unexpected {absent}\n{prompt}");
        }
        assert!(prompt.contains("Conflicted paths:\n(none)"));
        assert!(prompt.contains("Allowed edit paths:\n(none)"));
    }

    #[test]
    fn truncation_keeps_utf8_boundaries_and_appends_marker() {
        let truncated = truncate_for_prompt("ééé", 3, "sample truncated");

        assert_eq!(truncated, "éé\n\n[sample truncated]");
        assert!(truncated.is_char_boundary(truncated.len()));
    }
}
