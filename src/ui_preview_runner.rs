//! Shared headless UI-preview runner used by the TUI
//! `/preview-ui-changes` job, the workflow `git` step (PR previews), and
//! queue PR delivery. Disk and Git work run here (background-friendly);
//! callers only receive the saved record plus, for fresh runs, the raw
//! harness response and the built request for audit recording.
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::harness_adapters::{
    HarnessAdapterMap, HarnessExecution, HarnessExecutionControl, HarnessExecutionOutput,
    HarnessExecutionWorkspace, HarnessRequest, HarnessResponse,
};
use crate::harness_config::effective_profile_for_role;
use crate::log_redaction::redact_transcript_text;
use crate::prompt_catalog::{PromptCatalog, prompt_content_hash};
use crate::runtime_config::load_validated_forgra_config;
use crate::structured_output::validate_direct_response;
use crate::ui_preview_store::{
    PreparedPreviewWorkspace, TaskPatchPreviewInput, UiPreviewRecord, UiPreviewSourceSpec,
    UiPreviewUsageSummary,
};
use crate::ui_preview_types::{UiChangesPreviewResult, validate_ui_changes_preview_result};
use crate::workflows::types::HarnessRole;

/// Bounded timeout for automated PR UI previews (`git` step and queue).
/// The standalone `/preview-ui-changes` job keeps its 1-hour timeout.
pub const PR_UI_PREVIEW_TIMEOUT_SECS: u64 = 15 * 60;

const PROGRESS_THROTTLE: Duration = Duration::from_millis(250);

pub type UiPreviewProgressCallback = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct UiPreviewRunConfig {
    pub base: Utf8PathBuf,
    /// Optional config/catalog root when different from storage `base`
    /// (e.g. a workflow task targeting a separate `--repo`).
    pub config_base: Option<Utf8PathBuf>,
    pub preview_id: Uuid,
    pub source: UiPreviewSourceSpec,
    /// Explicit patch input; when set it takes precedence over `source`
    /// for digest computation and worktree preparation.
    pub patch_input: Option<TaskPatchPreviewInput>,
    pub timeout: Duration,
    pub keep_ids: BTreeSet<Uuid>,
    pub token: CancellationToken,
    pub force_rerun: bool,
    pub progress_callback: Option<UiPreviewProgressCallback>,
}

pub enum UiPreviewExecutionResult {
    Completed {
        record: Box<UiPreviewRecord>,
        cache_hit: bool,
        /// Raw harness response for fresh runs (usage/audit accounting).
        response: Option<Box<HarnessResponse>>,
        /// The built request for fresh runs, for audit recording.
        request: Option<Box<HarnessRequest>>,
    },
    Failed {
        message: String,
        /// Populated when the harness returned a response before failing
        /// validation or emitting an interactive question, so callers can
        /// still record invocation usage.
        response: Option<Box<HarnessResponse>>,
        request: Option<Box<HarnessRequest>>,
    },
    TimedOut,
    Cancelled,
}

pub(crate) fn redacted_error(error: &anyhow::Error) -> String {
    let text = redact_transcript_text(&format!("{error:#}"));
    text.chars().take(600).collect()
}

pub(crate) fn build_usage_summary(
    request_id: Uuid,
    harness: crate::workflows::types::HarnessKind,
    requested_model: Option<String>,
    requested_effort: Option<String>,
    response: &HarnessResponse,
    elapsed: Duration,
) -> UiPreviewUsageSummary {
    let usage = response.usage;
    let actual = response.actual_invocation.as_ref();
    let cost_usd = {
        let snapshot = crate::artifacts::ExplanationUsage {
            request_id,
            evidence: None,
            origin_index: 0,
            started_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
            harness,
            provider: actual.and_then(|a| a.provider.clone()),
            model_requested: actual.is_none_or(|a| a.model.is_none()),
            model: actual
                .and_then(|a| a.model.clone())
                .or_else(|| requested_model.clone()),
            service_tier: actual.and_then(|a| a.service_tier.clone()),
            usage,
            request_usage: response.request_usage.clone(),
        };
        crate::tui::task_cost::explanation_cost(
            &snapshot,
            crate::tui::task_cost::PricingPeriod::current(),
        )
        .and_then(|cost| cost.amount())
    };
    UiPreviewUsageSummary {
        harness,
        requested_model,
        confirmed_model: actual.and_then(|a| a.model.clone()),
        requested_effort,
        confirmed_effort: actual.and_then(|a| a.effort.clone()),
        input_tokens: (usage.tokens_read > 0).then_some(usage.tokens_read),
        output_tokens: (usage.tokens_written > 0).then_some(usage.tokens_written),
        cached_input_tokens: (usage.tokens_cached > 0).then_some(usage.tokens_cached),
        cost_usd,
        elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
    }
}

