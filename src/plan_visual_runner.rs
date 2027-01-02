//! Standalone headless runner for Plan Visual Summaries. Reuses
//! `HarnessRole::UiPreview` with `StepArtifactFormat::Markdown` inside a
//! strictly isolated disposable workspace containing only `./plan.md` and
//! `./images/`. All disk and harness I/O run here off the TUI UI thread.
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use camino::{Utf8Path, Utf8PathBuf};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::harness_adapters::{
    HarnessAdapterMap, HarnessExecution, HarnessExecutionControl, HarnessExecutionOutput,
    HarnessExecutionWorkspace, HarnessOutput, HarnessRequest, HarnessResponse,
};
use crate::harness_config::{HarnessProfile, ProjectEnvironmentConfig, effective_profile_for_role};
use crate::hashing::sha256_hex;
use crate::log_redaction::redact_transcript_text;
use crate::plan_visual_store::{
    PLAN_VISUAL_MAX_RETAINED, PlanVisualRecord, PreparedPlanVisualWorkspace,
};
use crate::prompt_catalog::{PromptCatalog, PromptValues, prompt_content_hash};
use crate::runtime_config::load_validated_forgra_config;
use crate::ui_preview_runner::{build_usage_summary, event_detail, redacted_error};
use crate::workflows::types::{
    HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, StepMode,
};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(250);

pub type PlanVisualProgressCallback = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct PlanVisualRunConfig {
    pub base: Utf8PathBuf,
    /// Optional config/catalog root when distinct from storage `base`
    /// (for example a workflow task targeting a separate `--repo`).
    pub config_base: Option<Utf8PathBuf>,
    pub visual_id: Uuid,
    pub plan_markdown: String,
    pub timeout: Duration,
    pub keep_ids: BTreeSet<Uuid>,
    pub token: CancellationToken,
    pub force_rerun: bool,
    /// When `false` (non-owning read-only TUI instance), checks the on-disk
    /// cache and returns `CacheMissReadOnly` without writing or spawning a
    /// harness.
    pub allow_generate: bool,
    pub progress_callback: Option<PlanVisualProgressCallback>,
}

pub enum PlanVisualExecutionResult {
    Completed {
        record: Box<PlanVisualRecord>,
        cache_hit: bool,
    },
    CacheMissReadOnly,
    Failed {
        message: String,
    },
    TimedOut,
    Cancelled,
}

struct PlanVisualRequestSpec {
    config_base: Utf8PathBuf,
    project_environment: ProjectEnvironmentConfig,
    profile: HarnessProfile,
    prompt: String,
}

struct ResolvedPlanVisual {
    spec: Option<PlanVisualRequestSpec>,
    cache_key: String,
    plan_digest: String,
    prompt_hash: String,
    role_fingerprint: String,
    cached: Option<PlanVisualRecord>,
}

fn effective_config_base(base: &Utf8Path, config_base: Option<&Utf8Path>) -> Utf8PathBuf {
    match config_base {
        Some(target) if target != base => {
            if crate::artifacts::forgra_root(target).exists() {
                target.to_owned()
            } else {
                crate::git::discover_forgra_state_root(target)
                    .ok()
                    .flatten()
                    .filter(|root| crate::artifacts::forgra_root(root).exists())
                    .unwrap_or_else(|| base.to_owned())
            }
        }
        Some(target) => target.to_owned(),
        None => base.to_owned(),
    }
}

fn resolve_plan_visual(
    config: &PlanVisualRunConfig,
) -> std::result::Result<ResolvedPlanVisual, String> {
    let base = &config.base;
    let config_base = effective_config_base(base, config.config_base.as_deref());
    let forg_config = load_validated_forgra_config(&config_base).map_err(|e| redacted_error(&e))?;
    let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(&config_base);
    let profile = effective_profile_for_role(&forg_config, &catalog, HarnessRole::UiPreview);
    let role_fingerprint = format!(
        "{}|{:?}|{:?}",
        profile.harness.harness_id(),
        profile.model,
        profile.effort
    );
    let prompt_catalog =
        PromptCatalog::load_from_owner(&config_base).map_err(|e| redacted_error(&e))?;
    let prompt_hash = prompt_catalog
        .entry("tui.plan_visual_summary")
        .map(|entry| prompt_content_hash(&entry.effective_template))
        .unwrap_or_default();
    let plan_digest = sha256_hex(config.plan_markdown.as_bytes());
    let cache_key =
        crate::plan_visual_store::compute_cache_key(&plan_digest, &prompt_hash, &role_fingerprint);
    let cached = if config.force_rerun {
        None
    } else {
        crate::plan_visual_store::find_cached_summary(base, &cache_key)
    };
    // Render the prompt from the exact PromptCatalog snapshot whose hash keyed
    // this run so cache_key/prompt_hash/role_fingerprint stay consistent with
    // the executed request without re-reading disk in Phase 3.
    let spec = if cached.is_none() && config.allow_generate {
        let prompt = prompt_catalog
            .render("tui.plan_visual_summary", None, &PromptValues::new())
            .map_err(|e| redacted_error(&e))?;
        Some(PlanVisualRequestSpec {
            config_base,
            project_environment: forg_config.project_environment,
            profile,
            prompt,
        })
    } else {
        None
    };
    Ok(ResolvedPlanVisual {
        spec,
        cache_key,
        plan_digest,
        prompt_hash,
        role_fingerprint,
        cached,
    })
}

