use super::*;
use crate::acp::live_usage::InvocationKey;
use crate::task_delivery::final_patch_path_is_real;
#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static PROJECTION_LOAD_COUNT: Cell<usize> = const { Cell::new(0) };
    static DASHBOARD_AUDIT_LOAD_COUNT: Cell<usize> = const { Cell::new(0) };
    pub(super) static SERIAL_PREDECESSOR_CHECKS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(in crate::tui) fn reset_projection_load_counts() {
    PROJECTION_LOAD_COUNT.with(|count| count.set(0));
    DASHBOARD_AUDIT_LOAD_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(in crate::tui) fn projection_load_count() -> usize {
    PROJECTION_LOAD_COUNT.with(Cell::get)
}

#[cfg(test)]
pub(in crate::tui) fn dashboard_audit_load_count() -> usize {
    DASHBOARD_AUDIT_LOAD_COUNT.with(Cell::get)
}

pub(in crate::tui) fn record_projection_load() {
    #[cfg(test)]
    PROJECTION_LOAD_COUNT.with(|count| count.set(count.get().saturating_add(1)));
}

/// Runtime-only state for an immutable TUI projection.
///
/// Generations deliberately are not persisted: they only order worker results for the
/// lifetime of one TUI process.
#[derive(Debug, Clone)]
pub(in crate::tui) struct ProjectionStore<T> {
    generation: u64,
    published_generation: u64,
    snapshot: Arc<T>,
    loading: bool,
    refresh_again: bool,
    loaded: bool,
    warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ProjectionRefreshOutcome {
    pub(in crate::tui) published: bool,
    pub(in crate::tui) follow_up: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProjectionFileStamp {
    path: String,
    kind: u8,
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DomainSignature {
    stamps: Vec<ProjectionFileStamp>,
    context: u64,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct ProjectionSignatures {
    task_dashboard: Option<DomainSignature>,
    queue: Option<DomainSignature>,
    connector_config: Option<DomainSignature>,
    pub(in crate::tui) project: Option<u64>,
}

fn collect_tree_signature(
    root: &Utf8Path,
    relative: &str,
    depth: usize,
    stamps: &mut Vec<ProjectionFileStamp>,
) {
    let Ok(read_dir) = fs::read_dir(root) else {
        stamps.push(ProjectionFileStamp {
            path: format!("{relative}:missing"),
            kind: 0,
            len: 0,
            modified: None,
        });
        return;
    };
    let mut entries = read_dir.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_relative = format!("{relative}/{name}");
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            stamps.push(ProjectionFileStamp {
                path: child_relative,
                kind: 0,
                len: 0,
                modified: None,
            });
            continue;
        };
        let kind = if metadata.file_type().is_symlink() {
            3
        } else if metadata.is_dir() {
            1
        } else {
            2
        };
        stamps.push(ProjectionFileStamp {
            path: child_relative,
            kind,
            len: metadata.len(),
            modified: metadata.modified().ok(),
        });
        if kind == 1 && depth > 0 {
            let child = Utf8PathBuf::from_path_buf(path).unwrap_or_default();
            if !child.as_str().is_empty() {
                collect_tree_signature(&child, &format!("{relative}/{name}"), depth - 1, stamps);
            }
        }
    }
}

fn stamp_signature(stamps: Vec<ProjectionFileStamp>, context: u64) -> DomainSignature {
    DomainSignature { stamps, context }
}

fn file_stamp(path: &Utf8Path, label: &str) -> ProjectionFileStamp {
    match fs::symlink_metadata(path) {
        Ok(metadata) => ProjectionFileStamp {
            path: label.to_owned(),
            kind: metadata_kind(&metadata),
            len: metadata.len(),
            modified: metadata.modified().ok(),
        },
        Err(_) => ProjectionFileStamp {
            path: label.to_owned(),
            kind: 0,
            len: 0,
            modified: None,
        },
    }
}

fn existence_stamp(path: &Utf8Path, label: &str) -> ProjectionFileStamp {
    let kind = fs::symlink_metadata(path)
        .map(|metadata| metadata_kind(&metadata))
        .unwrap_or(0);
    ProjectionFileStamp {
        path: label.to_owned(),
        kind,
        len: 0,
        modified: None,
    }
}

fn dir_entry_kind_stamp(path: &Path, label: String) -> (u8, ProjectionFileStamp) {
    let kind = fs::symlink_metadata(path)
        .map(|metadata| metadata_kind(&metadata))
        .unwrap_or(0);
    (
        kind,
        ProjectionFileStamp {
            path: label,
            kind,
            len: 0,
            modified: None,
        },
    )
}

fn metadata_kind(metadata: &fs::Metadata) -> u8 {
    if metadata.file_type().is_symlink() {
        3
    } else if metadata.is_dir() {
        1
    } else {
        2
    }
}

fn queue_projection_signature(base: &Utf8Path) -> DomainSignature {
    let mut stamps = vec![file_stamp(
        &base.join(".forgra/queue/state.json"),
        "queue/state.json",
    )];
    collect_tree_signature(
        &base.join(".forgra/queue/items"),
        "queue/items",
        1,
        &mut stamps,
    );
    stamp_signature(stamps, 0)
}

fn connector_config_signature(base: &Utf8Path) -> DomainSignature {
    let stamps = vec![
        file_stamp(&base.join(".forgra/tui.json"), "tui.json"),
        file_stamp(&base.join(".forgra/config.json"), "config.json"),
    ];
    stamp_signature(stamps, 0)
}

pub(in crate::tui) fn project_refresh_signature(
    state_dir: &Utf8Path,
    explorer_root: &Utf8Path,
    explorer_visible: bool,
    explorer_expanded: &BTreeSet<Utf8PathBuf>,
    workflow_target_git_root: Option<&Utf8Path>,
) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    explorer_visible.hash(&mut hasher);
    workflow_target_git_root
        .map(Utf8Path::as_str)
        .hash(&mut hasher);
    for path in explorer_expanded {
        path.as_str().hash(&mut hasher);
    }
    // Backlog reads only `.forgra/tasks/<id>/task.json` (depth 1).
    let tasks_dir = tasks_root(state_dir);
    let mut task_stamps = Vec::new();
    if let Ok(read_dir) = fs::read_dir(&tasks_dir) {
        let mut entries = read_dir.flatten().collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let metadata_path = task_metadata_path(&tasks_dir.join(&name));
            task_stamps.push(file_stamp(&metadata_path, &name));
        }
    }
    task_stamps.hash(&mut hasher);
    let mut worktrees = Vec::new();
    collect_tree_signature(
        &state_dir.join(".forgra/worktrees"),
        "worktrees",
        1,
        &mut worktrees,
    );
    worktrees.hash(&mut hasher);
    file_stamp(&state_dir.join(".forgra/tui.json"), "state/tui.json").hash(&mut hasher);
    file_stamp(&state_dir.join(".forgra/config.json"), "state/config.json").hash(&mut hasher);
    if let Some(target_root) = workflow_target_git_root {
        file_stamp(&target_root.join(".forgra/tui.json"), "target/tui.json").hash(&mut hasher);
        file_stamp(
            &target_root.join(".forgra/config.json"),
            "target/config.json",
        )
        .hash(&mut hasher);
    }
    if explorer_visible {
        // Inspect only immediate entries of the explorer root and explicitly
        // expanded directories so unexpanded trees like target/ or node_modules/
        // are never traversed.
        let mut explorer = Vec::new();
        collect_tree_signature(explorer_root, "explorer", 0, &mut explorer);
        for expanded in explorer_expanded {
            collect_tree_signature(expanded, expanded.as_str(), 0, &mut explorer);
        }
        explorer.hash(&mut hasher);
    }
    hasher.finish()
}

fn collect_tasks_dashboard_signature(
    base: &Utf8Path,
    recent_cache: &RecentTaskCache,
    open_output_tasks: &BTreeSet<Uuid>,
    stamps: &mut Vec<ProjectionFileStamp>,
) {
    let tasks_dir = tasks_root(base);
    let Ok(read_dir) = fs::read_dir(&tasks_dir) else {
        stamps.push(ProjectionFileStamp {
            path: "tasks:missing".to_owned(),
            kind: 0,
            len: 0,
            modified: None,
        });
        return;
    };
    let mut entries = read_dir.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let entry_path = entry.path();
        let (kind, stamp) = dir_entry_kind_stamp(&entry_path, format!("tasks/{name}"));
        stamps.push(stamp);
        if kind != 1 {
            continue;
        }
        let Ok(task_dir) = Utf8PathBuf::from_path_buf(entry_path) else {
            continue;
        };
        let metadata_path = task_metadata_path(&task_dir);
        let task_json_stamp = file_stamp(&metadata_path, &format!("tasks/{name}/task.json"));
        let cached = recent_cache.entries.get(&metadata_path);
        let metadata_matches_cache = cached.is_some_and(|entry| {
            task_json_stamp.kind == 2
                && entry.signature.len == task_json_stamp.len
                && entry.signature.modified == task_json_stamp.modified
        });
        stamps.push(task_json_stamp);
        stamps.push(file_stamp(
            &task_dir.join("final.patch"),
            &format!("tasks/{name}/final.patch"),
        ));
        stamps.push(file_stamp(
            &task_dir.join("fix-ready.json"),
            &format!("tasks/{name}/fix-ready.json"),
        ));

        let is_ask = cached.is_none_or(|entry| entry.task.metadata.is_user_ask());
        if is_ask {
            let ask_chat_dir = task_dir.join("ask-chat");
            if let Ok(ask_entries) = fs::read_dir(&ask_chat_dir) {
                let mut seq_entries = ask_entries.flatten().collect::<Vec<_>>();
                seq_entries.sort_by_key(|entry| entry.file_name());
                for seq_entry in seq_entries {
                    let seq_name = seq_entry.file_name().to_string_lossy().into_owned();
                    let seq_path = seq_entry.path();
                    let (seq_kind, stamp) = dir_entry_kind_stamp(
                        &seq_path,
                        format!("tasks/{name}/ask-chat/{seq_name}"),
                    );
                    stamps.push(stamp);
                    if seq_kind == 1
                        && let Ok(seq_dir) = Utf8PathBuf::from_path_buf(seq_path)
                    {
                        stamps.push(file_stamp(
                            &seq_dir.join("session.json"),
                            &format!("tasks/{name}/ask-chat/{seq_name}/session.json"),
                        ));
                    }
                }
            }
        }

        let is_diagnostic =
            cached.is_none_or(|entry| crate::diagnostic::origin(&entry.task.metadata).is_some());
        if is_diagnostic {
            stamps.push(file_stamp(
                &task_dir.join("fix-repair.md"),
                &format!("tasks/{name}/fix-repair.md"),
            ));
            stamps.push(file_stamp(
                &task_dir.join("fix-report.md"),
                &format!("tasks/{name}/fix-report.md"),
            ));
        }

        let is_open_output = cached
            .is_some_and(|entry| open_output_tasks.contains(&entry.task.metadata.id))
            || Uuid::parse_str(&name)
                .ok()
                .is_some_and(|id| open_output_tasks.contains(&id));

        let is_terminal_unchanged = metadata_matches_cache
            && !is_open_output
            && cached.is_some_and(|entry| {
                matches!(
                    entry.task.metadata.status,
                    TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Stopped
                )
            });
        if is_terminal_unchanged {
            continue;
        }

        let status = cached.map(|entry| entry.task.metadata.status);
        if status.is_none()
            || matches!(
                status,
                Some(TaskStatus::Queued | TaskStatus::WaitingForDependencies)
            )
        {
            stamps.push(file_stamp(
                &tui_launch_manifest_path(&task_dir),
                &format!("tasks/{name}/tui-launch.json"),
            ));
        }

        if status.is_none() || status == Some(TaskStatus::Blocked) {
            if let Some(recovery) =
                cached.and_then(|entry| entry.task.metadata.worktree_recovery.as_ref())
            {
                stamps.push(existence_stamp(
                    &recovery.folder,
                    &format!("tasks/{name}/blocked-recovery/files"),
                ));
                if let Some(recovery_dir) = recovery.folder.parent() {
                    for marker in ["chat.patch", "index", "head", "objects.pack"] {
                        stamps.push(file_stamp(
                            &recovery_dir.join(marker),
                            &format!("tasks/{name}/blocked-recovery/{marker}"),
                        ));
                    }
                }
            } else if let Ok(task_entries) = fs::read_dir(&task_dir) {
                let mut blocked_dirs = task_entries
                    .flatten()
                    .filter_map(|child| {
                        let child_name = child.file_name().to_string_lossy().into_owned();
                        child_name
                            .starts_with("blocked-worktree-")
                            .then_some((child_name, child.path()))
                    })
                    .collect::<Vec<_>>();
                blocked_dirs.sort_by(|left, right| left.0.cmp(&right.0));
                for (child_name, child_path) in blocked_dirs {
                    let (_, stamp) =
                        dir_entry_kind_stamp(&child_path, format!("tasks/{name}/{child_name}"));
                    stamps.push(stamp);
                }
            }
        }

        let Some(entry) = cached else {
            continue;
        };

        let waiting_or_blocked = matches!(
            entry.task.metadata.status,
            TaskStatus::WaitingForUser | TaskStatus::Blocked
        );
        if waiting_or_blocked {
            for step in &entry.task.metadata.steps {
                if let Some(question_rel) = &step.pending_question {
                    stamps.push(file_stamp(
                        &task_dir.join(question_rel),
                        &format!("tasks/{name}/{question_rel}"),
                    ));
                }
            }
        }

        for execution in &entry.task.metadata.step_executions {
            let exec_dir = task_dir.join(&execution.execution_dir);
            stamps.push(file_stamp(
                &crate::artifacts::task_execution_file_path(
                    &task_dir,
                    &execution.execution_dir,
                    "harness-invocations.json",
                ),
                &format!(
                    "tasks/{name}/{}/harness-invocations.json",
                    execution.execution_dir
                ),
            ));
            if waiting_or_blocked {
                for artifact in ["plan.md", "replan.md", "output.md", "output.json"] {
                    stamps.push(file_stamp(
                        &exec_dir.join(artifact),
                        &format!("tasks/{name}/{}/{artifact}", execution.execution_dir),
                    ));
                }
            }
            if is_open_output {
                for file_name in tasks::CANONICAL_VISIBLE_FILES {
                    stamps.push(existence_stamp(
                        &exec_dir.join(file_name),
                        &format!("tasks/{name}/{}/{file_name}", execution.execution_dir),
                    ));
                }
                for transcript in &execution.transcripts {
                    let filename = transcript.request.filename();
                    stamps.push(existence_stamp(
                        &exec_dir.join(&filename),
                        &format!("tasks/{name}/{}/{filename}", execution.execution_dir),
                    ));
                }
                let prefix = format!("{}/", execution.execution_dir);
                for relative in &execution.artifact_paths {
                    let normalized = relative.replace('\\', "/");
                    let Some(file_name) = normalized.rsplit('/').next() else {
                        continue;
                    };
                    if tasks::is_hidden_execution_file(file_name)
                        || !normalized.starts_with(&prefix)
                    {
                        continue;
                    }
                    stamps.push(existence_stamp(
                        &task_dir.join(&normalized),
                        &format!("tasks/{name}/{normalized}"),
                    ));
                }
            }
        }

        if is_open_output && let Ok(task_entries) = fs::read_dir(&task_dir) {
            let mut fix_reports = Vec::new();
            for child in task_entries.flatten() {
                let child_name = child.file_name().to_string_lossy().into_owned();
                if child_name
                    .strip_prefix("fix-")
                    .and_then(|s| s.strip_suffix(".md"))
                    .is_some_and(|id| Uuid::parse_str(id).is_ok())
                    && child.file_type().is_ok_and(|kind| kind.is_file())
                {
                    fix_reports.push(child_name);
                }
            }
            fix_reports.sort();
            for report in fix_reports {
                stamps.push(ProjectionFileStamp {
                    path: format!("tasks/{name}/{report}"),
                    kind: 2,
                    len: 0,
                    modified: None,
                });
            }
        }
    }
}