pub(crate) fn event_detail(event: &crate::harness_adapters::HarnessStreamEvent) -> Option<String> {
    use crate::agent_progress::{Status, Update};
    use crate::harness_adapters::HarnessStreamEvent;
    match event {
        HarnessStreamEvent::Progress { update, .. } => match update {
            Update::ProviderNotice(Some(text)) if !text.trim().is_empty() => {
                Some(text.trim().chars().take(180).collect())
            }
            Update::Checklist(entries) => entries
                .iter()
                .find(|entry| entry.status == Status::Active)
                .or_else(|| entries.last())
                .map(|entry| entry.text.trim().chars().take(180).collect()),
            Update::Agents(agents) => agents.last().map(|agent| {
                let text = agent.task.as_deref().unwrap_or(agent.name.as_str()).trim();
                text.chars().take(180).collect()
            }),
            Update::AgentsGroup {
                launch_title: Some(title),
                ..
            } if !title.trim().is_empty() => Some(title.trim().chars().take(180).collect()),
            _ => None,
        },
        HarnessStreamEvent::Stdout { chunk, .. } | HarnessStreamEvent::Stderr { chunk, .. } => {
            let line = chunk.lines().find(|line| !line.trim().is_empty())?;
            Some(line.trim().chars().take(180).collect())
        }
        HarnessStreamEvent::SemanticTranscript {
            event: crate::artifacts::TranscriptEvent::ToolCall { method, .. },
            ..
        } => Some(method.clone()),
        _ => None,
    }
}

fn git_text_checked(dir: &Utf8Path, args: &[&str]) -> Result<String> {
    let output = crate::git::run_git_raw_with_env_at(
        dir,
        args,
        [("GIT_OPTIONAL_LOCKS", "0"), ("GIT_NO_LAZY_FETCH", "1")],
    )?;
    if !output.success {
        bail!(
            "Git unavailable for UI preview targets. {}",
            output.stderr.trim()
        );
    }
    Ok(output.stdout.trim_end().to_owned())
}

pub struct UiPreviewRequestDirs<'a> {
    pub before_dir: &'a Utf8PathBuf,
    pub after_dir: &'a Utf8PathBuf,
    pub output_dir: &'a Utf8PathBuf,
    pub workspace_root: &'a Utf8PathBuf,
    pub target_label: &'a str,
    pub changed_files: &'a [String],
    pub diff_text: &'a str,
}

pub type UiPreviewRequestParts = (
    HarnessRequest,
    crate::workflows::types::HarnessKind,
    Option<String>,
    Option<String>,
    String,
);

