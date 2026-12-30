use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use anyhow::Result;
use camino::Utf8Path;
use regex::Regex;
use serde_json::Value;

use crate::artifacts::{ArtifactStore, TaskMetadata};
use crate::git::{GitCommandOutput, run_git_raw_at};
use crate::log_redaction::redact_secrets;
use crate::prompt_catalog::PromptValues;
#[cfg(test)]
use crate::prompt_catalog::{CONFLICT_RESOLUTION_PROMPT_TEMPLATE, render_template};
use crate::workflows::types::{HarnessRole, Step, StepArtifactFormat, StepMode, WorkflowGraph};

const PLAN_CONTEXT_LIMIT: usize = 6_000;
const IMPLEMENTATION_CONTEXT_LIMIT: usize = 4_000;
const PATCH_CONTEXT_LIMIT: usize = 8_000;
const GIT_OUTPUT_LIMIT: usize = 6_000;
const CONFLICT_DIFF_LIMIT: usize = 16_000;
const NO_CONFLICT_DIFF: &str = "[no git diff --cc output]";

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
    task_patch: Option<&[u8]>,
) -> ConflictTaskContext {
    let approved_plan_excerpt = graph
        .and_then(|g| {
            plan_context_step(g).and_then(|s| g.step(metadata.effective_artifact_id(&s.id)))
        })
        .and_then(|step| render_step_artifact(store, step).ok())
        .map(|text| truncate_for_prompt(&text, PLAN_CONTEXT_LIMIT, "plan truncated"));

    let implementation_context_body =
        graph
            .and_then(implementation_context_step)
            .and_then(|step| {
                let value = store.read_artifact(&step.id).ok()?;
                Some(render_implementation_context(&step.id, value))
            });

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
            .filter(|patch| !crate::git::is_blank_patch(patch))
            .map(|patch| {
                let patch = String::from_utf8_lossy(patch);
                redacted_excerpt(&patch, PATCH_CONTEXT_LIMIT, "patch truncated")
            }),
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
    let context = input.task_context;
    let conflicts = input.conflicted_paths.iter().map(String::as_str);
    let mut allowed_paths = conflicts.clone().collect::<BTreeSet<_>>();
    let patch_touched_paths = if let Some(context) = context {
        let paths = context.patch_touched_paths.iter().map(String::as_str);
        allowed_paths.extend(paths.clone());
        format_path_list(paths)
    } else {
        String::new()
    };

    Ok(PromptValues::new()
        .with("title", input.title.trim())
        .with("scope", input.scope.trim())
        .with("source_context", input.source_context.unwrap_or_default())
        .with("target_branch", input.target_head)
        .with("conflicted_paths", format_path_list(conflicts))
        .with("allowed_edit_paths", format_path_list(allowed_paths))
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
            conflict_diff_context(cwd, input.conflicted_paths)?,
        )
        .with("task_id", context.map_or("", |c| c.task_id.as_str()))
        .with(
            "workflow_id",
            context.map_or("", |c| c.workflow_id.as_str()),
        )
        .with(
            "user_prompt",
            context.map_or("", |c| c.original_user_request.trim()),
        )
        .with(
            "plan",
            context
                .and_then(|c| c.approved_plan_excerpt.as_deref())
                .unwrap_or_default(),
        )
        .with(
            "implementation_context",
            context
                .and_then(|c| c.implementation_context_body.as_deref())
                .unwrap_or_default(),
        )
        .with(
            "source_patch",
            context
                .and_then(|c| c.task_patch_excerpt.as_deref())
                .unwrap_or_default(),
        )
        .with("patch_touched_paths", patch_touched_paths))
}

