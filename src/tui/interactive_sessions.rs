use crate::path_containment::ContainmentRoots;

use super::*;

const INTERACTIVE_SESSIONS_DIR: &str = "sessions";
const INTERACTIVE_SESSION_METADATA_FILE: &str = "session.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum InteractiveSessionStatus {
    Running,
    Completed,
    Failed,
    Killed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum InteractiveSessionTurnStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Killed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InteractiveSessionTurnRecord {
    pub(super) index: u32,
    pub(super) status: InteractiveSessionTurnStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) turn_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) started_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) completed_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "StepUsageMetrics::is_empty")]
    pub(super) usage: StepUsageMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InteractiveSessionRecord {
    pub(super) id: Uuid,
    pub(super) harness: InteractiveHarness,
    pub(super) title: String,
    pub(super) cwd: Utf8PathBuf,
    pub(super) status: InteractiveSessionStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
    pub(super) started_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) completed_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) transcript_path: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) log_paths: Vec<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) attachments: Vec<HarnessImageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) live_tab_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) turns: Vec<InteractiveSessionTurnRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) prompt_snapshot: Option<Box<PromptSnapshot>>,
}

impl InteractiveSessionStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::Killed => "KILLED",
        }
    }

    pub(super) fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub(super) fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Killed)
    }
}

impl InteractiveSessionTurnStatus {
    fn from_terminal_session_status(status: InteractiveSessionStatus) -> Self {
        match status {
            InteractiveSessionStatus::Running => Self::Running,
            InteractiveSessionStatus::Completed => Self::Completed,
            InteractiveSessionStatus::Failed => Self::Failed,
            InteractiveSessionStatus::Killed => Self::Killed,
        }
    }

    pub(super) fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }

    pub(super) fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub(super) fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Killed)
    }
}

impl InteractiveSessionTurnRecord {
    fn pending(index: u32, requested_model: Option<String>) -> Self {
        Self {
            index,
            status: InteractiveSessionTurnStatus::Pending,
            turn_generation: None,
            requested_model,
            started_at: None,
            completed_at: None,
            usage: StepUsageMetrics::default(),
        }
    }

    fn running(index: u32, requested_model: Option<String>, now: OffsetDateTime) -> Self {
        let mut turn = Self::pending(index, requested_model);
        turn.mark_running(None, now);
        turn
    }

    fn mark_running(&mut self, turn_generation: Option<u64>, now: OffsetDateTime) {
        self.status = InteractiveSessionTurnStatus::Running;
        self.turn_generation = turn_generation.or(self.turn_generation);
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.completed_at = None;
    }

    fn mark_terminal(&mut self, status: InteractiveSessionTurnStatus, now: OffsetDateTime) {
        debug_assert!(status.is_terminal());
        self.status = status;
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.completed_at = Some(now);
    }
}

impl InteractiveSessionRecord {
    pub(super) fn new(
        harness: InteractiveHarness,
        title: String,
        cwd: Utf8PathBuf,
        transcript_path: Option<Utf8PathBuf>,
        log_paths: Vec<Utf8PathBuf>,
        attachments: Vec<HarnessImageAttachment>,
        live_tab_id: u64,
    ) -> Self {
        let now = OffsetDateTime::now_utc();
        Self {
            id: Uuid::new_v4(),
            harness,
            title,
            cwd,
            status: InteractiveSessionStatus::Running,
            created_at: now,
            updated_at: now,
            started_at: now,
            completed_at: None,
            transcript_path,
            log_paths,
            attachments,
            live_tab_id: Some(live_tab_id),
            turns: Vec::new(),
            prompt_snapshot: None,
        }
    }

    pub(super) fn push_pending_turn(&mut self, requested_model: Option<String>) -> u32 {
        let index = self.next_turn_index();
        self.turns.push(InteractiveSessionTurnRecord::pending(
            index,
            normalized_optional_value(requested_model.as_deref()),
        ));
        self.updated_at = OffsetDateTime::now_utc();
        index
    }