fn build_plan_visual_request(
    spec: PlanVisualRequestSpec,
    workspace_root: &Utf8Path,
    images_dir: &Utf8Path,
    token: CancellationToken,
    timeout: Duration,
) -> Result<HarnessRequest> {
    let harness = spec.profile.harness;
    let options = spec.profile.harness_options();
    let env = crate::project_environment::resolve_project_environment(
        workspace_root,
        &spec.project_environment,
    )
    .environment;
    crate::harness_adapters::approval::verify_workspace(workspace_root, workspace_root)?;
    let owner = if harness == HarnessKind::Codex {
        Some(
            crate::codex_process_pool::CodexProcessPool::new()
                .acquire_owner_with_environment(workspace_root, env.clone())?,
        )
    } else {
        None
    };
    let mut workspace = HarnessExecutionWorkspace::new(owner, Some(workspace_root.to_owned()), env);
    workspace.catalog_root = Some(spec.config_base);
    workspace.verified_implementation = true;
    workspace.extra_writable_roots = vec![images_dir.to_owned()];
    let execution = HarnessExecution::new(
        HarnessExecutionControl::new(token, 1),
        HarnessExecutionOutput::default(),
        workspace,
    );
    Ok(HarnessRequest {
        harness,
        harness_role: Some(HarnessRole::UiPreview),
        step_id: "tui_plan_visual_summary".into(),
        skill: None,
        skill_source: None,
        prompt: spec.prompt,
        image_attachments: Vec::new(),
        cwd: workspace_root.to_owned(),
        output_schema: serde_json::Value::Null,
        output_format: StepArtifactFormat::Markdown,
        timeout,
        mode: StepMode::Mutating,
        permission: PermissionPosture::WorkspaceWrite,
        options,
        execution,
    })
}