fn collect_sessions_dashboard_signature(
    base: &Utf8Path,
    previews: &[(u64, Utf8PathBuf)],
    stamps: &mut Vec<ProjectionFileStamp>,
) {
    let sessions_dir = base.join(".forgra/sessions");
    match fs::read_dir(&sessions_dir) {
        Ok(read_dir) => {
            let mut entries = read_dir.flatten().collect::<Vec<_>>();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let name = entry.file_name().to_string_lossy().into_owned();
                let entry_path = entry.path();
                let (kind, stamp) = dir_entry_kind_stamp(&entry_path, format!("sessions/{name}"));
                stamps.push(stamp);
                if kind == 1
                    && let Ok(session_dir) = Utf8PathBuf::from_path_buf(entry_path)
                {
                    stamps.push(file_stamp(
                        &session_dir.join("session.json"),
                        &format!("sessions/{name}/session.json"),
                    ));
                }
            }
        }
        Err(_) => {
            stamps.push(ProjectionFileStamp {
                path: "sessions:missing".to_owned(),
                kind: 0,
                len: 0,
                modified: None,
            });
        }
    }
    for (tab_id, path) in previews {
        stamps.push(file_stamp(
            path,
            &format!("session-preview/{tab_id}/{}", path.as_str()),
        ));
    }
}

fn task_dashboard_projection_signature(
    base: &Utf8Path,
    recent_cache: &RecentTaskCache,
    output_requests: &[TaskOutputProjectionRequest],
    previews: &[(u64, Utf8PathBuf)],
    context: u64,
) -> DomainSignature {
    let mut stamps = Vec::new();
    let open_output_tasks = output_requests
        .iter()
        .map(|request| request.task_id)
        .collect::<BTreeSet<_>>();
    collect_tasks_dashboard_signature(base, recent_cache, &open_output_tasks, &mut stamps);
    collect_sessions_dashboard_signature(base, previews, &mut stamps);
    collect_tree_signature(
        &base.join(".forgra/queue/items"),
        "queue/items",
        1,
        &mut stamps,
    );
    stamps.push(file_stamp(
        &base.join(".forgra/queue/state.json"),
        "queue/state.json",
    ));
    stamps.push(file_stamp(
        &base.join(".forgra/tui-model-catalog.json"),
        "tui-model-catalog.json",
    ));
    stamps.push(file_stamp(&base.join(".forgra/config.json"), "config.json"));
    stamps.push(file_stamp(&base.join(".forgra/tui.json"), "tui.json"));
    stamp_signature(stamps, context)
}

impl<T: Default> Default for ProjectionStore<T> {
    fn default() -> Self {
        Self {
            generation: 0,
            published_generation: 0,
            snapshot: Arc::new(T::default()),
            loading: false,
            refresh_again: false,
            loaded: false,
            warning: None,
        }
    }
}

impl<T> ProjectionStore<T> {
    pub(in crate::tui) fn from_snapshot(snapshot: T) -> Self {
        Self {
            generation: 0,
            published_generation: 0,
            snapshot: Arc::new(snapshot),
            loading: false,
            refresh_again: false,
            loaded: true,
            warning: None,
        }
    }

    pub(in crate::tui) fn published_generation(&self) -> u64 {
        self.published_generation
    }

    pub(in crate::tui) fn snapshot(&self) -> Arc<T> {
        Arc::clone(&self.snapshot)
    }

    pub(in crate::tui) fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub(in crate::tui) fn clear_warning(&mut self) {
        self.warning = None;
    }

