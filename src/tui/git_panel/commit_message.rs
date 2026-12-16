use super::*;

const GENERATED_COMMIT_DIFF_LIMIT: usize = 16_000;
const UNTRACKED_PREVIEW_LIMIT: u64 = 4_000;

impl TuiApp {
    pub(in crate::tui) fn start_generated_commit_message(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if self.generated_commit_message_pending {
            self.status_message = Some("commit message generation already in progress".to_owned());
            return;
        }
        self.error_message = None;
        if tokio::runtime::Handle::try_current().is_err() {
            self.error_message =
                Some("commit-message generation requires the TUI async runtime".to_owned());
            return;
        }
        self.generated_commit_message_pending = true;
        self.status_message = Some("generating commit message".to_owned());
        let base = self.git_base_dir().to_path_buf();
        let adapters = self
            .generated_commit_message_adapters
            .clone()
            .unwrap_or_else(HarnessAdapterMap::real);
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = generate_git_commit_prefill(&base, adapters)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(TuiMessage::GeneratedCommitMessage { result });
        });
    }

    pub(in crate::tui) fn apply_generated_commit_prefill(
        &mut self,
        prefill: GeneratedGitCommitPrefill,
    ) {
        let composer = if let Some((_, dashboard)) = &mut self.chat_composer {
            dashboard
        } else {
            self.focus_pane = FocusPane::Composer;
            &mut self.composer
        };
        composer.set_prompt(prefill.command);
        composer.slash_completion = None;
        composer.file_completion = None;
        composer.reset_caret_blink();
        composer.focus = ComposerFocus::Prompt;
        self.status_message = Some(if prefill.warnings.is_empty() {
            match prefill.scope {
                GeneratedCommitScope::Staged => "generated commit message for staged changes",
                GeneratedCommitScope::AllChanges => "generated commit message for all changes",
            }
            .to_owned()
        } else {
            prefill.warnings.join(" ")
        });
    }
}

pub(in crate::tui) async fn generate_git_commit_prefill(
    base: &Utf8Path,
    adapters: HarnessAdapterMap,
) -> Result<GeneratedGitCommitPrefill> {
    let repo = GitRepo::require(base)?;
    crate::runtime_config::check_repo_launch_harness_settings(&repo.root, &repo.root)?;
    let scope = git_commit_generation_scope(&repo.root)?;
    let config = crate::harness_config::load_validated_forgra_config(&repo.root)?;
    let (model_catalog, _model_catalog_warning) =
        crate::harness_catalog::load_tui_model_catalog(&repo.root);
    let profile = crate::harness_config::effective_profile_for_role(
        &config,
        &model_catalog,
        HarnessRole::Git,
    );
    let project_environment = crate::project_environment::resolve_project_environment(
        &repo.root,
        &config.project_environment,
    )
    .environment;
    let bounded_diff = truncate_for_prompt(&scope.diff, GENERATED_COMMIT_DIFF_LIMIT);
    let changed_files = scope.files.join("\n");
    let commit_context = format!(
        "Scope: {}\nUntrusted changed paths:\n{}\n\nUntrusted diff:\n{}",
        scope.label(),
        changed_files,
        bounded_diff
    );
    let prompt = PromptCatalog::load_for_target(&repo.root)?.render(
        "tui.git.commit_generation",
        None,
        &crate::prompt_catalog::PromptValues::new()
            .with("commit_context", commit_context)
            .with("scope", scope.label())
            .with("changed_files", changed_files)
            .with("diff", bounded_diff),
    )?;
    let (warnings_tx, mut warnings_rx) = mpsc::unbounded_channel();
    let request = HarnessRequest {
        harness: profile.harness,
        harness_role: Some(HarnessRole::Git),
        step_id: "tui_commit_message".to_owned(),
        skill: None,
        skill_source: None,
        prompt: prompt.clone(),
        image_attachments: Vec::new(),
        cwd: repo.root.clone(),
        output_schema: crate::structured_output::normalize_schema(serde_json::to_value(
            schemars::schema_for!(crate::queue::QueueCommitMessage),
        )?)?,
        output_format: StepArtifactFormat::Json,
        timeout: Duration::ZERO,
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: profile.harness_options(),
        execution: HarnessExecution::new(
            HarnessExecutionControl::default(),
            HarnessExecutionOutput {
                effort_warnings: Some(warnings_tx),
                ..Default::default()
            },
            HarnessExecutionWorkspace::new(None, None, project_environment),
        ),
    };
    let message =
        crate::structured_output::execute_direct_v2::<crate::queue::QueueCommitMessage, _>(
            &adapters,
            request,
            &prompt,
            |message| normalize_git_commit_message(message.clone()).map(|_| ()),
        )
        .await
        .with_context(|| "generating commit message")?
        .parsed;
    let message = normalize_git_commit_message(message)?;
    let command = generated_commit_command(scope.kind, &message);
    let mut warnings = Vec::new();
    while let Ok(note) = warnings_rx.try_recv() {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
    Ok(GeneratedGitCommitPrefill {
        warnings,
        scope: scope.kind,
        message,
        command,
    })
}

#[derive(Debug)]
struct GitCommitGenerationScope {
    kind: GeneratedCommitScope,
    files: Vec<String>,
    diff: String,
}

impl GitCommitGenerationScope {
    fn label(&self) -> &'static str {
        match self.kind {
            GeneratedCommitScope::Staged => "staged changes",
            GeneratedCommitScope::AllChanges => "all changes",
        }
    }
}