/// Build the `ui_preview` harness request for a prepared workspace:
/// `HarnessRole::UiPreview`, the editable `tui.ui_preview` prompt,
/// writable mode with response/requested folders writable, and a Codex
/// process-pool owner for Codex runs.
pub fn build_ui_preview_request(
    base: &Utf8Path,
    source: &UiPreviewSourceSpec,
    dirs: &UiPreviewRequestDirs<'_>,
    token: CancellationToken,
    timeout: Duration,
) -> Result<UiPreviewRequestParts> {
    use crate::workflows::types::{HarnessKind, PermissionPosture, StepArtifactFormat, StepMode};
    let prompt_catalog = PromptCatalog::load_from_owner(base)?;
    let custom = match source {
        UiPreviewSourceSpec::CurrentChanges {
            custom_instructions,
            ..
        } => custom_instructions.clone().unwrap_or_default(),
        _ => String::new(),
    };
    let preview_target = format!(
        "{} ({})",
        dirs.target_label,
        match source {
            UiPreviewSourceSpec::CurrentChanges { .. } => "current changes",
            UiPreviewSourceSpec::BaseBranch { .. } => "base branch comparison",
            UiPreviewSourceSpec::Commit { .. } => "single commit",
            UiPreviewSourceSpec::TaskStep { .. } => "task step worktree",
        }
    );
    let values = crate::prompt_catalog::PromptValues::new()
        .with("before_dir", dirs.before_dir.as_str())
        .with("after_dir", dirs.after_dir.as_str())
        .with("output_dir", dirs.output_dir.as_str())
        .with("preview_target", preview_target)
        .with("changed_files", dirs.changed_files.join("\n"))
        .with("diff", dirs.diff_text.to_owned())
        .with("custom_instructions", custom);
    let prompt = prompt_catalog.render("tui.ui_preview", None, &values)?;
    let config = load_validated_forgra_config(base)?;
    let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(base);
    let profile = effective_profile_for_role(&config, &catalog, HarnessRole::UiPreview);
    let harness = profile.harness;
    let requested_model = profile.model.clone();
    let requested_effort = profile.effort.clone();
    let options = profile.harness_options();
    let env = crate::project_environment::resolve_project_environment(
        dirs.after_dir,
        &config.project_environment,
    )
    .environment;
    crate::harness_adapters::approval::verify_workspace(dirs.workspace_root, dirs.after_dir)?;
    let owner = if harness == HarnessKind::Codex {
        Some(
            crate::codex_process_pool::CodexProcessPool::new()
                .acquire_owner_with_environment(dirs.after_dir, env.clone())?,
        )
    } else {
        None
    };
    let mut workspace =
        HarnessExecutionWorkspace::new(owner, Some(dirs.workspace_root.clone()), env);
    workspace.catalog_root = Some(base.to_owned());
    workspace.verified_implementation = true;
    workspace.extra_writable_roots = vec![dirs.output_dir.clone(), dirs.before_dir.clone()];
    let execution = HarnessExecution::new(
        HarnessExecutionControl::new(token, 1),
        HarnessExecutionOutput::default(),
        workspace,
    );
    let schema = crate::structured_output::normalize_schema(serde_json::to_value(
        schemars::schema_for!(UiChangesPreviewResult),
    )?)?;
    Ok((
        HarnessRequest {
            harness,
            harness_role: Some(HarnessRole::UiPreview),
            step_id: "tui_ui_preview".into(),
            skill: None,
            skill_source: None,
            prompt,
            image_attachments: Vec::new(),
            cwd: dirs.after_dir.clone(),
            output_schema: schema,
            output_format: StepArtifactFormat::Json,
            timeout,
            mode: StepMode::Mutating,
            permission: PermissionPosture::WorkspaceWrite,
            options,
            execution,
        },
        harness,
        requested_model,
        requested_effort,
        dirs.target_label.to_owned(),
    ))
}

struct ResolvedPreview {
    cache_key: String,
    diff_digest: String,
    prompt_hash: String,
    role_fingerprint: String,
    source: UiPreviewSourceSpec,
    cached: Option<UiPreviewRecord>,
}