    pub(super) fn push_running_turn(&mut self, requested_model: Option<String>) -> u32 {
        let now = OffsetDateTime::now_utc();
        let index = self.next_turn_index();
        self.turns.push(InteractiveSessionTurnRecord::running(
            index,
            normalized_optional_value(requested_model.as_deref()),
            now,
        ));
        self.status = InteractiveSessionStatus::Running;
        self.updated_at = now;
        self.completed_at = None;
        index
    }

    pub(super) fn mark_turn_running(&mut self, turn_index: Option<u32>, turn_generation: u64) {
        let now = OffsetDateTime::now_utc();
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.mark_running(Some(turn_generation), now);
        }
        self.status = InteractiveSessionStatus::Running;
        self.updated_at = now;
        self.completed_at = None;
    }

    pub(super) fn mark_turn_terminal(
        &mut self,
        turn_index: Option<u32>,
        status: InteractiveSessionTurnStatus,
    ) {
        let now = OffsetDateTime::now_utc();
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.mark_terminal(status, now);
            self.updated_at = now;
        }
    }

    pub(super) fn update_turn_usage(&mut self, turn_index: Option<u32>, usage: StepUsageMetrics) {
        if usage.is_empty() {
            return;
        }
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.usage = usage;
            self.updated_at = OffsetDateTime::now_utc();
        }
    }

    pub(super) fn mark_running(
        &mut self,
        title: Option<String>,
        attachments: Vec<HarnessImageAttachment>,
    ) {
        let now = OffsetDateTime::now_utc();
        self.status = InteractiveSessionStatus::Running;
        self.updated_at = now;
        self.completed_at = None;
        if let Some(title) = title.filter(|title| !title.trim().is_empty()) {
            self.title = title;
        }
        self.extend_attachments(attachments);
    }

    pub(super) fn mark_terminal(&mut self, status: InteractiveSessionStatus) {
        debug_assert!(status.is_terminal());
        let now = OffsetDateTime::now_utc();
        self.status = status;
        self.updated_at = now;
        self.completed_at = Some(now);
        let turn_status = InteractiveSessionTurnStatus::from_terminal_session_status(status);
        for turn in &mut self.turns {
            if turn.status.is_running() {
                turn.mark_terminal(turn_status, now);
            }
        }
        self.turns.retain(|turn| !turn.status.is_pending());
    }

    pub(super) fn attach_live_tab(&mut self, tab_id: u64) {
        self.live_tab_id = Some(tab_id);
    }

    pub(super) fn detach_live_tab(&mut self) {
        self.live_tab_id = None;
    }

    fn extend_attachments(&mut self, attachments: Vec<HarnessImageAttachment>) {
        if attachments.is_empty() {
            return;
        }
        let mut seen = self
            .attachments
            .iter()
            .map(|attachment| attachment.path.clone())
            .collect::<BTreeSet<_>>();
        for attachment in attachments {
            if seen.insert(attachment.path.clone()) {
                self.attachments.push(attachment);
            }
        }
    }

    fn next_turn_index(&self) -> u32 {
        self.turns
            .iter()
            .map(|turn| turn.index)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    fn turn_for_update(
        &mut self,
        turn_index: Option<u32>,
    ) -> Option<&mut InteractiveSessionTurnRecord> {
        if let Some(turn_index) = turn_index {
            return self.turns.iter_mut().find(|turn| turn.index == turn_index);
        }
        self.turns
            .iter_mut()
            .rev()
            .find(|turn| turn.status.is_running() || turn.status.is_pending())
    }
}

pub(super) fn interactive_session_title(
    harness: InteractiveHarness,
    options: &InteractiveLaunchOptions,
) -> String {
    let prompt = options.prompt.trim();
    let fallback = match options.preset {
        InteractivePreset::Default => format!("{} session", harness.label()),
        InteractivePreset::Plan => format!("{} plan", harness.label()),
        InteractivePreset::Review => format!("{} review", harness.label()),
    };
    let title = if prompt.is_empty() {
        fallback
    } else {
        prompt.to_owned()
    };
    task_title_display(&title)
}

pub(super) fn interactive_session_metadata_path(base: &Utf8Path, session_id: Uuid) -> Utf8PathBuf {
    interactive_session_dir(base, session_id).join(INTERACTIVE_SESSION_METADATA_FILE)
}

