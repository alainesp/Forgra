use super::*;
use crate::artifacts::{
    AuxiliaryTranscript, ExplanationUsage, RequestUsageRecord, StepUsageMetrics, TranscriptEvent,
    TranscriptRequest, TranscriptStatus,
};
use crate::explain_visual_store::{
    EXPLAIN_VISUAL_MAX_RETAINED, EXPLAIN_VISUAL_TIMEOUT_SECS, ExplainDiagramSlot,
    ExplainVisualRecord, PreparedExplainVisualWorkspace,
};
use crate::harness_adapters::HarnessStreamEvent;
use crate::log_redaction::{redact_secrets, redact_transcript_text};
use crate::prompt_catalog::prompt_content_hash;
use crate::user_questions::{self, ExplainIdentity};
use serde_json::json;
use std::collections::BTreeSet;
use std::ops::Range;
use time::OffsetDateTime;
use unicode_width::UnicodeWidthStr;

const LIMIT: Duration = Duration::from_secs(EXPLAIN_VISUAL_TIMEOUT_SECS);
const PROGRESS_THROTTLE: Duration = Duration::from_millis(250);

pub(super) enum Outcome {
    Ready {
        visual_id: Uuid,
        text: String,
        diagram: ExplainDiagramSlot,
        cost: String,
        cached: bool,
    },
    ReadOnlyCacheMiss,
    Error(&'static str),
    TimedOut,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelAnchor {
    Diagram(usize),
    DiagramSeparator,
    Text(usize, usize),
}

impl Default for PanelAnchor {
    fn default() -> Self {
        Self::Diagram(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelRowStyle {
    Normal,
    Muted,
    Accent,
    Blank,
}

pub(super) struct PanelWrappedRow {
    pub text: String,
    pub style: PanelRowStyle,
    pub anchor: PanelAnchor,
}

pub(super) struct PanelDocument {
    pub rows: Vec<PanelWrappedRow>,
    pub caption_label_rows: Vec<(usize, Range<usize>)>,
}

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pub button: Rect,
    pub body: Rect,
    pub offset: usize,
    pub max: usize,
    pub viewport: usize,
    pub(super) anchor: PanelAnchor,
    pub(super) cached_width: Option<usize>,
    cached_anchors: Vec<PanelAnchor>,
    started_at: Option<Instant>,
    progress: Option<String>,
    running: Option<(Uuid, CancellationToken, Uuid)>,
    result: Option<Outcome>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.close();
    }
}

impl Panel {
    pub fn close(&mut self) {
        self.open = false;
        self.body = Rect::default();
        self.started_at = None;
        self.progress = None;
        if let Some((_, token, _)) = self.running.take() {
            token.cancel();
        }
    }

    pub(super) fn reset_reading(&mut self) {
        self.offset = 0;
        self.max = 0;
        self.viewport = 0;
        self.anchor = PanelAnchor::default();
        self.cached_width = None;
        self.cached_anchors.clear();
    }

    pub fn matches_request(&self, request: Uuid) -> bool {
        self.running
            .as_ref()
            .is_some_and(|(id, _, _)| *id == request)
    }

    pub fn set_progress(&mut self, request: Uuid, detail: String) {
        if !self.matches_request(request) {
            return;
        }
        let cleaned = redact_transcript_text(&detail);
        let one_line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !one_line.is_empty() {
            self.progress = Some(one_line.chars().take(60).collect());
        }
    }

    pub fn finish(&mut self, request: Uuid, result: Outcome) {
        if self.matches_request(request) {
            self.running = None;
            self.started_at = None;
            self.progress = None;
            self.result = Some(result);
        }
    }

    pub fn visual_id(&self) -> Option<Uuid> {
        if let Some((_, _, visual_id)) = &self.running {
            return Some(*visual_id);
        }
        match &self.result {
            Some(Outcome::Ready { visual_id, .. }) => Some(*visual_id),
            _ => None,
        }
    }

    pub fn ready_diagram(&self) -> Option<(Uuid, &ExplainDiagramSlot)> {
        match &self.result {
            Some(Outcome::Ready {
                visual_id, diagram, ..
            }) => Some((*visual_id, diagram)),
            _ => None,
        }
    }

    pub fn has_graphical_diagram(
        &self,
        images: Option<&model_images::Images>,
        state_dir: Option<&Utf8Path>,
    ) -> bool {
        let Some((visual_id, ExplainDiagramSlot::Available(asset))) = self.ready_diagram() else {
            return false;
        };
        let Some(imgs) = images.filter(|imgs| imgs.mode != ModelImages::Labels) else {
            return false;
        };
        state_dir.is_none_or(|base| {
            imgs.explain_visual_failure(Rect::new(0, 0, 1, 1), base, visual_id, asset)
                .is_none()
        })
    }

    pub fn has_available_diagram(&self) -> bool {
        matches!(
            &self.result,
            Some(Outcome::Ready {
                diagram: ExplainDiagramSlot::Available(_),
                ..
            })
        )
    }

    pub fn diagram_open_target(
        &self,
        base: &Utf8Path,
    ) -> Option<(image_history::display::OriginalRef, String)> {
        match &self.result {
            Some(Outcome::Ready {
                visual_id,
                diagram: ExplainDiagramSlot::Available(asset),
                ..
            }) => Some((
                image_history::display::OriginalRef::explain_visual(
                    base,
                    *visual_id,
                    &asset.filename,
                    &asset.digest,
                ),
                asset.digest.clone(),
            )),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn with_text_for_test(text: &str) -> Self {
        let mut panel = Self::default();
        panel.open = true;
        panel.result = Some(Outcome::Ready {
            visual_id: Uuid::nil(),
            text: text.to_owned(),
            diagram: ExplainDiagramSlot::Unavailable {
                original_relative_path: String::new(),
                caption: String::new(),
                reason: String::new(),
            },
            cost: "$0.01".to_owned(),
            cached: false,
        });
        panel
    }

    #[cfg(test)]
    pub(super) fn with_diagram_for_test(
        visual_id: Uuid,
        text: &str,
        diagram: ExplainDiagramSlot,
    ) -> Self {
        let mut panel = Self::default();
        panel.open = true;
        panel.result = Some(Outcome::Ready {
            visual_id,
            text: text.to_owned(),
            diagram,
            cost: "$0.01".to_owned(),
            cached: false,
        });
        panel
    }

    #[cfg(test)]
    pub(super) fn with_error_for_test(text: &'static str) -> Self {
        let mut panel = Self::default();
        panel.open = true;
        panel.result = Some(Outcome::Error(text));
        panel
    }

    pub fn loading(&self) -> bool {
        self.open && self.result.is_none()
    }

    pub fn loading_elapsed_status(&self) -> String {
        let secs = self.started_at.map_or(0, |s| s.elapsed().as_secs());
        format!("Generating\u{2026} {}:{:02}", secs / 60, secs % 60)
    }

    pub fn loading_status(&self) -> String {
        let secs = self.started_at.map_or(0, |s| s.elapsed().as_secs());
        let elapsed = format!("{}:{:02}", secs / 60, secs % 60);
        if let Some(progress) = &self.progress {
            format!("{progress} \u{00b7} {elapsed}")
        } else {
            format!("Generating\u{2026} {elapsed}")
        }
    }

    pub fn action(&self) -> &'static str {
        if !self.open {
            return "Explain";
        }
        match self.result {
            None => "Cancel",
            Some(Outcome::Ready { .. }) => "Hide",
            Some(Outcome::Error(_) | Outcome::TimedOut) => "Retry",
            Some(Outcome::Unavailable) => "Retry with provider defaults",
            Some(Outcome::ReadOnlyCacheMiss) => "Explain",
        }
    }

    pub fn cost(&self) -> Option<&str> {
        match &self.result {
            Some(Outcome::Ready { cost, .. }) if self.open => Some(cost),
            _ => None,
        }
    }

    pub fn text(&self) -> &str {
        match &self.result {
            None => "Generating explanation\u{2026}",
            Some(Outcome::Error(e)) => e,
            Some(Outcome::TimedOut) => "Explanation timed out.",
            Some(Outcome::Unavailable) => "The model or effort is unavailable.",
            Some(Outcome::ReadOnlyCacheMiss) => {
                "Workspace is read-only; cached explanation unavailable."
            }
            Some(Outcome::Ready { text, .. }) => text,
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        let offset = self.offset.saturating_add_signed(delta).min(self.max);
        if offset == self.offset {
            // A clamp while the whole explanation fits or the view is at an
            // edge must not replace the saved passage with the visible top.
            return;
        }
        self.offset = offset;
        self.sync_anchor();
    }

    pub fn scroll_page(&mut self, direction: isize) {
        let page = self.viewport.max(1) as isize;
        self.scroll(direction.signum() * page);
    }

    pub(super) fn apply_viewport(
        &mut self,
        rows: &[PanelWrappedRow],
        viewport: usize,
        width: usize,
    ) {
        let max = rows.len().saturating_sub(viewport);
        let anchor_row = panel_row_for_anchor(rows, self.anchor);
        self.offset = anchor_row.min(max);
        // Keep the original passage when it is merely clamped into viewport range;
        // a later resize can then return it to the top.
        if self.offset == anchor_row
            && let Some(row) = rows.get(self.offset)
        {
            self.anchor = row.anchor;
        }
        self.max = max;
        self.viewport = viewport;
        self.cached_width = Some(width);
        self.cached_anchors = rows.iter().map(|row| row.anchor).collect();
    }

    fn sync_anchor(&mut self) {
        if let Some(&anchor) = self.cached_anchors.get(self.offset) {
            self.anchor = anchor;
            return;
        }
        if self.offset == 0 {
            self.anchor = PanelAnchor::default();
            return;
        }
        let Some(width) = self.cached_width else {
            return;
        };
        let rows = wrap_panel_text(self.text(), width);
        if let Some(row) = rows.get(self.offset) {
            self.anchor = row.anchor;
        }
    }
}

fn clamp_display_line(raw: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in raw.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > max_width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn format_caption_hint_line(caption: &str, editing: bool, width: usize) -> String {
    let hint = if editing {
        "Click or Alt+O to open"
    } else {
        "Click or O to open"
    };
    if caption.is_empty() {
        return clamp_display_line(hint, width);
    }
    let sep = " \u{00b7} ";
    let full = format!("{caption}{sep}{hint}");
    if UnicodeWidthStr::width(full.as_str()) <= width {
        return full;
    }
    let suffix = format!("\u{2026}{sep}{hint}");
    let suffix_w = UnicodeWidthStr::width(suffix.as_str());
    if width > suffix_w + 4 {
        let prefix = clamp_display_line(caption, width - suffix_w);
        return format!("{}{suffix}", prefix.trim_end());
    }
    clamp_display_line(&full, width)
}

pub(super) fn wrap_panel_text(text: &str, width: usize) -> Vec<PanelWrappedRow> {
    let mut rows = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        let graphemes = question_wrap_graphemes(line);
        dialog_wrap_line(line, &graphemes, width, |start, row| {
            rows.push(PanelWrappedRow {
                text: row,
                style: PanelRowStyle::Normal,
                anchor: PanelAnchor::Text(line_index, start),
            });
        });
    }
    if rows.is_empty() {
        rows.push(PanelWrappedRow {
            text: String::new(),
            style: PanelRowStyle::Normal,
            anchor: PanelAnchor::Text(0, 0),
        });
    }
    rows
}

/// Count wrapped explanation text rows at `width` without building the diagram
/// header, so dialog sizing can wrap text once per candidate width.
pub(super) fn panel_text_row_count(panel: &Panel, width: usize) -> usize {
    let width = width.max(1);
    let mut count = 0usize;
    for line in panel.text().lines() {
        let graphemes = question_wrap_graphemes(line);
        dialog_wrap_line(line, &graphemes, width, |_, _| count += 1);
    }
    count.max(1)
}

/// Count rows occupied by the diagram header (image + caption/notice + blank
/// separator) at `width` and `fit_height`, matching `build_panel_rows` without
/// allocating or re-wrapping explanation prose. Zero disk I/O.
pub(super) fn panel_diagram_row_count(
    panel: &Panel,
    width: usize,
    fit_height: usize,
    images: Option<&model_images::Images>,
    state_dir: Option<&Utf8Path>,
) -> usize {
    let width = width.max(1);
    let Some((visual_id, diagram)) = panel.ready_diagram() else {
        return 0;
    };
    match diagram {
        ExplainDiagramSlot::Available(asset) => {
            let fit_area = Rect::new(
                0,
                0,
                u16::try_from(width).unwrap_or(u16::MAX),
                u16::try_from(fit_height).unwrap_or(u16::MAX),
            );
            if images.is_some_and(|imgs| imgs.mode == ModelImages::Labels) {
                return 2;
            }
            if images.zip(state_dir).is_some_and(|(imgs, base)| {
                imgs.explain_visual_failure(fit_area, base, visual_id, asset)
                    .is_some()
            }) {
                return 2;
            }
            let img_rows = images.map_or(0, |imgs| {
                imgs.explain_visual_diagram_rows(fit_area, state_dir, Some(visual_id), diagram)
            });
            if img_rows > 0 { img_rows + 2 } else { 0 }
        }
        ExplainDiagramSlot::Unavailable { reason, .. } if !reason.is_empty() => {
            let notice = format!("[diagram unavailable: {reason}]");
            let graphemes = question_wrap_graphemes(&notice);
            let mut notice_rows = 0usize;
            dialog_wrap_line(&notice, &graphemes, width, |_, _| notice_rows += 1);
            notice_rows + 1
        }
        ExplainDiagramSlot::Unavailable { .. } => 0,
    }
}

/// Build the unified image-first Explain document for `panel` at `width` and
/// diagram fit height `fit_height`. Performs zero disk I/O.
pub(super) fn build_panel_rows(
    panel: &Panel,
    width: usize,
    fit_height: usize,
    editing: bool,
    images: Option<&model_images::Images>,
    state_dir: Option<&Utf8Path>,
) -> PanelDocument {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut caption_label_rows = Vec::new();

    if let Some((visual_id, diagram)) = panel.ready_diagram() {
        match diagram {
            ExplainDiagramSlot::Available(asset) => {
                let fit_area = Rect::new(
                    0,
                    0,
                    u16::try_from(width).unwrap_or(u16::MAX),
                    u16::try_from(fit_height).unwrap_or(u16::MAX),
                );
                let labels_mode = images.is_some_and(|imgs| imgs.mode == ModelImages::Labels);
                let failure = images.zip(state_dir).and_then(|(imgs, base)| {
                    imgs.explain_visual_failure(fit_area, base, visual_id, asset)
                });

                if labels_mode {
                    let label = model_images::Images::explain_visual_labels_mode_text(
                        asset,
                        fit_area.width,
                    );
                    rows.push(PanelWrappedRow {
                        text: label,
                        style: PanelRowStyle::Accent,
                        anchor: PanelAnchor::Diagram(0),
                    });
                    rows.push(PanelWrappedRow {
                        text: String::new(),
                        style: PanelRowStyle::Blank,
                        anchor: PanelAnchor::DiagramSeparator,
                    });
                } else if let Some(reason) = failure {
                    let notice =
                        model_images::Images::explain_visual_failure_label(&reason, fit_area.width);
                    rows.push(PanelWrappedRow {
                        text: notice,
                        style: PanelRowStyle::Muted,
                        anchor: PanelAnchor::Diagram(0),
                    });
                    rows.push(PanelWrappedRow {
                        text: String::new(),
                        style: PanelRowStyle::Blank,
                        anchor: PanelAnchor::DiagramSeparator,
                    });
                } else {
                    let img_rows = images.map_or(0, |imgs| {
                        imgs.explain_visual_diagram_rows(
                            fit_area,
                            state_dir,
                            Some(visual_id),
                            diagram,
                        )
                    });
                    if img_rows > 0 {
                        let cached = images.zip(state_dir).is_some_and(|(imgs, base)| {
                            imgs.explain_visual_preview_cached(fit_area, base, visual_id, asset)
                        });
                        for idx in 0..img_rows {
                            let (text, style) = if idx == 0 && !cached {
                                (
                                    clamp_display_line("Loading diagram\u{2026}", width),
                                    PanelRowStyle::Muted,
                                )
                            } else {
                                (String::new(), PanelRowStyle::Blank)
                            };
                            rows.push(PanelWrappedRow {
                                text,
                                style,
                                anchor: PanelAnchor::Diagram(idx),
                            });
                        }
                        let caption_line = format_caption_hint_line(&asset.caption, editing, width);
                        let caption_width =
                            UnicodeWidthStr::width(caption_line.as_str()).min(width);
                        if caption_width > 0 {
                            caption_label_rows.push((0, 0..caption_width));
                        }
                        rows.push(PanelWrappedRow {
                            text: caption_line,
                            style: PanelRowStyle::Muted,
                            anchor: PanelAnchor::Diagram(img_rows),
                        });
                        rows.push(PanelWrappedRow {
                            text: String::new(),
                            style: PanelRowStyle::Blank,
                            anchor: PanelAnchor::DiagramSeparator,
                        });
                    }
                }
            }
            ExplainDiagramSlot::Unavailable { reason, .. } if !reason.is_empty() => {
                let notice = format!("[diagram unavailable: {reason}]");
                let graphemes = question_wrap_graphemes(&notice);
                let mut notice_rows = 0usize;
                dialog_wrap_line(&notice, &graphemes, width, |_, row| {
                    rows.push(PanelWrappedRow {
                        text: row,
                        style: PanelRowStyle::Muted,
                        anchor: PanelAnchor::Diagram(notice_rows),
                    });
                    notice_rows += 1;
                });
                rows.push(PanelWrappedRow {
                    text: String::new(),
                    style: PanelRowStyle::Blank,
                    anchor: PanelAnchor::DiagramSeparator,
                });
            }
            ExplainDiagramSlot::Unavailable { .. } => {}
        }
    }

    rows.extend(wrap_panel_text(panel.text(), width));
    PanelDocument {
        rows,
        caption_label_rows,
    }
}

pub(super) fn panel_row_for_anchor(rows: &[PanelWrappedRow], anchor: PanelAnchor) -> usize {
    if rows.is_empty() {
        return 0;
    }
    match anchor {
        PanelAnchor::Diagram(target) => {
            let mut last_diagram = None;
            for (index, row) in rows.iter().enumerate() {
                if let PanelAnchor::Diagram(idx) = row.anchor {
                    last_diagram = Some(index);
                    if idx >= target {
                        return index;
                    }
                } else {
                    break;
                }
            }
            last_diagram.unwrap_or(0)
        }
        PanelAnchor::DiagramSeparator => rows
            .iter()
            .position(|row| matches!(row.anchor, PanelAnchor::DiagramSeparator))
            .unwrap_or(0),
        PanelAnchor::Text(line, character) => {
            let mut last_same_line = None;
            for (index, row) in rows.iter().enumerate() {
                let PanelAnchor::Text(r_line, r_char) = row.anchor else {
                    continue;
                };
                if r_line > line {
                    return last_same_line.unwrap_or(index);
                }
                if r_line == line {
                    last_same_line = Some(index);
                    if r_char > character {
                        return if index > 0
                            && matches!(
                                rows[index - 1].anchor,
                                PanelAnchor::Text(prev_line, _) if prev_line == line
                            ) {
                            index - 1
                        } else {
                            index
                        };
                    }
                }
            }
            last_same_line.unwrap_or(rows.len() - 1)
        }
    }
}

impl UserQuestionDialog {
    pub(super) fn explain_id(&self) -> Option<Uuid> {
        let identity = self.explain.as_ref()?;
        (!identity.secret
            && matches!(self.presentation, UserQuestionPresentation::Question)
            && matches!(
                self.question_kind,
                Some(
                    HarnessQuestionKind::CodexAppServerUserInput
                        | HarnessQuestionKind::AcpQuestion { .. }
                        | HarnessQuestionKind::AcpOpenCodeQuestion { .. }
                )
            )
            && (self.key.workflow_task_id().is_none() || identity.origin.is_some()))
        .then_some(identity.id)
    }
}

impl TuiApp {
    /// Startup sweep (owning TUI only): remove stale `workspace/` directories
    /// and incomplete `<id>/` dirs left under `.forgra/explain-visuals/`.
    pub(super) fn start_explain_visual_maintenance(&self) {
        if !self.owns_workspace() {
            return;
        }
        let active_ids: BTreeSet<Uuid> = self
            .explanations
            .values()
            .filter_map(Panel::visual_id)
            .collect();
        let base = self.state_dir.clone();
        thread::spawn(move || {
            let _ = crate::explain_visual_store::cleanup_stale_workspaces(&base, &active_ids);
        });
    }

    pub(super) fn prune_explanations(&mut self) {
        if self.explanations.is_empty() {
            return;
        }
        self.explanations.retain(|id, p| {
            p.button = Rect::default();
            p.body = Rect::default();
            let matches = |e: &ExplainIdentity| e.id == *id;
            let live = self.active_tasks.values().any(|task| {
                task.pending_live_question
                    .as_ref()
                    .and_then(|q| q.explain.as_deref())
                    .is_some_and(matches)
            });
            let chat = self.tabs.iter().any(|tab| {
                let MainTabKind::CodexSession(session) = &tab.kind else {
                    return false;
                };
                session
                    .pending_question
                    .as_ref()
                    .and_then(|q| q.explain.as_deref())
                    .is_some_and(matches)
            });
            live || chat
                || self
                    .dashboard_task_projections
                    .values()
                    .any(|task| task.questions.values().any(|q| q.explain_id() == Some(*id)))
        });
    }

    pub(super) fn explain_action(
        &mut self,
        q: &UserQuestionDialog,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(id) = q.explain_id() else {
            return;
        };
        let panel = self.explanations.entry(id).or_default();
        let cached = matches!(panel.result, Some(Outcome::Ready { .. }));
        if panel.open && (panel.running.is_some() || cached) {
            panel.close();
            return;
        }
        if !panel.open && cached {
            panel.open = true;
            return;
        }
        let force_rerun = panel.open
            && matches!(
                panel.result,
                Some(Outcome::Error(_) | Outcome::TimedOut | Outcome::Unavailable)
            );
        let defaults = panel.open && matches!(panel.result, Some(Outcome::Unavailable));
        let allow_generate = self.owns_workspace();
        if force_rerun && !allow_generate {
            self.ensure_workspace_owner("explain questions");
            return;
        }
        // A published page can belong to an older turn when the user has scrolled back.
        let at_tail = |history: &&tasks::SemanticTranscriptSource| {
            if history.window.as_ref().is_some_and(|w| w.next.is_some()) {
                return false;
            }
            self.tabs.iter().all(|tab| {
                let owns_history = match q.key {
                    UserQuestionKey::CodexSession { tab_id, .. } => tab.id == tab_id,
                    _ => matches!(&tab.kind, MainTabKind::ActiveTask(run) if run.task_key == q.live_task_key),
                };
                !owns_history || self.transcript_fold_states.get(&tab.id)
                    .is_none_or(|folds| folds.at_tail(&history.page_counts))
            })
        };
        let mut assistant = String::new();
        let mut session = None;
        let chat = match q.key {
            UserQuestionKey::CodexSession { tab_id, .. } => {
                let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
                else {
                    return;
                };
                let Some(opts) = &tab.active_options else {
                    return;
                };
                assistant = recent(
                    tab.history
                        .as_ref()
                        .map(|(_, history)| history)
                        .filter(at_tail),
                    &tab.semantic_transcript,
                    tab.turn_body_bytes,
                    &q.question,
                );
                session = Some(tab.session_id);
                Some(Source {
                    index: match tab.active_turn_index.or_else(|| {
                        self.interactive_sessions
                            .iter()
                            .find(|s| s.id == tab.session_id)?
                            .turns
                            .iter()
                            .rev()
                            .find(|turn| turn.status.is_running())
                            .map(|turn| turn.index)
                    }) {
                        Some(index) => index,
                        None => return,
                    },
                    cwd: tab.cwd.clone(),
                    config_root: self.state_dir.clone(),
                    mode: format!("{:?}", opts.preset),
                    prompt: opts
                        .display_prompt
                        .clone()
                        .unwrap_or_else(|| opts.prompt.clone()),
                })
            }
            _ => {
                if let Some(active) = q.live_task_key.and_then(|k| self.active_tasks.get(&k))
                    && active.semantic_transcript.accepts_step(&q.step_id)
                {
                    assistant = recent(
                        active.semantic_transcript.history.as_ref().filter(at_tail),
                        active.semantic_transcript.events(),
                        usize::MAX,
                        &q.question,
                    );
                }
                None
            }
        };
        let visual_id = Uuid::new_v4();
        let mut keep_ids: BTreeSet<Uuid> = self
            .explanations
            .values()
            .filter_map(Panel::visual_id)
            .collect();
        keep_ids.insert(visual_id);

        let token = CancellationToken::new();
        let request = Uuid::new_v4();
        let panel = self.explanations.entry(id).or_default();
        panel.open = true;
        panel.reset_reading();
        panel.result = None;
        panel.body = Rect::default();
        panel.started_at = Some(Instant::now());
        panel.progress = None;
        panel.running = Some((request, token.clone(), visual_id));
        let tx = tx.clone();
        let base = self.state_dir.clone();
        let q = q.clone();
        #[cfg(test)]
        let adapters = self
            .explain_adapters
            .clone()
            .unwrap_or_else(HarnessAdapterMap::real);
        #[cfg(not(test))]
        let adapters = HarnessAdapterMap::real();
        #[cfg(test)]
        let timeout = self.explain_timeout.unwrap_or(LIMIT);
        #[cfg(not(test))]
        let timeout = LIMIT;

        let (updates, receiver) = mpsc::unbounded_channel();
        let (activity, mut events) = mpsc::unbounded_channel();
        let notify = tx.clone();
        let writer = tokio::task::spawn_blocking(move || {
            record_activity(
                || events.blocking_recv(),
                || {
                    let _ = notify.send(TuiMessage::ExplanationTranscript);
                },
            )
        });
        self.explanation_jobs.push(Job {
            receiver,
            writer: Some(writer),
            pending: None,
            saving: None,
            retry_at: None,
            session,
            task: q.task_id,
            step: q.step_id.clone(),
        });
        tokio::spawn(async move {
            let cancel = token.clone();
            let stream = activity.clone();
            let progress_tx = tx.clone();
            let job = async move {
                let is_workflow = chat.is_none();
                let phase1_base = base.clone();
                let phase1_q = q.clone();
                let phase1_cancel = cancel.clone();
                let resolved = tokio::task::spawn_blocking(move || {
                    resolve_explain(
                        &phase1_base,
                        phase1_q,
                        chat,
                        assistant,
                        defaults,
                        force_rerun,
                        allow_generate,
                        phase1_cancel,
                    )
                })
                .await??;

                if let Some(cached_record) = resolved.cached {
                    return Ok(Outcome::Ready {
                        visual_id: cached_record.id,
                        text: cached_record.text,
                        diagram: cached_record.diagram,
                        cost: cached_record.cost,
                        cached: true,
                    });
                }
                if !allow_generate {
                    return Ok(Outcome::ReadOnlyCacheMiss);
                }

                let phase2_base = base.clone();
                let phase2_q = q.clone();
                let phase2_cancel = cancel.clone();
                let phase2_stream = stream.clone();
                let (prepared_workspace, harness_request, labels, origin_index, meta) =
                    tokio::task::spawn_blocking(move || {
                        let prepared_workspace = crate::explain_visual_store::prepare_workspace(
                            &phase2_base,
                            visual_id,
                            &resolved.context_json,
                        )?;
                        let build_res = build_explain_request(
                            &resolved,
                            &prepared_workspace,
                            defaults,
                            timeout,
                            phase2_cancel,
                        );
                        let harness_request = match build_res {
                            Ok(req) => req,
                            Err(error) => {
                                prepared_workspace.cleanup();
                                return Err(error);
                            }
                        };
                        if is_workflow {
                            let mut question = redact_secrets(question_text(&phase2_q.question));
                            for (label, option) in resolved.labels.iter().zip(&phase2_q.options) {
                                question.push_str(&format!(
                                    "\n- {label}: {}",
                                    redact_secrets(
                                        &user_questions::sanitized_user_question_option_description(
                                            &option.description
                                        )
                                    )
                                ));
                            }
                            let recording = ArtifactStore::open(&phase2_base, phase2_q.task_id)
                                .and_then(|store| {
                                    Recording::start(
                                        store,
                                        &phase2_q.step_id,
                                        resolved.origin_index,
                                        request,
                                        question,
                                    )
                                })
                                .inspect_err(|error| {
                                    let _ = phase2_stream
                                        .send(Activity::StartFailed(format!("{error:#}")));
                                });
                            match recording {
                                Ok(recording) => {
                                    let _ =
                                        phase2_stream.send(Activity::Start(Box::new(recording)));
                                }
                                Err(error) => {
                                    prepared_workspace.cleanup();
                                    return Err(error);
                                }
                            }
                        }
                        let meta = SaveMeta {
                            base: phase2_base,
                            visual_id,
                            cache_key: resolved.cache_key,
                            context_digest: resolved.context_digest,
                            prompt_hash: resolved.prompt_hash,
                            role_fingerprint: resolved.role_fingerprint,
                            keep_ids,
                        };
                        Ok::<_, anyhow::Error>((
                            prepared_workspace,
                            harness_request,
                            resolved.labels,
                            resolved.origin_index,
                            meta,
                        ))
                    })
                    .await??;

                let events_tx = is_workflow.then(|| stream.clone());
                generate(
                    adapters,
                    prepared_workspace,
                    harness_request,
                    labels,
                    origin_index,
                    meta,
                    id,
                    request,
                    updates,
                    events_tx,
                    Some(progress_tx),
                )
                .await
            };
            let mut outcome = (TranscriptStatus::Cancelled, None);
            bounded_with(&token, timeout, job, |result| {
                outcome = match &result {
                    Outcome::Ready {
                        text,
                        diagram,
                        cached: false,
                        ..
                    } => (
                        TranscriptStatus::Completed,
                        Some(format_transcript_result(text, diagram)),
                    ),
                    Outcome::Ready { cached: true, .. } | Outcome::ReadOnlyCacheMiss => {
                        (TranscriptStatus::Completed, None)
                    }
                    Outcome::TimedOut => (TranscriptStatus::TimedOut, None),
                    _ => (TranscriptStatus::Failed, None),
                };
                let _ = tx.send(TuiMessage::Explanation(id, request, result));
            })
            .await;
            let _ = activity.send(Activity::Finish(outcome.0, outcome.1));
        });
    }
}

fn format_transcript_result(text: &str, diagram: &ExplainDiagramSlot) -> String {
    match diagram {
        ExplainDiagramSlot::Available(asset) => {
            let label = if !asset.caption.is_empty() {
                asset.caption.as_str()
            } else {
                asset.original_relative_path.as_str()
            };
            format!("[Diagram: {label}]\n\n{text}")
        }
        ExplainDiagramSlot::Unavailable { reason, .. } if !reason.is_empty() => {
            format!("[Diagram unavailable: {reason}]\n\n{text}")
        }
        ExplainDiagramSlot::Unavailable { .. } => text.to_owned(),
    }
}

#[cfg(test)]
async fn bounded(
    token: &CancellationToken,
    job: impl Future<Output = Result<Outcome>>,
    publish: impl FnOnce(Outcome),
) {
    bounded_with(token, LIMIT, job, publish).await;
}

async fn bounded_with(
    token: &CancellationToken,
    timeout: Duration,
    job: impl Future<Output = Result<Outcome>>,
    publish: impl FnOnce(Outcome),
) {
    if token.is_cancelled() {
        return;
    }
    tokio::pin!(job);
    tokio::select! {
        biased;
        _ = token.cancelled() => {}
        _ = tokio::time::sleep(timeout) => {
            token.cancel();
            publish(Outcome::TimedOut);
        }
        result = &mut job => {
            publish(match result {
                Ok(outcome) => outcome,
                Err(error) => failure(&error),
            });
            return;
        }
    }
    // ACP can spend one second sending cancel and two collecting final usage.
    // Keep polling for accounting only, without delaying the timeout panel.
    let _ = tokio::time::timeout(Duration::from_secs(5), job).await;
}

fn recent(
    history: Option<&tasks::SemanticTranscriptSource>,
    events: &[TranscriptEvent],
    mut bytes: usize,
    question: &str,
) -> String {
    let published = history
        .filter(|source| source.warning.is_none() && !source.continues)
        .map_or(&[][..], |source| source.events.as_slice());
    for event in published.iter().chain(events).rev() {
        let Some(left) = bytes.checked_sub(event.body().len()) else {
            break;
        };
        bytes = left;
        if matches!(event, TranscriptEvent::ToolCall { method, status: Some(status), .. } if method == crate::user_questions::EXCHANGE && status == "answered")
            || transcript::native_prompt_text(event).is_some()
            || matches!(event, TranscriptEvent::ToolOutput {method: Some(method), ..}
                if matches!(method.as_str(), transcript::CODEX_SESSION_ANSWER_METHOD | crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD | "forgra/steer"))
            || transcript::is_muse_steered_prompt_event(event)
            || transcript::is_opencode_injected_background_event(event)
        {
            break;
        }
        if let TranscriptEvent::Agent { body } = event
            && !body.trim().is_empty()
            && !question.contains(body.trim())
        {
            return body.clone();
        }
    }
    String::new()
}

struct Source {
    index: u32,
    cwd: Utf8PathBuf,
    config_root: Utf8PathBuf,
    mode: String,
    prompt: String,
}

fn workflow(
    base: &Utf8Path,
    q: &UserQuestionDialog,
    identity: &ExplainIdentity,
    assistant: &mut String,
) -> Result<Source> {
    let (cwd, _) = identity.origin.clone().context("missing origin")?;
    let store = ArtifactStore::open(base, q.task_id)?;
    let metadata = store.read_metadata()?;
    let step = metadata.step(&q.step_id).context("missing question step")?;
    if let Some(path) = &q.question_path {
        let queued = user_questions::read_queued_user_question(&store, &q.step_id)?;
        anyhow::ensure!(
            step.pending_question.as_ref() == Some(path)
                && queued.task_id == metadata.id
                && queued.step_id == q.step_id
                && queued.question_kind == q.question_kind
                && queued.question == q.question
                && queued.options == q.options
                && queued.explain.as_deref() == Some(identity),
            "question replaced"
        );
    }
    let root = step.worktree.as_deref().context("missing worktree")?;
    let repo = GitRepo::require(&metadata.target)?;
    crate::task_runner::retained_worktree_owner(&metadata, &repo, root)?;
    let expected = root.join(metadata.target.strip_prefix(&repo.root)?);
    anyhow::ensure!(
        cwd == expected
            && cwd.is_dir()
            && cwd
                .canonicalize_utf8()?
                .starts_with(root.canonicalize_utf8()?),
        "invalid task directory"
    );
    if !identity.batch
        && assistant.is_empty()
        && q.question_path.is_some()
        && let Some(destination) = question_execution(&metadata, &q.step_id, step.attempts)
        && let Ok(execution) = store.step_execution(&destination.step_id, destination.attempt)
        && let Ok(read) =
            tasks::read_transcript_aware_tail(&execution.transcript_path(), 64 * 1024, 4096)
        && let tasks::TranscriptAwareContent::Semantic(source) = read.content
        && source.warning.is_none()
    {
        *assistant = recent(None, &source.events, usize::MAX, &q.question);
    }
    Ok(Source {
        index: step.attempts,
        cwd,
        config_root: repo.root,
        mode: q.step_id.clone(),
        prompt: metadata.prompt,
    })
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExplanationDiagram {
    path: String,
    caption: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Explanation {
    overview: String,
    options: Vec<Choice>,
    #[serde(default)]
    diagram: Option<ExplanationDiagram>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Choice {
    label: String,
    explanation: String,
}

fn excerpt(s: &str) -> String {
    redact_secrets(s).chars().take(4000).collect()
}

pub(super) fn question_text(question: &str) -> &str {
    crate::acp::strip_question_request_token(question)
        .split("\nForm validation failed:")
        .next()
        .unwrap_or_default()
}

struct ResolvedExplain {
    origin_index: u32,
    config_root: Utf8PathBuf,
    project_environment: crate::harness_config::ProjectEnvironmentConfig,
    harness: HarnessKind,
    options: crate::harness_adapters::HarnessOptions,
    prompt: String,
    context_json: String,
    labels: Vec<String>,
    cache_key: String,
    context_digest: String,
    prompt_hash: String,
    role_fingerprint: String,
    cached: Option<ExplainVisualRecord>,
}

struct SaveMeta {
    base: Utf8PathBuf,
    visual_id: Uuid,
    cache_key: String,
    context_digest: String,
    prompt_hash: String,
    role_fingerprint: String,
    keep_ids: BTreeSet<Uuid>,
}

#[allow(clippy::too_many_arguments)]
fn resolve_explain(
    base: &Utf8Path,
    q: UserQuestionDialog,
    chat: Option<Source>,
    mut assistant: String,
    defaults: bool,
    force_rerun: bool,
    allow_generate: bool,
    token: CancellationToken,
) -> Result<ResolvedExplain> {
    anyhow::ensure!(q.explain_id().is_some(), "question is ineligible");
    let identity = q.explain.as_deref().context("missing identity")?;
    let Source {
        index,
        cwd,
        config_root,
        mode,
        prompt,
    } = match chat {
        Some(source) => source,
        None => workflow(base, &q, identity, &mut assistant)?,
    };
    anyhow::ensure!(
        cwd.is_dir() && !token.is_cancelled(),
        "directory unavailable"
    );
    let mut labels = Vec::with_capacity(q.options.len());
    let mut choices = Vec::with_capacity(q.options.len());
    let free_text = is_text_only_question(&q);
    let options_to_explain = if free_text { &[][..] } else { &q.options[..] };
    for (index, option) in options_to_explain.iter().enumerate() {
        let label = redact_secrets(&user_questions::sanitized_user_question_option_label(
            &option.label,
        ));
        let description =
            user_questions::sanitized_user_question_option_description(&option.description);
        let custom = if q.question_kind.is_some_and(HarnessQuestionKind::is_acp) {
            q.question_kind
                .and_then(HarnessQuestionKind::other_option_index)
                == Some(index)
        } else {
            user_questions::is_none_of_the_above_option(option)
        };
        choices.push(json!({
            "custom_answer": custom,
            "label": label,
            "description": redact_secrets(&description),
            "recommended": !custom && user_questions::user_question_option_is_recommended(option),
        }));
        labels.push(label);
    }
    let question = question_text(&q.question);
    let mut context = json!({
        "mode": mode,
        "question": redact_secrets(question),
        "options": choices,
        "free_text_only": free_text,
        "user_prompt": excerpt(&prompt),
    });
    if !identity.batch
        && !assistant.is_empty()
        && !assistant.contains("Form validation failed:")
        && !question.contains(assistant.trim())
    {
        context["assistant"] = json!(excerpt(crate::acp::strip_question_request_token(
            &assistant
        )));
    }
    let context_json = context.to_string();
    let prompt_catalog = PromptCatalog::load_from_owner(base)?;
    let prompt_hash = prompt_catalog
        .entry("tui.question.explain")
        .map(|entry| prompt_content_hash(&entry.effective_template))
        .unwrap_or_default();
    let config = crate::runtime_config::load_validated_forgra_config(&config_root)?;
    let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(&config_root);
    let profile = effective_profile_for_role(&config, &catalog, HarnessRole::Explain);
    let harness = profile.harness;
    let mut options = profile.harness_options();
    if defaults {
        options.model = None;
        options.effort = None;
    }
    if options.codex_sandbox == Some(crate::harness_adapters::CodexSandboxMode::ReadOnly) {
        options.codex_sandbox = None;
    }
    let role_fingerprint = format!(
        "{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        harness.harness_id(),
        options.model,
        options.effort,
        options.codex_service_tier,
        options.approval_policy,
        options.codex_sandbox,
        options.opencode_agent
    );
    let context_digest = crate::hashing::sha256_hex(context_json.as_bytes());
    let cache_key = crate::explain_visual_store::compute_cache_key(
        &context_digest,
        &prompt_hash,
        &role_fingerprint,
    );
    let cached = if force_rerun || defaults {
        None
    } else {
        crate::explain_visual_store::find_cached_record(base, &cache_key)
    };
    let rendered_prompt = if cached.is_none() && allow_generate {
        prompt_catalog.render(
            "tui.question.explain",
            None,
            &crate::prompt_catalog::PromptValues::new().with("question_context", &context_json),
        )?
    } else {
        String::new()
    };
    Ok(ResolvedExplain {
        origin_index: index,
        config_root,
        project_environment: config.project_environment,
        harness,
        options,
        prompt: rendered_prompt,
        context_json,
        labels,
        cache_key,
        context_digest,
        prompt_hash,
        role_fingerprint,
        cached,
    })
}

fn build_explain_request(
    resolved: &ResolvedExplain,
    prepared: &PreparedExplainVisualWorkspace,
    defaults: bool,
    timeout: Duration,
    token: CancellationToken,
) -> Result<HarnessRequest> {
    crate::harness_adapters::approval::verify_workspace(
        &prepared.workspace_root,
        &prepared.workspace_root,
    )?;
    let env = crate::project_environment::resolve_project_environment(
        &prepared.workspace_root,
        &resolved.project_environment,
    )
    .environment;
    let owner = if resolved.harness == HarnessKind::Codex {
        Some(
            crate::codex_process_pool::CodexProcessPool::new()
                .acquire_owner_with_environment(&prepared.workspace_root, env.clone())?,
        )
    } else {
        None
    };
    let mut workspace =
        HarnessExecutionWorkspace::new(owner, Some(prepared.workspace_root.clone()), env);
    workspace.catalog_root = Some(resolved.config_root.clone());
    workspace.verified_implementation = true;
    workspace.explanation = true;
    workspace.provider_defaults = defaults;
    workspace.extra_writable_roots = vec![prepared.images_dir.clone()];
    let mut execution = HarnessExecution::new(
        HarnessExecutionControl::new(token, 1),
        HarnessExecutionOutput::default(),
        workspace,
    );
    execution.idle_recovery.policy.max_recoveries = 0;
    Ok(HarnessRequest {
        harness: resolved.harness,
        harness_role: Some(HarnessRole::Explain),
        step_id: "tui_question_explain".into(),
        skill: None,
        skill_source: None,
        prompt: resolved.prompt.clone(),
        image_attachments: Vec::new(),
        cwd: prepared.workspace_root.clone(),
        output_schema: crate::structured_output::normalize_schema(serde_json::to_value(
            schemars::schema_for!(Explanation),
        )?)?,
        output_format: StepArtifactFormat::Json,
        timeout,
        mode: StepMode::Mutating,
        permission: PermissionPosture::WorkspaceWrite,
        options: resolved.options.clone(),
        execution,
    })
}

enum Activity {
    Start(Box<Recording>),
    StartFailed(String),
    Event(TranscriptEvent),
    Finish(TranscriptStatus, Option<String>),
}

struct Recording {
    store: ArtifactStore,
    execution: crate::artifacts::StepExecutionRecord,
    request: TranscriptRequest,
}

fn question_execution<'a>(
    metadata: &'a crate::artifacts::TaskMetadata,
    step: &str,
    attempt: u32,
) -> Option<&'a crate::artifacts::StepExecutionRecord> {
    let owner = metadata.step_execution(step, attempt)?;
    let invocation = metadata.step(step)?.latest_harness_invocation.as_ref();
    Some(match invocation.filter(|i| i.attempt == attempt) {
        Some(i) => metadata.transcript_destination(owner, i.invocation_index, i.role, i.started_at),
        None => owner,
    })
}

impl Recording {
    fn start(
        store: ArtifactStore,
        step: &str,
        attempt: u32,
        request_id: Uuid,
        question: String,
    ) -> Result<Self> {
        let mut recording = None;
        store.mutate_current_metadata(|metadata| {
            let sequence = question_execution(metadata, step, attempt)
                .context("missing question execution")?
                .sequence;
            let execution = metadata
                .step_executions
                .iter_mut()
                .find(|e| e.sequence == sequence)
                .context("missing question execution")?;
            let mut number = execution
                .transcripts
                .iter()
                .filter_map(|t| match t.request {
                    TranscriptRequest::Explain { number, .. } => Some(number),
                    _ => None,
                })
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .context("too many explanations")?;
            // An interrupted metadata commit can leave an unreferenced file.
            while store
                .root()
                .join(&execution.execution_dir)
                .join(TranscriptRequest::Explain { number, request_id }.filename())
                .try_exists()?
            {
                number = number.checked_add(1).context("too many explanations")?;
            }
            let request = TranscriptRequest::Explain { number, request_id };
            store.append_auxiliary_event(
                execution,
                request,
                &TranscriptEvent::agent(format!("{question}\n")),
            )?;
            execution.transcripts.push(AuxiliaryTranscript {
                request,
                status: TranscriptStatus::Running,
            });
            recording = Some((execution.clone(), request));
            Ok(true)
        })?;
        let (execution, request) = recording.context("missing explanation")?;
        Ok(Self {
            store,
            execution,
            request,
        })
    }
}

fn record_activity(mut next: impl FnMut() -> Option<Activity>, notify: impl Fn()) -> Result<()> {
    let mut recording = None;
    let mut capture = crate::artifacts::TranscriptStreamCapture::default();
    let mut outcome = (TranscriptStatus::Interrupted, None);
    let mut saved = Ok(());
    while let Some(activity) = next() {
        match activity {
            Activity::StartFailed(error) => anyhow::bail!("starting transcript: {error}"),
            Activity::Start(start) => {
                recording = Some(*start);
                notify();
            }
            Activity::Event(event) => {
                if let Some(Recording {
                    store,
                    execution,
                    request,
                }) = &recording
                {
                    // Keep the first failure, but still process later activity and the outcome.
                    saved =
                        saved.and(capture.auxiliary_activity(store, execution, *request, event));
                }
            }
            Activity::Finish(status, result) => outcome = (status, result),
        }
    }
    let Some(Recording {
        store,
        execution,
        request,
    }) = recording
    else {
        return Ok(());
    };
    saved = saved.and(capture.flush_auxiliary(&store, &execution, request));
    let (status, result) = outcome;
    let text =
        result.unwrap_or_else(|| format!("Explanation {}.", status.notice().unwrap_or("failed")));
    let terminal = store.append_auxiliary_event(
        &execution,
        request,
        &TranscriptEvent::agent(format!("\n{text}\n")),
    );
    store.mutate_current_metadata(|metadata| {
        let record = metadata
            .step_executions
            .iter_mut()
            .find(|e| e.sequence == execution.sequence)
            .and_then(|e| e.transcripts.iter_mut().find(|t| t.request == request))
            .context("missing explanation transcript")?;
        record.status = status;
        Ok(true)
    })?;
    notify();
    saved.and(terminal)
}

struct Tracker {
    activity: Option<mpsc::UnboundedSender<Activity>>,
    progress: Option<(Uuid, Uuid, mpsc::UnboundedSender<TuiMessage>)>,
    last_progress: Instant,
    events: mpsc::UnboundedReceiver<HarnessStreamEvent>,
    updates: mpsc::UnboundedSender<ExplanationUsage>,
    snapshot: ExplanationUsage,
}

impl Tracker {
    fn event(&mut self, event: HarnessStreamEvent) {
        if let Some((explain_id, request_id, tx)) = &self.progress
            && let Some(detail) = crate::ui_preview_runner::event_detail(&event)
            && self.last_progress.elapsed() >= PROGRESS_THROTTLE
        {
            self.last_progress = Instant::now();
            let _ = tx.send(TuiMessage::ExplanationProgress(
                *explain_id,
                *request_id,
                redact_transcript_text(&detail),
            ));
        }
        match (event, &self.activity) {
            (HarnessStreamEvent::Selection { evidence, .. }, Some(_)) => {
                self.snapshot.evidence = Some(evidence);
                self.publish_usage();
            }
            (
                HarnessStreamEvent::Usage {
                    usage,
                    request_usage,
                    ..
                },
                _,
            ) => {
                self.report(usage, request_usage);
            }
            (HarnessStreamEvent::SemanticTranscript { event, .. }, Some(activity)) => {
                let _ = activity.send(Activity::Event(event));
            }
            _ => {}
        }
    }

    fn report(&mut self, usage: StepUsageMetrics, records: Vec<RequestUsageRecord>) {
        let has_records = records.iter().any(|record| {
            !record.usage().is_empty()
                || record.reported_turn_usd.is_some()
                || record.reported_turn_usd_partial.is_some()
        });
        if has_records {
            self.snapshot.request_usage = records;
        }
        if task_cost::token_usage_present(usage) {
            self.snapshot.usage = usage;
        } else if has_records {
            let mut total = StepUsageMetrics::default();
            for record in &self.snapshot.request_usage {
                total.saturating_add_assign(record.usage());
            }
            self.snapshot.usage = total;
        }
        self.publish_usage();
    }

    fn publish_usage(&mut self) {
        if task_cost::token_usage_present(self.snapshot.usage)
            || !self.snapshot.request_usage.is_empty()
        {
            self.snapshot.updated_at = OffsetDateTime::now_utc();
            let _ = self.updates.send(self.snapshot.clone());
        }
    }

    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.event(event);
        }
    }
}

// A forced drop after the cancellation grace period can leave events queued.
impl Drop for Tracker {
    fn drop(&mut self) {
        self.drain();
    }
}

pub(super) struct Job {
    receiver: mpsc::UnboundedReceiver<ExplanationUsage>,
    writer: Option<tokio::task::JoinHandle<Result<()>>>,
    pending: Option<ExplanationUsage>,
    saving: Option<tokio::task::JoinHandle<Result<()>>>,
    retry_at: Option<Instant>,
    session: Option<Uuid>,
    task: Uuid,
    step: String,
}

impl Job {
    async fn finish_recording(&mut self) -> Result<()> {
        if let Some(writer) = self.writer.take() {
            writer
                .await
                .context("joining explanation transcript writer")?
                .context("saving explanation transcript")?;
        }
        Ok(())
    }

    fn start_save(&mut self, app: &mut TuiApp, snapshot: ExplanationUsage) -> Result<()> {
        let base = app.state_dir.clone();
        let task = self.task;
        let step = self.step.clone();
        let session = if let Some(id) = self.session {
            let record = app
                .interactive_sessions
                .iter_mut()
                .find(|r| r.id == id)
                .context("missing explanation session")?;
            record.publish_explanation(&snapshot)?;
            let ask = record.ask.as_ref().map(|a| a.key);
            let session = record.id;
            app.invalidate_session_usage(session);
            if ask.is_some() {
                app.refresh_ask_chart_cache();
            }
            Some((id, ask))
        } else {
            None
        };
        self.saving = Some(tokio::task::spawn_blocking(move || {
            if let Some((id, ask)) = session {
                return interactive_sessions::save_explanation(&base, id, ask, &snapshot);
            }
            ArtifactStore::open(&base, task)?.mutate_current_metadata(|metadata| {
                snapshot.publish(&mut metadata.step_mut(&step)?.explanation_usage);
                Ok(true)
            })?;
            Ok(())
        }));
        Ok(())
    }

    async fn finish_save(&mut self) -> Result<()> {
        if let Some(save) = self.saving.take() {
            save.await??;
            self.pending = None;
        }
        Ok(())
    }

    async fn service(&mut self, app: &mut TuiApp, shutdown: bool) -> Result<bool> {
        // Leave newer cumulative snapshots queued until the previous save finishes.
        let completed = self.saving.is_some();
        if !shutdown && self.saving.as_ref().is_some_and(|save| !save.is_finished()) {
            return Ok(false);
        }
        self.finish_save().await?;
        if shutdown {
            while let Some(snapshot) = self.receiver.recv().await {
                self.pending = Some(snapshot);
            }
        } else {
            while let Ok(snapshot) = self.receiver.try_recv() {
                self.pending = Some(snapshot);
            }
        }
        if let Some(snapshot) = &self.pending
            && (shutdown || self.retry_at.is_none_or(|at| Instant::now() >= at))
        {
            self.start_save(app, snapshot.clone())?;
            if shutdown {
                self.finish_save().await?;
            }
            return Ok(true);
        }
        Ok(completed)
    }
}

impl TuiApp {
    pub(super) async fn service_explanations(&mut self, shutdown: bool) -> bool {
        let mut changed = false;
        for mut job in std::mem::take(&mut self.explanation_jobs) {
            if job
                .writer
                .as_ref()
                .is_some_and(|writer| writer.is_finished())
                && let Err(error) = job.finish_recording().await
            {
                self.error_message = Some(format!("{error:#}"));
                changed = true;
            }
            match job.service(self, shutdown).await {
                Ok(update) => changed |= update,
                Err(error) => {
                    changed = true;
                    self.status_message = Some(format!(
                        "Saving explanation usage failed, retrying: {error:#}"
                    ));
                    job.retry_at = Some(Instant::now() + Duration::from_secs(2));
                }
            }
            if job.writer.is_some()
                || job.pending.is_some()
                || !job.receiver.is_closed()
                || !job.receiver.is_empty()
            {
                self.explanation_jobs.push(job);
            }
        }
        changed
    }

    pub(super) async fn drain_explanations(&mut self) -> Result<()> {
        self.explanations.clear();
        let mut recorded = Ok(());
        for job in &mut self.explanation_jobs {
            recorded = recorded.and(job.finish_recording().await);
        }
        self.service_explanations(true).await;
        self.service_explanations(true).await;
        anyhow::ensure!(
            self.explanation_jobs.is_empty(),
            "could not save explanation usage"
        );
        recorded
    }
}

#[allow(clippy::too_many_arguments)]
async fn generate(
    adapters: HarnessAdapterMap,
    prepared: PreparedExplainVisualWorkspace,
    mut request: HarnessRequest,
    labels: Vec<String>,
    origin_index: u32,
    meta: SaveMeta,
    explain_id: Uuid,
    request_id: Uuid,
    updates: mpsc::UnboundedSender<ExplanationUsage>,
    activity: Option<mpsc::UnboundedSender<Activity>>,
    progress_tx: Option<mpsc::UnboundedSender<TuiMessage>>,
) -> Result<Outcome> {
    let schema = request.output_schema.clone();
    let cancel_token = request.execution.control.cancellation_token.clone();
    anyhow::ensure!(!cancel_token.is_cancelled(), "cancelled");
    let (sender, events) = mpsc::unbounded_channel();
    request.execution.output.event_sender = Some(sender);
    let started_at = OffsetDateTime::now_utc();
    let mut tracker = Tracker {
        activity,
        progress: progress_tx.map(|tx| (explain_id, request_id, tx)),
        last_progress: Instant::now() - PROGRESS_THROTTLE,
        events,
        updates,
        snapshot: ExplanationUsage {
            request_id,
            evidence: None,
            origin_index,
            started_at,
            updated_at: started_at,
            harness: request.harness,
            provider: None,
            model_requested: true,
            model: request.options.model.clone(),
            service_tier: (request.harness == HarnessKind::Codex)
                .then(|| request.options.codex_speed().requested_label().to_owned()),
            usage: Default::default(),
            request_usage: Vec::new(),
        },
    };
    let response = {
        let execute = adapters.execute(request);
        tokio::pin!(execute);
        loop {
            tokio::select! {
                response = &mut execute => break response,
                Some(event) = tracker.events.recv() => tracker.event(event),
            }
        }
    };
    tracker.drain();
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            prepared.cleanup();
            return Err(error);
        }
    };
    if let Some(actual) = &response.actual_invocation {
        tracker.snapshot.provider.clone_from(&actual.provider);
        if actual.model.is_some() {
            tracker.snapshot.model_requested = false;
            tracker.snapshot.model.clone_from(&actual.model);
        }
        if actual.service_tier.is_some() {
            tracker
                .snapshot
                .service_tier
                .clone_from(&actual.service_tier);
        }
    }
    tracker.report(response.usage, response.request_usage.clone());
    if response.user_question.is_some() {
        prepared.cleanup();
        anyhow::bail!("recursive question");
    }
    let result: Explanation = match crate::structured_output::validate_direct_response(
        &response,
        &schema,
        &|output: &Explanation| {
            anyhow::ensure!(
                !output.overview.trim().is_empty()
                    && output.options.len() == labels.len()
                    && output
                        .options
                        .iter()
                        .zip(&labels)
                        .all(|(option, label)| &option.label == label
                            && !option.explanation.trim().is_empty()),
                "incomplete explanation"
            );
            Ok(())
        },
    ) {
        Ok(result) => result,
        Err(error) => {
            prepared.cleanup();
            return Err(error);
        }
    };
    let mut text = result.overview;
    for option in result.options {
        text.push_str(&format!(
            "\n\n{} \u{2014} {}",
            option.label, option.explanation
        ));
    }
    let redacted_text = redact_secrets(&text);
    let cost = task_cost::explanation_cost(&tracker.snapshot, task_cost::PricingPeriod::current())
        .and_then(|cost| cost.text())
        .unwrap_or_else(|| "$--".into());
    let raw_diagram = result.diagram.map(|d| (d.path, d.caption));
    tokio::task::spawn_blocking(move || {
        if cancel_token.is_cancelled() {
            prepared.cleanup();
            anyhow::bail!("cancelled");
        }
        let mut diagram = crate::explain_visual_store::ingest_diagram(
            &meta.base,
            meta.visual_id,
            &prepared.images_dir,
            raw_diagram
                .as_ref()
                .map(|(path, caption)| (path.as_str(), caption.as_str())),
        );
        let record = ExplainVisualRecord {
            version: 1,
            id: meta.visual_id,
            created_at: OffsetDateTime::now_utc(),
            cache_key: meta.cache_key,
            context_digest: meta.context_digest,
            prompt_hash: meta.prompt_hash,
            role_fingerprint: meta.role_fingerprint,
            text: redacted_text.clone(),
            cost: cost.clone(),
            diagram: diagram.clone(),
        };
        if crate::explain_visual_store::save_record(&meta.base, &record).is_ok() {
            let mut keep_ids = meta.keep_ids;
            keep_ids.insert(meta.visual_id);
            let _ = crate::explain_visual_store::prune_old_records(
                &meta.base,
                &keep_ids,
                EXPLAIN_VISUAL_MAX_RETAINED,
            );
        } else if diagram.is_available() {
            // Unsaved visual dir will be removed by prepared.cleanup(); degrade
            // cleanly so the UI never references a missing diagram file.
            diagram = ExplainDiagramSlot::Unavailable {
                original_relative_path: String::new(),
                caption: diagram.caption().to_owned(),
                reason: "Could not persist explanation record".into(),
            };
        }
        prepared.cleanup();
        Ok(Outcome::Ready {
            visual_id: meta.visual_id,
            text: redacted_text,
            diagram,
            cost,
            cached: false,
        })
    })
    .await?
}

fn failure(error: &anyhow::Error) -> Outcome {
    let message = format!("{error:#}").to_lowercase();
    if message.contains("timed out") || message.contains("timeout") {
        return Outcome::TimedOut;
    }
    if ["model", "effort", "thought_level"]
        .iter()
        .any(|s| message.contains(s))
        && [
            "unsupported",
            "unavailable",
            "not available",
            "not supported",
            "does not offer",
            "does not support",
            "does not exist",
            "unknown",
            "not found",
        ]
        .iter()
        .any(|s| message.contains(s))
    {
        Outcome::Unavailable
    } else {
        Outcome::Error("Could not generate a complete explanation.")
    }
}

#[cfg(test)]
pub(super) fn sample_usage(index: u32, at: OffsetDateTime) -> ExplanationUsage {
    ExplanationUsage {
        request_id: Uuid::new_v4(),
        evidence: None,
        origin_index: index,
        started_at: at,
        updated_at: at,
        harness: HarnessKind::Codex,
        provider: None,
        model: Some("gpt-6.3-astra".into()),
        model_requested: false,
        service_tier: Some("standard".into()),
        usage: StepUsageMetrics {
            tokens_written: 25_000,
            ..Default::default()
        },
        request_usage: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_adapters::{
        HarnessAdapter, HarnessOutput, HarnessResponse, HarnessUserQuestion,
    };
    use async_trait::async_trait;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn png_bytes() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(16, 12, image::Rgba([30, 120, 210, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn question() -> UserQuestionDialog {
        let mut question = "Which database?\nForm validation failed: supplied-secret".to_owned();
        crate::acp::tag_question_request(&mut question);
        UserQuestionDialog {
            failed_git: false,
            failed_plan: false,
            finish_without_patch: false,
            explain: Some(ExplainIdentity::new(true)),
            key: UserQuestionKey::codex_session(1, 1),
            task_id: Uuid::nil(),
            step_id: "plan".into(),
            question_path: None,
            question,
            presentation: UserQuestionPresentation::Question,
            question_kind: Some(HarnessQuestionKind::AcpQuestion {
                other_index: Some(1),
                multi: false,
            }),
            options: vec![
                UserQuestionOption {
                    label: "SQL (Recommended)".into(),
                    ..Default::default()
                },
                UserQuestionOption {
                    label: "Other".into(),
                    ..Default::default()
                },
            ],
            live_task_key: None,
            checkpoint_body: None,
            ui_preview_summary: None,
            restored_indices: Vec::new(),
        }
    }

    #[test]
    fn explain_identity_is_unique_and_fails_closed() {
        let mut q = question();
        let id = q.explain_id().unwrap();
        q.explain = Some(ExplainIdentity::codex(&json!({"isSecret":true}), true));
        assert_eq!(q.explain_id(), None);
        q.explain = Some(ExplainIdentity::codex(&json!({}), true));
        assert_ne!(q.explain_id(), Some(id));
        for kind in [
            HarnessQuestionKind::AcpPermission,
            HarnessQuestionKind::AcpForm,
            HarnessQuestionKind::AcpFormQuestion {
                other_index: Some(0),
                multi: false,
            },
            HarnessQuestionKind::CodexAppServerApproval,
        ] {
            q.question_kind = Some(kind);
            assert_eq!(q.explain_id(), None);
        }
        q.question_kind = Some(HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        });
        assert!(q.explain_id().is_some());
        let legacy: HarnessUserQuestion = serde_json::from_value(
            json!({"question":"?","kind":"codex_app_server_user_input","options":[]}),
        )
        .unwrap();
        assert!(legacy.explain.is_none());
        assert_eq!(excerpt(&"界".repeat(4100)).chars().count(), 4000);
    }

    #[test]
    fn explain_codex_free_text_has_no_recommended_choice_and_strict_schema() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let base = Utf8Path::from_path(dir.path()).unwrap();
        for free in [true, false] {
            let mut q = question();
            q.question_kind = Some(HarnessQuestionKind::CodexAppServerUserInput);
            let raw = if free {
                json!({})
            } else {
                json!({"options":[{"label":"Answer"}]})
            };
            q.options = crate::harness_adapters::codex_user_question_options(&raw);
            let source = Source {
                index: 1,
                cwd: base.into(),
                config_root: base.into(),
                mode: "chat".into(),
                prompt: "user".into(),
            };
            let resolved = resolve_explain(
                base,
                q,
                Some(source),
                String::new(),
                false,
                true,
                true,
                CancellationToken::new(),
            )
            .unwrap();
            assert_eq!(resolved.labels.is_empty(), free);
            assert_eq!(resolved.prompt.contains(r#""free_text_only":true"#), free);
            let prepared = crate::explain_visual_store::prepare_workspace(
                base,
                Uuid::new_v4(),
                &resolved.context_json,
            )
            .unwrap();
            let req =
                build_explain_request(&resolved, &prepared, false, LIMIT, CancellationToken::new())
                    .unwrap();
            assert_eq!(req.mode, StepMode::Mutating);
            assert_eq!(req.permission, PermissionPosture::WorkspaceWrite);
            assert!(req.execution.workspace.verified_implementation);
            assert!(req.execution.workspace.explanation);
            assert_eq!(req.cwd, prepared.workspace_root);
            assert_eq!(
                req.execution.workspace.extra_writable_roots,
                vec![prepared.images_dir.clone()]
            );
            assert_eq!(req.timeout, Duration::from_secs(300));
            // Strict schema includes nullable diagram property.
            let required = req.output_schema["required"].as_array().unwrap();
            assert!(required.contains(&json!("overview")));
            assert!(required.contains(&json!("options")));
            assert!(required.contains(&json!("diagram")));
            prepared.cleanup();
        }
    }

    fn start_test_recording(root: &Utf8Path) -> (Recording, Utf8PathBuf) {
        use crate::artifacts::StepTaskMetadata;
        use crate::workflows::types::GateResult;

        let mut task = TaskMetadata::new("plan", root.to_owned(), None, TaskKind::Workflow, 1);
        let step = Step::ask_user::<GateResult>("plan", "Question", vec![]).unwrap();
        task.steps.push(StepTaskMetadata::pending(&step));
        task.record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        let store = ArtifactStore::create(root, &task).unwrap();
        let recording =
            Recording::start(store, "plan", 1, Uuid::new_v4(), "Question".into()).unwrap();
        let path = recording
            .store
            .root()
            .join(&recording.execution.execution_dir)
            .join(recording.request.filename());
        (recording, path)
    }

    #[test]
    fn explain_records_later_activity_and_outcome_after_a_write_error() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (recording, path) = start_test_recording(&root);
        let store = recording.store.clone();
        let original = std::fs::read(&path).unwrap();
        let mut events = [
            Activity::Start(Box::new(recording)),
            Activity::Event(TranscriptEvent::agent("first\n")),
            Activity::Event(TranscriptEvent::agent("recovered\n")),
            Activity::Finish(TranscriptStatus::Completed, Some("Answer".into())),
        ]
        .into_iter()
        .enumerate();
        let error = record_activity(
            || {
                let (index, event) = events.next()?;
                match index {
                    1 => std::fs::write(&path, "<!-- forgra:transcript-v2 00 -->").unwrap(),
                    2 => std::fs::write(&path, &original).unwrap(),
                    _ => {}
                }
                Some(event)
            },
            || {},
        )
        .unwrap_err();
        assert!(error.is::<crate::artifacts::UnsupportedRecord>());
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(saved.contains("recovered"));
        assert_eq!(saved.matches("Answer").count(), 1);
        assert_eq!(
            store.read_metadata().unwrap().step_executions[0].transcripts[0].status,
            TranscriptStatus::Completed
        );
    }

    #[test]
    fn explain_cancel_drains_reported_usage() {
        let (tx, events) = mpsc::unbounded_channel();
        let (updates, mut rx) = mpsc::unbounded_channel();
        let mut snapshot = sample_usage(1, OffsetDateTime::UNIX_EPOCH);
        snapshot.usage = Default::default();
        tx.send(HarnessStreamEvent::Selection {
            step_id: "explain".into(),
            evidence: Box::new(crate::artifacts::SelectionEvidence {
                model: Some("confirmed".into()),
                ..Default::default()
            }),
        })
        .unwrap();
        tx.send(HarnessStreamEvent::Usage {
            step_id: "explain".into(),
            usage: StepUsageMetrics {
                tokens_written: 12,
                ..Default::default()
            },
            request_usage: vec![],
        })
        .unwrap();
        drop(Tracker {
            activity: Some(mpsc::unbounded_channel().0),
            progress: None,
            last_progress: Instant::now(),
            events,
            updates,
            snapshot,
        });
        let saved = rx.try_recv().unwrap();
        assert_eq!(saved.evidence.unwrap().model.as_deref(), Some("confirmed"));
        assert_eq!(saved.usage.tokens_written, 12);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn explain_assistant_stops_at_answers_and_excludes_tools() {
        let mut events = vec![
            TranscriptEvent::agent("previous"),
            transcript::codex_session_answer_marker_event(1, "answer").unwrap(),
            TranscriptEvent::tool_output(None, None, "tool secret"),
        ];
        assert!(recent(None, &events, usize::MAX, "Choose?").is_empty());
        events.push(TranscriptEvent::agent("current"));
        assert_eq!(recent(None, &events, usize::MAX, "Choose?"), "current");
        assert!(recent(None, &events, 1, "Choose?").is_empty());
        let history = tasks::SemanticTranscriptSource::from_replay(events);
        assert_eq!(recent(Some(&history), &[], 7, "Choose?"), "current");
        assert!(recent(Some(&history), &[], 6, "Choose?").is_empty());
        let marker = TranscriptEvent::agent("\n\nChoose?\n\n");
        assert_eq!(
            recent(Some(&history), &[marker], usize::MAX, "Header\nChoose?"),
            "current"
        );
        let answer = transcript::codex_session_answer_marker_event(2, "answer").unwrap();
        assert!(recent(Some(&history), &[answer], usize::MAX, "Choose?").is_empty());
        let muse_steer = TranscriptEvent::tool_output(
            Some(codex_session::MUSE_STEERED_PROMPT_METHOD.into()),
            None,
            "redirect",
        );
        assert!(recent(Some(&history), &[muse_steer], usize::MAX, "Choose?").is_empty());
        let opencode_injected = TranscriptEvent::tool_output(
            Some("opencode/background".into()),
            Some(crate::acp::chat_host::OPENCODE_BACKGROUND_INJECTED_NAME.into()),
            "redirect",
        );
        assert!(recent(Some(&history), &[opencode_injected], usize::MAX, "Choose?").is_empty());
        let legacy_injected = TranscriptEvent::tool_output(
            Some("opencode/background".into()),
            Some("Background".into()),
            "You (injected): redirect",
        );
        assert!(recent(Some(&history), &[legacy_injected], usize::MAX, "Choose?").is_empty());
        let opencode_notice = TranscriptEvent::tool_output(
            Some("opencode/background".into()),
            Some("Background".into()),
            "background notice",
        );
        assert_eq!(
            recent(Some(&history), &[opencode_notice], usize::MAX, "Choose?"),
            "current"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn explain_deadline_cancels_pending_work() {
        let token = CancellationToken::new();
        let start = tokio::time::Instant::now();
        let mut published = false;
        bounded(&token, std::future::pending(), |outcome| {
            assert!(matches!(outcome, Outcome::TimedOut));
            assert_eq!(start.elapsed(), LIMIT);
            assert_eq!(LIMIT, Duration::from_secs(300));
            published = true;
        })
        .await;
        assert!(published && token.is_cancelled());
        bounded(
            &token,
            async { panic!("cancelled generation started") },
            |_| unreachable!(),
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn explain_collects_usage_after_cancel_and_timeout() {
        for timeout in [false, true] {
            let token = CancellationToken::new();
            let (updates, mut rx) = mpsc::unbounded_channel();
            let mut tracker = Tracker {
                activity: None,
                progress: None,
                last_progress: Instant::now(),
                events: mpsc::unbounded_channel().1,
                updates,
                snapshot: sample_usage(1, OffsetDateTime::UNIX_EPOCH),
            };
            tracker.snapshot.usage = Default::default();
            let placeholder = RequestUsageRecord {
                incomplete_reasons: vec!["input_tokens_missing".into()],
                ..Default::default()
            };
            tracker.report(Default::default(), vec![placeholder.clone()]);
            assert!(rx.try_recv().is_err());
            let job = async {
                if !timeout {
                    token.cancel();
                }
                token.cancelled().await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                tracker.report(
                    Default::default(),
                    vec![RequestUsageRecord {
                        reported_turn_usd: Some(1.into()),
                        ..placeholder
                    }],
                );
                anyhow::bail!("cancelled")
            };
            let mut published = false;
            bounded(&token, job, |outcome| {
                assert!(matches!(outcome, Outcome::TimedOut));
                published = true;
            })
            .await;
            assert_eq!(published, timeout);
            assert_eq!(
                rx.try_recv().unwrap().request_usage[0].reported_turn_usd,
                Some(1.into())
            );
        }
    }

    #[test]
    fn explain_recognizes_provider_timeouts_before_the_outer_deadline() {
        for message in [
            "Codex app-server turn timed out after 5s",
            "Antigravity ACP step timed out",
            "provider timeout",
        ] {
            let error = anyhow!("{message}").context("request failed");
            assert!(matches!(failure(&error), Outcome::TimedOut));
        }
        assert!(matches!(
            failure(&anyhow!("invalid response")),
            Outcome::Error(_)
        ));
    }

    #[test]
    fn explain_cancel_rejects_stale_results() {
        for error in [
            "ACP model does not offer effort",
            "ACP thought_level selection is unavailable",
        ] {
            assert!(matches!(failure(&anyhow!("{error}")), Outcome::Unavailable));
        }
        let token = CancellationToken::new();
        let stale = Uuid::new_v4();
        let mut p = Panel::default();
        p.running = Some((stale, token.clone(), Uuid::new_v4()));
        p.close();
        assert!(token.is_cancelled());
        let fresh = Uuid::new_v4();
        p.open = true;
        p.running = Some((fresh, CancellationToken::new(), Uuid::new_v4()));
        p.finish(
            stale,
            Outcome::Ready {
                visual_id: Uuid::new_v4(),
                text: "old".into(),
                diagram: ExplainDiagramSlot::Unavailable {
                    original_relative_path: String::new(),
                    caption: String::new(),
                    reason: String::new(),
                },
                cost: "$1.00".into(),
                cached: false,
            },
        );
        assert_eq!(p.cost(), None);
        assert_eq!(p.action(), "Cancel");
        p.finish(fresh, failure(&anyhow!("unknown model")));
        assert_eq!(p.action(), "Retry with provider defaults");
    }

    enum FakeExplainBehavior {
        ValidWithPng,
        ValidWithoutDiagram,
        ValidWithInvalidDiagram,
        AskQuestion,
        UnavailableModel,
    }

    struct FakeExplainAdapter {
        calls: Arc<AtomicUsize>,
        behavior: FakeExplainBehavior,
    }

    #[async_trait]
    impl HarnessAdapter for FakeExplainAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(request.harness_role, Some(HarnessRole::Explain));
            assert_eq!(request.mode, StepMode::Mutating);
            assert_eq!(request.permission, PermissionPosture::WorkspaceWrite);
            assert!(request.execution.workspace.verified_implementation);
            assert!(request.execution.workspace.explanation);
            let mut entries: Vec<String> = std::fs::read_dir(&request.cwd)?
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            entries.sort();
            assert_eq!(
                entries,
                vec!["images".to_owned(), "question.json".to_owned()]
            );
            if let Some(tx) = &request.execution.output.event_sender {
                let _ = tx.send(HarnessStreamEvent::Stdout {
                    step_id: request.step_id.clone(),
                    chunk: "Drawing decision diagram\n".into(),
                });
            }
            match self.behavior {
                FakeExplainBehavior::ValidWithPng => {
                    std::fs::write(request.cwd.join("images").join("diagram.png"), png_bytes())?;
                    Ok(HarnessResponse {
                        output: Some(HarnessOutput::Json(json!({
                            "overview": "SQL gives strong transactional guarantees.",
                            "options": [
                                {"label": "SQL", "explanation": "Reliable ACID transactions."},
                                {"label": "Other", "explanation": "Provide a custom database choice."}
                            ],
                            "diagram": {
                                "path": "images/diagram.png",
                                "caption": "SQL vs custom trade-offs"
                            }
                        }))),
                        stdout: String::new(),
                        stderr: String::new(),
                        final_prompt: None,
                        user_question: None,
                        usage: StepUsageMetrics {
                            tokens_read: 100,
                            tokens_written: 50,
                            ..Default::default()
                        },
                        request_usage: Vec::new(),
                        actual_invocation: None,
                    })
                }
                FakeExplainBehavior::ValidWithoutDiagram => Ok(HarnessResponse {
                    output: Some(HarnessOutput::Json(json!({
                        "overview": "Text-only explanation.",
                        "options": [
                            {"label": "SQL", "explanation": "Reliable ACID transactions."},
                            {"label": "Other", "explanation": "Provide a custom database choice."}
                        ],
                        "diagram": null
                    }))),
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    user_question: None,
                    usage: StepUsageMetrics {
                        tokens_read: 100,
                        tokens_written: 50,
                        ..Default::default()
                    },
                    request_usage: Vec::new(),
                    actual_invocation: None,
                }),
                FakeExplainBehavior::ValidWithInvalidDiagram => Ok(HarnessResponse {
                    output: Some(HarnessOutput::Json(json!({
                        "overview": "Degraded explanation.",
                        "options": [
                            {"label": "SQL", "explanation": "Reliable ACID transactions."},
                            {"label": "Other", "explanation": "Provide a custom database choice."}
                        ],
                        "diagram": {
                            "path": "../escape.png",
                            "caption": "Invalid path"
                        }
                    }))),
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    user_question: None,
                    usage: Default::default(),
                    request_usage: Vec::new(),
                    actual_invocation: None,
                }),
                FakeExplainBehavior::AskQuestion => Ok(HarnessResponse {
                    output: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    user_question: Some(
                        HarnessUserQuestion {
                            explain: None,
                            question: "Nested?".into(),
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
                FakeExplainBehavior::UnavailableModel => {
                    anyhow::bail!("model 'gpt-missing' is unavailable")
                }
            }
        }
    }

    fn fake_adapters(adapter: Arc<dyn HarnessAdapter>) -> HarnessAdapterMap {
        let mut map = HarnessAdapterMap::default();
        for &kind in HarnessKind::REAL_HARNESSES {
            map.insert(kind, Arc::clone(&adapter));
        }
        map
    }

    #[tokio::test]
    async fn explain_generate_caches_valid_png_degrades_missing_and_cleans_workspace() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let make_resolved = |force_rerun: bool| {
            let source = Source {
                index: 1,
                cwd: root.clone(),
                config_root: root.clone(),
                mode: "chat".into(),
                prompt: "Build database layer".into(),
            };
            resolve_explain(
                &root,
                question(),
                Some(source),
                String::new(),
                false,
                force_rerun,
                true,
                CancellationToken::new(),
            )
            .unwrap()
        };

        // 1. Degraded invalid diagram still succeeds and auto-bypasses disk cache on next lookup.
        let calls = Arc::new(AtomicUsize::new(0));
        let resolved = make_resolved(false);
        assert!(resolved.cached.is_none());
        let degraded_id = Uuid::new_v4();
        let prepared = crate::explain_visual_store::prepare_workspace(
            &root,
            degraded_id,
            &resolved.context_json,
        )
        .unwrap();
        let req =
            build_explain_request(&resolved, &prepared, false, LIMIT, CancellationToken::new())
                .unwrap();
        let (updates_tx, _updates_rx) = mpsc::unbounded_channel();
        let outcome = generate(
            fake_adapters(Arc::new(FakeExplainAdapter {
                calls: Arc::clone(&calls),
                behavior: FakeExplainBehavior::ValidWithInvalidDiagram,
            })),
            prepared,
            req,
            resolved.labels.clone(),
            resolved.origin_index,
            SaveMeta {
                base: root.clone(),
                visual_id: degraded_id,
                cache_key: resolved.cache_key.clone(),
                context_digest: resolved.context_digest.clone(),
                prompt_hash: resolved.prompt_hash.clone(),
                role_fingerprint: resolved.role_fingerprint.clone(),
                keep_ids: BTreeSet::new(),
            },
            Uuid::new_v4(),
            Uuid::new_v4(),
            updates_tx,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(
            outcome,
            Outcome::Ready {
                diagram: ExplainDiagramSlot::Unavailable { .. },
                cached: false,
                ..
            }
        ));
        assert!(
            !crate::artifacts::explain_visual_dir(&root, degraded_id)
                .join("workspace")
                .exists()
        );
        // Degraded entry must NOT be returned as a disk cache hit.
        assert!(make_resolved(false).cached.is_none());

        // 2. Null diagram also succeeds with Unavailable notice and bypasses cache.
        let null_id = Uuid::new_v4();
        let prepared =
            crate::explain_visual_store::prepare_workspace(&root, null_id, &resolved.context_json)
                .unwrap();
        let req =
            build_explain_request(&resolved, &prepared, false, LIMIT, CancellationToken::new())
                .unwrap();
        let (updates_tx, _updates_rx) = mpsc::unbounded_channel();
        let outcome = generate(
            fake_adapters(Arc::new(FakeExplainAdapter {
                calls: Arc::clone(&calls),
                behavior: FakeExplainBehavior::ValidWithoutDiagram,
            })),
            prepared,
            req,
            resolved.labels.clone(),
            resolved.origin_index,
            SaveMeta {
                base: root.clone(),
                visual_id: null_id,
                cache_key: resolved.cache_key.clone(),
                context_digest: resolved.context_digest.clone(),
                prompt_hash: resolved.prompt_hash.clone(),
                role_fingerprint: resolved.role_fingerprint.clone(),
                keep_ids: BTreeSet::new(),
            },
            Uuid::new_v4(),
            Uuid::new_v4(),
            updates_tx,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(
            outcome,
            Outcome::Ready {
                diagram: ExplainDiagramSlot::Unavailable { ref reason, .. },
                ..
            } if !reason.is_empty()
        ));
        assert!(make_resolved(false).cached.is_none());

        // 3. Valid PNG persists, cleans workspace, and hits disk cache on next lookup.
        let valid_id = Uuid::new_v4();
        let prepared =
            crate::explain_visual_store::prepare_workspace(&root, valid_id, &resolved.context_json)
                .unwrap();
        let req =
            build_explain_request(&resolved, &prepared, false, LIMIT, CancellationToken::new())
                .unwrap();
        let (updates_tx, mut updates_rx) = mpsc::unbounded_channel();
        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
        let outcome = generate(
            fake_adapters(Arc::new(FakeExplainAdapter {
                calls: Arc::clone(&calls),
                behavior: FakeExplainBehavior::ValidWithPng,
            })),
            prepared,
            req,
            resolved.labels.clone(),
            resolved.origin_index,
            SaveMeta {
                base: root.clone(),
                visual_id: valid_id,
                cache_key: resolved.cache_key.clone(),
                context_digest: resolved.context_digest.clone(),
                prompt_hash: resolved.prompt_hash.clone(),
                role_fingerprint: resolved.role_fingerprint.clone(),
                keep_ids: BTreeSet::new(),
            },
            Uuid::new_v4(),
            Uuid::new_v4(),
            updates_tx,
            None,
            Some(progress_tx),
        )
        .await
        .unwrap();
        let Outcome::Ready {
            visual_id,
            text,
            diagram: ExplainDiagramSlot::Available(asset),
            cached: false,
            ..
        } = outcome
        else {
            panic!("expected fresh Ready outcome with Available diagram");
        };
        assert_eq!(visual_id, valid_id);
        assert!(text.contains("SQL gives strong transactional guarantees."));
        assert_eq!(asset.caption, "SQL vs custom trade-offs");
        assert!(updates_rx.try_recv().is_ok());
        assert!(matches!(
            progress_rx.try_recv(),
            Ok(TuiMessage::ExplanationProgress(_, _, ref detail)) if detail.contains("Drawing decision diagram")
        ));
        assert!(
            !crate::artifacts::explain_visual_dir(&root, valid_id)
                .join("workspace")
                .exists()
        );

        let cached_lookup = make_resolved(false);
        let hit = cached_lookup.cached.expect("expected disk cache hit");
        assert_eq!(hit.id, valid_id);
        assert!(make_resolved(true).cached.is_none());

        // 4. Interactive question and unavailable model errors clean up workspace.
        for behavior in [
            FakeExplainBehavior::AskQuestion,
            FakeExplainBehavior::UnavailableModel,
        ] {
            let err_id = Uuid::new_v4();
            let prepared = crate::explain_visual_store::prepare_workspace(
                &root,
                err_id,
                &resolved.context_json,
            )
            .unwrap();
            let req =
                build_explain_request(&resolved, &prepared, false, LIMIT, CancellationToken::new())
                    .unwrap();
            let (updates_tx, _) = mpsc::unbounded_channel();
            let err = generate(
                fake_adapters(Arc::new(FakeExplainAdapter {
                    calls: Arc::clone(&calls),
                    behavior,
                })),
                prepared,
                req,
                resolved.labels.clone(),
                resolved.origin_index,
                SaveMeta {
                    base: root.clone(),
                    visual_id: err_id,
                    cache_key: resolved.cache_key.clone(),
                    context_digest: resolved.context_digest.clone(),
                    prompt_hash: resolved.prompt_hash.clone(),
                    role_fingerprint: resolved.role_fingerprint.clone(),
                    keep_ids: BTreeSet::new(),
                },
                Uuid::new_v4(),
                Uuid::new_v4(),
                updates_tx,
                None,
                None,
            )
            .await
            .err()
            .expect("expected error");
            assert!(
                !crate::artifacts::explain_visual_dir(&root, err_id).exists(),
                "unsaved error dir must be removed on failure: {err:#}"
            );
        }
    }
}