fn resolve_preview(config: &UiPreviewRunConfig) -> std::result::Result<ResolvedPreview, String> {
    let base = &config.base;
    let config_base = config.config_base.as_deref().unwrap_or(base.as_path());
    let forg_config = load_validated_forgra_config(config_base).map_err(|e| redacted_error(&e))?;
    let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(config_base);
    let profile = effective_profile_for_role(&forg_config, &catalog, HarnessRole::UiPreview);
    let role_fingerprint = format!(
        "{}|{:?}|{:?}",
        profile.harness.harness_id(),
        profile.model,
        profile.effort
    );
    let prompt_catalog =
        PromptCatalog::load_from_owner(config_base).map_err(|e| redacted_error(&e))?;
    let prompt_hash = prompt_catalog
        .entry("tui.ui_preview")
        .map(|entry| prompt_content_hash(&entry.effective_template))
        .unwrap_or_default();
    let mut resolved_source = config.source.clone();
    if config.patch_input.is_none()
        && let UiPreviewSourceSpec::BaseBranch {
            repo_root,
            ref_name,
            merge_base,
        } = &mut resolved_source
        && merge_base.trim().is_empty()
    {
        let root =
            crate::ui_preview_store::repo_root_of(repo_root).map_err(|e| redacted_error(&e))?;
        let tip = git_text_checked(&root, &["show-ref", "--verify", "--hash", ref_name])
            .map_err(|e| redacted_error(&e))?;
        *merge_base = git_text_checked(&root, &["merge-base", "HEAD", &tip])
            .map_err(|e| redacted_error(&e))?;
    }
    let (canonical, diff_digest) = if let Some(patch_input) = &config.patch_input {
        (
            format!(
                "taskpatch:{}:{}:{}",
                resolved_source.canonical(),
                patch_input.repo_root,
                patch_input.base_rev.as_deref().unwrap_or_default()
            ),
            crate::ui_preview_store::diff_digest_for_patch(
                patch_input.base_rev.as_deref(),
                &patch_input.patch,
            ),
        )
    } else {
        let digest = crate::ui_preview_store::source_digest(base, &resolved_source)
            .map_err(|e| redacted_error(&e))?;
        (resolved_source.canonical(), digest.digest)
    };
    let cache_key = crate::ui_preview_store::compute_cache_key(
        &canonical,
        &diff_digest,
        &prompt_hash,
        &role_fingerprint,
    );
    let cached = crate::ui_preview_store::find_cached_preview(base, &cache_key).or_else(|| {
        // Cross-step reuse is scoped strictly to steps of the same task so
        // custom-instruction previews and other tasks are never conflated.
        match &resolved_source {
            UiPreviewSourceSpec::TaskStep { task_id, .. } => {
                crate::ui_preview_store::find_cached_task_preview_by_diff(
                    base,
                    *task_id,
                    &diff_digest,
                    &prompt_hash,
                    &role_fingerprint,
                )
            }
            _ => None,
        }
    });
    Ok(ResolvedPreview {
        cache_key,
        diff_digest,
        prompt_hash,
        role_fingerprint,
        source: resolved_source,
        cached,
    })
}

