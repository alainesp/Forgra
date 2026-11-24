use super::*;
use crate::antigravity_limits::{Bucket, Model, Snapshot};
use crate::task_runner::resolved_step_harness_options;

#[derive(Default)]
pub(in crate::tui) struct AntigravityLimits {
    models: Vec<Option<String>>,
    composer_graph: Option<ComposerGraph>,
    composer_repo_settings: Option<(crate::harness_config::ForgraConfig, HarnessCatalog)>,
    running: BTreeMap<Uuid, Vec<Option<String>>>,
    sample: Option<QuotaSample>,
    pending: bool,
    next_refresh: Option<Instant>,
    error: Option<String>,
}

struct ComposerGraph {
    workflow: String,
    prompt: String,
    target: String,
    graph: Option<WorkflowGraph>,
}

struct QuotaSample {
    model: Option<Model>,
    groups: BTreeMap<String, BTreeMap<String, QuotaWindow>>,
    sampled_at: i64,
}

struct QuotaWindow {
    remaining: QuotaBalance,
    resets_at: Option<i64>,
}

enum QuotaBalance {
    Numeric(String),
    Status(&'static str),
}

impl QuotaBalance {
    fn text(&self) -> &str {
        match self {
            Self::Numeric(value) => value,
            Self::Status(status) => status,
        }
    }

    fn padded(&self, width: usize) -> String {
        match self {
            Self::Numeric(value) => format!("{value:>width$}"),
            Self::Status(status) => pad_display_width(status, width),
        }
    }
}

impl QuotaWindow {
    fn new(bucket: Bucket, sampled_at: i64) -> Self {
        let remaining = if bucket.disabled {
            QuotaBalance::Status("disabled")
        } else if let Some(fraction) = bucket.remaining_fraction {
            QuotaBalance::Numeric(format!("{:.0}%", (fraction * 100.0).clamp(0.0, 100.0)))
        } else if let Some(amount) = bucket.remaining_amount {
            QuotaBalance::Numeric(amount.to_string())
        } else {
            QuotaBalance::Status("unavailable")
        };
        Self {
            remaining,
            resets_at: bucket.resets_at(sampled_at),
        }
    }

    fn balance(&self, now: i64) -> &QuotaBalance {
        if self.resets_at.is_some_and(|at| at <= now) {
            &QuotaBalance::Status("reset")
        } else {
            &self.remaining
        }
    }
}

impl QuotaSample {
    fn new(snapshot: Snapshot, sampled_at: i64) -> Self {
        let mut groups = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (bucket, value) in snapshot.quota {
            let (group, window) = bucket.rsplit_once('-').unwrap_or((&bucket, "allowance"));
            groups
                .entry(group.to_owned())
                .or_default()
                .insert(window.to_owned(), QuotaWindow::new(value, sampled_at));
        }
        Self {
            groups,
            model: snapshot.model,
            sampled_at,
        }
    }

    fn group_for(&self, model: &str) -> Option<&str> {
        let name = model.to_ascii_lowercase();
        let words: Vec<_> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        let group = if words.contains(&"argon") || name == "gemini-pro-orchestrator-g1-pro" {
            "gemini-argon-wtu"
        } else if words.contains(&"gemini")
            || (words.contains(&"orchestrator") && words.contains(&"neon"))
        {
            "gemini"
        } else if words.contains(&"claude") || words.contains(&"gpt") {
            "3p"
        } else {
            return None;
        };
        self.groups
            .get_key_value(group)
            .map(|(key, _)| key.as_str())
    }

    fn selected_groups<'a>(&'a self, models: &'a [Option<String>]) -> (Vec<&'a str>, Vec<&'a str>) {
        let mut groups = Vec::new();
        let mut unknown = Vec::new();
        for model in models {
            let provider = self.model.as_ref();
            let id = model.as_deref().or_else(|| provider?.id.as_deref());
            let display = model
                .as_deref()
                .or_else(|| provider?.display_name.as_deref());
            if let Some(group) = display
                .and_then(|name| self.group_for(name))
                .or_else(|| id.and_then(|id| self.group_for(id)))
            {
                if !groups.contains(&group) {
                    groups.push(group);
                }
            } else {
                let name = id
                    .or(display)
                    .unwrap_or("provider default (model not reported)");
                if !unknown.contains(&name) {
                    unknown.push(name);
                }
                for group in self.groups.keys() {
                    if !groups.contains(&group.as_str()) {
                        groups.push(group);
                    }
                }
            }
        }
        (groups, unknown)
    }

    fn resets(&self) -> impl Iterator<Item = i64> {
        self.groups
            .values()
            .flat_map(|windows| windows.values())
            .filter_map(|window| window.resets_at)
    }