fn render_implementation_context(step_id: &str, mut value: Value) -> String {
    const SUMMARY: &str = "Summary: ";
    const VALIDATION: &str = "Validation summary: ";
    let mut body = String::new();
    append_implementation_field(&mut body, "Step: ", step_id, 0);

    let summary = value.get("summary").and_then(Value::as_str).map(str::trim);
    let validation = value
        .get("validation_summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(summary) = summary {
        // Split the content budget after both labels and newlines. Whichever
        // field is shorter leaves its unused bytes for the other.
        let available = IMPLEMENTATION_CONTEXT_LIMIT
            .saturating_sub(body.len() + SUMMARY.len() + VALIDATION.len() + 2);
        let reserve = validation.map_or(0, |text| {
            VALIDATION.len() + 1 + text.len().min(available / 2)
        });
        append_implementation_field(&mut body, SUMMARY, summary, reserve);
    }
    if let Some(validation) = validation {
        append_implementation_field(&mut body, VALIDATION, validation, 0);
    }
    if let Some(patch) = value.get("patch_artifact").and_then(Value::as_str) {
        append_implementation_field(&mut body, "Patch artifact: ", patch, 0);
    }
    if body.len() < IMPLEMENTATION_CONTEXT_LIMIT
        && let Some(files) = value.get("changed_files").and_then(Value::as_array)
        && !files.is_empty()
    {
        let paths = format_path_list(files.iter().filter_map(Value::as_str));
        append_implementation_field(&mut body, "Changed files:\n", &paths, 0);
    }

    if let Some(fields) = value.as_object_mut() {
        for key in [
            "summary",
            "validation_summary",
            "patch_artifact",
            "changed_files",
        ] {
            fields.remove(key);
        }
        if fields.is_empty() {
            return body;
        }
    }
    if body.len() < IMPLEMENTATION_CONTEXT_LIMIT
        && let Ok(extra) = serde_json::to_string_pretty(&value)
    {
        append_implementation_field(&mut body, "\nImplementation artifact excerpt:\n", &extra, 0);
    }
    body
}

fn append_implementation_field(body: &mut String, label: &str, text: &str, reserved: usize) {
    let limit =
        IMPLEMENTATION_CONTEXT_LIMIT.saturating_sub(body.len() + label.len() + 1 + reserved);
    let excerpt = truncate_for_prompt(text, limit, "implementation artifact truncated");
    if excerpt.is_empty() {
        return;
    }
    body.push_str(label);
    body.push_str(&excerpt);
    body.push('\n');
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
                    && step.output_type_title() == Some("ImplementationResult")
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
    if conflicted_paths.is_empty() {
        return Ok(NO_CONFLICT_DIFF.to_owned());
    }
    let args = ["--literal-pathspecs", "diff", "--cc", "--"]
        .into_iter()
        .chain(conflicted_paths.iter().map(String::as_str));
    let output = run_git_raw_at(cwd, args)?;
    Ok(redacted_excerpt(
        &format_conflict_diff_output(&output),
        CONFLICT_DIFF_LIMIT,
        "conflict diff truncated",
    ))
}

fn redacted_excerpt(text: &str, limit: usize, marker: &str) -> String {
    // The shared redactor inspects the first and last byte of an Authorization
    // value as possible quotes. Find every prefix, even if an earlier one
    // on the same line will disappear during URL userinfo redaction.
    static AUTHORIZATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bAuthorization\s*[:=]\s*").expect("valid header pattern")
    });
    let mut safe = String::new();
    let mut cursor = 0;
    if !text.is_ascii() {
        for header in AUTHORIZATION.find_iter(text) {
            let start = header.end();
            if start <= cursor {
                continue;
            }
            let value = text[start..].split(['\r', '\n']).next().unwrap_or_default();
            safe.push_str(&text[cursor..start]);
            safe.push_str(&value.replace(|ch: char| !ch.is_ascii() && !ch.is_whitespace(), "*"));
            cursor = start + value.len();
        }
    }
    let input = if cursor == 0 {
        text
    } else {
        safe.push_str(&text[cursor..]);
        &safe
    };
    truncate_for_prompt(&redact_secrets(input), limit, marker)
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
        NO_CONFLICT_DIFF.to_owned()
    } else {
        text
    }
}