/// Run a Plan Visual Summary headlessly. Disposable `workspace/` cleanup runs
/// unconditionally on every exit path (success, error, timeout, cancellation,
/// interactive question).
pub async fn run_plan_visual_headless(
    adapters: HarnessAdapterMap,
    config: PlanVisualRunConfig,
) -> PlanVisualExecutionResult {
    let started = Instant::now();
    let parent_token = config.token.clone();
    let run_token = parent_token.child_token();
    let progress = config.progress_callback.clone();
    let send_progress = |detail: &str| {
        if let Some(callback) = &progress {
            callback(redact_transcript_text(detail));
        }
    };
    let fail = |message: String| PlanVisualExecutionResult::Failed { message };

    // Phase 1: resolve cache key, profile, and prompt without creating a workspace.
    let phase_config = config.clone();
    let mut resolved =
        match tokio::task::spawn_blocking(move || resolve_plan_visual(&phase_config)).await {
            Ok(Ok(resolved)) => resolved,
            Ok(Err(message)) => return fail(message),
            Err(join_error) => return fail(redacted_error(&anyhow::anyhow!("{join_error}"))),
        };
    if parent_token.is_cancelled() {
        return PlanVisualExecutionResult::Cancelled;
    }
    if !config.force_rerun
        && let Some(cached) = resolved.cached.take()
    {
        return PlanVisualExecutionResult::Completed {
            record: Box::new(cached),
            cache_hit: true,
        };
    }
    if !config.allow_generate {
        return PlanVisualExecutionResult::CacheMissReadOnly;
    }
    let Some(spec) = resolved.spec.take() else {
        return fail("Missing plan visual summary prompt.".into());
    };

    // Phase 2: prepare strictly isolated disposable workspace.
    send_progress("Preparing isolated workspace…");
    let work_base = config.base.clone();
    let work_id = config.visual_id;
    let work_markdown = config.plan_markdown.clone();
    let prepared = match tokio::task::spawn_blocking(move || {
        crate::plan_visual_store::prepare_workspace(&work_base, work_id, &work_markdown)
    })
    .await
    {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => return fail(redacted_error(&error)),
        Err(join_error) => return fail(redacted_error(&anyhow::anyhow!("{join_error}"))),
    };
    if parent_token.is_cancelled() {
        prepared.cleanup();
        return PlanVisualExecutionResult::Cancelled;
    }

    // Phase 3: build request from the Phase-1 resolved snapshot and execute with timeout/cancellation.
    send_progress("Generating visual summary…");
    let harness = spec.profile.harness;
    let requested_model = spec.profile.model.clone();
    let requested_effort = spec.profile.effort.clone();
    let build_result = {
        let workspace_root = prepared.workspace_root.clone();
        let images_dir = prepared.images_dir.clone();
        let token_owned = run_token.clone();
        let timeout = config.timeout;
        tokio::task::spawn_blocking(move || {
            build_plan_visual_request(spec, &workspace_root, &images_dir, token_owned, timeout)
        })
        .await
    };
    let mut request = match build_result {
        Ok(Ok(request)) => request,
        Ok(Err(error)) => {
            prepared.cleanup();
            return fail(redacted_error(&error));
        }
        Err(join_error) => {
            prepared.cleanup();
            return fail(redacted_error(&anyhow::anyhow!("{join_error}")));
        }
    };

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
            return PlanVisualExecutionResult::Cancelled;
        }
        End::TimedOut => {
            run_token.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut execute).await;
            prepared.cleanup();
            return PlanVisualExecutionResult::TimedOut;
        }
        End::Done(boxed) => match *boxed {
            Err(error) => {
                prepared.cleanup();
                if parent_token.is_cancelled() {
                    return PlanVisualExecutionResult::Cancelled;
                }
                return fail(redacted_error(&error));
            }
            Ok(response) => response,
        },
    };
    if parent_token.is_cancelled() {
        prepared.cleanup();
        return PlanVisualExecutionResult::Cancelled;
    }
    if response.user_question.is_some() {
        prepared.cleanup();
        return fail("Visual summary asked an interactive question; it was not answered.".into());
    }
    let raw_markdown = match &response.output {
        Some(HarnessOutput::Markdown(text)) if !text.trim().is_empty() => text.clone(),
        _ => response.stdout.trim().to_owned(),
    };
    if raw_markdown.trim().is_empty() {
        prepared.cleanup();
        return fail("Visual summary produced an empty response.".into());
    }

    finish_with_response(
        config,
        resolved,
        prepared,
        raw_markdown,
        response,
        harness,
        requested_model,
        requested_effort,
        started,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finish_with_response(
    config: PlanVisualRunConfig,
    resolved: ResolvedPlanVisual,
    prepared: PreparedPlanVisualWorkspace,
    raw_markdown: String,
    response: HarnessResponse,
    harness: HarnessKind,
    requested_model: Option<String>,
    requested_effort: Option<String>,
    started: Instant,
) -> PlanVisualExecutionResult {
    let visual_id = config.visual_id;
    if let Some(callback) = &config.progress_callback {
        callback("Validating generated diagrams…".to_owned());
    }
    let usage_summary = build_usage_summary(
        visual_id,
        harness,
        requested_model,
        requested_effort,
        &response,
        started.elapsed(),
    );
    let base = config.base.clone();
    let token = config.token.clone();
    let mut keep_ids = config.keep_ids.clone();
    keep_ids.insert(visual_id);
    let cache_key = resolved.cache_key;
    let plan_digest = resolved.plan_digest;
    let prompt_hash = resolved.prompt_hash;
    let role_fingerprint = resolved.role_fingerprint;
    enum SaveOutcome {
        Saved(Box<PlanVisualRecord>),
        Cancelled,
        Failed(String),
    }
    let saved = tokio::task::spawn_blocking(move || -> SaveOutcome {
        if token.is_cancelled() {
            prepared.cleanup();
            return SaveOutcome::Cancelled;
        }
        let ingested = crate::plan_visual_store::ingest_markdown_images(
            &base,
            visual_id,
            &prepared.images_dir,
            &raw_markdown,
        );
        if token.is_cancelled() {
            prepared.cleanup();
            return SaveOutcome::Cancelled;
        }
        let record = PlanVisualRecord {
            version: 1,
            id: visual_id,
            created_at: OffsetDateTime::now_utc(),
            cache_key,
            plan_digest,
            prompt_hash,
            role_fingerprint,
            markdown: ingested.markdown,
            images: ingested.images,
            warnings: ingested.warnings,
            usage: usage_summary,
        };
        let save_result =
            crate::plan_visual_store::save_summary(&base, &record).map_err(|e| redacted_error(&e));
        if save_result.is_ok() {
            let _ = crate::plan_visual_store::prune_old_summaries(
                &base,
                &keep_ids,
                PLAN_VISUAL_MAX_RETAINED,
            );
        }
        prepared.cleanup();
        match save_result {
            Ok(()) => SaveOutcome::Saved(Box::new(record)),
            Err(message) => SaveOutcome::Failed(message),
        }
    })
    .await;
    match saved {
        Ok(SaveOutcome::Saved(record)) => PlanVisualExecutionResult::Completed {
            record,
            cache_hit: false,
        },
        Ok(SaveOutcome::Cancelled) => PlanVisualExecutionResult::Cancelled,
        Ok(SaveOutcome::Failed(message)) => PlanVisualExecutionResult::Failed { message },
        Err(join_error) => PlanVisualExecutionResult::Failed {
            message: redacted_error(&anyhow::anyhow!("{join_error}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_adapters::{
        HarnessAdapter, HarnessQuestionKind, HarnessResponse, HarnessStreamEvent,
        HarnessUserQuestion,
    };
    use crate::test_support::temp_utf8_dir;
    use async_trait::async_trait;
    use std::fs;
    use std::io::Cursor;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn png_bytes() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(12, 8, image::Rgba([30, 120, 210, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    enum FakeBehavior {
        Success { secret_progress: String },
        Slow(Duration),
        Fail(String),
        AskQuestion,
    }

    struct FakeVisualAdapter {
        calls: Arc<AtomicUsize>,
        seen_requests: Arc<Mutex<Vec<String>>>,
        behavior: FakeBehavior,
    }

    #[async_trait]
    impl HarnessAdapter for FakeVisualAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(request.harness_role, Some(HarnessRole::UiPreview));
            assert_eq!(request.output_format, StepArtifactFormat::Markdown);
            assert_eq!(request.mode, StepMode::Mutating);
            assert_eq!(request.permission, PermissionPosture::WorkspaceWrite);
            assert_eq!(
                request.execution.workspace.extra_writable_roots,
                vec![request.cwd.join("images")]
            );
            // Verify workspace contains strictly plan.md and images/.
            let mut entries: Vec<String> = fs::read_dir(&request.cwd)?
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            entries.sort();
            assert_eq!(entries, vec!["images".to_owned(), "plan.md".to_owned()]);
            let staged_plan = fs::read_to_string(request.cwd.join("plan.md"))?;
            self.seen_requests.lock().unwrap().push(staged_plan);

            match &self.behavior {
                FakeBehavior::Success { secret_progress } => {
                    if let Some(tx) = &request.execution.output.event_sender {
                        let _ = tx.send(HarnessStreamEvent::Stdout {
                            step_id: request.step_id.clone(),
                            chunk: format!("Rendering with token {secret_progress}\n"),
                        });
                    }
                    fs::write(request.cwd.join("images").join("arch.png"), png_bytes())?;
                    Ok(HarnessResponse {
                        output: Some(HarnessOutput::Markdown(
                            "## TL;DR\nVisual overview.\n\n![Architecture](images/arch.png)\n"
                                .into(),
                        )),
                        stdout: String::new(),
                        stderr: String::new(),
                        final_prompt: None,
                        user_question: None,
                        usage: Default::default(),
                        request_usage: Vec::new(),
                        actual_invocation: None,
                    })
                }
                FakeBehavior::Slow(delay) => {
                    tokio::select! {
                        _ = request.execution.control.cancellation_token.cancelled() => {
                            anyhow::bail!("cancelled")
                        }
                        _ = tokio::time::sleep(*delay) => {
                            Ok(HarnessResponse {
                                output: Some(HarnessOutput::Markdown("## TL;DR\nLate".into())),
                                stdout: String::new(),
                                stderr: String::new(),
                                final_prompt: None,
                                user_question: None,
                                usage: Default::default(),
                                request_usage: Vec::new(),
                                actual_invocation: None,
                            })
                        }
                    }
                }
                FakeBehavior::Fail(msg) => anyhow::bail!("{msg}"),
                FakeBehavior::AskQuestion => Ok(HarnessResponse {
                    output: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    user_question: Some(
                        HarnessUserQuestion {
                            explain: None,
                            question: "Which palette?".into(),
                            options: Vec::new(),
                            kind: HarnessQuestionKind::Clarification,
                            restored_indices: Vec::new(),
                        }
                        .into(),
                    ),
                    usage: Default::default(),
                    request_usage: Vec::new(),
                    actual_invocation: None,
                }),
            }
        }
    }

    fn adapters_with(adapter: Arc<dyn HarnessAdapter>) -> HarnessAdapterMap {
        let mut map = HarnessAdapterMap::default();
        for harness in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
            HarnessKind::Claude,
            HarnessKind::Copilot,
            HarnessKind::Muse,
        ] {
            map.insert(harness, Arc::clone(&adapter));
        }
        map
    }

    fn write_claude_ui_preview_config(root: &Utf8Path) {
        let dir = crate::artifacts::forgra_root(root);
        fs::create_dir_all(&dir).unwrap();
        let cfg = serde_json::json!({
            "harness_profiles": {
                "ui_preview_profile": {
                    "harness": "claude",
                    "model": "claude-test"
                }
            },
            "roles": {
                "ui_preview": "ui_preview_profile"
            }
        });
        fs::write(
            dir.join("config.json"),
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn plan_visual_runner_executes_caches_redacts_and_honors_read_only() {
        let (_temp, root) = temp_utf8_dir();
        write_claude_ui_preview_config(&root);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let secret = "ghp_1234567890abcdefghijklmnopqrstuvwxyzABCD";
        let adapters = adapters_with(Arc::new(FakeVisualAdapter {
            calls: Arc::clone(&calls),
            seen_requests: Arc::clone(&seen),
            behavior: FakeBehavior::Success {
                secret_progress: secret.into(),
            },
        }));

        // Read-only cache miss creates no workspace or summary.
        let ro_miss = run_plan_visual_headless(
            adapters.clone(),
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: Uuid::new_v4(),
                plan_markdown: "# Plan Alpha\n".into(),
                timeout: Duration::from_secs(30),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: false,
                allow_generate: false,
                progress_callback: None,
            },
        )
        .await;
        assert!(matches!(
            ro_miss,
            PlanVisualExecutionResult::CacheMissReadOnly
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(!crate::artifacts::plan_visuals_root(&root).exists());

        // Fresh run generates, saves, redacts progress, and cleans workspace/.
        let progress_lines = Arc::new(Mutex::new(Vec::new()));
        let progress_sink = Arc::clone(&progress_lines);
        let visual_id = Uuid::new_v4();
        let fresh = run_plan_visual_headless(
            adapters.clone(),
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id,
                plan_markdown: "# Plan Alpha\n".into(),
                timeout: Duration::from_secs(30),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: false,
                allow_generate: true,
                progress_callback: Some(Arc::new(move |line| {
                    progress_sink.lock().unwrap().push(line);
                })),
            },
        )
        .await;
        let PlanVisualExecutionResult::Completed { record, cache_hit } = fresh else {
            panic!("expected completed fresh plan visual summary");
        };
        assert!(!cache_hit);
        assert_eq!(record.id, visual_id);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(record.images.len(), 1);
        assert!(matches!(
            &record.images[0],
            crate::plan_visual_store::PlanVisualImageSlot::Available(_)
        ));
        assert!(
            !crate::artifacts::plan_visual_dir(&root, visual_id)
                .join("workspace")
                .exists()
        );
        {
            let recorded_progress = progress_lines.lock().unwrap();
            assert!(
                recorded_progress.iter().all(|line| !line.contains(secret)),
                "progress lines must redact secrets: {recorded_progress:?}"
            );
        }

        // Read-only cache hit succeeds without invoking the adapter!
        let ro_hit = run_plan_visual_headless(
            adapters.clone(),
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: Uuid::new_v4(),
                plan_markdown: "# Plan Alpha\n".into(),
                timeout: Duration::from_secs(30),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: false,
                allow_generate: false,
                progress_callback: None,
            },
        )
        .await;
        let PlanVisualExecutionResult::Completed {
            record: cached_record,
            cache_hit,
        } = ro_hit
        else {
            panic!("expected read-only cache hit");
        };
        assert!(cache_hit);
        assert_eq!(cached_record.id, visual_id);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Prompt override invalidates cache.
        let mut catalog = PromptCatalog::load_from_owner(&root).unwrap();
        catalog
            .save_override(
                "tui.plan_visual_summary",
                "Custom prompt for ./plan.md -> ./images/.".into(),
                Vec::new(),
            )
            .unwrap();
        let after_override = run_plan_visual_headless(
            adapters,
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: Uuid::new_v4(),
                plan_markdown: "# Plan Alpha\n".into(),
                timeout: Duration::from_secs(30),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: false,
                allow_generate: true,
                progress_callback: None,
            },
        )
        .await;
        assert!(matches!(
            after_override,
            PlanVisualExecutionResult::Completed {
                cache_hit: false,
                ..
            }
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn plan_visual_runner_handles_timeout_cancel_question_and_redacted_error() {
        let (_temp, root) = temp_utf8_dir();
        write_claude_ui_preview_config(&root);

        // Timeout cleans up workspace.
        let timeout_id = Uuid::new_v4();
        let slow_adapters = adapters_with(Arc::new(FakeVisualAdapter {
            calls: Arc::new(AtomicUsize::new(0)),
            seen_requests: Arc::new(Mutex::new(Vec::new())),
            behavior: FakeBehavior::Slow(Duration::from_secs(10)),
        }));
        let timed_out = run_plan_visual_headless(
            slow_adapters.clone(),
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: timeout_id,
                plan_markdown: "# Slow Plan\n".into(),
                timeout: Duration::from_millis(80),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: true,
                allow_generate: true,
                progress_callback: None,
            },
        )
        .await;
        assert!(matches!(timed_out, PlanVisualExecutionResult::TimedOut));
        assert!(!crate::artifacts::plan_visual_dir(&root, timeout_id).exists());

        // Cancellation cleans up workspace.
        let cancel_id = Uuid::new_v4();
        let token = CancellationToken::new();
        let cancel_trigger = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel_trigger.cancel();
        });
        let cancelled = run_plan_visual_headless(
            slow_adapters,
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: cancel_id,
                plan_markdown: "# Cancel Plan\n".into(),
                timeout: Duration::from_secs(10),
                keep_ids: BTreeSet::new(),
                token,
                force_rerun: true,
                allow_generate: true,
                progress_callback: None,
            },
        )
        .await;
        assert!(matches!(cancelled, PlanVisualExecutionResult::Cancelled));
        assert!(!crate::artifacts::plan_visual_dir(&root, cancel_id).exists());

        // Failure redacts secrets and cleans up workspace.
        let secret = "ghp_1234567890abcdefghijklmnopqrstuvwxyzABCD";
        let fail_id = Uuid::new_v4();
        let fail_adapters = adapters_with(Arc::new(FakeVisualAdapter {
            calls: Arc::new(AtomicUsize::new(0)),
            seen_requests: Arc::new(Mutex::new(Vec::new())),
            behavior: FakeBehavior::Fail(format!("auth failed with {secret}")),
        }));
        let failed = run_plan_visual_headless(
            fail_adapters,
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: fail_id,
                plan_markdown: "# Fail Plan\n".into(),
                timeout: Duration::from_secs(10),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: true,
                allow_generate: true,
                progress_callback: None,
            },
        )
        .await;
        let PlanVisualExecutionResult::Failed { message } = failed else {
            panic!("expected failure");
        };
        assert!(
            !message.contains(secret),
            "secret leaked in error: {message}"
        );
        assert!(!crate::artifacts::plan_visual_dir(&root, fail_id).exists());

        // Interactive question fails cleanly and cleans up workspace.
        let question_id = Uuid::new_v4();
        let q_adapters = adapters_with(Arc::new(FakeVisualAdapter {
            calls: Arc::new(AtomicUsize::new(0)),
            seen_requests: Arc::new(Mutex::new(Vec::new())),
            behavior: FakeBehavior::AskQuestion,
        }));
        let asked = run_plan_visual_headless(
            q_adapters,
            PlanVisualRunConfig {
                base: root.clone(),
                config_base: None,
                visual_id: question_id,
                plan_markdown: "# Question Plan\n".into(),
                timeout: Duration::from_secs(10),
                keep_ids: BTreeSet::new(),
                token: CancellationToken::new(),
                force_rerun: true,
                allow_generate: true,
                progress_callback: None,
            },
        )
        .await;
        assert!(matches!(
            asked,
            PlanVisualExecutionResult::Failed { message } if message.contains("interactive question")
        ));
        assert!(!crate::artifacts::plan_visual_dir(&root, question_id).exists());
    }
}