    fn column_widths(&self, now: i64) -> (usize, usize) {
        let mut window_width = 0;
        let mut balance_width = 0;
        for (window, bucket) in self.groups.values().flatten() {
            window_width = window_width.max(display_width(window));
            balance_width = balance_width.max(display_width(bucket.balance(now).text()));
        }
        (window_width, balance_width)
    }
}

fn group_heading(group: &str) -> &str {
    match group {
        "gemini" => "Gemini",
        "gemini-argon-wtu" => "Argon",
        "3p" => "3rdParty",
        other => other,
    }
}

impl AntigravityLimits {
    pub(in crate::tui) fn set_composer_repo(
        &mut self,
        workspace: &Utf8Path,
        root: Option<&Utf8Path>,
    ) {
        self.composer_repo_settings = root
            .filter(|root| *root != workspace)
            .and_then(|root| super::super::scheduler::load_harness_settings(root).ok());
    }

    pub(in crate::tui) fn minimum_footer_width(&self, entries: &[String]) -> u16 {
        match entries.first() {
            None => 0,
            Some(status) if self.sample.is_none() => status.len() as u16,
            Some(_) => format!("Agy +{}", entries.len()).len() as u16,
        }
    }

    pub(in crate::tui) fn is_relevant(&self) -> bool {
        !self.models.is_empty()
    }

    pub(in crate::tui) fn shows_in(&self, view: LimitsView) -> bool {
        match view {
            LimitsView::Overview => {
                self.is_relevant() || self.pending || self.sample.is_some() || self.error.is_some()
            }
            LimitsView::Antigravity => true,
            LimitsView::Codex => false,
        }
    }

    pub(in crate::tui) fn next_reset_redraw(&self, now: Instant) -> Option<Instant> {
        let sample = self.sample.as_ref()?;
        let wall = OffsetDateTime::now_utc();
        let reset = sample
            .resets()
            .filter(|at| *at > wall.unix_timestamp())
            .min()?;
        let delay = OffsetDateTime::from_unix_timestamp(reset).ok()? - wall;
        now.checked_add(delay.try_into().ok()?)
    }

    fn begin_refresh(&mut self, direct: bool, now: Instant) -> bool {
        if !(self.is_relevant() || direct)
            || self.pending
            || self.next_refresh.is_some_and(|at| now < at)
        {
            return false;
        }
        self.pending = true;
        true
    }

    pub(in crate::tui) fn on_open(&mut self) {
        let now = current_epoch_secs();
        if self.error.is_some()
            || self.sample.as_ref().is_none_or(|s| {
                now.saturating_sub(s.sampled_at) >= HARNESS_LIMITS_REFRESH_INTERVAL.as_secs() as i64
                    || s.resets().any(|reset| reset <= now)
            })
        {
            self.next_refresh = None;
        }
    }