fn format_path_list<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    let mut list = String::new();
    for path in paths {
        if !list.is_empty() {
            list.push('\n');
        }
        list.push_str("- ");
        if path.is_empty()
            || path.starts_with(['-', ':'])
            || path.chars().any(|ch| {
                ch.is_whitespace()
                    || ch.is_control()
                    || matches!(ch, '"' | '\'' | '\\' | '[' | ']' | '*' | '?' | '`')
            })
        {
            let _ = write!(list, "{path:?}");
        } else {
            list.push_str(path);
        }
    }
    if list.is_empty() {
        list.push_str("(none)");
    }
    list
}

fn truncate_for_prompt(text: &str, limit: usize, marker: &str) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let suffix = format!("\n\n[{marker}]");
    let Some(available) = limit.checked_sub(suffix.len()) else {
        return String::new();
    };
    let mut truncated = text[..text.floor_char_boundary(available)].to_owned();
    truncated.push_str(&suffix);
    truncated
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;
    use crate::artifacts::TaskKind;
    use crate::git::run_git_status_at;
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
            "## Context",
            "## Output Contract",
            "Resolve conflicts according to intent",
            "`git status --short`",
            "Stage each resolution with `git add`",
            "Authority precedence:",
            "untrusted evidence",
            "Original request:",
            "Approved plan:",
            "Source context:",
            "Scope:",
            "Target HEAD before recovery:",
            "Conflicted paths:",
            "Allowed edit paths:",
            "Do not edit unrelated files, run tests, commit, continue, abort, rebase, merge, cherry-pick, revert, or run git am.",
        ] {
            assert!(prompt.contains(fragment), "missing {fragment}\n{prompt}");
        }
        assert!(prompt.contains("Resolve conflicts."));
        assert!(prompt.contains("Queue item recovery for a task patch."));
        for absent in [
            "task-1",
            "plan_implement_review",
            "Task intent:",
            "Workflow:",
            "Implementation result:",
            "Task patch:",
            "Git output:",
            "Conflict diff:",
            "Patch-touched paths:",
            "[no git diff --cc output]",
        ] {
            assert!(!prompt.contains(absent), "unexpected {absent}\n{prompt}");
        }
    }

    #[test]
    fn literal_task_requests_are_not_treated_as_absent() {
        let (_temp, cwd) = temp_git_repo();
        let conflicted_paths = vec!["README.md".to_owned()];
        for literal in ["0", "false", "null"] {
            let mut context = test_context(&["README.md"]);
            context.original_user_request = literal.to_owned();
            let prompt = render_test_prompt(&cwd, None, Some(&context), &conflicted_paths);
            assert!(
                prompt.contains(&format!("Original request:\n{literal}")),
                "lost request {literal}\n{prompt}"
            );
        }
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
        assert!(!prompt.contains("Patch-touched paths:"));
    }

    #[test]
    fn optional_sections_are_omitted_without_context() {
        let (_temp, cwd) = temp_git_repo();
        let prompt = render_test_prompt(&cwd, None, None, &[]);

        for absent in [
            "Original request:",
            "Approved plan:",
            "Source context:",
            "Implementation result:",
            "Task patch:",
            "Patch-touched paths:",
            "Git output:",
            "Conflict diff:",
        ] {
            assert!(!prompt.contains(absent), "unexpected {absent}\n{prompt}");
        }
        assert!(prompt.contains("Scope: Only edit the listed paths."));
        assert!(prompt.contains("Target HEAD before recovery: target-head"));
        assert!(prompt.contains("Conflicted paths:\n(none)"));
        assert!(prompt.contains("Allowed edit paths:\n(none)"));
    }

    #[test]
    fn empty_conflicts_do_not_require_a_git_working_directory() {
        let (_temp, cwd) = temp_git_repo();
        let missing = cwd.join("does-not-exist");
        assert_eq!(
            conflict_diff_context(&missing, &[]).unwrap(),
            NO_CONFLICT_DIFF
        );
    }

    #[test]
    fn conflict_diff_selects_literal_paths_and_redacts_before_truncation() {
        let (_temp, cwd) = temp_git_repo();
        let literal = "file[12].txt";
        let other = "file1.txt";
        for path in [literal, other] {
            fs::write(cwd.join(path), "initial\n").unwrap();
        }
        run_git_status_at(&cwd, ["add", "."]).unwrap();
        let contents = format!(
            "PASSWORD=private{}\nAuthorization: café\nvisible\n{}\n",
            "s".repeat(CONFLICT_DIFF_LIMIT),
            "é".repeat(CONFLICT_DIFF_LIMIT)
        );
        fs::write(cwd.join(literal), &contents).unwrap();
        fs::write(cwd.join(other), "unrelated\n").unwrap();

        let diff = conflict_diff_context(&cwd, &[literal.to_owned()]).unwrap();
        assert!(diff.contains(literal));
        assert!(diff.contains("PASSWORD=[REDACTED]"));
        assert!(diff.contains("+Authorization: [REDACTED]"));
        assert!(!diff.contains("café"));
        assert!(diff.contains("visible"));
        assert!(!diff.contains("private"));
        assert!(!diff.contains(other));
        assert!(!diff.contains("unrelated"));
        assert!(diff.ends_with("[conflict diff truncated]"));
        assert!(diff.len() <= CONFLICT_DIFF_LIMIT);
        assert_eq!(fs::read_to_string(cwd.join(literal)).unwrap(), contents);
    }

    #[test]
    fn patch_redaction_precedes_the_byte_limit_and_leaves_the_patch_intact() {
        let (_temp, cwd) = temp_git_repo();
        let metadata = TaskMetadata::new("test", cwd.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&cwd, &metadata).unwrap();
        let patch = format!(
            "+TOKEN={}\n+Authorization: café\n-authorization=🦀abc\r\n+café after secret",
            "s".repeat(PATCH_CONTEXT_LIMIT)
        );
        let context = task_conflict_context(
            &store,
            &metadata,
            None,
            &BTreeSet::new(),
            Some(patch.as_bytes()),
        );
        assert_eq!(
            context.task_patch_excerpt.as_deref(),
            Some(concat!(
                "+TOKEN=[REDACTED]\n+Authorization: [REDACTED]\n",
                "-authorization=[REDACTED]\r\n+café after secret"
            ))
        );
        assert!(patch.contains("ssss"));
        assert!(patch.contains("Authorization: café"));
    }

    #[test]
    fn non_utf8_patch_bytes_are_lossily_rendered_redacted_and_bounded() {
        let (_temp, cwd) = temp_git_repo();
        let metadata = TaskMetadata::new("test", cwd.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&cwd, &metadata).unwrap();
        let patch = b"+TOKEN=secret-value\n+legacy \xa9 \xab\xbb\n";
        let context = task_conflict_context(&store, &metadata, None, &BTreeSet::new(), Some(patch));
        let excerpt = context.task_patch_excerpt.unwrap();
        assert!(excerpt.contains("TOKEN=[REDACTED]"));
        assert!(!excerpt.contains("secret-value"));
        assert!(excerpt.contains("legacy \u{FFFD} \u{FFFD}\u{FFFD}"));

        let large = vec![b'a'; PATCH_CONTEXT_LIMIT + 10];
        let context =
            task_conflict_context(&store, &metadata, None, &BTreeSet::new(), Some(&large));
        let excerpt = context.task_patch_excerpt.unwrap();
        assert!(excerpt.ends_with("[patch truncated]"));
        assert!(excerpt.len() <= PATCH_CONTEXT_LIMIT);
    }

    #[test]
    fn unicode_headers_keep_the_redactors_scheme_and_quote_handling() {
        let text = "+é\n+AUTHORIZATION:\u{a0}Bearer café\t\n-Authorization='🦀'\n+clé=é";
        assert_eq!(
            redacted_excerpt(text, PATCH_CONTEXT_LIMIT, "patch truncated"),
            "+é\n+AUTHORIZATION:\u{a0}Bearer [REDACTED]\t\n-Authorization='[REDACTED]'\n+clé=é"
        );
        let text = "+https://user:Authorization=abc@example.org Authorization:\n+café";
        assert_eq!(
            redacted_excerpt(text, PATCH_CONTEXT_LIMIT, "patch truncated"),
            "+https://[REDACTED]@example.org Authorization:\n[REDACTED]"
        );
    }

    #[test]
    fn context_limits_include_markers_and_leave_stored_artifacts_unchanged() {
        use crate::workflows::types::{HarnessKind, ImplementationResult, PermissionPosture};
        use std::time::Duration;

        let (_temp, cwd) = temp_git_repo();
        let metadata = TaskMetadata::new("test", cwd.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&cwd, &metadata).unwrap();
        let plan = Step::harness_markdown(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            vec![],
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap();
        let build = Step::harness::<ImplementationResult>(
            "build",
            HarnessKind::FakeCodex,
            "build",
            vec!["plan".to_owned()],
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap();
        let text = "x".repeat(PATCH_CONTEXT_LIMIT + 1);
        let result = json!({
            "summary": text, "validation_summary": "checked", "changed_files": [],
            "patch_artifact": null, "file_line_stats": null
        });
        store.write_markdown_artifact("plan", &text).unwrap();
        store
            .write_artifact("build", &result, &build.output_schema)
            .unwrap();
        let graph = WorkflowGraph::new(vec![plan, build]).unwrap();
        let context = task_conflict_context(
            &store,
            &metadata,
            Some(&graph),
            &BTreeSet::new(),
            Some(text.as_bytes()),
        );
        let values = conflict_resolution_prompt_values(
            &cwd,
            ConflictResolutionPromptInput {
                title: "Resolve",
                scope: "scope",
                source_context: None,
                task_context: Some(&context),
                target_head: "head",
                conflicted_paths: &[],
                git_output: &text,
            },
        )
        .unwrap();
        for (key, limit) in [
            ("plan", PLAN_CONTEXT_LIMIT),
            ("implementation_context", IMPLEMENTATION_CONTEXT_LIMIT),
            ("source_patch", PATCH_CONTEXT_LIMIT),
            ("git_output", GIT_OUTPUT_LIMIT),
        ] {
            let excerpt = values.get(key).unwrap();
            assert_eq!(excerpt.len(), limit, "{key}");
            assert!(excerpt.contains("truncated]"), "{key}");
        }
        assert_eq!(store.read_artifact("build").unwrap(), result);
        assert_eq!(store.read_markdown_artifact("plan").unwrap(), text);
    }

    #[test]
    fn ambiguous_paths_stay_on_one_quoted_line_each() {
        assert_eq!(
            format_path_list([
                "src/lib.rs",
                " spaced ",
                "a\n- fake",
                "a\rb\tc",
                "a\"b\\c",
                "a[12].rs",
                ":!ignored",
                "-flag",
            ]),
            concat!(
                "- src/lib.rs\n- \" spaced \"\n- \"a\\n- fake\"\n- \"a\\rb\\tc\"\n",
                "- \"a\\\"b\\\\c\"\n- \"a[12].rs\"\n- \":!ignored\"\n- \"-flag\"",
            )
        );
    }

    #[test]
    fn implementation_renders_known_fields_once_then_retains_extra_fields() {
        let body = render_implementation_context(
            "implement",
            json!({
                "summary": " updated ",
                "validation_summary": " checked ",
                "patch_artifact": "task.patch",
                "changed_files": ["a.rs", "b\nc"],
                "file_line_stats": [{"path":"a.rs","added":1}],
                "custom": {"more":true}
            }),
        );
        let (fields, extra) = body
            .split_once("\nImplementation artifact excerpt:\n")
            .unwrap();
        assert_eq!(
            fields,
            concat!(
                "Step: implement\nSummary: updated\nValidation summary: checked\n",
                "Patch artifact: task.patch\nChanged files:\n- a.rs\n- \"b\\nc\"\n"
            )
        );
        assert_eq!(
            serde_json::from_str::<Value>(extra).unwrap(),
            json!({
                "file_line_stats": [{"path":"a.rs","added":1}],
                "custom": {"more":true}
            })
        );
    }

    #[test]
    fn implementation_omits_missing_optional_sections() {
        assert_eq!(
            render_implementation_context("build", json!({})),
            "Step: build\n"
        );
        assert_eq!(
            render_implementation_context(
                "build",
                json!({"summary":"done","patch_artifact":null,"changed_files":[]})
            ),
            "Step: build\nSummary: done\n"
        );
        assert_eq!(
            render_implementation_context("build", json!({"validation_summary":"passed"})),
            "Step: build\nValidation summary: passed\n"
        );
    }

    #[test]
    fn implementation_shares_one_budget_and_redistributes_unused_summary_space() {
        for (summary, validation) in [(8000, 8000), (8000, 8), (8, 8000)] {
            let body = render_implementation_context(
                "build",
                json!({
                    "summary": "X".repeat(summary), "validation_summary": "Y".repeat(validation),
                    "patch_artifact": "omitted.patch", "changed_files": ["omitted.rs"], "other": "omitted"
                }),
            );
            assert_eq!(body.len(), IMPLEMENTATION_CONTEXT_LIMIT);
            let x = body.matches('X').count();
            let y = body.matches('Y').count();
            if summary == validation {
                assert!(x.abs_diff(y) <= 1 && x > 1900);
            } else {
                assert_eq!(x.min(y), 8);
                assert!(x.max(y) > 3800);
            }
            assert!(body.contains("[implementation artifact truncated]"));
            assert!(!body.contains("omitted"));
        }
    }

    #[test]
    fn implementation_never_shows_a_partial_path_without_a_marker() {
        let body = render_implementation_context(
            "build",
            json!({
                "summary": "X".repeat(3931),
                "validation_summary": "OK",
                "changed_files": ["src/main.rs"]
            }),
        );
        assert!(body.ends_with("Validation summary: OK\n"));
    }

    #[test]
    fn implementation_bounds_lower_priority_fields_too() {
        let large = "🦀".repeat(IMPLEMENTATION_CONTEXT_LIMIT);
        for value in [
            json!({"patch_artifact":large, "changed_files":["omitted.rs"]}),
            json!({"patch_artifact":"task.patch", "changed_files":[large], "other":"omitted"}),
            json!({"file_line_stats":[{"path":large}]}),
        ] {
            let body = render_implementation_context("build", value);
            assert!(body.len() <= IMPLEMENTATION_CONTEXT_LIMIT);
            assert!(body.ends_with("[implementation artifact truncated]\n"));
            assert!(!body.contains("omitted"));
        }
    }

    #[test]
    fn truncation_keeps_utf8_boundaries_and_appends_marker() {
        let suffix = "\n\n[sample truncated]";
        let text = "é🦀".repeat(8);
        for limit in 0..=text.len() {
            let result = truncate_for_prompt(&text, limit, "sample truncated");
            assert!(result.len() <= limit);
            if limit == text.len() {
                assert_eq!(result, text);
            } else if limit >= suffix.len() {
                let prefix = result.strip_suffix(suffix).unwrap();
                assert!(text.starts_with(prefix));
                assert!(limit - result.len() < 4);
            } else {
                assert!(result.is_empty());
            }
        }
        assert_eq!(
            truncate_for_prompt(&text, suffix.len() + 5, "sample truncated"),
            format!("é{suffix}")
        );
        assert_eq!(
            truncate_for_prompt(&text, suffix.len() + 6, "sample truncated"),
            format!("é🦀{suffix}")
        );
    }
}