pub(super) fn interactive_session_dir(base: &Utf8Path, session_id: Uuid) -> Utf8PathBuf {
    interactive_sessions_dir(base).join(session_id.to_string())
}

pub(super) fn interactive_sessions_dir(base: &Utf8Path) -> Utf8PathBuf {
    interactive_transcript_dir(base).join(INTERACTIVE_SESSIONS_DIR)
}

pub(super) fn load_interactive_sessions(base: &Utf8Path) -> Result<Vec<InteractiveSessionRecord>> {
    let dir = interactive_sessions_dir(base);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut sessions = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {dir}"))? {
        let entry = entry.with_context(|| format!("reading {dir} entry"))?;
        if !entry
            .file_type()
            .with_context(|| format!("reading file type in {dir}"))?
            .is_dir()
        {
            continue;
        }
        let path = Utf8PathBuf::from_path_buf(entry.path())
            .map_err(|path| anyhow!("interactive session path is not UTF-8: {}", path.display()))?
            .join(INTERACTIVE_SESSION_METADATA_FILE);
        if !path.exists() {
            continue;
        }
        let mut record: InteractiveSessionRecord = read_json(&path)?;
        record.live_tab_id = None;
        if record.status == InteractiveSessionStatus::Running {
            record.mark_terminal(InteractiveSessionStatus::Killed);
            save_interactive_session(base, &record).with_context(|| {
                format!("marking stale interactive session {} killed", record.id)
            })?;
        }
        sessions.push(record);
    }
    sessions.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
    Ok(sessions)
}

pub(super) fn save_interactive_session(
    base: &Utf8Path,
    record: &InteractiveSessionRecord,
) -> Result<()> {
    crate::artifacts::write_json(interactive_session_metadata_path(base, record.id), record)
}

pub(super) fn cleanup_interactive_session(base: &Utf8Path, session_id: Uuid) -> Result<()> {
    let path = interactive_session_metadata_path(base, session_id);
    let record = read_json::<InteractiveSessionRecord>(&path)
        .with_context(|| format!("reading interactive session {session_id}"))?;
    let artifact_roots = interactive_session_cleanup_artifact_roots(base)?;
    let attachment_roots = interactive_session_cleanup_attachment_roots(base);
    let mut artifact_paths = BTreeSet::new();
    if let Some(path) = &record.transcript_path
        && let Some(path) = contained_existing_artifact_path(
            &artifact_roots,
            base,
            path,
            "interactive session transcript",
        )
    {
        artifact_paths.insert(path);
    }
    for path in &record.log_paths {
        if let Some(path) =
            contained_existing_artifact_path(&artifact_roots, base, path, "interactive session log")
        {
            artifact_paths.insert(path);
        }
    }
    let mut attachment_dirs = BTreeSet::new();
    if let Some(attachment_roots) = &attachment_roots {
        for attachment in &record.attachments {
            let Some(path) = contained_existing_artifact_path(
                attachment_roots,
                base,
                &attachment.path,
                "interactive session attachment",
            ) else {
                continue;
            };
            if let Some(parent) = path.parent() {
                attachment_dirs.insert(parent.to_path_buf());
            }
            artifact_paths.insert(path);
        }
    }
    for path in artifact_paths {
        crate::artifacts::remove_file_if_exists(&path)
            .with_context(|| format!("removing interactive session artifact {path}"))?;
    }
    for dir in attachment_dirs {
        let _ = fs::remove_dir(&dir);
    }
    crate::artifacts::remove_file_if_exists(&path)
        .with_context(|| format!("removing interactive session metadata {path}"))?;
    let session_dir = interactive_session_dir(base, session_id);
    match fs::remove_dir(&session_dir) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("removing interactive session directory {session_dir}"));
        }
    }
    Ok(())
}

fn interactive_session_cleanup_artifact_roots(base: &Utf8Path) -> Result<ContainmentRoots> {
    let interactive_root = interactive_transcript_dir(base);
    let codex_root = forgra_root(base).join(super::codex_session::CODEX_SESSION_LOG_DIR);
    let mut roots = Vec::new();
    if interactive_root.exists() {
        roots.push((interactive_root.as_path(), "interactive artifact root"));
    }
    if codex_root.exists() {
        roots.push((codex_root.as_path(), "Codex session artifact root"));
    }
    ContainmentRoots::from_existing_dirs(roots)
}