    pub(in crate::tui) fn finish(&mut self, result: Result<Snapshot, String>, now: i64) {
        self.pending = false;
        self.next_refresh = Some(Instant::now() + HARNESS_LIMITS_REFRESH_INTERVAL);
        match result {
            Ok(snapshot) => {
                self.sample = Some(QuotaSample::new(snapshot, now));
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(in crate::tui) fn footer_entries(&self, now: i64) -> Vec<String> {
        if !self.is_relevant() {
            return Vec::new();
        }
        let Some(sample) = &self.sample else {
            return vec![
                if self.error.is_some() {
                    "Agy unavailable"
                } else {
                    "Agy loading"
                }
                .into(),
            ];
        };
        let (groups, _) = sample.selected_groups(&self.models);
        groups
            .into_iter()
            .map(|group| {
                let mut text = match group {
                    "gemini" => "Agy".to_owned(),
                    "3p" => "Agy 3P".to_owned(),
                    _ => format!("Agy {}", group_heading(group)),
                };
                for (window, bucket) in &sample.groups[group] {
                    let label = if window == "weekly" { "wk" } else { window };
                    text.push_str(&format!(" {label} {}", bucket.balance(now).text()));
                }
                if self.error.is_some() {
                    text.push_str(" stale");
                }
                text
            })
            .collect()
    }

    pub(in crate::tui) fn detail_rows(&self, now: i64) -> Vec<HarnessLimitsDetailRow> {
        let mut lines = Vec::new();
        if self.pending || (self.sample.is_none() && self.error.is_none()) {
            lines.push("refreshing".into());
        }
        if let Some(error) = &self.error {
            lines.push(format!("warning: {error}"));
        }
        if let Some(sample) = &self.sample {
            let age = relative_epoch_text(sample.sampled_at, now);
            let label = if self.error.is_some() {
                "Stale balances"
            } else {
                "Refreshed"
            };
            lines.push(format!("{label}: {age}"));
            let (_, unknown) = sample.selected_groups(&self.models);
            for model in unknown {
                lines.push(format!(
                    "Unmatched model: {model}. Showing all reported groups."
                ));
            }
            let (window_width, balance_width) = sample.column_widths(now);
            for (group, windows) in &sample.groups {
                lines.push(group_heading(group).to_owned());
                for (window, bucket) in windows {
                    let window = pad_display_width(window, window_width);
                    let balance = bucket.balance(now).padded(balance_width);
                    let when = bucket
                        .resets_at
                        .map(|at| format!("({})", reset_detail_text(Some(at), now)))
                        .unwrap_or_else(|| "reset unavailable".into());
                    lines.push(format!("  {window}  {balance}  {when}"));
                }
            }
        }
        lines
            .into_iter()
            .map(HarnessLimitsDetailRow::Text)
            .collect()
    }
}

fn workflow_models(
    graph: &WorkflowGraph,
    options: &TaskOptions,
    config: &crate::harness_config::ForgraConfig,
    catalog: &HarnessCatalog,
) -> Vec<Option<String>> {
    let bypassed = graph
        .bypassed_step_ids(options.bypass_steps())
        .unwrap_or_default();
    graph
        .steps()
        .iter()
        .filter(|step| composer_workflow_step_has_profile(step) && !bypassed.contains(&step.id))
        .filter_map(|step| {
            let (harness, options) = resolved_step_harness_options(step, options, config, catalog);
            (harness.real_kind() == HarnessKind::Antigravity).then_some(options.model)
        })
        .collect()
}

fn target_run_models(base: &Utf8Path, metadata: &TaskMetadata) -> Option<Vec<Option<String>>> {
    let graph = metadata.graph.as_ref()?;
    let (config, catalog) =
        super::super::scheduler::load_limit_forecast_harness_settings(base, metadata).ok()?;
    Some(workflow_models(
        graph,
        metadata
            .runtime_options
            .as_ref()
            .unwrap_or(&TaskOptions::default()),
        &config,
        &catalog,
    ))
}

impl RecentTaskCache {
    pub(in crate::tui) fn refresh_target_quota_models(
        &mut self,
        base: &Utf8Path,
        tasks: &[RecentTask],
    ) {
        let mut previous = std::mem::take(&mut self.target_quota_models);
        for task in tasks {
            let metadata = &task.metadata;
            if metadata.status == TaskStatus::Running
                && metadata.target != base
                && let Some(models) = previous
                    .remove(&metadata.id)
                    .or_else(|| target_run_models(base, metadata))
            {
                self.target_quota_models.insert(metadata.id, models);
            }
        }
    }
}

impl TuiApp {
    fn composer_quota_models(&mut self) -> Vec<Option<String>> {
        if self.composer.mode == ComposerMode::Interactive {
            if self.composer.interactive_harness != InteractiveHarness::Antigravity {
                return Vec::new();
            }
            if let Some(tab) = self.focused_acp_session()
                && let Some(settings) = &tab.acp_settings
            {
                return vec![
                    settings
                        .model_label(tab.acp_edits.model.as_deref())
                        .map(str::to_owned),
                ];
            }
            return vec![
                self.composer_launch_target_config(
                    InteractiveHarness::Antigravity,
                    self.composer.interactive_preset,
                    &self.forgra_config,
                )
                .harness_options()
                .model,
            ];
        }
        let id = &self.composer.workflow_id;
        if self.agy_limits.composer_graph.as_ref().is_none_or(|cache| {
            cache.workflow != *id
                || cache.target != self.target_input
                || cache.prompt != self.composer.prompt
        }) {
            self.agy_limits.composer_graph = Some(ComposerGraph {
                workflow: id.clone(),
                target: self.target_input.clone(),
                prompt: self.composer.prompt.clone(),
                graph: self.workflow_graph_for_id(id).ok(),
            });
        }
        self.agy_limits
            .composer_graph
            .as_ref()
            .and_then(|cache| cache.graph.as_ref())
            .map(|graph| {
                let (config, catalog) = self
                    .agy_limits
                    .composer_repo_settings
                    .as_ref()
                    .map(|(config, catalog)| (config, catalog))
                    .unwrap_or((&self.forgra_config, &self.model_catalog));
                workflow_models(graph, &self.workflow_options(id), config, catalog)
            })
            .unwrap_or_default()
    }

    pub(in crate::tui) fn capture_run_quota_models(&mut self, metadata: &TaskMetadata) {
        if let Some(graph) = &metadata.graph {
            let models = (metadata.target != self.state_dir)
                .then(|| target_run_models(&self.state_dir, metadata))
                .flatten()
                .unwrap_or_else(|| self.workspace_run_quota_models(metadata, graph));
            self.agy_limits.running.insert(metadata.id, models);
        }
    }

    fn workspace_run_quota_models(
        &self,
        metadata: &TaskMetadata,
        graph: &WorkflowGraph,
    ) -> Vec<Option<String>> {
        workflow_models(
            graph,
            metadata
                .runtime_options
                .as_ref()
                .unwrap_or(&TaskOptions::default()),
            &self.forgra_config,
            &self.model_catalog,
        )
    }

    pub(in crate::tui) fn sync_antigravity_models(&mut self) {
        let mut models = self.composer_quota_models();
        let mut running: BTreeSet<_> = self
            .active_tasks
            .values()
            .filter(|task| task.phase == ActiveTaskPhase::Running && !task.worker_exited)
            .filter_map(|task| task.task_id)
            .collect();
        for task in &self.recent_tasks {
            let metadata = &task.metadata;
            if metadata.status == TaskStatus::Running {
                running.insert(metadata.id);
            }
            if running.contains(&metadata.id)
                && !self.agy_limits.running.contains_key(&metadata.id)
                && let Some(graph) = &metadata.graph
            {
                let groups = self
                    .recent_task_cache
                    .target_quota_models
                    .get(&metadata.id)
                    .cloned()
                    .unwrap_or_else(|| self.workspace_run_quota_models(metadata, graph));
                self.agy_limits.running.insert(metadata.id, groups);
            }
        }
        self.agy_limits.running.retain(|id, _| running.contains(id));
        models.extend(self.agy_limits.running.values().flatten().cloned());
        for id in running {
            if let Some(projection) = self.dashboard_task_projections.get(&id) {
                models.extend(projection.antigravity_models.iter().cloned());
            }
        }
        for session in &self.interactive_sessions {
            if session.harness == InteractiveHarness::Antigravity && session.status.is_running() {
                let settings = session
                    .live_tab_id
                    .and_then(|id| self.tab_by_id(id))
                    .and_then(|tab| match &tab.kind {
                        MainTabKind::CodexSession(chat) if chat.session_id == session.id => {
                            chat.acp_settings.as_ref()
                        }
                        _ => None,
                    });
                for (index, turn) in session
                    .turns
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.status.is_running())
                {
                    let requested = turn.requested_model.as_deref();
                    let model = settings
                        .and_then(|s| s.model_label(requested))
                        .or(requested)
                        .or_else(|| {
                            session.turns[..index]
                                .iter()
                                .rev()
                                .filter(|prior| {
                                    prior.status == InteractiveSessionTurnStatus::Completed
                                })
                                .find_map(|prior| prior.requested_model.as_deref())
                        });
                    models.push(model.map(str::to_owned));
                }
            }
        }
        self.agy_limits.models = models;
    }

    pub(in crate::tui) fn service_antigravity_limits(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &CancellationToken,
    ) -> bool {
        let direct = self
            .harness_limits_overlay
            .as_ref()
            .is_some_and(|o| self.agy_limits.shows_in(o.view));
        if !self.owns_workspace() {
            if (direct || self.agy_limits.is_relevant()) && self.agy_limits.error.is_none() {
                self.agy_limits.error =
                    Some("Quota reads run in the TUI that owns this workspace.".into());
                return true;
            }
            return false;
        }
        if !self.agy_limits.begin_refresh(direct, now) {
            return false;
        }
        let root = self.state_dir.clone();
        let tx = tx.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                crate::antigravity_limits::collect(&root, &shutdown)
            })
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r)
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::AntigravityLimits(
                result,
            )));
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_limits_coalesce_dialog_and_cadence_refreshes() {
        let mut limits = AntigravityLimits::default();
        let now = Instant::now();
        assert!(!limits.begin_refresh(false, now));
        assert!(limits.begin_refresh(true, now));
        limits.models.push(None);
        limits.on_open();
        assert!(!limits.begin_refresh(true, now));
        limits.finish(Err("sign-in required".into()), current_epoch_secs());
        assert!(!limits.begin_refresh(false, now));
        limits.on_open();
        assert!(limits.begin_refresh(true, now));
        limits.finish(
            Ok(serde_json::from_value(
                serde_json::json!({"quota":{"gemini-weekly":{"remaining_fraction":0.9}}}),
            )
            .unwrap()),
            current_epoch_secs(),
        );
        limits.on_open();
        assert!(!limits.begin_refresh(true, now));
        assert!(limits.begin_refresh(
            false,
            now + HARNESS_LIMITS_REFRESH_INTERVAL + Duration::from_secs(1)
        ));
    }
}
