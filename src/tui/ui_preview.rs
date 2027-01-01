//! Standalone background UI-preview jobs, the `/preview-ui-changes`
//! picker, and the `MainTabKind::UiPreview` master-detail tab. Modeled on
//! `explain.rs` (background harness call with cancellation/timeout) and
//! `review.rs` (target picker). Disk and Git work always run on background
//! workers; rendering and typing stay disk-free.
use super::*;
use crate::log_redaction::redact_transcript_text;
use crate::ui_preview_store::{UiPreviewRecord, UiPreviewSourceSpec};

mod picker;
mod view;

pub(super) use picker::{UiPreviewPicker, UiPreviewPickerRow};
#[cfg(test)]
pub(super) use view::{ui_preview_model_candidates, ui_preview_right_candidates};

pub(super) const PREVIEW_TIMEOUT: Duration =
    Duration::from_secs(crate::ui_preview_store::UI_PREVIEW_TIMEOUT_SECS);

pub(super) fn format_timeout_label(secs: u64) -> String {
    if secs >= 3600 && secs.is_multiple_of(3600) {
        let hours = secs / 3600;
        if hours == 1 {
            "1 hour".to_owned()
        } else {
            format!("{hours} hours")
        }
    } else if secs >= 60 && secs.is_multiple_of(60) {
        let minutes = secs / 60;
        if minutes == 1 {
            "1 minute".to_owned()
        } else {
            format!("{minutes} minutes")
        }
    } else if secs == 1 {
        "1 second".to_owned()
    } else {
        format!("{secs} seconds")
    }
}
pub(super) enum UiPreviewRunOutcome {
    Completed(Box<UiPreviewRecord>),
    Failed(String),
    TimedOut,
    Cancelled,
}

#[allow(dead_code)]
pub(super) struct UiPreviewJobHandle {
    pub(super) token: CancellationToken,
    pub(super) preview_id: Uuid,
    pub(super) tab_id: u64,
    pub(super) started_at: Instant,
    pub(super) source: UiPreviewSourceSpec,
}

impl Drop for UiPreviewJobHandle {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

fn send_progress(
    tx: &mpsc::UnboundedSender<TuiMessage>,
    preview_id: Uuid,
    detail: impl Into<String>,
) {
    let _ = tx.send(TuiMessage::UiPreviewProgress {
        preview_id,
        detail: detail.into(),
    });
}

impl TuiApp {
    pub(super) fn launch_ui_preview(
        &mut self,
        source: UiPreviewSourceSpec,
        destination: Option<Box<ImplementReturn>>,
        force_rerun: bool,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !force_rerun {
            let existing_tab_id = self
                .ui_preview_jobs
                .values()
                .find(|job| job.source.canonical() == source.canonical())
                .map(|job| job.tab_id)
                .or_else(|| {
                    self.tabs.iter().find_map(|tab| {
                        let MainTabKind::UiPreview(preview) = &tab.kind else {
                            return None;
                        };
                        (matches!(preview.status, UiPreviewTabStatus::Ready(_))
                            && preview.source.canonical() == source.canonical())
                        .then_some(tab.id)
                    })
                });
            if let Some(tab_id) = existing_tab_id {
                if let Some(dest) = destination
                    && let Some(index) = self.tab_index_by_id(tab_id)
                    && let MainTabKind::UiPreview(preview) = &mut self.tabs[index].kind
                {
                    preview.destination = Some(dest);
                }
                self.activate_tab_by_id(tab_id);
                self.focus_pane = FocusPane::Main;
                return true;
            }
        }
        if !self.ensure_workspace_owner("preview UI changes") {
            return false;
        }
        let preview_id = Uuid::new_v4();
        let profile =
            UiPreviewRunProfile::from_profile(&self.effective_role_profile(HarnessRole::UiPreview));
        let tab = UiPreviewTab::new(preview_id, source.clone(), destination, profile);
        let tab_id = self.push_tab(MainTabKind::UiPreview(Box::new(tab)));
        self.focus_pane = FocusPane::Main;
        self.spawn_ui_preview_job(preview_id, tab_id, source, force_rerun, tx);
        true
    }