fn git_commit_generation_scope(base: &Utf8Path) -> Result<GitCommitGenerationScope> {
    let staged_files = git_lines(base, &["diff", "--cached", "--name-only"])?;
    if !staged_files.is_empty() {
        let diff = git_string(base, &["diff", "--cached", "--"])?;
        return Ok(GitCommitGenerationScope {
            kind: GeneratedCommitScope::Staged,
            files: staged_files,
            diff,
        });
    }

    let tracked_files = git_lines(base, &["diff", "--name-only"])?;
    let untracked_files = git_lines(base, &["ls-files", "--others", "--exclude-standard"])?;
    let files = dedupe_paths(
        tracked_files
            .iter()
            .chain(untracked_files.iter())
            .cloned()
            .collect(),
    );
    if files.is_empty() {
        bail!("no changes available for commit-message generation");
    }
    let mut diff = git_string(base, &["diff", "--"])?;
    if !untracked_files.is_empty() {
        if !diff.trim().is_empty() {
            diff.push_str("\n\n");
        }
        diff.push_str("Untracked file previews:\n");
        diff.push_str(&untracked_previews(base, &untracked_files));
    }
    Ok(GitCommitGenerationScope {
        kind: GeneratedCommitScope::AllChanges,
        files,
        diff,
    })
}

fn git_string(base: &Utf8Path, args: &[&str]) -> Result<String> {
    Ok(crate::git::run_git_checked_at(base, args)?.stdout)
}

fn git_lines(base: &Utf8Path, args: &[&str]) -> Result<Vec<String>> {
    Ok(git_string(base, args)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

fn untracked_previews(base: &Utf8Path, files: &[String]) -> String {
    files
        .iter()
        .map(|file| {
            let path = base.join(file);
            let preview = match fs::metadata(&path) {
                Ok(metadata) if metadata.is_dir() => "[directory preview unavailable]".to_owned(),
                Ok(metadata) if metadata.len() > UNTRACKED_PREVIEW_LIMIT => format!(
                    "[file too large to preview: {} bytes, limit {} bytes]",
                    metadata.len(),
                    UNTRACKED_PREVIEW_LIMIT
                ),
                Ok(_) => fs::read_to_string(&path)
                    .unwrap_or_else(|error| format!("[file preview unavailable: {error}]")),
                Err(error) => format!("[file preview unavailable: {error}]"),
            };
            format!("--- {file}\n{preview}")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn normalize_git_commit_message(
    message: crate::queue::QueueCommitMessage,
) -> Result<crate::queue::QueueCommitMessage> {
    crate::workflows::types::validate_commit_message_contract(&message)
        .map_err(anyhow::Error::msg)?;
    Ok(message)
}

pub(in crate::tui) fn generated_commit_command(
    scope: GeneratedCommitScope,
    message: &crate::queue::QueueCommitMessage,
) -> String {
    let mut args = vec!["/git".to_owned(), "commit".to_owned()];
    if scope == GeneratedCommitScope::AllChanges {
        args.push("--stage-all".to_owned());
    }
    args.push("-m".to_owned());
    args.push(quote_git_arg(&message.subject));
    if let Some(body) = message.body.as_deref() {
        args.push("-m".to_owned());
        args.push(quote_git_arg(body));
    }
    args.join(" ")
}

fn quote_git_arg(value: &str) -> String {
    shell_words::quote(value).into_owned()
}

fn truncate_for_prompt(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut truncated = text
        .char_indices()
        .take_while(|(index, _)| *index < limit)
        .map(|(_, ch)| ch)
        .collect::<String>();
    truncated.push_str("\n\n[diff truncated]");
    truncated
}