fn interactive_session_cleanup_attachment_roots(base: &Utf8Path) -> Option<ContainmentRoots> {
    let attachment_root = interactive_transcript_dir(base).join("attachments");
    if !attachment_root.exists() {
        return None;
    }
    ContainmentRoots::from_existing_dirs([(
        attachment_root.as_path(),
        "interactive session attachment root",
    )])
    .ok()
}

fn contained_existing_artifact_path(
    roots: &ContainmentRoots,
    base: &Utf8Path,
    path: &Utf8Path,
    label: &str,
) -> Option<Utf8PathBuf> {
    roots.resolve_existing_file(base, path, label).ok()
}

pub(super) fn interactive_session_archived(
    record: &InteractiveSessionRecord,
    now: OffsetDateTime,
    dashboard_max_age_hours: usize,
) -> bool {
    if dashboard_max_age_hours == 0 || record.status != InteractiveSessionStatus::Completed {
        return false;
    }
    let max_age = time::Duration::hours(dashboard_max_age_hours as i64);
    now > record.updated_at && now - record.updated_at > max_age
}

impl TuiApp {
    pub(super) fn add_interactive_session(
        &mut self,
        record: InteractiveSessionRecord,
    ) -> Result<()> {
        save_interactive_session(&self.state_dir, &record)?;
        self.interactive_sessions.push(record);
        self.dashboard_frame_cache.clear();
        self.interactive_session_warning = None;
        Ok(())
    }

    pub(super) fn mark_interactive_session_running(
        &mut self,
        session_id: Uuid,
        tab_id: u64,
        title: Option<String>,
        attachments: Vec<HarnessImageAttachment>,
    ) {
        self.update_interactive_session(session_id, |record| {
            record.attach_live_tab(tab_id);
            record.mark_running(title, attachments);
        });
    }