/// Run a UI preview headlessly. Disposable worktree cleanup runs on
/// every exit path (success, error, timeout, cancellation, question).
/// Timeouts cancel only an internal child token so the caller's token
/// (for example a workflow task's cancellation token) is never cancelled.
pub async fn run_ui_preview_headless(
    adapters: HarnessAdapterMap,
    config: UiPreviewRunConfig,
) -> UiPreviewExecutionResult {
    let started = Instant::now();
    let parent_token = config.token.clone();
    let run_token = parent_token.child_token();
    let progress = config.progress_callback.clone();
    let send_progress = |detail: &str| {
        if let Some(callback) = &progress {
            callback(detail.to_owned());
        }
    };
    let fail = |message: String| UiPreviewExecutionResult::Failed {
        message,
        response: None,
        request: None,
    };
    // Phase 1: resolve cache key (and fill merge-base) without worktrees.
    let phase_config = config.clone();
    let resolved = match tokio::task::spawn_blocking(move || resolve_preview(&phase_config)).await {
        Ok(Ok(resolved)) => resolved,
        Ok(Err(message)) => return fail(message),
        Err(join_error) => return fail(redacted_error(&anyhow::anyhow!("{join_error}"))),
    };
    if !config.force_rerun
        && let Some(cached) = resolved.cached
    {
        return UiPreviewExecutionResult::Completed {
            record: Box::new(cached),
            cache_hit: true,
            response: None,
            request: None,
        };
    }
    if parent_token.is_cancelled() {
        return UiPreviewExecutionResult::Cancelled;
    }
    let source = resolved.source.clone();
    send_progress("Preparing isolated worktrees…");

    // Phase 2: prepare worktrees.
    let work_config = config.clone();
    let work_source = source.clone();
    let prepared =
        match tokio::task::spawn_blocking(move || prepare_workspace(&work_config, &work_source))
            .await
        {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(error)) => return fail(redacted_error(&error)),
            Err(join_error) => return fail(redacted_error(&anyhow::anyhow!("{join_error}"))),
        };

    send_progress("Running UI preview…");
    // Phase 3: build the request and execute with timeout/cancellation.
    let build_result = {
        let config_base = config
            .config_base
            .clone()
            .unwrap_or_else(|| config.base.clone());
        let before_dir = prepared.before_dir.clone();
        let after_dir = prepared.after_dir.clone();
        let output_dir = prepared.output_dir.clone();
        let workspace_root = prepared.workspace_root.clone();
        let target_label_owned = prepared.target_label.clone();
        let changed_files_owned = prepared.changed_files.clone();
        let diff_text_owned = prepared.diff_text.clone();
        let source_owned = source.clone();
        let token_owned = run_token.clone();
        let timeout = config.timeout;
        tokio::task::spawn_blocking(move || -> Result<UiPreviewRequestParts> {
            let dirs = UiPreviewRequestDirs {
                before_dir: &before_dir,
                after_dir: &after_dir,
                output_dir: &output_dir,
                workspace_root: &workspace_root,
                target_label: &target_label_owned,
                changed_files: &changed_files_owned,
                diff_text: &diff_text_owned,
            };
            build_ui_preview_request(&config_base, &source_owned, &dirs, token_owned, timeout)
        })
        .await
    };
    let (mut request, harness, requested_model, requested_effort, target_label) = match build_result
    {
        Ok(Ok(parts)) => parts,
        Ok(Err(error)) => {
            prepared.cleanup();
            return fail(redacted_error(&error));
        }
        Err(join_error) => {
            prepared.cleanup();
            return fail(redacted_error(&anyhow::anyhow!("{join_error}")));
        }
    };
    let audit_request = Box::new(request.clone());
    let schema = request.output_schema.clone();
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    request.execution.output.event_sender = Some(sender);
    let execute = adapters.execute(request);
    tokio::pin!(execute);
    let deadline = tokio::time::sleep(config.timeout);
    tokio::pin!(deadline);
    let mut last_progress = Instant::now() - PROGRESS_THROTTLE;
    let mut events_open = true;
    enum End {
        Done(Box<Result<HarnessResponse, anyhow::Error>>),
        TimedOut,
        Cancelled,
    }
    let end = loop {
        tokio::select! {
            biased;
            _ = parent_token.cancelled() => break End::Cancelled,
            _ = &mut deadline => break End::TimedOut,
            response = &mut execute => break End::Done(Box::new(response)),
            maybe_event = events.recv(), if events_open => match maybe_event {
                Some(event) => {
                    if let Some(detail) = event_detail(&event)
                        && last_progress.elapsed() >= PROGRESS_THROTTLE
                    {
                        last_progress = Instant::now();
                        send_progress(&detail);
                    }
                }
                None => events_open = false,
            }
        }
    };
    let response = match end {
        End::Cancelled => {
            run_token.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut execute).await;
            prepared.cleanup();
            return UiPreviewExecutionResult::Cancelled;
        }
        End::TimedOut => {
            run_token.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut execute).await;
            prepared.cleanup();
            return UiPreviewExecutionResult::TimedOut;
        }
        End::Done(boxed) => match *boxed {
            Err(error) => {
                prepared.cleanup();
                if parent_token.is_cancelled() {
                    return UiPreviewExecutionResult::Cancelled;
                }
                return fail(redacted_error(&error));
            }
            Ok(response) => response,
        },
    };
    if parent_token.is_cancelled() {
        prepared.cleanup();
        return UiPreviewExecutionResult::Cancelled;
    }
    if response.user_question.is_some() {
        prepared.cleanup();
        return UiPreviewExecutionResult::Failed {
            message: "UI preview run asked an interactive question; it was not answered.".into(),
            response: Some(Box::new(response)),
            request: Some(audit_request),
        };
    }
    let parsed: UiChangesPreviewResult =
        match validate_direct_response(&response, &schema, &|output: &UiChangesPreviewResult| {
            validate_ui_changes_preview_result(output)
        }) {
            Ok(parsed) => parsed,
            Err(error) => {
                prepared.cleanup();
                return UiPreviewExecutionResult::Failed {
                    message: redacted_error(&error),
                    response: Some(Box::new(response)),
                    request: Some(audit_request),
                };
            }
        };
    finish_with_response(
        config,
        resolved,
        prepared,
        parsed,
        response,
        audit_request,
        harness,
        requested_model,
        requested_effort,
        target_label,
        started,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finish_with_response(
    config: UiPreviewRunConfig,
    resolved: ResolvedPreview,
    prepared: PreparedPreviewWorkspace,
    parsed: UiChangesPreviewResult,
    response: HarnessResponse,
    audit_request: Box<HarnessRequest>,
    harness: crate::workflows::types::HarnessKind,
    requested_model: Option<String>,
    requested_effort: Option<String>,
    target_label: String,
    started: Instant,
) -> UiPreviewExecutionResult {
    let preview_id = config.preview_id;
    if let Some(callback) = &config.progress_callback {
        callback("Saving preview images…".to_owned());
    }
    let usage_summary = build_usage_summary(
        preview_id,
        harness,
        requested_model,
        requested_effort,
        &response,
        started.elapsed(),
    );
    let base = config.base.clone();
    let mut keep_ids = config.keep_ids.clone();
    keep_ids.insert(preview_id);
    let cache_key = resolved.cache_key.clone();
    let diff_digest = resolved.diff_digest.clone();
    let prompt_hash = resolved.prompt_hash.clone();
    let role_fingerprint = resolved.role_fingerprint.clone();
    let source = resolved.source.clone();
    let saved = tokio::task::spawn_blocking(move || -> Result<UiPreviewRecord, String> {
        let changes = crate::ui_preview_store::ingest_images(
            &base,
            preview_id,
            &prepared.output_dir,
            &parsed,
        );
        let record = UiPreviewRecord {
            version: 1,
            id: preview_id,
            created_at: OffsetDateTime::now_utc(),
            cache_key,
            source,
            title: "UI Preview".into(),
            target_label,
            changed_files: prepared.changed_files.clone(),
            summary: parsed.summary,
            changes,
            usage: usage_summary,
            warnings: Vec::new(),
            diff_digest,
            prompt_hash,
            role_fingerprint,
        };
        let save_result =
            crate::ui_preview_store::save_preview(&base, &record).map_err(|e| redacted_error(&e));
        if save_result.is_ok() {
            let _ = crate::ui_preview_store::prune_old_previews(
                &base,
                &keep_ids,
                crate::ui_preview_store::UI_PREVIEW_MAX_RETAINED,
            );
        }
        prepared.cleanup();
        save_result.map(|()| record)
    })
    .await;
    match saved {
        Ok(Ok(record)) => UiPreviewExecutionResult::Completed {
            record: Box::new(record),
            cache_hit: false,
            response: Some(Box::new(response)),
            request: Some(audit_request),
        },
        Ok(Err(message)) => UiPreviewExecutionResult::Failed {
            message,
            response: Some(Box::new(response)),
            request: Some(audit_request),
        },
        Err(join_error) => UiPreviewExecutionResult::Failed {
            message: redacted_error(&anyhow::anyhow!("{join_error}")),
            response: Some(Box::new(response)),
            request: Some(audit_request),
        },
    }
}

fn prepare_workspace(
    config: &UiPreviewRunConfig,
    source: &UiPreviewSourceSpec,
) -> Result<PreparedPreviewWorkspace> {
    if let Some(patch_input) = &config.patch_input {
        crate::ui_preview_store::prepare_preview_workspace_for_patch(
            &config.base,
            config.preview_id,
            &patch_input.repo_root,
            patch_input.base_rev.as_deref(),
            &patch_input.patch,
            &patch_input.target_label,
        )
    } else {
        crate::ui_preview_store::prepare_preview_workspace(&config.base, config.preview_id, source)
    }
}