    /// Open a UI preview from a completed or approval step dialog:
    /// opens the already-captured preview directly when available
    /// (falling back to the task-owned snapshot if evicted from cache),
    /// otherwise launches a fresh preview job.
    pub(super) fn open_dialog_ui_preview(
        &mut self,
        summary: Option<&GitStepUiPreviewSummary>,
        source: UiPreviewSourceSpec,
        destination: ImplementReturn,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if let Some(saved) = summary.filter(|summary| summary.warning.is_none()) {
            self.open_saved_ui_preview(
                saved.preview_id,
                saved.snapshot_dir.clone(),
                source,
                Some(Box::new(destination)),
                tx,
            )
        } else {
            self.launch_ui_preview(source, Some(Box::new(destination)), false, tx)
        }
    }

    /// Open an already-saved preview (e.g. captured by the workflow
    /// `git` step) in the UI Preview tab without re-running the model.
    /// Loads on a background thread (restoring from `snapshot_dir` if the
    /// cache entry was evicted by global LRU pruning); rendering stays
    /// disk-free.
    pub(super) fn open_saved_ui_preview(
        &mut self,
        preview_id: Uuid,
        snapshot_dir: Option<Utf8PathBuf>,
        source: UiPreviewSourceSpec,
        destination: Option<Box<ImplementReturn>>,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if let Some(tab_id) = self.tabs.iter().find_map(|tab| {
            let MainTabKind::UiPreview(preview) = &tab.kind else {
                return None;
            };
            (preview.preview_id == preview_id
                && matches!(
                    preview.status,
                    UiPreviewTabStatus::Ready(_) | UiPreviewTabStatus::Restoring
                ))
            .then_some(tab.id)
        }) {
            if let Some(dest) = destination
                && let Some(index) = self.tab_index_by_id(tab_id)
                && let MainTabKind::UiPreview(preview) = &mut self.tabs[index].kind
            {
                preview.destination = Some(dest);
            }
            self.activate_tab_by_id(tab_id);
            self.focus_pane = FocusPane::Main;
            return true;
        }
        if !self.ensure_workspace_owner("preview UI changes") {
            return false;
        }
        let mut tab = UiPreviewTab::restoring(preview_id, source);
        tab.destination = destination;
        let tab_id = self.push_tab(MainTabKind::UiPreview(Box::new(tab)));
        self.focus_pane = FocusPane::Main;
        let base = self.state_dir.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            let result = crate::ui_preview_store::load_preview(&base, preview_id)
                .and_then(|record| {
                    let images = crate::ui_preview_store::preview_images_dir(&base, record.id);
                    anyhow::ensure!(
                        crate::ui_preview_store::preview_images_present(&images, &record),
                        "UI preview images are missing from cache"
                    );
                    Ok(record)
                })
                .or_else(|load_err| match snapshot_dir.as_deref() {
                    Some(snapshot) => {
                        let restored = crate::ui_preview_store::restore_preview_from_snapshot(
                            &base, snapshot,
                        )?;
                        anyhow::ensure!(
                            restored.id == preview_id,
                            "Saved UI preview snapshot ID {} does not match {}",
                            restored.id,
                            preview_id
                        );
                        Ok(restored)
                    }
                    None => Err(load_err),
                })
                .map(Box::new)
                .map_err(|error| format!("Saved UI preview is unavailable: {error:#}"));
            let _ = tx.send(TuiMessage::UiPreviewLoaded {
                tab_id,
                preview_id,
                result,
            });
        });
        true
    }

    pub(super) fn spawn_ui_preview_job(
        &mut self,
        preview_id: Uuid,
        tab_id: u64,
        source: UiPreviewSourceSpec,
        force_rerun: bool,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let token = CancellationToken::new();
        self.ui_preview_jobs.insert(
            preview_id,
            UiPreviewJobHandle {
                token: token.clone(),
                preview_id,
                tab_id,
                started_at: Instant::now(),
                source: source.clone(),
            },
        );
        let mut keep_ids: BTreeSet<Uuid> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::UiPreview(preview) => Some(preview.preview_id),
                _ => None,
            })
            .collect();
        keep_ids.insert(preview_id);
        let base = self.state_dir.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let outcome = run_ui_preview_with_adapters(
                HarnessAdapterMap::real(),
                PREVIEW_TIMEOUT,
                base,
                preview_id,
                source,
                force_rerun,
                keep_ids,
                token,
                tx.clone(),
            )
            .await;
            let _ = tx.send(TuiMessage::UiPreviewFinished {
                preview_id,
                outcome,
            });
        });
    }

    pub(super) fn cancel_ui_preview(&mut self, preview_id: Uuid) {
        if let Some(job) = self.ui_preview_jobs.remove(&preview_id) {
            job.token.cancel();
        }
    }

    pub(super) fn cancel_ui_preview_for_tab(&mut self, tab_id: u64) {
        let preview_id = self.tabs.iter().find_map(|tab| {
            if tab.id != tab_id {
                return None;
            }
            match &tab.kind {
                MainTabKind::UiPreview(preview) => Some(preview.preview_id),
                _ => None,
            }
        });
        if let Some(preview_id) = preview_id {
            self.cancel_ui_preview(preview_id);
        }
    }

    pub(super) fn ui_preview_tab_mut(&mut self, preview_id: Uuid) -> Option<&mut UiPreviewTab> {
        self.tabs.iter_mut().find_map(|tab| match &mut tab.kind {
            MainTabKind::UiPreview(preview) if preview.preview_id == preview_id => {
                Some(&mut **preview)
            }
            _ => None,
        })
    }

    pub(super) fn ui_preview_progress(&mut self, preview_id: Uuid, detail: String) {
        if let Some(tab) = self.ui_preview_tab_mut(preview_id)
            && let UiPreviewTabStatus::Loading { progress, .. } = &mut tab.status
        {
            *progress = redact_transcript_text(&detail);
        }
    }

    pub(super) fn ui_preview_finished(&mut self, preview_id: Uuid, outcome: UiPreviewRunOutcome) {
        self.ui_preview_jobs.remove(&preview_id);
        let Some(tab) = self.ui_preview_tab_mut(preview_id) else {
            return;
        };
        let (profile, elapsed_ms) = match &tab.status {
            UiPreviewTabStatus::Loading {
                started_at,
                profile,
                ..
            } => (
                Some(profile.clone()),
                Some(u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)),
            ),
            _ => (None, None),
        };
        match outcome {
            UiPreviewRunOutcome::Completed(record) => {
                tab.preview_id = record.id;
                tab.selected_change = 0;
                tab.selected_source = 0;
                tab.detail_scroll = 0;
                tab.status = UiPreviewTabStatus::Ready(std::sync::Arc::new(*record));
            }
            UiPreviewRunOutcome::Failed(message) => {
                tab.status = UiPreviewTabStatus::Failed {
                    message: redact_transcript_text(&message),
                    profile,
                    elapsed_ms,
                };
            }
            UiPreviewRunOutcome::TimedOut => {
                tab.status = UiPreviewTabStatus::Failed {
                    message: format!(
                        "UI preview timed out after {}. Try a narrower target or the Custom instructions picker choice.",
                        format_timeout_label(crate::ui_preview_store::UI_PREVIEW_TIMEOUT_SECS),
                    ),
                    profile,
                    elapsed_ms,
                };
            }
            UiPreviewRunOutcome::Cancelled => {
                tab.status = UiPreviewTabStatus::Cancelled {
                    profile,
                    elapsed_ms,
                };
            }
        }
    }

    pub(super) fn ui_preview_loaded(
        &mut self,
        tab_id: u64,
        preview_id: Uuid,
        result: Result<Box<UiPreviewRecord>, String>,
    ) {
        let Some(tab) = self.tab_mut_by_id(tab_id) else {
            return;
        };
        let MainTabKind::UiPreview(preview) = &mut tab.kind else {
            return;
        };
        if preview.preview_id != preview_id {
            return;
        }
        match result {
            Ok(record) => {
                preview.source = record.source.clone();
                preview.selected_change = preview
                    .selected_change
                    .min(record.changes.len().saturating_sub(1));
                preview.status = UiPreviewTabStatus::Ready(std::sync::Arc::new(*record));
            }
            Err(message) => {
                preview.status = UiPreviewTabStatus::Failed {
                    message: redact_transcript_text(&message),
                    profile: None,
                    elapsed_ms: None,
                };
            }
        }
    }

    /// Startup: prune stale crashed workspaces (owning TUI only) and load
    /// restored `Ready` preview tabs asynchronously off the UI thread.
    pub(super) fn start_restored_ui_previews(&self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        let owns_workspace = self.owns_workspace();
        let active_ids: BTreeSet<Uuid> = self.ui_preview_jobs.keys().copied().collect();
        let jobs: Vec<(u64, Uuid)> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::UiPreview(preview)
                    if matches!(preview.status, UiPreviewTabStatus::Restoring) =>
                {
                    Some((tab.id, preview.preview_id))
                }
                _ => None,
            })
            .collect();
        if !owns_workspace && jobs.is_empty() {
            return;
        }
        let base = self.state_dir.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            if owns_workspace {
                let _ = crate::ui_preview_store::cleanup_stale_workspaces(&base, &active_ids);
            }
            for (tab_id, preview_id) in jobs {
                let result = crate::ui_preview_store::load_preview(&base, preview_id)
                    .map(Box::new)
                    .map_err(|error| format!("Saved UI preview is unavailable: {error:#}"));
                let _ = tx.send(TuiMessage::UiPreviewLoaded {
                    tab_id,
                    preview_id,
                    result,
                });
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_ui_preview_with_adapters(
    adapters: HarnessAdapterMap,
    timeout: Duration,
    base: Utf8PathBuf,
    preview_id: Uuid,
    source: UiPreviewSourceSpec,
    force_rerun: bool,
    keep_ids: BTreeSet<Uuid>,
    token: CancellationToken,
    tx: mpsc::UnboundedSender<TuiMessage>,
) -> UiPreviewRunOutcome {
    let progress_tx = tx.clone();
    let progress: crate::ui_preview_runner::UiPreviewProgressCallback =
        std::sync::Arc::new(move |detail: String| {
            send_progress(&progress_tx, preview_id, detail);
        });
    let config = crate::ui_preview_runner::UiPreviewRunConfig {
        base,
        config_base: None,
        preview_id,
        source,
        patch_input: None,
        timeout,
        keep_ids,
        token,
        force_rerun,
        progress_callback: Some(progress),
    };
    match crate::ui_preview_runner::run_ui_preview_headless(adapters, config).await {
        crate::ui_preview_runner::UiPreviewExecutionResult::Completed { record, .. } => {
            UiPreviewRunOutcome::Completed(record)
        }
        crate::ui_preview_runner::UiPreviewExecutionResult::Failed { message, .. } => {
            UiPreviewRunOutcome::Failed(message)
        }
        crate::ui_preview_runner::UiPreviewExecutionResult::TimedOut => {
            UiPreviewRunOutcome::TimedOut
        }
        crate::ui_preview_runner::UiPreviewExecutionResult::Cancelled => {
            UiPreviewRunOutcome::Cancelled
        }
    }
}