    pub(super) fn mark_interactive_session_completed(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            if record.status != InteractiveSessionStatus::Killed {
                record.mark_terminal(InteractiveSessionStatus::Completed);
            }
        });
    }

    pub(super) fn mark_interactive_session_failed(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            if record.status != InteractiveSessionStatus::Killed {
                record.mark_terminal(InteractiveSessionStatus::Failed);
            }
        });
    }

    pub(super) fn mark_interactive_session_killed(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            record.mark_terminal(InteractiveSessionStatus::Killed);
        });
    }

    pub(super) fn add_interactive_session_pending_turn(
        &mut self,
        session_id: Uuid,
        requested_model: Option<String>,
    ) -> Option<u32> {
        self.update_interactive_session(session_id, |record| {
            record.push_pending_turn(requested_model)
        })
    }

    pub(super) fn mark_interactive_session_turn_running(
        &mut self,
        session_id: Uuid,
        turn_index: Option<u32>,
        turn_generation: u64,
    ) {
        self.update_interactive_session(session_id, |record| {
            record.mark_turn_running(turn_index, turn_generation);
        });
    }

    pub(super) fn mark_interactive_session_turn_completed(
        &mut self,
        session_id: Uuid,
        turn_index: Option<u32>,
    ) {
        self.update_interactive_session(session_id, |record| {
            record.mark_turn_terminal(turn_index, InteractiveSessionTurnStatus::Completed);
        });
    }

    pub(super) fn mark_interactive_session_turn_usage(
        &mut self,
        session_id: Uuid,
        turn_index: Option<u32>,
        usage: StepUsageMetrics,
    ) {
        self.update_interactive_session(session_id, |record| {
            record.update_turn_usage(turn_index, usage);
        });
    }

    pub(super) fn detach_interactive_session_live_tab(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            record.detach_live_tab();
        });
    }

    pub(super) fn cleanup_interactive_session_card(&mut self, session_id: Uuid) {
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
        else {
            self.error_message = Some("select a persisted session to clean up".to_owned());
            return;
        };
        if !record.status.is_terminal() {
            self.error_message = Some("abort the running session before cleanup".to_owned());
            return;
        }
        let live_tab_id = record.live_tab_id;
        if let Some(tab_id) = live_tab_id
            && let Some(index) = self.tab_index_by_id(tab_id)
        {
            self.remove_tab_by_index(index);
        }
        match cleanup_interactive_session(&self.state_dir, session_id) {
            Ok(()) => {
                self.interactive_sessions
                    .retain(|record| record.id != session_id);
                if self.selected_task_card == Some(TaskCardSelection::Session(session_id)) {
                    self.selected_task_card = None;
                }
                if self.archived_task_card == Some(TaskCardSelection::Session(session_id)) {
                    self.archived_task_card = None;
                }
                self.dashboard_frame_cache.clear();
                self.status_message = Some(format!("removed interactive session {session_id}"));
                self.interactive_session_warning = None;
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
            }
        }
    }

    pub(super) fn abort_interactive_session_card(&mut self, session_id: Uuid) {
        let Some(live_tab_id) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .and_then(|record| record.live_tab_id)
        else {
            self.error_message = Some("session has no live tab to abort".to_owned());
            return;
        };
        let Some(index) = self.tab_index_by_id(live_tab_id) else {
            self.error_message = Some("session tab is no longer open".to_owned());
            return;
        };
        if matches!(self.tabs[index].kind, MainTabKind::CodexSession(_)) {
            self.stop_codex_session_turn(live_tab_id);
            return;
        }
        if let MainTabKind::Interactive(tab) = &mut self.tabs[index].kind {
            if tab.is_running()
                && let Err(error) = kill_running_interactive(tab)
            {
                self.error_message = Some(format!("interactive kill failed: {error}"));
            }
            self.mark_interactive_session_killed(session_id);
            self.status_message = Some("interactive session killed".to_owned());
        } else {
            self.error_message = Some("session tab is no longer interactive".to_owned());
        }
    }

    pub(super) fn open_interactive_session_card(&mut self, session_id: Uuid) {
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .cloned()
        else {
            return;
        };
        if let Some(tab_id) = record.live_tab_id
            && self.session_tab_matches(tab_id, session_id)
        {
            self.activate_tab_by_id(tab_id);
            return;
        }
        if let Some(path) = record
            .transcript_path
            .as_ref()
            .filter(|path| path.exists())
            .or_else(|| record.log_paths.iter().find(|path| path.exists()))
        {
            self.open_interactive_session_file(path.clone());
        } else {
            self.error_message = Some("session transcript is not available".to_owned());
        }
    }

    fn update_interactive_session<R>(
        &mut self,
        session_id: Uuid,
        update: impl FnOnce(&mut InteractiveSessionRecord) -> R,
    ) -> Option<R> {
        let index = self
            .interactive_sessions
            .iter()
            .position(|record| record.id == session_id)?;
        let result = update(&mut self.interactive_sessions[index]);
        let record = self.interactive_sessions[index].clone();
        match save_interactive_session(&self.state_dir, &record) {
            Ok(()) => {
                self.interactive_session_warning = None;
                self.dashboard_frame_cache.clear();
            }
            Err(error) => {
                self.interactive_session_warning =
                    Some(format!("Interactive session save failed: {error:#}"));
            }
        }
        Some(result)
    }

    fn session_tab_matches(&self, tab_id: u64, session_id: Uuid) -> bool {
        self.tab_by_id(tab_id).is_some_and(|tab| match &tab.kind {
            MainTabKind::Interactive(session) => session.session_id == session_id,
            MainTabKind::CodexSession(session) => session.session_id == session_id,
            _ => false,
        })
    }

    fn open_interactive_session_file(&mut self, path: Utf8PathBuf) {
        if let Some(tab_id) = self.find_tab_in_active_pane(
            |tab| matches!(&tab.kind, MainTabKind::File(file) if file.path == path),
        ) {
            self.activate_tab_by_id(tab_id);
            return;
        }
        let tab = read_only_file_tab(&self.state_dir, path, 0, 0);
        self.push_tab(MainTabKind::File(tab));
        self.focus_pane = FocusPane::Main;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_preset_override_is_rendered_from_persisted_launch_snapshot() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut catalog = PromptCatalog::load_from_owner(&root).unwrap();
        catalog
            .save_override(
                "tui.interactive.plan",
                "Custom plan preset: {{user_prompt}}".to_owned(),
                Vec::new(),
            )
            .unwrap();
        let (options, snapshot) = super::super::composer::catalog_interactive_launch_options(
            &root,
            InteractiveLaunchOptions {
                prompt: "inspect queue safety".to_owned(),
                skill: None,
                preset: InteractivePreset::Plan,
                harness_options: HarnessOptions::default(),
                image_attachments: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(options.prompt, "Custom plan preset: inspect queue safety");
        assert_eq!(
            snapshot
                .templates
                .get("tui.interactive.plan")
                .unwrap()
                .template,
            "Custom plan preset: {{user_prompt}}"
        );

        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Plan".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        record.prompt_snapshot = Some(snapshot);
        save_interactive_session(&root, &record).unwrap();
        let loaded: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, record.id)).unwrap();
        assert!(
            loaded
                .prompt_snapshot
                .as_deref()
                .unwrap()
                .templates
                .contains_key("tui.interactive.plan")
        );
    }

    #[test]
    fn session_store_create_load_update_archive_and_cleanup() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let transcript = interactive_transcript_dir(&root).join("claude.log");
        let attachment_dir = interactive_transcript_dir(&root)
            .join("attachments")
            .join("images");
        let attachment_path = attachment_dir.join("image-01.png");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::create_dir_all(&attachment_dir).unwrap();
        fs::write(&transcript, "transcript").unwrap();
        fs::write(&attachment_path, [1_u8, 2, 3]).unwrap();
        let attachment = HarnessImageAttachment {
            name: "image".to_owned(),
            path: attachment_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 1,
            height: 1,
            size_bytes: 3,
        };
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Claude,
            "Investigate parser".to_owned(),
            root.clone(),
            Some(transcript.clone()),
            Vec::new(),
            vec![attachment],
            7,
        );
        let session_id = record.id;
        save_interactive_session(&root, &record).unwrap();

        let loaded = load_interactive_sessions(&root).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, session_id);
        assert_eq!(loaded[0].live_tab_id, None);
        assert_eq!(loaded[0].status, InteractiveSessionStatus::Killed);
        assert!(loaded[0].completed_at.is_some());
        let persisted_after_load: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
        assert_eq!(
            persisted_after_load.status,
            InteractiveSessionStatus::Killed
        );
        assert_eq!(persisted_after_load.live_tab_id, None);

        record.mark_terminal(InteractiveSessionStatus::Completed);
        record.updated_at = OffsetDateTime::UNIX_EPOCH;
        save_interactive_session(&root, &record).unwrap();
        assert!(interactive_session_archived(
            &record,
            OffsetDateTime::UNIX_EPOCH + time::Duration::hours(25),
            24,
        ));
        assert!(!interactive_session_archived(
            &record,
            OffsetDateTime::UNIX_EPOCH + time::Duration::hours(25),
            0,
        ));

        cleanup_interactive_session(&root, session_id).unwrap();
        assert!(!transcript.exists());
        assert!(!attachment_path.exists());
        assert!(!interactive_session_metadata_path(&root, session_id).exists());
    }

    #[test]
    fn session_turn_records_round_trip() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Multi-turn Codex".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        let turn_index = record.push_pending_turn(Some("gpt-5.3-codex".to_owned()));
        record.mark_turn_running(Some(turn_index), 42);
        record.update_turn_usage(
            Some(turn_index),
            StepUsageMetrics {
                tokens_read: 1_000,
                tokens_cached: 100,
                tokens_written: 50,
                ..StepUsageMetrics::default()
            },
        );
        record.mark_turn_terminal(Some(turn_index), InteractiveSessionTurnStatus::Completed);
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let session_id = record.id;

        save_interactive_session(&root, &record).unwrap();
        let loaded: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, session_id)).unwrap();

        assert_eq!(loaded.turns.len(), 1);
        let turn = &loaded.turns[0];
        assert_eq!(turn.index, 1);
        assert_eq!(turn.status, InteractiveSessionTurnStatus::Completed);
        assert_eq!(turn.turn_generation, Some(42));
        assert_eq!(turn.requested_model.as_deref(), Some("gpt-5.3-codex"));
        assert!(turn.started_at.is_some());
        assert!(turn.completed_at.is_some());
        assert_eq!(turn.usage.tokens_read, 1_000);
        assert_eq!(turn.usage.tokens_cached, 100);
        assert_eq!(turn.usage.tokens_written, 50);
    }

    #[test]
    fn non_codex_session_single_turn_closes_with_session() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Claude,
            "Claude session".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        record.push_running_turn(Some("sonnet".to_owned()));

        record.mark_terminal(InteractiveSessionStatus::Completed);

        assert_eq!(record.turns.len(), 1);
        assert_eq!(record.turns[0].index, 1);
        assert_eq!(
            record.turns[0].status,
            InteractiveSessionTurnStatus::Completed
        );
        assert_eq!(record.turns[0].requested_model.as_deref(), Some("sonnet"));
        assert!(record.turns[0].started_at.is_some());
        assert!(record.turns[0].completed_at.is_some());
    }

    #[test]
    fn cleanup_interactive_session_ignores_artifact_paths_outside_allowed_roots() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let outside_transcript = root.join("outside-transcript.log");
        let outside_log = root.join("outside-log.jsonl");
        let outside_attachment = root.join("outside-image.png");
        fs::write(&outside_transcript, "outside transcript").unwrap();
        fs::write(&outside_log, "outside log").unwrap();
        fs::write(&outside_attachment, [9_u8]).unwrap();

        let safe_log = forgra_root(&root)
            .join(super::super::codex_session::CODEX_SESSION_LOG_DIR)
            .join("safe.jsonl");
        let safe_attachment_dir = interactive_transcript_dir(&root)
            .join("attachments")
            .join("safe-session");
        let safe_attachment = safe_attachment_dir.join("image.png");
        fs::create_dir_all(safe_log.parent().unwrap()).unwrap();
        fs::create_dir_all(&safe_attachment_dir).unwrap();
        fs::write(&safe_log, "safe log").unwrap();
        fs::write(&safe_attachment, [1_u8, 2, 3]).unwrap();

        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Clean safely".to_owned(),
            root.clone(),
            Some(outside_transcript.clone()),
            vec![safe_log.clone(), outside_log.clone()],
            vec![
                HarnessImageAttachment {
                    name: "safe".to_owned(),
                    path: safe_attachment.clone(),
                    mime_type: "image/png".to_owned(),
                    width: 1,
                    height: 1,
                    size_bytes: 3,
                },
                HarnessImageAttachment {
                    name: "outside".to_owned(),
                    path: outside_attachment.clone(),
                    mime_type: "image/png".to_owned(),
                    width: 1,
                    height: 1,
                    size_bytes: 1,
                },
            ],
            7,
        );
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let session_id = record.id;
        save_interactive_session(&root, &record).unwrap();

        cleanup_interactive_session(&root, session_id).unwrap();

        assert!(outside_transcript.exists());
        assert!(outside_log.exists());
        assert!(outside_attachment.exists());
        assert!(!safe_log.exists());
        assert!(!safe_attachment.exists());
        assert!(!interactive_session_metadata_path(&root, session_id).exists());
    }

    #[test]
    fn killed_session_status_survives_late_terminal_updates() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let record = InteractiveSessionRecord::new(
            InteractiveHarness::Claude,
            "Killed session".to_owned(),
            root,
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        let session_id = record.id;
        app.add_interactive_session(record).unwrap();
        app.mark_interactive_session_killed(session_id);

        app.mark_interactive_session_failed(session_id);
        assert_eq!(
            app.interactive_sessions
                .iter()
                .find(|record| record.id == session_id)
                .unwrap()
                .status,
            InteractiveSessionStatus::Killed
        );

        app.mark_interactive_session_completed(session_id);
        assert_eq!(
            app.interactive_sessions
                .iter()
                .find(|record| record.id == session_id)
                .unwrap()
                .status,
            InteractiveSessionStatus::Killed
        );
        let loaded: InteractiveSessionRecord = read_json(interactive_session_metadata_path(
            &app.state_dir,
            session_id,
        ))
        .unwrap();
        assert_eq!(loaded.status, InteractiveSessionStatus::Killed);
    }
}