    pub(in crate::tui) fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub(in crate::tui) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.loading {
            self.refresh_again = true;
        }
    }

    pub(in crate::tui) fn is_loading(&self) -> bool {
        self.loading
    }

    pub(in crate::tui) fn publish_now(&mut self, snapshot: T) {
        self.generation = self.generation.wrapping_add(1);
        self.published_generation = self.generation;
        self.snapshot = Arc::new(snapshot);
        self.loaded = true;
        self.warning = None;
        if self.loading {
            self.refresh_again = true;
        }
    }

    /// Starts one worker generation. Overlapping requests are coalesced.
    pub(in crate::tui) fn begin_refresh(&mut self) -> Option<u64> {
        if self.loading {
            self.refresh_again = true;
            return None;
        }
        self.loading = true;
        self.refresh_again = false;
        Some(self.generation)
    }

    /// Completes a worker generation that found no change without publishing.
    pub(in crate::tui) fn finish_unchanged(&mut self, generation: u64) -> bool {
        if !self.loading {
            return false;
        }
        self.loading = false;
        let stale = generation != self.generation;
        if !stale {
            self.warning = None;
        }
        let refresh_again = stale || self.refresh_again;
        self.refresh_again = false;
        refresh_again
    }

    /// Publishes a worker result if it still belongs to the current generation.
    ///
    /// Reports whether the result was published and whether an invalidation arrived
    /// while the worker was running, requiring a follow-up refresh. Failures retain
    /// the last good snapshot.
    pub(in crate::tui) fn finish_refresh(
        &mut self,
        generation: u64,
        result: std::result::Result<T, String>,
    ) -> ProjectionRefreshOutcome {
        if !self.loading {
            return ProjectionRefreshOutcome {
                published: false,
                follow_up: false,
            };
        }
        self.loading = false;
        let stale = generation != self.generation;
        let mut published = false;
        if !stale {
            match result {
                Ok(snapshot) => {
                    self.snapshot = Arc::new(snapshot);
                    self.published_generation = generation;
                    self.loaded = true;
                    self.warning = None;
                    published = true;
                }
                Err(error) => self.warning = Some(error),
            }
        }
        let refresh_again = stale || self.refresh_again;
        self.refresh_again = false;
        ProjectionRefreshOutcome {
            published,
            follow_up: refresh_again,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct DashboardCostProjection {
    pub(in crate::tui) copilot: CopilotCharges,
    pub(in crate::tui) known_usd: f64,
    pub(in crate::tui) priceable_attempts: usize,
    pub(in crate::tui) unpriceable_attempts: usize,
    pub(in crate::tui) incomplete: bool,
    pub(in crate::tui) non_copilot_usd: bool,
    pub(in crate::tui) unpriced_usage: StepUsageMetrics,
}

impl DashboardCostProjection {
    fn add_invocation(&mut self, cost: Option<&UsageCostResult>) {
        match cost {
            Some(result) => {
                self.copilot.add(result.copilot);
                if let Some(cost) = result.amount() {
                    self.known_usd += cost;
                    self.priceable_attempts = self.priceable_attempts.saturating_add(1);
                    self.non_copilot_usd |= result.non_copilot_usd;
                }
                if result.amount().is_none() || result.is_partial() {
                    self.unpriceable_attempts = self.unpriceable_attempts.saturating_add(1);
                }
                self.incomplete |= result.is_incomplete() || result.catalog_estimated;
                self.unpriced_usage
                    .saturating_add_assign(result.unpriced_usage);
            }
            None => {
                self.unpriceable_attempts = self.unpriceable_attempts.saturating_add(1);
            }
        }
    }

    pub(in crate::tui) fn merge(&mut self, other: &Self) {
        self.copilot.add(other.copilot);
        self.known_usd += other.known_usd;
        self.priceable_attempts = self
            .priceable_attempts
            .saturating_add(other.priceable_attempts);
        self.unpriceable_attempts = self
            .unpriceable_attempts
            .saturating_add(other.unpriceable_attempts);
        self.incomplete |= other.incomplete;
        self.non_copilot_usd |= other.non_copilot_usd;
        self.unpriced_usage
            .saturating_add_assign(other.unpriced_usage);
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct DashboardStepProjection {
    pub(in crate::tui) cost: DashboardCostProjection,
    // Keep the boundaries of active tasks in the audit cache. The sampled
    // overlay is never put into this cache or into task metadata.
    non_live_cost: UsageCostResult,
    active_execution: Option<u32>,
    invocations: BTreeMap<InvocationKey, DashboardInvocationCost>,
    historical_acp_aggregates: Vec<RequestUsageRecord>,
    pub(in crate::tui) context_window_compactions: u64,
}

#[derive(Debug, Clone)]
struct DashboardInvocationCost {
    running_acp: bool,
    finalized: bool,
    cost: Option<UsageCostResult>,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct TranscriptUsage {
    pub(super) tokens: crate::artifacts::StepUsageMetrics,
    pub(super) cost: task_cost::UsageCostResult,
}

impl TranscriptUsage {
    fn add(
        &mut self,
        usage: crate::artifacts::StepUsageMetrics,
        records: &[crate::artifacts::RequestUsageRecord],
        cost: Option<task_cost::UsageCostResult>,
        provider: task_cost::Provider,
    ) {
        let usage = task_cost::normalize_aggregate_usage(usage, records, provider);
        if task_cost::token_usage_present(usage)
            || records
                .iter()
                .any(|r| r.reported_turn_usd.is_some() || r.reported_turn_usd_partial.is_some())
        {
            self.tokens.saturating_add_assign(usage);
            self.cost.merge_invocation(cost);
        } else {
            self.cost.merge_invocation(None);
        }
    }
}

#[derive(Debug, Clone)]
struct DashboardInvocationUsage {
    running_acp: bool,
    usage: task_cost::AttemptUsage,
}

#[derive(Debug, Clone, Default)]
struct ExecutionUsageParts {
    own_audit_loaded: bool,
    invocations: BTreeMap<InvocationKey, DashboardInvocationUsage>,
    explanations: task_cost::AttemptUsage,
    fallback: Option<task_cost::AttemptUsage>,
    unavailable: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct DashboardExecutionTiming {
    pub(in crate::tui) elapsed_ms: Option<u64>,
    pub(in crate::tui) incomplete: bool,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct DashboardExecutionProjection {
    pub(in crate::tui) usage: task_cost::AttemptUsage,
    pub(in crate::tui) replan_audit_timing: DashboardExecutionTiming,
    parts: ExecutionUsageParts,
}

impl DashboardExecutionProjection {
    fn refresh_usage(&mut self) {
        self.usage = recorded_execution_usage(&self.parts);
    }
}

impl DashboardExecutionTiming {
    pub(super) fn from_timestamps(
        execution: &crate::artifacts::StepExecutionRecord,
    ) -> Option<Self> {
        let end = execution.completed_at?;
        (end >= execution.started_at).then(|| Self {
            elapsed_ms: Some((end - execution.started_at).whole_milliseconds() as u64),
            incomplete: false,
        })
    }
}

fn replan_audit_timing(
    execution: &crate::artifacts::StepExecutionRecord,
    invocations: &[crate::artifacts::HarnessInvocationAudit],
) -> DashboardExecutionTiming {
    let mut intervals = Vec::new();
    let mut incomplete = false;
    for invocation in invocations {
        if invocation.step_id != execution.step_id || invocation.attempt != execution.attempt {
            continue;
        }
        if let Some(end) = invocation.completed_at
            && invocation.status != crate::artifacts::HarnessInvocationStatus::Running
            && end >= invocation.started_at
        {
            intervals.push((invocation.started_at, end));
        } else {
            incomplete = true;
        }
    }
    // Only count the portion of each interval beyond the previous covered end.
    intervals.sort_unstable();
    let mut covered_until = None;
    let mut total = time::Duration::ZERO;
    for (start, end) in intervals {
        let start = start.max(covered_until.unwrap_or(start));
        if end >= start {
            total = total.saturating_add(end - start);
            covered_until = Some(end);
        }
    }
    DashboardExecutionTiming {
        elapsed_ms: covered_until.map(|_| total.whole_milliseconds() as u64),
        incomplete: incomplete || covered_until.is_none(),
    }
}

fn recorded_execution_usage(parts: &ExecutionUsageParts) -> task_cost::AttemptUsage {
    if let Some(fallback) = &parts.fallback {
        let mut usage = fallback.clone();
        usage.unavailable = parts.unavailable;
        return usage;
    }
    let mut usage = task_cost::AttemptUsage::default();
    for invocation in parts.invocations.values() {
        usage.merge(&invocation.usage);
    }
    usage.merge(&parts.explanations);
    usage.unavailable |= parts.unavailable;
    usage
}

fn live_key_active(projection: &DashboardTaskProjection, key: &InvocationKey) -> bool {
    projection
        .steps
        .get(&key.step)
        .is_some_and(|step| step.active_execution == Some(key.execution))
}

fn overlay_execution_usage(
    task_id: Uuid,
    execution_sequence: u32,
    projection: &DashboardTaskProjection,
    execution: &DashboardExecutionProjection,
    snapshots: &BTreeMap<InvocationKey, crate::acp::live_usage::LiveUsage>,
    period: PricingPeriod,
) -> task_cost::AttemptUsage {
    let parts = &execution.parts;
    let mut usage = task_cost::AttemptUsage::default();
    let mut live_applied = false;
    for (key, invocation) in &parts.invocations {
        let live = invocation.running_acp
            && key.task == task_id
            && snapshots.contains_key(key)
            && live_key_active(projection, key);
        if live {
            let estimate = task_cost::estimate_live_acp_usage(&snapshots[key], period);
            usage.merge(&estimate);
            live_applied = true;
        } else {
            usage.merge(&invocation.usage);
        }
    }
    for (key, snapshot) in snapshots {
        if key.task != task_id
            || key.execution != execution_sequence
            || projection
                .executions
                .values()
                .any(|row| row.parts.invocations.contains_key(key))
            || !live_key_active(projection, key)
        {
            continue;
        }
        let estimate = task_cost::estimate_live_acp_usage(snapshot, period);
        usage.merge(&estimate);
        live_applied = true;
    }
    if live_applied {
        usage.merge(&parts.explanations);
        return usage;
    }
    if let Some(fallback) = &parts.fallback {
        let mut usage = fallback.clone();
        usage.unavailable = parts.unavailable;
        return usage;
    }
    usage.merge(&parts.explanations);
    usage.unavailable |= parts.unavailable;
    usage
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct DashboardTaskProjection {
    pub(in crate::tui) fix_status: Option<&'static str>,
    pub(super) artifact_title: Option<String>,
    pub(super) transcripts: BTreeMap<String, TranscriptUsage>,
    pub(in crate::tui) forecast_calls: Arc<ForecastCalls>,
    pub(in crate::tui) step_quota_models: BTreeMap<String, QuotaModel>,
    pub(in crate::tui) live_quota_keys: BTreeMap<String, InvocationKey>,
    pub(in crate::tui) classification_key: Option<InvocationKey>,
    pub(in crate::tui) labeling_key: Option<InvocationKey>,
    pub(in crate::tui) auxiliary_quotas: BTreeMap<InvocationKey, QuotaModel>,
    pub(in crate::tui) cost: DashboardCostProjection,
    pub(in crate::tui) context_window_compactions: u64,
    pub(in crate::tui) steps: BTreeMap<String, DashboardStepProjection>,
    pub(in crate::tui) executions: BTreeMap<u32, DashboardExecutionProjection>,
    pub(in crate::tui) final_patch_ready: bool,
    pub(in crate::tui) manifest: Option<Result<Arc<TuiLaunchManifest>, String>>,
    pub(in crate::tui) dependency_transition: bool,
    pub(in crate::tui) serial_ready: bool,
    pub(in crate::tui) dependency_wait: bool,
    pub(in crate::tui) git_wait: Option<String>,
    pub(in crate::tui) plan_models: Option<Arc<crate::task_runner::plan_models::Choices>>,
    pub(in crate::tui) review_efforts:
        BTreeMap<String, crate::task_runner::review_effort::ReviewPreview>,
    pub(in crate::tui) questions: BTreeMap<String, Arc<UserQuestionDialog>>,
    pub(in crate::tui) blocked_recovery: Option<crate::task_runner::ActionableBlockedTaskRecovery>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuditFileSignature {
    path: Utf8PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Clone)]
struct DashboardAuditCacheEntry {
    signature: Vec<AuditFileSignature>,
    projection: DashboardTaskProjection,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct DashboardAuditCache {
    pricing_period: PricingPeriod,
    entries: BTreeMap<Uuid, DashboardAuditCacheEntry>,
    gate: crate::checkout_gate::Projection,
}

impl DashboardAuditCache {
    pub(in crate::tui) fn retry_failed_targets(&mut self) {
        self.gate.retry_failed_targets();
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct TaskDashboardSnapshot {
    pub(super) session_previews: BTreeMap<u64, std::sync::Arc<tasks::ArtifactPreviewSource>>,
    pub(super) completions: BTreeMap<Uuid, CompletionResultDialog>,
    pub(super) terminal_outputs: BTreeMap<Uuid, Result<serde_json::Value, String>>,
    pub(in crate::tui) tasks: Vec<RecentTask>,
    pub(in crate::tui) interactive_sessions: Vec<InteractiveSessionRecord>,
    pub(in crate::tui) recent_cache: RecentTaskCache,
    pub(in crate::tui) audit_cache: DashboardAuditCache,
    pub(in crate::tui) dashboard: BTreeMap<Uuid, DashboardTaskProjection>,
    pub(in crate::tui) tab_output_entries: BTreeMap<u64, Vec<TaskOutputEntry>>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct TaskOutputProjectionRequest {
    tab_id: u64,
    task_id: Uuid,
    expanded_steps: BTreeSet<String>,
}

pub(in crate::tui) fn load_task_dashboard_snapshot(
    base: &Utf8Path,
    mut recent_cache: RecentTaskCache,
    mut audit_cache: DashboardAuditCache,
    output_requests: Vec<TaskOutputProjectionRequest>,
    period: PricingPeriod,
) -> Result<TaskDashboardSnapshot> {
    if audit_cache.pricing_period != period {
        audit_cache.entries.clear();
        audit_cache.pricing_period = period;
    }
    record_projection_load();
    let mut tasks = load_recent_tasks_cached(base, &mut recent_cache)?;
    recent_cache.refresh_target_quota_models(base, &tasks);
    for task in &mut tasks {
        crate::task_dependencies::populate_dependency_blocker(base, &mut task.metadata);
    }
    let mut interactive_sessions = load_interactive_sessions(base)?;
    for task in &tasks {
        for key in ask_executions(&task.metadata) {
            match key.load(base) {
                Ok(Some(record)) => interactive_sessions.push(record),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!("Skipped Ask conversation for {}: {error:#}", task.task_dir)
                }
            }
        }
    }
    let mut gate = std::mem::take(&mut audit_cache.gate);
    gate.begin_load();
    let batch_heads = serial_batch_heads(&tasks);
    let mut dashboard = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for task in &tasks {
        seen.insert(task.metadata.id);
        let signature = dashboard_audit_signature(task);
        let mut projection = match audit_cache.entries.get(&task.metadata.id) {
            Some(entry) if entry.signature == signature => entry.projection.clone(),
            _ => {
                let projection = load_dashboard_task_projection(task, &signature, period);
                audit_cache.entries.insert(
                    task.metadata.id,
                    DashboardAuditCacheEntry {
                        signature,
                        projection: projection.clone(),
                    },
                );
                projection
            }
        };
        project_task_actions(base, task, &batch_heads, &mut projection, &mut gate);
        dashboard.insert(task.metadata.id, projection);
    }
    for task in &tasks {
        if let Some(origin) = crate::diagnostic::origin(&task.metadata)
            && let Some(source) = dashboard.get_mut(&origin.source)
        {
            if crate::task_runner::fix::repair_pending(&task.task_dir) {
                source.fix_status = Some("Fixing");
            } else if matches!(
                task.metadata.status,
                TaskStatus::Queued | TaskStatus::Running | TaskStatus::WaitingForDependencies
            ) {
                source.fix_status = Some("Investigating");
            }
        }
    }
    for task in &mut tasks {
        let projection = &dashboard[&task.metadata.id];
        for step in &mut task.metadata.steps {
            if let Some(projected) = projection.steps.get(&step.id)
                && !projected.historical_acp_aggregates.is_empty()
            {
                if step.request_usage.is_empty()
                    && let Some(latest) = &step.latest_harness_invocation
                {
                    step.request_usage.clone_from(&latest.request_usage);
                }
                step.request_usage
                    .extend_from_slice(&projected.historical_acp_aggregates);
            }
        }
    }
    audit_cache
        .entries
        .retain(|task_id, _| seen.contains(task_id));
    let tab_output_entries = output_requests
        .into_iter()
        .filter_map(|request| {
            let task = tasks
                .iter()
                .find(|task| task.metadata.id == request.task_id)?;
            Some((
                request.tab_id,
                task_output_entries(task, &request.expanded_steps),
            ))
        })
        .collect();
    audit_cache.gate = gate;
    Ok(TaskDashboardSnapshot {
        session_previews: BTreeMap::new(),
        completions: BTreeMap::new(),
        terminal_outputs: BTreeMap::new(),
        tasks,
        interactive_sessions,
        recent_cache,
        audit_cache,
        dashboard,
        tab_output_entries,
    })
}

// Only the first queued item in each serial batch can be ready. Keep its
// earlier items for the full dependency check, including delivery state.
fn serial_batch_heads(tasks: &[RecentTask]) -> BTreeMap<Uuid, Vec<Uuid>> {
    let mut batches = BTreeMap::new();
    for task in tasks {
        if let Some(batch) = queue_order::serial_for_each_batch_id(&task.metadata) {
            batches
                .entry(batch)
                .or_insert_with(Vec::new)
                .push(&task.metadata);
        }
    }
    let mut heads = BTreeMap::new();
    for mut items in batches.into_values() {
        items.sort_unstable_by_key(|item| (item.created_at, item.id));
        if let Some(index) = items.iter().position(|item| {
            matches!(
                item.status,
                TaskStatus::Queued | TaskStatus::WaitingForDependencies
            )
        }) {
            heads.insert(
                items[index].id,
                items[..index].iter().map(|item| item.id).collect(),
            );
        }
    }
    heads
}

// Action inputs have a different lifetime from the invocation audit cache.
fn project_task_actions(
    base: &Utf8Path,
    task: &RecentTask,
    batch_heads: &BTreeMap<Uuid, Vec<Uuid>>,
    projection: &mut DashboardTaskProjection,
    gate: &mut crate::checkout_gate::Projection,
) {
    if matches!(
        task.metadata.status,
        TaskStatus::Queued | TaskStatus::WaitingForDependencies
    ) {
        if tui_launch_manifest_path(&task.task_dir).is_file() {
            projection.manifest = match read_tui_launch_manifest(&task.task_dir) {
                Ok(manifest) => Some(Ok(Arc::new(manifest))),
                Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => None,
                Err(error) => Some(Err(format!("{error:#}"))),
            };
        }
        let serial_predecessors = match &projection.manifest {
            Some(Ok(manifest)) => manifest.serial_predecessors(),
            _ => &[],
        };
        let prerequisites = crate::task_dependencies::EffectivePrerequisites::from_metadata(
            &task.metadata,
            serial_predecessors,
        );
        projection.git_wait = gate.wait_with_prerequisites(base, &task.metadata, &prerequisites);
        if task.metadata.status == TaskStatus::WaitingForDependencies {
            let evaluation = evaluate_task_dependencies(base, &task.metadata);
            projection.dependency_transition =
                evaluation.is_satisfied() || evaluation.problem_message().is_some();
        }
        if task.metadata.status == TaskStatus::Queued
            && (task.metadata.in_plan_group() || !task.metadata.depends_on.is_empty())
        {
            projection.dependency_wait =
                !evaluate_task_dependencies(base, &task.metadata).is_satisfied();
        }
        if task.metadata.serial
            && let Some(Ok(manifest)) = &projection.manifest
            && (queue_order::serial_for_each_batch_id(&task.metadata).is_none()
                || batch_heads.contains_key(&task.metadata.id))
        {
            let mut metadata = task.metadata.clone();
            // Serial predecessors are external delivery owners. The ordinary
            // dependency evaluation separately checks the group's sibling gate.
            if metadata.plan_member().is_some() {
                metadata.parent_subtask = None;
            }
            metadata.depends_on = manifest.serial_predecessors().to_vec();
            if let Some(earlier) = batch_heads.get(&metadata.id) {
                metadata.depends_on.extend_from_slice(earlier);
                metadata.depends_on.sort_unstable();
                metadata.depends_on.dedup();
            }
            #[cfg(test)]
            SERIAL_PREDECESSOR_CHECKS
                .with(|count| count.set(count.get() + metadata.depends_on.len()));
            projection.serial_ready = evaluate_task_dependencies(base, &metadata).is_satisfied();
        }
    }
    if task.metadata.status == TaskStatus::Blocked
        && let Ok(base) = task_base_from_task_dir(&task.task_dir, task.metadata.id)
        && let Ok(store) = ArtifactStore::open(&base, task.metadata.id)
    {
        projection.blocked_recovery = actionable_blocked_task_recovery(&store, &task.metadata);
    }
    if (projection.blocked_recovery.is_some()
        || matches!(
            task.metadata.status,
            TaskStatus::Stopped | TaskStatus::Failed
        ))
        && let Ok((id, version)) = crate::artifacts::read_json::<(Uuid, OffsetDateTime)>(
            task.task_dir.join("fix-ready.json"),
        )
        && task.metadata.id == id
        && task.metadata.updated_at == version
    {
        projection.fix_status = Some("Ready to resume");
    }
    if matches!(
        task.metadata.status,
        TaskStatus::WaitingForUser | TaskStatus::Blocked
    ) {
        for step in &task.metadata.steps {
            if let Some(dialog) = TuiApp::prepare_question_dialog(
                task,
                &step.id,
                projection.blocked_recovery.as_ref(),
            ) {
                if matches!(
                    dialog.checkpoint_body,
                    Some(CheckpointBody::Plan {
                        execution: Some(_),
                        ..
                    })
                ) {
                    projection.plan_models =
                        crate::task_runner::plan_models::preview(base, &task.metadata)
                            .map(Arc::new);
                }
                if let Some(CheckpointBody::Review(review)) = &dialog.checkpoint_body
                    && !review.artifact.blockers.is_empty()
                    && let Ok(models) = crate::task_runner::prospective_models(base, &task.metadata)
                {
                    let mut view = task.metadata.clone();
                    view.runtime_options = Some(models.options);
                    if let Some(context) = crate::task_runner::review_effort::preview(
                        &view,
                        &step.id,
                        models.config,
                        models.catalog,
                    ) {
                        projection.review_efforts.insert(step.id.clone(), context);
                    }
                }
                projection
                    .questions
                    .insert(step.id.clone(), Arc::new(dialog));
            }
        }
    }
}

#[cfg(test)]
pub(super) fn project_fixture_tasks(app: &mut TuiApp) {
    let batch_heads = serial_batch_heads(&app.recent_tasks);
    for task in &app.recent_tasks {
        let mut projection = load_dashboard_task_projection(
            task,
            &dashboard_audit_signature(task),
            PricingPeriod::current(),
        );
        project_task_actions(
            &app.state_dir,
            task,
            &batch_heads,
            &mut projection,
            &mut Default::default(),
        );
        app.dashboard_task_projections
            .insert(task.metadata.id, projection);
    }
    app.refresh_live_costs();
    app.refresh_step_preview_histories();
    app.dashboard_frame_cache.clear();
}

fn dashboard_audit_signature(task: &RecentTask) -> Vec<AuditFileSignature> {
    crate::tui::projections::record_projection_load();
    let metadata_path = task_metadata_path(&task.task_dir);
    let metadata = fs::metadata(&metadata_path).ok();
    let mut signature = vec![AuditFileSignature {
        path: metadata_path,
        len: metadata.as_ref().map_or(0, std::fs::Metadata::len),
        modified: metadata.and_then(|metadata| metadata.modified().ok()),
    }];
    signature.extend(
        task.metadata
            .step_executions
            .iter()
            .map(|execution| {
                let path = crate::artifacts::task_execution_file_path(
                    &task.task_dir,
                    &execution.execution_dir,
                    "harness-invocations.json",
                );
                let metadata = fs::metadata(&path).ok();
                AuditFileSignature {
                    path,
                    len: metadata.as_ref().map_or(0, std::fs::Metadata::len),
                    modified: metadata.and_then(|metadata| metadata.modified().ok()),
                }
            })
            .collect::<Vec<_>>(),
    );
    signature
}

fn load_dashboard_task_projection(
    task: &RecentTask,
    signature: &[AuditFileSignature],
    period: PricingPeriod,
) -> DashboardTaskProjection {
    let mut projection = DashboardTaskProjection {
        artifact_title: artifact_title(task),
        final_patch_ready: final_patch_path_is_real(task.task_dir.join("final.patch")),
        ..DashboardTaskProjection::default()
    };
    let active = matches!(
        task.metadata.status,
        TaskStatus::Running | TaskStatus::WaitingForUser
    );
    let mut loaded_steps = BTreeSet::new();
    let mut missing_audit_steps: Vec<String> = Vec::new();
    let plan_review =
        task.metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let mut missing_replan_audits = 0_usize;
    let explanation_by_id: BTreeMap<Uuid, &crate::artifacts::ExplanationUsage> = task
        .metadata
        .steps
        .iter()
        .flat_map(|step| &step.explanation_usage)
        .map(|record| (record.request_id, record))
        .collect();
    let mut attached_explanations = BTreeSet::new();
    let step_execution_counts: BTreeMap<&str, usize> =
        task.metadata
            .step_executions
            .iter()
            .fold(BTreeMap::new(), |mut counts, execution| {
                *counts.entry(execution.step_id.as_str()).or_default() += 1;
                counts
            });
    for execution in &task.metadata.step_executions {
        projection.executions.entry(execution.sequence).or_default();
    }
    for (execution, signature) in task
        .metadata
        .step_executions
        .iter()
        .zip(signature.iter().skip(1))
    {
        #[cfg(test)]
        DASHBOARD_AUDIT_LOAD_COUNT.with(|count| count.set(count.get().saturating_add(1)));
        for transcript in &execution.transcripts {
            if let crate::artifacts::TranscriptRequest::Explain { request_id, .. } =
                transcript.request
                && let Some(record) = explanation_by_id.get(&request_id).copied()
            {
                let cost = explanation_cost(record, period);
                let path = format!(
                    "{}/{}",
                    execution.execution_dir,
                    transcript.request.filename()
                );
                let provider = task_cost::lookup_provider(
                    record.provider.as_deref(),
                    Some(record.harness),
                    None,
                );
                projection.transcripts.entry(path).or_default().add(
                    record.usage,
                    &record.request_usage,
                    cost.clone(),
                    provider,
                );
                if attached_explanations.insert(request_id) {
                    let contribution = task_cost::AttemptUsage::from_cost(
                        cost,
                        task_cost::explanation_tokens(record),
                    );
                    projection
                        .executions
                        .entry(execution.sequence)
                        .or_default()
                        .parts
                        .explanations
                        .merge(&contribution);
                }
            }
        }
        // A new execution supersedes the prior attempt even before its audit exists.
        projection.step_quota_models.remove(&execution.step_id);
        projection.live_quota_keys.remove(&execution.step_id);
        let invocations =
            read_json::<Vec<crate::artifacts::HarnessInvocationAudit>>(&signature.path)
                .unwrap_or_default();
        let execution_projection = projection.executions.entry(execution.sequence).or_default();
        // A missing or corrupt audit must not erase a retained attempt.
        // Price the execution's invocation summary once here; marking the
        // step loaded keeps the step aggregate below from counting the
        // same attempt again.
        let mut summary_priced = false;
        if invocations.is_empty() && execution.invocation.is_some() {
            summary_priced = true;
            let summary = execution.invocation.as_deref().unwrap();
            let cost = task_cost::estimate_invocation_summary_cost_result(summary, period);
            let owner = if crate::diagnostic::origin(&task.metadata).is_some() {
                "ask"
            } else {
                &execution.step_id
            };
            loaded_steps.insert(owner.to_owned());
            let step = projection.steps.entry(owner.to_owned()).or_default();
            step.cost.add_invocation(cost.as_ref());
            step.context_window_compactions = step
                .context_window_compactions
                .saturating_add(summary.usage.context_window_compactions);
            let running_acp = summary.harness.is_acp()
                && summary.status == crate::artifacts::HarnessInvocationStatus::Running;
            let key = InvocationKey {
                task: task.metadata.id,
                step: execution.step_id.clone(),
                execution: execution.sequence,
                invocation: summary.invocation_index,
            };
            let summary_provider = task_cost::lookup_provider(
                summary.actual_provider.as_deref(),
                Some(summary.harness),
                None,
            );
            execution_projection.parts.invocations.insert(
                key.clone(),
                DashboardInvocationUsage {
                    running_acp,
                    usage: task_cost::AttemptUsage::from_cost(
                        cost.clone(),
                        task_cost::usage_tokens_for_provider(
                            summary.usage,
                            &summary.request_usage,
                            summary_provider,
                        ),
                    ),
                },
            );
            if active {
                let finalized = summary
                    .request_usage
                    .iter()
                    .any(|record| record.reported_turn_usd.is_some());
                step.invocations.insert(
                    key,
                    DashboardInvocationCost {
                        running_acp,
                        finalized,
                        cost,
                    },
                );
            }
        } else if invocations.is_empty() {
            let owner = if crate::diagnostic::origin(&task.metadata).is_some() {
                "ask"
            } else {
                &execution.step_id
            };
            missing_audit_steps.push(owner.to_owned());
        }
        if plan_review && execution.step_id == "replan" {
            if DashboardExecutionTiming::from_timestamps(execution).is_none() {
                execution_projection.replan_audit_timing =
                    replan_audit_timing(execution, &invocations);
            }
            // A new Plan resets the step aggregate. It cannot stand in for a
            // missing audit from a previous planning cycle.
            if invocations.is_empty()
                && !summary_priced
                && task.metadata.step("replan").is_none_or(|step| {
                    step.retry_state
                        .original_plan
                        .is_some_and(|plan| execution.sequence < plan)
                })
            {
                missing_replan_audits += 1;
            }
        }
        if invocations.is_empty() {
            continue;
        }
        execution_projection.parts.own_audit_loaded = true;
        // Unaccepted Fix executions have their own audits but belong to
        // the diagnostic Ask for task totals. Keep per-execution costs separate.
        let owner = if crate::diagnostic::origin(&task.metadata).is_some() {
            "ask"
        } else {
            &execution.step_id
        };
        loaded_steps.insert(owner.to_owned());
        let step = projection.steps.entry(owner.to_owned()).or_default();
        for invocation in &invocations {
            if let Some(record) = historical_acp_aggregate(invocation) {
                step.historical_acp_aggregates.push(record);
            }
            let key = InvocationKey {
                task: task.metadata.id,
                step: execution.step_id.clone(),
                execution: execution.sequence,
                invocation: invocation.invocation_index,
            };
            let running_acp = invocation.harness.is_acp()
                && invocation.status == crate::artifacts::HarnessInvocationStatus::Running;
            let running_antigravity = invocation.harness.real_kind() == HarnessKind::Antigravity
                && invocation.status == crate::artifacts::HarnessInvocationStatus::Running;
            let confirmed = if invocation.harness.real_kind() == HarnessKind::OpenCode {
                QuotaModel::confirmed_opencode_usage(&invocation.request_usage)
            } else {
                QuotaModel::confirmed_usage(&invocation.request_usage)
            };
            let actual = invocation
                .actual
                .as_ref()
                .and_then(|a| a.model.clone())
                .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
                .or(confirmed);
            if invocation.step_id == execution.step_id {
                projection.step_quota_models.remove(&execution.step_id);
                projection.live_quota_keys.remove(&execution.step_id);
                if running_antigravity {
                    projection
                        .live_quota_keys
                        .insert(execution.step_id.clone(), key.clone());
                }
                if let Some(model) = actual
                    && let Some(quota) = QuotaModel::new(invocation.harness, Some(model))
                {
                    projection
                        .step_quota_models
                        .insert(execution.step_id.clone(), quota);
                }
            } else if let Some(quota) = QuotaModel::new(
                invocation.harness,
                actual.or_else(|| invocation.requested_model.clone()),
            ) {
                // Keep the current classifier/labeler (including repair) separate from Plan.
                let auxiliary_key = if invocation.step_id
                    == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION
                {
                    Some(&mut projection.classification_key)
                } else if invocation.step_id == crate::harness_adapters::PLAN_LABELING_INVOCATION {
                    Some(&mut projection.labeling_key)
                } else {
                    None
                };
                if let Some(auxiliary_key) = auxiliary_key {
                    if task
                        .metadata
                        .latest_step_execution("plan")
                        .is_some_and(|latest| latest.sequence == execution.sequence)
                        && task.metadata.step("plan").is_some_and(|step| {
                            step.status != crate::artifacts::StepStatus::Pending
                        })
                    {
                        if let Some(previous) = auxiliary_key.replace(key.clone()) {
                            projection.auxiliary_quotas.remove(&previous);
                        }
                        projection.auxiliary_quotas.insert(key.clone(), quota);
                    }
                } else {
                    projection.auxiliary_quotas.insert(key.clone(), quota);
                }
            }
            let cost =
                estimate_harness_invocations_cost_result(std::slice::from_ref(invocation), period);
            let destination = task.metadata.transcript_destination(
                execution,
                invocation.invocation_index,
                invocation.role,
                invocation.started_at,
            );
            let invocation_usage = task_cost::AttemptUsage::from_cost(
                cost.clone(),
                task_cost::invocation_tokens(invocation),
            );
            projection
                .executions
                .entry(destination.sequence)
                .or_default()
                .parts
                .invocations
                .insert(
                    key.clone(),
                    DashboardInvocationUsage {
                        running_acp,
                        usage: invocation_usage,
                    },
                );
            let filename = if invocation.step_id
                == crate::harness_adapters::PLAN_LABELING_INVOCATION
            {
                crate::artifacts::TranscriptRequest::labeling(invocation.invocation_index)
                    .filename()
            } else if invocation.step_id == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION {
                execution
                    .transcripts
                    .iter()
                    .find(|t| {
                        matches!(
                            t.request,
                            crate::artifacts::TranscriptRequest::Classification { .. }
                        )
                    })
                    .map_or_else(
                        || {
                            crate::artifacts::TranscriptRequest::classification(
                                invocation.invocation_index,
                            )
                            .filename()
                        },
                        |t| t.request.filename(),
                    )
            } else {
                execution
                    .transcripts
                    .iter()
                    .find(|t| {
                        matches!(
                            t.request,
                            crate::artifacts::TranscriptRequest::Classification {
                                invocation: index,
                                ..
                            } | crate::artifacts::TranscriptRequest::UiPreview {
                                invocation: index,
                            } if index == invocation.invocation_index
                        )
                    })
                    .map_or_else(|| "transcript.md".to_owned(), |t| t.request.filename())
            };
            let path = format!("{}/{}", destination.execution_dir, filename);
            let invocation_provider = task_cost::lookup_provider(
                invocation
                    .actual
                    .as_ref()
                    .and_then(|actual| actual.provider.as_deref()),
                Some(invocation.harness),
                None,
            );
            projection.transcripts.entry(path).or_default().add(
                invocation.usage,
                &invocation.request_usage,
                cost.clone(),
                invocation_provider,
            );
            step.cost.add_invocation(cost.as_ref());
            if active {
                let finalized = invocation
                    .request_usage
                    .iter()
                    .any(|record| record.reported_turn_usd.is_some());
                step.invocations.insert(
                    key,
                    DashboardInvocationCost {
                        running_acp,
                        finalized,
                        cost,
                    },
                );
            }
            step.context_window_compactions = step
                .context_window_compactions
                .saturating_add(invocation.usage.context_window_compactions);
        }
        if let Some(metadata) = task.metadata.step(&execution.step_id) {
            Arc::make_mut(&mut projection.forecast_calls).record(metadata, invocations);
        }
    }
    // Attempts whose audit and summary are both unavailable still count
    // as unpriced work when a sibling attempt of the same step was
    // recorded, so the step total keeps its partial marker instead of
    // silently dropping the attempt. Steps with no recorded attempt at
    // all fall through to their aggregate estimate below. Replan keeps
    // its dedicated missing-audit accounting above.
    for owner in &missing_audit_steps {
        if owner != "replan"
            && loaded_steps.contains(owner)
            && let Some(step) = projection.steps.get_mut(owner)
        {
            step.cost.unpriceable_attempts = step.cost.unpriceable_attempts.saturating_add(1);
        }
    }
    for execution in &task.metadata.step_executions {
        let execution_projection = projection.executions.entry(execution.sequence).or_default();
        let parts = &mut execution_projection.parts;
        if parts.own_audit_loaded || !parts.invocations.is_empty() {
            continue;
        }
        let single = step_execution_counts
            .get(execution.step_id.as_str())
            .copied()
            == Some(1);
        let attributable = single
            && execution.transcript_routes.is_empty()
            && !execution.transcripts.iter().any(|t| {
                matches!(
                    t.request,
                    crate::artifacts::TranscriptRequest::Classification { .. }
                        | crate::artifacts::TranscriptRequest::Labeling { .. }
                )
            });
        if attributable && let Some(step_metadata) = task.metadata.step(&execution.step_id) {
            parts.fallback = Some(task_cost::AttemptUsage::from_cost(
                estimate_step_cost_result_at(step_metadata, period),
                task_cost::step_attempt_tokens(step_metadata),
            ));
        } else {
            parts.unavailable = true;
        }
    }
    for step_metadata in &task.metadata.steps {
        if !loaded_steps.contains(&step_metadata.id) {
            continue;
        }
        let executions: Vec<_> = task
            .metadata
            .step_executions
            .iter()
            .filter(|execution| execution.step_id == step_metadata.id)
            .collect();
        for record in &step_metadata.explanation_usage {
            if attached_explanations.contains(&record.request_id) {
                continue;
            }
            let sequence = if let [execution] = executions.as_slice() {
                Some(execution.sequence)
            } else {
                let mut matching = executions
                    .iter()
                    .filter(|execution| execution.attempt == record.origin_index);
                match (matching.next(), matching.next()) {
                    (Some(execution), None) => Some(execution.sequence),
                    _ => None,
                }
            };
            let Some(sequence) = sequence else {
                continue;
            };
            let execution_projection = projection.executions.entry(sequence).or_default();
            if execution_projection.parts.fallback.is_some() {
                continue;
            }
            let contribution = task_cost::AttemptUsage::from_cost(
                explanation_cost(record, period),
                task_cost::explanation_tokens(record),
            );
            execution_projection.parts.explanations.merge(&contribution);
        }
    }
    for execution_projection in projection.executions.values_mut() {
        execution_projection.refresh_usage();
    }
    for step_metadata in &task.metadata.steps {
        let step = projection
            .steps
            .entry(step_metadata.id.clone())
            .or_default();
        if active
            && matches!(
                step_metadata.status,
                crate::artifacts::StepStatus::Running
                    | crate::artifacts::StepStatus::WaitingForUser
            )
        {
            step.active_execution = task
                .metadata
                .latest_step_execution(&step_metadata.id)
                .map(|execution| execution.sequence);
        }
        for record in &step_metadata.explanation_usage {
            step.non_live_cost
                .merge_invocation(explanation_cost(record, period));
        }
        if loaded_steps.contains(&step_metadata.id) {
            for record in &step_metadata.explanation_usage {
                step.cost
                    .add_invocation(explanation_cost(record, period).as_ref());
            }
        } else {
            // A historical step aggregate is attributable only when there is one destination.
            let mut executions = task
                .metadata
                .step_executions
                .iter()
                .filter(|e| e.step_id == step_metadata.id);
            if let Some(execution) = executions.next()
                && executions.next().is_none()
                && execution.transcript_routes.is_empty()
                && !execution.transcripts.iter().any(|t| {
                    matches!(
                        t.request,
                        crate::artifacts::TranscriptRequest::Classification { .. }
                            | crate::artifacts::TranscriptRequest::Labeling { .. }
                    )
                })
            {
                let path = format!("{}/transcript.md", execution.execution_dir);
                projection.transcripts.entry(path).or_default().add(
                    task_cost::raw_main_step_usage(step_metadata).unwrap_or_default(),
                    task_cost::step_request_usage(step_metadata),
                    task_cost::main_step_cost(step_metadata, period),
                    task_cost::step_provider(step_metadata),
                );
            }
            step.context_window_compactions = step_metadata.usage.context_window_compactions;
            if (step_metadata.attempts > 0 && step_metadata.harness.is_some())
                || step_metadata.latest_harness_invocation.is_some()
            {
                step.cost
                    .add_invocation(estimate_step_cost_result_at(step_metadata, period).as_ref());
            }
        }
        projection.context_window_compactions = projection
            .context_window_compactions
            .saturating_add(step.context_window_compactions);
    }
    if missing_replan_audits > 0 {
        let step = projection.steps.entry("replan".into()).or_default();
        step.cost.unpriceable_attempts = step
            .cost
            .unpriceable_attempts
            .saturating_add(missing_replan_audits);
        step.non_live_cost.merge_invocation(None);
    }
    for id in dashboard_cost_step_ids(&task.metadata) {
        if let Some(step) = projection.steps.get(id) {
            projection.cost.merge(&step.cost);
        }
    }
    projection
}

// A Plan retry removes Replan from the schedule, but its executions still
// belong to the card and contribute to both recorded and live totals.
pub(super) fn dashboard_has_historical_replan(metadata: &TaskMetadata) -> bool {
    metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && metadata.step("replan").is_none()
        && metadata.latest_step_execution("replan").is_some()
}

pub(super) fn dashboard_cost_step_ids(metadata: &TaskMetadata) -> impl Iterator<Item = &str> {
    metadata
        .steps
        .iter()
        .map(|step| step.id.as_str())
        .chain(dashboard_has_historical_replan(metadata).then_some("replan"))
}

impl TuiApp {
    pub(super) fn refresh_active_task_dashboard(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.refresh_live_costs();
        // A periodic poll does not supersede an in-flight read. Even a worker
        // slower than the polling interval must be able to publish its result.
        if !self.task_dashboard_projection.loading {
            self.invalidate_task_dashboard_projection(Some(app_tx));
        }
    }

    pub(super) fn publish_dashboard_tasks(&mut self, snapshot: &TaskDashboardSnapshot) {
        self.dashboard_task_projections = snapshot.dashboard.clone();
        for active in self.active_tasks.values().filter(|a| !a.worker_exited) {
            if let Some((source, stage)) = active.fix_progress
                && let Some(projection) = self.dashboard_task_projections.get_mut(&source)
            {
                projection.fix_status = Some(stage);
            }
        }
    }

    /// Sample at the active-task cadence and when a new set of audit boundaries
    /// is published. Rebuild from reported prices so estimates can fall or vanish.
    pub(super) fn refresh_live_costs(&mut self) {
        let snapshots = self.live_acp_usage.snapshots();
        let mut costs = BTreeMap::<Uuid, BTreeMap<String, UsageCostResult>>::new();
        let period = PricingPeriod::current();
        for (key, snapshot) in &snapshots {
            let Some(step) = self
                .dashboard_task_projections
                .get(&key.task)
                .and_then(|task| task.steps.get(&key.step))
            else {
                continue;
            };
            // StepStarted publishes the execution before its first audit exists.
            // A runner registration can fill that gap, but cannot override a
            // terminal audit or move an estimate across attempts.
            if step.active_execution != Some(key.execution)
                || step
                    .invocations
                    .get(key)
                    .is_some_and(|i| !i.running_acp || i.finalized)
            {
                continue;
            }
            let total = costs
                .entry(key.task)
                .or_default()
                .entry(key.step.clone())
                .or_insert_with(|| {
                    let mut total = step.non_live_cost.clone();
                    for (audited, invocation) in &step.invocations {
                        if !invocation.running_acp
                            || invocation.finalized
                            || audited.execution != key.execution
                            || !snapshots.contains_key(audited)
                        {
                            total.merge_invocation(invocation.cost.clone());
                        }
                    }
                    total
                });
            total.merge_invocation(Some(estimate_live_acp_cost(snapshot, period)));
        }
        let mut execution_usages = BTreeMap::new();
        for (task_id, projection) in &self.dashboard_task_projections {
            if !snapshots.keys().any(|key| key.task == *task_id) {
                continue;
            }
            let recorded: BTreeMap<u32, task_cost::AttemptUsage> = projection
                .executions
                .iter()
                .map(|(sequence, execution)| (*sequence, execution.usage.clone()))
                .collect();
            let mut overlaid = BTreeMap::new();
            for (sequence, execution) in &projection.executions {
                overlaid.insert(
                    *sequence,
                    overlay_execution_usage(
                        *task_id, *sequence, projection, execution, &snapshots, period,
                    ),
                );
            }
            if overlaid != recorded {
                execution_usages.insert(*task_id, overlaid);
            }
        }
        let step_changed = costs != self.live_step_costs;
        let execution_changed = execution_usages != self.live_execution_usages;
        if step_changed {
            self.live_step_costs = costs;
        }
        if execution_changed {
            self.live_execution_usages = execution_usages;
        }
        if step_changed || execution_changed {
            self.dashboard_frame_cache.clear();
        }
        if execution_changed {
            self.refresh_step_preview_histories();
        }
    }

    pub(in crate::tui) fn execution_usage_map(
        &self,
        task_id: Uuid,
    ) -> BTreeMap<u32, task_cost::AttemptUsage> {
        if let Some(executions) = self.live_execution_usages.get(&task_id) {
            return executions.clone();
        }
        self.dashboard_task_projections
            .get(&task_id)
            .map(|projection| {
                projection
                    .executions
                    .iter()
                    .map(|(sequence, execution)| (*sequence, execution.usage.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn refresh_step_preview_histories(&mut self) {
        for dialog in &mut self.completion_result_dialogs {
            if dialog.history.is_none() {
                continue;
            }
            let Some(run) = self
                .recent_tasks
                .iter()
                .find(|run| run.metadata.id == dialog.task_id)
            else {
                continue;
            };
            let usages = if let Some(executions) = self.live_execution_usages.get(&dialog.task_id) {
                executions.clone()
            } else {
                match self.dashboard_task_projections.get(&dialog.task_id) {
                    Some(projection) => projection
                        .executions
                        .iter()
                        .map(|(sequence, execution)| (*sequence, execution.usage.clone()))
                        .collect(),
                    None => BTreeMap::new(),
                }
            };
            let Some(updated) = model_execution::StepHistory::capture_with_usage(
                &run.metadata,
                &dialog.step_id,
                &usages,
            ) else {
                continue;
            };
            if let Some(existing) = &dialog.history
                && existing.rows == updated.rows
                && existing.markdown == updated.markdown
            {
                continue;
            }
            dialog.history = Some(Arc::new(updated));
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct QueueProjectionSnapshot {
    pub(in crate::tui) items: Vec<QueueItem>,
    pub(in crate::tui) paused: bool,
    pub(in crate::tui) eligible: bool,
}

pub(in crate::tui) fn load_queue_projection(base: &Utf8Path) -> Result<QueueProjectionSnapshot> {
    record_projection_load();
    let store = QueueStore::new(base.to_path_buf());
    let (state, items) = store.list_items_with_state()?;
    let eligible = queue_work_eligible(&items, &state);
    Ok(QueueProjectionSnapshot {
        items,
        paused: state.paused,
        eligible,
    })
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct ConnectorConfigProjection {
    pub(in crate::tui) config: crate::connectors::ConnectorConfig,
}

pub(in crate::tui) fn load_connector_config_projection(
    base: &Utf8Path,
) -> Result<ConnectorConfigProjection> {
    record_projection_load();
    Ok(ConnectorConfigProjection {
        config: crate::connectors::load_connector_config(base)?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum RepositoryIndexLoadKind {
    Full,
    Branches,
    Mentions,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct RepositoryIndexProjection {
    pub(in crate::tui) chat_candidates: Option<(Utf8PathBuf, Vec<FileMentionCandidate>)>,
    pub(in crate::tui) candidates: Vec<FileMentionCandidate>,
    pub(in crate::tui) branches: Vec<BranchCandidate>,
    pub(in crate::tui) files: Vec<RepositoryFileIndexEntry>,
    pub(in crate::tui) branch_error: Option<String>,
    pub(in crate::tui) mention_text_cache: MentionTextCache,
    /// Last cached status for the active chat mention worktree.
    pub(in crate::tui) chat_status: Option<(Utf8PathBuf, GitStatusSnapshot)>,
    /// True when this publication refreshed the active chat worktree status.
    pub(in crate::tui) chat_status_refreshed: bool,
}

pub(in crate::tui) fn load_repository_index_projection(
    base: &Utf8Path,
    allowed_root: &Utf8Path,
    git_status: &GitStatusSnapshot,
    mut mention_text_cache: MentionTextCache,
) -> RepositoryIndexProjection {
    record_projection_load();
    let branches = load_branch_candidates(allowed_root, git_status.branch.as_deref());
    RepositoryIndexProjection {
        chat_candidates: None,
        candidates: load_file_mention_candidates(
            base,
            allowed_root,
            git_status,
            &mut mention_text_cache,
        ),
        branches: branches.as_ref().cloned().unwrap_or_default(),
        files: load_repository_file_index(allowed_root).unwrap_or_default(),
        branch_error: branches.err().map(|error| format!("{error:#}")),
        mention_text_cache,
        chat_status: None,
        chat_status_refreshed: false,
    }
}

impl TuiApp {
    pub(in crate::tui) fn start_projection_hydration(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.start_task_dashboard_projection_worker(app_tx);
        self.start_queue_projection_worker(app_tx);
        self.start_connector_config_projection_worker(app_tx);
        if self.explorer_visible() {
            self.invalidate_repository_index_projection(Some(app_tx));
        }
    }

    pub(in crate::tui) fn explorer_visible(&self) -> bool {
        self.side_panel_visible && self.active_side_panel == SidePanel::Explorer
    }

    pub(in crate::tui) fn ensure_explorer_index_hydration(&mut self) {
        if !self.explorer_visible() {
            return;
        }
        if !self.explorer.repository_index.is_empty() && !self.explorer_index_dirty {
            return;
        }
        if let Some(app_tx) = self.runtime_tx.clone() {
            self.invalidate_repository_index_projection(Some(&app_tx));
        }
    }

    pub(in crate::tui) fn invalidate_task_dashboard_projection(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.task_dashboard_projection.invalidate();
        if let Some(app_tx) = app_tx {
            self.start_task_dashboard_projection_worker(app_tx);
        }
    }

    pub(in crate::tui) fn invalidate_queue_projection(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.queue_projection.invalidate();
        if let Some(app_tx) = app_tx {
            self.start_queue_projection_worker(app_tx);
        }
    }

    pub(in crate::tui) fn invalidate_connector_config_projection(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.connector_config_projection.invalidate();
        if let Some(app_tx) = app_tx {
            self.start_connector_config_projection_worker(app_tx);
        }
    }

    pub(in crate::tui) fn invalidate_repository_index_projection(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.repository_index_dirty = true;
        self.explorer_index_dirty = true;
        self.invalidate_repository_parts(app_tx, RepositoryIndexLoadKind::Full);
    }

    /// Mark file mention data dirty without starting a worker; the next
    /// active mention session or explicit refresh loads it.
    pub(in crate::tui) fn mark_file_mentions_dirty(&mut self) {
        self.repository_index_dirty = true;
        self.explorer_index_dirty = true;
        self.chat_mention_status_dirty = true;
        self.repository_index_projection.invalidate();
    }

    /// Branch-picker demand: refresh only branch candidates, preserving the
    /// cached mention candidates, file index, and classification cache.
    pub(in crate::tui) fn invalidate_repository_branch_candidates(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.invalidate_repository_parts(app_tx, RepositoryIndexLoadKind::Branches);
    }

    /// Active mention-session demand: one tracked/untracked path query,
    /// preserving branch candidates and the file index.
    pub(in crate::tui) fn invalidate_repository_mention_candidates(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.invalidate_repository_parts(app_tx, RepositoryIndexLoadKind::Mentions);
    }

    fn invalidate_repository_parts(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
        kind: RepositoryIndexLoadKind,
    ) {
        self.repository_index_request_kind = kind;
        self.repository_index_projection.invalidate();
        if let Some(app_tx) = app_tx {
            self.start_repository_index_projection_worker_kind(app_tx, kind);
        }
    }

    fn start_task_dashboard_projection_worker(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let Some(generation) = self.task_dashboard_projection.begin_refresh() else {
            return false;
        };
        let base = self.state_dir.clone();
        let owns_workspace = self.owns_workspace();
        let recent_cache = self.recent_task_cache.clone();
        let audit_cache = self.dashboard_audit_cache.clone();
        let output_requests = self.task_output_projection_requests();
        // In the runtime each file view requests its own indexed snapshot
        // with the current folds. Avoid a second, eager tail read here.
        let previews = self
            .tabs
            .iter()
            .filter(|_| self.runtime_tx.is_none())
            .filter_map(|tab| match &tab.kind {
                MainTabKind::File(file) => Some((tab.id, file.path.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        let groups = self
            .recent_tasks
            .iter()
            .filter(|r| {
                self.owns_workspace()
                    && r.metadata.plan_group().is_some()
                    && r.metadata.status == TaskStatus::WaitingForDependencies
            })
            .map(|r| r.metadata.id)
            .collect::<Vec<_>>();
        let finishes = self.pending_finishes.clone();
        let signatures = self.projection_signatures.clone();
        let context = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for request in &output_requests {
                request.tab_id.hash(&mut hasher);
                request.task_id.hash(&mut hasher);
                for step in &request.expanded_steps {
                    step.hash(&mut hasher);
                }
            }
            for (id, path) in &previews {
                id.hash(&mut hasher);
                path.as_str().hash(&mut hasher);
            }
            for finish in &finishes {
                finish.task_id.hash(&mut hasher);
                finish.status.hash(&mut hasher);
            }
            for id in &groups {
                id.hash(&mut hasher);
            }
            hasher.finish()
        };
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let snapshot_base = base.clone();
            let result = tokio::task::spawn_blocking(move || {
                let groups_empty = groups.is_empty();
                for id in groups {
                    crate::task_runner::plan_subtasks::reconcile(&snapshot_base, id)
                        .map_err(|e| format!("{e:#}"))?;
                }
                let signature = groups_empty.then(|| {
                    task_dashboard_projection_signature(
                        &snapshot_base,
                        &recent_cache,
                        &output_requests,
                        &previews,
                        context,
                    )
                });
                if let Some(signature) = &signature {
                    let unchanged = {
                        let guard = signatures
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.task_dashboard.as_ref() == Some(signature)
                    };
                    if unchanged {
                        return Ok(None);
                    }
                }
                let loaded = load_task_dashboard_snapshot(
                    &snapshot_base,
                    recent_cache,
                    audit_cache,
                    output_requests,
                    PricingPeriod::current(),
                )
                .map(|mut snapshot| {
                    for (id, path) in previews {
                        if let Some(record) = snapshot
                            .interactive_sessions
                            .iter()
                            .find(|r| r.transcript_path.as_ref() == Some(&path))
                            && let Some(source) =
                                tasks::ArtifactPreviewSource::session(&path, record)
                        {
                            snapshot.session_previews.insert(id, source);
                        }
                    }
                    for finish in finishes {
                        let id = finish.task_id;
                        let Some(run) = snapshot.tasks.iter().find(|run| run.metadata.id == id)
                        else {
                            continue;
                        };
                        if finish.status != Some(TaskStatus::Completed)
                            && crate::diagnostic::origin(&run.metadata).is_none()
                        {
                            continue;
                        }
                        let usage = snapshot
                            .dashboard
                            .get(&id)
                            .map(|projection| {
                                projection
                                    .executions
                                    .iter()
                                    .map(|(sequence, execution)| {
                                        (*sequence, execution.usage.clone())
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if let Some(dialog) = TuiApp::prepare_completion_with_usage(run, &usage) {
                            snapshot.completions.insert(id, dialog);
                        }
                        let step = match run.metadata.workflow_id.as_str() {
                            AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID => AUDIT_CODEBASE_SUMMARY_STEP_ID,
                            AUDIT_CODEBASE_MODULES_WORKFLOW_ID => AUDIT_CODEBASE_MODULES_STEP_ID,
                            SUGGEST_FEATURES_WORKFLOW_ID => SUGGEST_FEATURES_STEP_ID,
                            FOR_EACH_EXTRACTOR_WORKFLOW_ID => FOR_EACH_EXTRACTOR_STEP_ID,
                            _ => continue,
                        };
                        let output = ArtifactStore::find_from(&snapshot_base, id)
                            .and_then(|store| store.read_artifact(step));
                        snapshot
                            .terminal_outputs
                            .insert(id, output.map_err(|error| format!("{error:#}")));
                    }
                    Box::new(snapshot)
                })
                .map_err(|error| format!("{error:#}"))?;
                if let Some(signature) = signature {
                    signatures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .task_dashboard = Some(signature);
                }
                Ok(Some(loaded))
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            let blocked = result
                .as_ref()
                .ok()
                .and_then(|snapshot| snapshot.as_ref())
                .map(|snapshot| {
                    snapshot
                        .tasks
                        .iter()
                        .filter(|task| {
                            owns_workspace
                                && crate::task_runner::blocked_worktree::needs_reconciliation(
                                    &task.metadata,
                                )
                        })
                        .map(|task| task.metadata.id)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            match result {
                Ok(Some(snapshot)) => {
                    let _ = tx.send(TuiMessage::Projection(
                        TuiProjectionMessage::TaskDashboard {
                            generation,
                            result: Ok(snapshot),
                        },
                    ));
                }
                Ok(None) => {
                    let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Unchanged {
                        generation,
                        domain: super::messages::ProjectionDomain::TaskDashboard,
                    }));
                }
                Err(error) => {
                    let _ = tx.send(TuiMessage::Projection(
                        TuiProjectionMessage::TaskDashboard {
                            generation,
                            result: Err(error),
                        },
                    ));
                }
            }
            if !blocked.is_empty() {
                let _ = tokio::task::spawn_blocking(move || {
                    for id in blocked {
                        let result = ArtifactStore::find_from(&base, id).and_then(|store| {
                            crate::task_runner::blocked_worktree::reconcile(&store)
                        });
                        if let Err(error) = result {
                            tracing::warn!("reconciling task {id} blocked worktree: {error:#}");
                        }
                    }
                })
                .await;
            }
        });
        true
    }

    fn start_queue_projection_worker(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let Some(generation) = self.queue_projection.begin_refresh() else {
            return false;
        };
        let base = self.state_dir.clone();
        let signatures = self.projection_signatures.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let signature = queue_projection_signature(&base);
                {
                    let guard = signatures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if guard.queue.as_ref() == Some(&signature) {
                        return Ok(None);
                    }
                }
                let snapshot =
                    load_queue_projection(&base).map_err(|error| format!("{error:#}"))?;
                signatures
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .queue = Some(signature);
                Ok(Some(snapshot))
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            match result {
                Ok(Some(snapshot)) => {
                    let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Queue {
                        generation,
                        result: Ok(snapshot),
                    }));
                }
                Ok(None) => {
                    let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Unchanged {
                        generation,
                        domain: super::messages::ProjectionDomain::Queue,
                    }));
                }
                Err(error) => {
                    let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Queue {
                        generation,
                        result: Err(error),
                    }));
                }
            }
        });
        true
    }

    fn start_connector_config_projection_worker(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let Some(generation) = self.connector_config_projection.begin_refresh() else {
            return false;
        };
        let base = self.state_dir.clone();
        let signatures = self.projection_signatures.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let signature = connector_config_signature(&base);
                {
                    let guard = signatures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if guard.connector_config.as_ref() == Some(&signature) {
                        return Ok(None);
                    }
                }
                let projection = load_connector_config_projection(&base)
                    .map_err(|error| format!("{error:#}"))?;
                signatures
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .connector_config = Some(signature);
                Ok(Some(projection))
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            match result {
                Ok(Some(projection)) => {
                    let _ = tx.send(TuiMessage::Projection(
                        TuiProjectionMessage::ConnectorConfig {
                            generation,
                            result: Ok(projection),
                        },
                    ));
                }
                Ok(None) => {
                    let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Unchanged {
                        generation,
                        domain: super::messages::ProjectionDomain::ConnectorConfig,
                    }));
                }
                Err(error) => {
                    let _ = tx.send(TuiMessage::Projection(
                        TuiProjectionMessage::ConnectorConfig {
                            generation,
                            result: Err(error),
                        },
                    ));
                }
            }
        });
        true
    }

    fn start_repository_index_projection_worker_kind(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        kind: RepositoryIndexLoadKind,
    ) -> bool {
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let Some(generation) = self.repository_index_projection.begin_refresh() else {
            return false;
        };
        let base = self.base_dir.clone();
        let allowed_root = self.git_base_dir().to_path_buf();
        let mention_active =
            file_mention_token_at(&self.composer.prompt, self.composer.cursor).is_some();
        let chat = match kind {
            RepositoryIndexLoadKind::Branches => None,
            RepositoryIndexLoadKind::Mentions => self
                .mention_worktree()
                .map(|(base, root)| (base.to_owned(), root.to_owned())),
            RepositoryIndexLoadKind::Full if mention_active => self
                .mention_worktree()
                .map(|(base, root)| (base.to_owned(), root.to_owned())),
            RepositoryIndexLoadKind::Full => None,
        };
        let git_status = self.git_status.clone();
        let chat_status_dirty = self.chat_mention_status_dirty;
        let mut previous = (*self.repository_index_projection.snapshot()).clone();
        previous.chat_status_refreshed = false;
        let tx = app_tx.clone();
        let intent = match kind {
            RepositoryIndexLoadKind::Branches | RepositoryIndexLoadKind::Mentions => {
                crate::git::GitInvocationIntent::ExplicitLoad
            }
            RepositoryIndexLoadKind::Full => crate::git::GitInvocationIntent::BackgroundInspection,
        };
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                crate::git::with_git_intent_sync(intent, || {
                    let projection = match kind {
                        RepositoryIndexLoadKind::Branches => {
                            let branches =
                                load_branch_candidates(&allowed_root, git_status.branch.as_deref());
                            previous.branches = branches.as_ref().cloned().unwrap_or_default();
                            previous.branch_error =
                                branches.err().map(|error| format!("{error:#}"));
                            previous
                        }
                        RepositoryIndexLoadKind::Mentions => {
                            if let Some((cwd, root)) = chat {
                                let cached = previous
                                    .chat_status
                                    .as_ref()
                                    .filter(|(path, _)| path == &root)
                                    .map(|(_, status)| status.clone());
                                let status = if !chat_status_dirty && cached.is_some() {
                                    cached.unwrap_or_default()
                                } else {
                                    match try_load_git_status(&root) {
                                        Ok(status) => {
                                            previous.chat_status =
                                                Some((root.clone(), status.clone()));
                                            previous.chat_status_refreshed = true;
                                            status
                                        }
                                        Err(_) => cached.unwrap_or_default(),
                                    }
                                };
                                let candidates = load_file_mention_candidates(
                                    &cwd,
                                    &root,
                                    &status,
                                    &mut previous.mention_text_cache,
                                );
                                previous.chat_candidates = Some((cwd, candidates));
                            } else {
                                previous.candidates = load_file_mention_candidates(
                                    &base,
                                    &allowed_root,
                                    &git_status,
                                    &mut previous.mention_text_cache,
                                );
                            }
                            previous
                        }
                        RepositoryIndexLoadKind::Full => {
                            let cache = std::mem::take(&mut previous.mention_text_cache);
                            let mut projection = load_repository_index_projection(
                                &base,
                                &allowed_root,
                                &git_status,
                                cache,
                            );
                            if let Some((cwd, root)) = chat {
                                let cached = projection
                                    .chat_status
                                    .as_ref()
                                    .filter(|(path, _)| path == &root)
                                    .map(|(_, status)| status.clone());
                                let status = if !chat_status_dirty && cached.is_some() {
                                    cached.unwrap_or_default()
                                } else {
                                    match try_load_git_status(&root) {
                                        Ok(status) => {
                                            projection.chat_status =
                                                Some((root.clone(), status.clone()));
                                            projection.chat_status_refreshed = true;
                                            status
                                        }
                                        Err(_) => cached.unwrap_or_default(),
                                    }
                                };
                                let candidates = load_file_mention_candidates(
                                    &cwd,
                                    &root,
                                    &status,
                                    &mut projection.mention_text_cache,
                                );
                                projection.chat_candidates = Some((cwd, candidates));
                            }
                            projection
                        }
                    };
                    Ok(projection)
                })
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result: std::result::Result<RepositoryIndexProjection, String>| result);
            let _ = tx.send(TuiMessage::Projection(
                TuiProjectionMessage::RepositoryIndex {
                    generation,
                    kind,
                    result: Box::new(result),
                },
            ));
        });
        true
    }

    pub(in crate::tui) fn handle_projection_message(
        &mut self,
        message: TuiProjectionMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiProjectionMessage::Unchanged { generation, domain } => match domain {
                super::messages::ProjectionDomain::TaskDashboard => {
                    let follow_up = self.task_dashboard_projection.finish_unchanged(generation);
                    if self.task_dashboard_projection.warning().is_none()
                        && self.task_dashboard_projection.is_loaded()
                    {
                        self.projection_warning = None;
                    }
                    if follow_up {
                        self.projection_signatures
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .task_dashboard = None;
                        if let Some(app_tx) = app_tx {
                            self.start_task_dashboard_projection_worker(app_tx);
                        }
                    }
                }
                super::messages::ProjectionDomain::Queue => {
                    let follow_up = self.queue_projection.finish_unchanged(generation);
                    if follow_up {
                        self.projection_signatures
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .queue = None;
                        if let Some(app_tx) = app_tx {
                            self.start_queue_projection_worker(app_tx);
                        }
                    }
                }
                super::messages::ProjectionDomain::ConnectorConfig => {
                    let follow_up = self
                        .connector_config_projection
                        .finish_unchanged(generation);
                    if follow_up {
                        self.projection_signatures
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .connector_config = None;
                        if let Some(app_tx) = app_tx {
                            self.start_connector_config_projection_worker(app_tx);
                        }
                    }
                }
            },
            TuiProjectionMessage::Charts { generation, result } => {
                self.publish_charts(generation, result)
            }
            TuiProjectionMessage::TaskDashboard { generation, result } => {
                let outcome = self
                    .task_dashboard_projection
                    .finish_refresh(generation, result.map(|snapshot| *snapshot));
                if outcome.published {
                    let snapshot = self.task_dashboard_projection.snapshot();
                    self.awaiting_dependency_refresh = false;
                    self.set_recent_tasks(snapshot.tasks.clone());
                    let session_records = snapshot.interactive_sessions.clone();
                    for tab in &mut self.tabs {
                        if let MainTabKind::File(file) = &mut tab.kind
                            && self.runtime_tx.is_some()
                            && session_records
                                .iter()
                                .any(|r| r.transcript_path.as_ref() == Some(&file.path))
                        {
                            file.transcript_max_scroll.get_or_insert(0);
                        }
                        if let MainTabKind::File(file) = &mut tab.kind
                            && let Some(source) = snapshot.session_previews.get(&tab.id)
                            && let Some(record) = session_records
                                .iter()
                                .find(|r| r.transcript_path.as_ref() == Some(&file.path))
                        {
                            file.session_preview = Some(source.clone());
                            file.transcript_max_scroll.get_or_insert(0);
                            self.task_artifact_views
                                .entry(tab.id)
                                .or_default()
                                .entry(file.path.clone())
                                .or_default()
                                .folds
                                .turn_ended = record.status.is_terminal();
                        }
                    }
                    self.recent_task_cache = snapshot.recent_cache.clone();
                    self.dashboard_audit_cache = snapshot.audit_cache.clone();
                    self.publish_dashboard_tasks(&snapshot);
                    self.refresh_live_costs();
                    self.refresh_step_preview_histories();
                    for (tab_id, entries) in &snapshot.tab_output_entries {
                        if let Some(MainTab {
                            kind: MainTabKind::Task(tab),
                            ..
                        }) = self.tabs.iter_mut().find(|tab| tab.id == *tab_id)
                            && let Some(key) = tab.output.selected_key.as_ref()
                            && let Some(selected) = entries
                                .iter()
                                .position(|entry| entry.selection_key() == *key)
                        {
                            tab.output.selected = selected;
                        }
                    }
                    self.publish_session_snapshot(session_records);
                    self.apply_pending_limit_observation();
                    self.dashboard_frame_cache.clear();
                    self.apply_pending_finishes(app_tx);
                }
                if let Some(error) = self.task_dashboard_projection.warning() {
                    self.projection_warning =
                        Some(format!("Task projection refresh failed: {error}"));
                } else if self.task_dashboard_projection.is_loaded() {
                    self.projection_warning = None;
                }
                if outcome.follow_up {
                    self.projection_signatures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .task_dashboard = None;
                    if let Some(app_tx) = app_tx {
                        self.start_task_dashboard_projection_worker(app_tx);
                    }
                }
            }
            TuiProjectionMessage::Queue { generation, result } => {
                let outcome = self.queue_projection.finish_refresh(generation, result);
                if outcome.published {
                    let snapshot = self.queue_projection.snapshot();
                    self.queue_items = snapshot.items.clone();
                    self.queue_paused = snapshot.paused;
                    self.selected_queue_item = self
                        .selected_queue_item
                        .min(self.queue_items.len().saturating_sub(1));
                    self.queue_warning = first_queue_blocker(&self.queue_items)
                        .map(|blocker| queue_blocker_warning(&blocker, self.icon_mode));
                    self.dashboard_frame_cache.clear();
                }
                if let Some(error) = self.queue_projection.warning() {
                    self.queue_warning = Some(format!("Queue projection refresh failed: {error}"));
                }
                if outcome.follow_up {
                    self.projection_signatures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .queue = None;
                    if let Some(app_tx) = app_tx {
                        self.start_queue_projection_worker(app_tx);
                    }
                }
            }
            TuiProjectionMessage::ConnectorConfig { generation, result } => {
                let outcome = self
                    .connector_config_projection
                    .finish_refresh(generation, result);
                if outcome.follow_up {
                    self.projection_signatures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .connector_config = None;
                    if let Some(app_tx) = app_tx {
                        self.start_connector_config_projection_worker(app_tx);
                    }
                }
            }
            TuiProjectionMessage::RepositoryIndex {
                generation,
                kind,
                result,
            } => {
                let outcome = self
                    .repository_index_projection
                    .finish_refresh(generation, *result);
                if outcome.published {
                    let snapshot = self.repository_index_projection.snapshot();
                    self.file_mention_candidates = snapshot.candidates.clone();
                    if kind == RepositoryIndexLoadKind::Full {
                        self.explorer
                            .replace_repository_index(snapshot.files.clone());
                        self.explorer_index_dirty = false;
                    }
                    if kind != RepositoryIndexLoadKind::Branches {
                        self.repository_index_dirty = false;
                        if snapshot.chat_status_refreshed {
                            self.chat_mention_status_dirty = false;
                        }
                    }
                    if !self.prompt_has_selection()
                        && file_mention_token_at(&self.composer.prompt, self.composer.cursor)
                            .is_some()
                    {
                        self.refresh_file_completion(true);
                    }
                }
                if kind == RepositoryIndexLoadKind::Branches && self.branch_picker.is_some() {
                    let snapshot = self.repository_index_projection.snapshot();
                    let discovery_error = snapshot
                        .branch_error
                        .clone()
                        .or_else(|| {
                            self.repository_index_projection
                                .warning()
                                .map(str::to_owned)
                        })
                        .map(|error| format!("branch list unavailable: {error}"));
                    if let Some(picker) = self.branch_picker.as_mut() {
                        if outcome.published {
                            picker.candidates = snapshot.branches.clone();
                            picker.clamp_for_filter();
                        }
                        picker.discovery_error = discovery_error;
                    }
                }
                if let Some(error) = self.repository_index_projection.warning() {
                    self.projection_warning =
                        Some(format!("Repository index refresh failed: {error}"));
                } else if self.repository_index_projection.is_loaded() {
                    self.projection_warning = None;
                }
                if outcome.follow_up
                    && let Some(app_tx) = app_tx
                {
                    let kind = self.repository_index_request_kind;
                    self.start_repository_index_projection_worker_kind(app_tx, kind);
                }
            }
            TuiProjectionMessage::RepositoryTabs { generation, files } => {
                if self.branch_reload_generation != generation {
                    return;
                }
                for (tab_id, content) in files {
                    if let Some(MainTab {
                        kind: MainTabKind::File(file),
                        ..
                    }) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
                    {
                        file.replace_content(content);
                        file.layout.reloading = false;
                    }
                }
            }
        }
    }

    pub(in crate::tui) fn task_output_projection_requests(
        &self,
    ) -> Vec<TaskOutputProjectionRequest> {
        self.tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::Task(task) => Some(TaskOutputProjectionRequest {
                    tab_id: tab.id,
                    task_id: task.task_id,
                    expanded_steps: task.output.expanded_folders.clone(),
                }),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replan_execution_timing_prefers_timestamps_and_unions_audit_intervals() {
        fn invocation(
            step_id: &str,
            attempt: u32,
            started_at: OffsetDateTime,
            completed_at: Option<OffsetDateTime>,
            status: crate::artifacts::HarnessInvocationStatus,
        ) -> crate::artifacts::HarnessInvocationAudit {
            crate::artifacts::HarnessInvocationAudit {
                selection: None,
                step_id: step_id.to_owned(),
                invocation_index: 1,
                attempt,
                harness: HarnessKind::FakeCodex,
                role: None,
                mode: StepMode::ReadOnly,
                cwd: Utf8PathBuf::from("."),
                requested_model: None,
                requested_effort: None,
                requested_service_tier: None,
                requested_sandbox: None,
                requested_approval: None,
                image_attachments: Vec::new(),
                started_at,
                completed_at,
                status,
                error: None,
                actual: None,
                usage: Default::default(),
                request_usage: Vec::new(),
                idle_recoveries: 0,
                idle_recovery_notes: Vec::new(),
            }
        }

        let epoch = OffsetDateTime::UNIX_EPOCH;
        let mut metadata = TaskMetadata::new(
            "replan timing",
            Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        let sequence = metadata.record_step_execution_start("replan", 1, epoch);
        metadata.complete_step_execution(sequence, epoch + time::Duration::seconds(12));
        let execution = metadata.execution(sequence).unwrap();
        assert_eq!(
            DashboardExecutionTiming::from_timestamps(execution).unwrap(),
            DashboardExecutionTiming {
                elapsed_ms: Some(12_000),
                incomplete: false,
            }
        );

        let mut unfinished = execution.clone();
        unfinished.completed_at = None;
        let audits = vec![
            invocation(
                "replan",
                1,
                epoch,
                Some(epoch + time::Duration::seconds(5)),
                crate::artifacts::HarnessInvocationStatus::Completed,
            ),
            invocation(
                "replan",
                1,
                epoch + time::Duration::seconds(4),
                Some(epoch + time::Duration::seconds(12)),
                crate::artifacts::HarnessInvocationStatus::Completed,
            ),
            invocation(
                "plan_difficulty",
                1,
                epoch,
                Some(epoch + time::Duration::seconds(100)),
                crate::artifacts::HarnessInvocationStatus::Completed,
            ),
            invocation(
                "replan",
                2,
                epoch,
                Some(epoch + time::Duration::seconds(100)),
                crate::artifacts::HarnessInvocationStatus::Completed,
            ),
        ];
        assert_eq!(
            replan_audit_timing(&unfinished, &audits),
            DashboardExecutionTiming {
                elapsed_ms: Some(12_000),
                incomplete: false,
            }
        );
        let mut with_unfinished = audits.clone();
        with_unfinished.push(invocation(
            "replan",
            1,
            epoch + time::Duration::seconds(12),
            None,
            crate::artifacts::HarnessInvocationStatus::Running,
        ));
        assert_eq!(
            replan_audit_timing(&unfinished, &with_unfinished),
            DashboardExecutionTiming {
                elapsed_ms: Some(12_000),
                incomplete: true,
            }
        );
        let reversed = vec![invocation(
            "replan",
            1,
            epoch + time::Duration::seconds(12),
            Some(epoch),
            crate::artifacts::HarnessInvocationStatus::Completed,
        )];
        assert_eq!(
            replan_audit_timing(&unfinished, &reversed),
            DashboardExecutionTiming {
                elapsed_ms: None,
                incomplete: true,
            }
        );
    }

    #[test]
    fn routed_estimate_has_one_destination() {
        let task = Uuid::new_v4();
        let key = InvocationKey {
            task,
            step: "git".into(),
            execution: 1,
            invocation: 1,
        };
        let mut projection = DashboardTaskProjection::default();
        projection
            .steps
            .entry(key.step.clone())
            .or_default()
            .active_execution = Some(1);
        projection.executions.entry(1).or_default();
        projection
            .executions
            .entry(2)
            .or_default()
            .parts
            .invocations
            .insert(
                key.clone(),
                DashboardInvocationUsage {
                    running_acp: true,
                    usage: Default::default(),
                },
            );
        let live = crate::acp::live_usage::LiveUsage {
            reported_usd: Some(1.0),
            reported_usd_final: true,
            ..Default::default()
        };
        let period = PricingPeriod::current();
        let expected = task_cost::estimate_live_acp_usage(&live, period);
        let snapshots = BTreeMap::from([(key, live)]);
        assert_ne!(expected, task_cost::AttemptUsage::default());
        for seq in [1, 2] {
            let usage = overlay_execution_usage(
                task,
                seq,
                &projection,
                &projection.executions[&seq],
                &snapshots,
                period,
            );
            if seq == 1 {
                assert_eq!(usage, task_cost::AttemptUsage::default());
            } else {
                assert_eq!(usage, expected);
            }
        }
    }

    #[test]
    fn stale_results_are_ignored_and_invalidations_coalesce() {
        let mut store = ProjectionStore::<Vec<u8>>::default();
        let generation = store.begin_refresh().unwrap();
        store.invalidate();
        assert!(store.begin_refresh().is_none());
        assert_eq!(
            store.finish_refresh(generation, Ok(vec![1])),
            ProjectionRefreshOutcome {
                published: false,
                follow_up: true,
            }
        );
        assert!(!store.is_loaded());
        let current = store.begin_refresh().unwrap();
        assert_eq!(
            store.finish_refresh(current, Ok(vec![2])),
            ProjectionRefreshOutcome {
                published: true,
                follow_up: false,
            }
        );
        assert_eq!(store.snapshot().as_slice(), &[2]);
    }

    #[test]
    fn failure_retains_last_good_snapshot_and_recovery_clears_warning() {
        let mut store = ProjectionStore::<Vec<u8>>::default();
        let first = store.begin_refresh().unwrap();
        assert!(store.finish_refresh(first, Ok(vec![7])).published);
        store.invalidate();
        let failed = store.begin_refresh().unwrap();
        assert!(
            !store
                .finish_refresh(failed, Err("broken".to_owned()))
                .published
        );
        assert_eq!(store.snapshot().as_slice(), &[7]);
        assert_eq!(store.warning(), Some("broken"));
        store.invalidate();
        let recovered = store.begin_refresh().unwrap();
        assert!(store.finish_refresh(recovered, Ok(vec![8])).published);
        assert_eq!(store.snapshot().as_slice(), &[8]);
        assert_eq!(store.warning(), None);
    }

    #[test]
    fn unchanged_projection_completion_preserves_published_generation_and_follows_up_on_invalidation()
     {
        let mut store = ProjectionStore::<Vec<u8>>::default();
        let first = store.begin_refresh().unwrap();
        assert!(store.finish_refresh(first, Ok(vec![1])).published);
        assert_eq!(store.published_generation(), first);

        // Unchanged completion does not advance published_generation or request follow-up.
        store.invalidate();
        let second = store.begin_refresh().unwrap();
        assert!(!store.finish_unchanged(second));
        assert_eq!(store.published_generation(), first);
        assert_eq!(store.snapshot().as_slice(), &[1]);

        // An invalidation arriving while a refresh is in-flight triggers a follow-up even on unchanged.
        store.invalidate();
        let third = store.begin_refresh().unwrap();
        store.invalidate();
        assert!(store.finish_unchanged(third));
        assert_eq!(store.published_generation(), first);
    }

    #[test]
    fn project_refresh_signature_ignores_unexpanded_subdirectories() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let target_nested = root.join("target").join("debug").join("deps");
        let expanded_dir = root.join("src");
        std::fs::create_dir_all(&target_nested).unwrap();
        std::fs::create_dir_all(&expanded_dir).unwrap();
        let expanded = BTreeSet::from([expanded_dir.clone()]);

        let before = project_refresh_signature(&root, &root, true, &expanded, None);
        // Mutating files inside an unexpanded directory (e.g. target/) must not change signature.
        std::fs::write(target_nested.join("artifact.rlib"), b"12345").unwrap();
        let after_unexpanded = project_refresh_signature(&root, &root, true, &expanded, None);
        assert_eq!(before, after_unexpanded);

        // Mutating an expanded directory's immediate entries must change the signature.
        std::fs::write(expanded_dir.join("lib.rs"), b"pub fn hi() {}\n").unwrap();
        let after_expanded = project_refresh_signature(&root, &root, true, &expanded, None);
        assert_ne!(before, after_expanded);
    }

    #[test]
    fn projection_normalizes_legacy_antigravity_transcripts_and_preserves_fallback_copilot_charges()
    {
        let legacy_usage = crate::artifacts::StepUsageMetrics {
            tokens_read: 80_000,
            tokens_cached: 20_000,
            tokens_written: 10_000,
            ..Default::default()
        };
        let mut agg_only = TranscriptUsage::default();
        agg_only.add(legacy_usage, &[], None, task_cost::Provider::Antigravity);
        assert_eq!(agg_only.tokens.tokens_read, 100_000);
        assert_eq!(agg_only.tokens.tokens_cached, 20_000);

        let record = crate::artifacts::RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("gemini-4-neon".into()),
            input_tokens: 80_000,
            cached_input_tokens: 20_000,
            cache_write_input_tokens: Some(0),
            output_tokens: 10_000,
            ..Default::default()
        };
        let mut with_req = TranscriptUsage::default();
        with_req.add(
            legacy_usage,
            std::slice::from_ref(&record),
            None,
            task_cost::Provider::Antigravity,
        );
        assert_eq!(with_req.tokens.tokens_read, 100_000);

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let copilot_record = crate::artifacts::RequestUsageRecord {
            provider: Some("copilot".into()),
            model_id: Some("unknown-model".into()),
            copilot_provenance: Some("acp/assistant.usage".into()),
            input_tokens: 1_000,
            reported_turn_usd: Some(0.into()),
            copilot_nano_aiu: Some(250_000_000),
            copilot_premium_requests: Some(2.into()),
            ..Default::default()
        };
        let mut metadata = crate::artifacts::TaskMetadata::new(
            "ask",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.steps.push(crate::artifacts::StepTaskMetadata {
            id: "ask".into(),
            harness: Some(HarnessKind::Copilot),
            mode: crate::workflows::types::StepMode::ReadOnly,
            status: crate::artifacts::StepStatus::Completed,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: None,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: copilot_record.usage(),
            request_usage: vec![copilot_record],
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        });
        let task = RecentTask {
            task_dir: root,
            metadata,
        };
        let signature = dashboard_audit_signature(&task);
        let projection = load_dashboard_task_projection(&task, &signature, PricingPeriod::Verified);
        assert_eq!(
            projection.steps["ask"].cost.copilot.text().as_deref(),
            Some("0.25 AI credits · 2 premium requests")
        );
        assert_eq!(
            projection.cost.copilot.text().as_deref(),
            Some("0.25 AI credits · 2 premium requests")
        );
    }

    #[test]
    fn projection_tracks_labeling_key_and_attributes_usage_to_labeling_transcript() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut metadata = crate::artifacts::TaskMetadata::new(
            "plan_implement_review",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.status = crate::artifacts::TaskStatus::Running;
        metadata.record_step_execution_start("plan", 1, now);
        metadata.step_executions[0]
            .transcripts
            .push(crate::artifacts::AuxiliaryTranscript {
                request: crate::artifacts::TranscriptRequest::labeling(2),
                status: crate::artifacts::TranscriptStatus::Completed,
            });
        let exec_dir = metadata.step_executions[0].execution_dir.clone();
        metadata.steps.push(crate::artifacts::StepTaskMetadata {
            id: "plan".into(),
            harness: Some(HarnessKind::Codex),
            mode: crate::workflows::types::StepMode::ReadOnly,
            status: crate::artifacts::StepStatus::Running,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: None,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(now),
            completed_at: None,
        });
        let store = crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
        let labeling_usage = crate::artifacts::StepUsageMetrics {
            tokens_read: 500,
            tokens_written: 40,
            ..Default::default()
        };
        let audit = crate::artifacts::HarnessInvocationAudit {
            selection: None,
            step_id: crate::harness_adapters::PLAN_LABELING_INVOCATION.into(),
            invocation_index: 2,
            attempt: 1,
            harness: HarnessKind::Codex,
            role: Some(crate::workflows::types::HarnessRole::Labeling),
            mode: crate::workflows::types::StepMode::ReadOnly,
            cwd: ".".into(),
            requested_model: Some("gpt-5.3-luna".into()),
            requested_effort: Some("low".into()),
            requested_service_tier: None,
            requested_sandbox: None,
            requested_approval: None,
            image_attachments: Vec::new(),
            started_at: now,
            completed_at: Some(now),
            status: crate::artifacts::HarnessInvocationStatus::Completed,
            error: None,
            actual: None,
            usage: labeling_usage,
            request_usage: Vec::new(),
            idle_recoveries: 0,
            idle_recovery_notes: Vec::new(),
        };
        store.write_harness_invocations("plan", &[audit]).unwrap();
        let task = RecentTask {
            task_dir: store.root().to_path_buf(),
            metadata,
        };
        let signature = dashboard_audit_signature(&task);
        let projection = load_dashboard_task_projection(&task, &signature, PricingPeriod::Verified);
        let expected_key = InvocationKey {
            task: task.metadata.id,
            step: "plan".into(),
            execution: 1,
            invocation: 2,
        };
        assert_eq!(projection.labeling_key, Some(expected_key.clone()));
        assert!(projection.auxiliary_quotas.contains_key(&expected_key));
        let transcript_path = format!("{exec_dir}/labeling.md");
        let transcript = projection
            .transcripts
            .get(&transcript_path)
            .expect("labeling.md transcript usage");
        assert_eq!(transcript.tokens.tokens_read, 500);
        assert_eq!(transcript.tokens.tokens_written, 40);
    }

    #[test]
    fn task_dashboard_projection_signature_ignores_streaming_logs_and_terminal_subdirs() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::UNIX_EPOCH;

        // Create one running task and one completed terminal task.
        let mut running = TaskMetadata::new(
            "plan_implement_review",
            root.clone(),
            None,
            TaskKind::Workflow,
            1,
        );
        running.status = TaskStatus::Running;
        running.record_step_execution_start("plan", 1, now);
        let running_store = ArtifactStore::create(&root, &running).unwrap();
        let running_exec = running_store
            .root()
            .join(&running.step_executions[0].execution_dir);
        fs::create_dir_all(&running_exec).unwrap();
        fs::write(running_exec.join("prompt.md"), "prompt").unwrap();
        fs::write(running_exec.join("transcript.md"), "line 1\n").unwrap();
        fs::write(running_exec.join("stdout.log"), "out 1\n").unwrap();
        fs::write(running_exec.join("stderr.log"), "err 1\n").unwrap();

        let mut terminal = TaskMetadata::new(
            "plan_implement_review",
            root.clone(),
            None,
            TaskKind::Workflow,
            1,
        );
        terminal.status = TaskStatus::Completed;
        terminal.record_step_execution_start("plan", 1, now);
        let terminal_store = ArtifactStore::create(&root, &terminal).unwrap();
        let terminal_exec = terminal_store
            .root()
            .join(&terminal.step_executions[0].execution_dir);
        fs::create_dir_all(&terminal_exec).unwrap();

        // Create an interactive session with session.json + background.jsonl.
        let session_dir = root.join(".forgra/sessions/session-1");
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(session_dir.join("session.json"), "{}").unwrap();
        fs::write(session_dir.join("background.jsonl"), "row 1\n").unwrap();

        let mut recent_cache = RecentTaskCache::default();
        let _ = load_recent_tasks_cached(&root, &mut recent_cache).unwrap();

        let open_running = vec![TaskOutputProjectionRequest {
            tab_id: 1,
            task_id: running.id,
            expanded_steps: BTreeSet::new(),
        }];
        let baseline =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);

        // Appending to streaming logs, transcript.md, session background.jsonl,
        // or writing inside an unchanged terminal task's execution dir must NOT
        // invalidate the dashboard signature.
        fs::write(running_exec.join("stdout.log"), "out 1\nout 2\nout 3\n").unwrap();
        fs::write(running_exec.join("stderr.log"), "err 1\nerr 2\nerr 3\n").unwrap();
        fs::write(
            running_exec.join("transcript.md"),
            "line 1\nstreaming delta 2\nstreaming delta 3\n",
        )
        .unwrap();
        fs::write(
            session_dir.join("background.jsonl"),
            "row 1\nrow 2\nrow 3\n",
        )
        .unwrap();
        fs::write(
            terminal_exec.join("harness-invocations.json"),
            "[{\"ignored\":true}]",
        )
        .unwrap();

        let after_noise =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_eq!(baseline, after_noise);

        // Creating a new visible file for the open task MUST invalidate.
        fs::write(running_exec.join("plan.md"), "# Plan\n").unwrap();
        let after_new_visible =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(baseline, after_new_visible);

        // Updating harness-invocations.json on the running task MUST invalidate.
        fs::write(running_exec.join("harness-invocations.json"), "[]").unwrap();
        let after_audit =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_new_visible, after_audit);

        // Updating final.patch, fix-ready.json, session.json, queue items, or
        // task.json MUST invalidate.
        fs::write(running_store.root().join("final.patch"), "diff --git\n").unwrap();
        let after_patch =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_audit, after_patch);

        fs::write(running_store.root().join("fix-ready.json"), "[]").unwrap();
        let after_fix_ready =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_patch, after_fix_ready);

        fs::write(session_dir.join("session.json"), "{\"updated\":true}").unwrap();
        let after_session =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_fix_ready, after_session);

        let queue_items = root.join(".forgra/queue/items");
        fs::create_dir_all(&queue_items).unwrap();
        fs::write(queue_items.join("item-1.json"), "{}").unwrap();
        let after_queue =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_session, after_queue);

        let mut ask = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        ask.status = TaskStatus::Completed;
        let ask_store = ArtifactStore::create(&root, &ask).unwrap();
        let ask_seq = ask_store.root().join("ask-chat/1");
        fs::create_dir_all(&ask_seq).unwrap();
        fs::write(ask_seq.join("session.json"), "{}").unwrap();
        let after_ask_chat =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_queue, after_ask_chat);

        // Reload recent_cache so ask task is cached, then verify ask-chat/1/session.json updates invalidate.
        let _ = load_recent_tasks_cached(&root, &mut recent_cache).unwrap();
        let ask_cached_sig =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        fs::write(ask_seq.join("session.json"), "{\"turns\":2}").unwrap();
        let after_ask_update =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(ask_cached_sig, after_ask_update);

        // Queued task tui-launch.json changes MUST invalidate.
        let mut queued = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        queued.status = TaskStatus::Queued;
        let queued_store = ArtifactStore::create(&root, &queued).unwrap();
        let _ = load_recent_tasks_cached(&root, &mut recent_cache).unwrap();
        let queued_sig =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        fs::write(tui_launch_manifest_path(queued_store.root()), "{\"v\":1}").unwrap();
        let after_manifest =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(queued_sig, after_manifest);

        // task.json mutation MUST invalidate.
        let meta_path = task_metadata_path(running_store.root());
        let mut meta_bytes = fs::read_to_string(&meta_path).unwrap();
        meta_bytes.push('\n');
        fs::write(&meta_path, meta_bytes).unwrap();
        let after_task_json =
            task_dashboard_projection_signature(&root, &recent_cache, &open_running, &[], 0);
        assert_ne!(after_manifest, after_task_json);
    }

    #[test]
    fn queue_projection_signature_ignores_queue_logs_and_detects_state_and_item_changes() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let queue_dir = root.join(".forgra/queue");
        fs::create_dir_all(queue_dir.join("items")).unwrap();
        fs::create_dir_all(queue_dir.join("logs")).unwrap();
        fs::write(queue_dir.join("state.json"), "{\"paused\":false}").unwrap();
        fs::write(queue_dir.join("items/1.json"), "{\"status\":\"queued\"}").unwrap();
        fs::write(queue_dir.join("logs/1.log"), "initial log\n").unwrap();

        let before = queue_projection_signature(&root);
        fs::write(
            queue_dir.join("logs/1.log"),
            "initial log\nmore log lines\n",
        )
        .unwrap();
        fs::write(queue_dir.join("logs/2.log"), "another log\n").unwrap();
        assert_eq!(before, queue_projection_signature(&root));

        fs::write(queue_dir.join("state.json"), "{\"paused\":true}").unwrap();
        let after_state = queue_projection_signature(&root);
        assert_ne!(before, after_state);

        fs::write(queue_dir.join("items/1.json"), "{\"status\":\"delivered\"}").unwrap();
        let after_item = queue_projection_signature(&root);
        assert_ne!(after_state, after_item);
    }

    #[test]
    fn project_refresh_signature_detects_task_json_changes() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let expanded = BTreeSet::new();

        let before = project_refresh_signature(&root, &root, false, &expanded, None);
        let meta_path = task_metadata_path(store.root());
        let mut text = fs::read_to_string(&meta_path).unwrap();
        text.push_str("\n ");
        fs::write(&meta_path, text).unwrap();
        let after = project_refresh_signature(&root, &root, false, &expanded, None);
        assert_ne!(before, after);
    }
}
