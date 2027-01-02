use super::*;
use crate::task_runner::{ReviewCheckpoint, parse_review_artifact};
use crate::tui::expandable_cards::ExpandableCardController;
use crate::user_questions::{
    NONE_OF_THE_ABOVE_LABEL, USER_QUESTION_NOTES_DESCRIPTION,
    is_none_of_the_above_option as is_none_of_the_above,
    sanitized_user_question_option_description as sanitized_user_question_description,
    sanitized_user_question_option_label as sanitized_user_question_label,
    user_question_answer_payload, user_question_option_is_recommended,
};
use crate::workflows::types::{
    CommitMessage, ImplementationFileLineStats, ReviewImpact, validate_commit_message_contract,
};
use ratatui::buffer::{Buffer, CellWidth};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod checkpoint;
mod completion;
mod conflict;
mod feature_suggestions;
mod plan;
mod subtask_details;
mod subtasks;
use checkpoint::{CheckpointBuilder, LineStats, checkpoint_subsection_heading};
pub(in crate::tui) use conflict::{ConflictLink, ConflictPresentation};
pub(in crate::tui) use feature_suggestions::render_feature_suggestions_dialog;
#[cfg(test)]
pub(in crate::tui) use plan::VisualHeaderAction;
pub(in crate::tui) use plan::{PlanDocument, PlanReading, PlanVisualRenderCtx};
pub(in crate::tui) use subtask_details::SubtaskDetailsDialog;
pub(in crate::tui) use subtasks::SubtasksDialog;

const GIT_COMMIT_MESSAGE_TITLE: &str = "Git Commit Message";
const CONFIRM_LABEL: &str = "[ Confirm ]";
const CANCEL_LABEL: &str = "[ Cancel ]";
const CONFIRM_BUTTON_GAP: &str = "   ";
const CONFIRM_DIALOG_MIN_WIDTH: u16 = 24;
const CONFIRM_DIALOG_MAX_WIDTH: u16 = 72;
const STEP_FAILURE_OPEN_LABEL: &str = "[ Open Task ]";
const STEP_FAILURE_DISMISS_LABEL: &str = "[ Dismiss ]";
const STEP_FAILURE_BUTTON_GAP: &str = "   ";
const STEP_FAILURE_DIALOG_MIN_WIDTH: u16 = 52;
const STEP_FAILURE_DIALOG_MAX_WIDTH: u16 = 110;

const STEP_PREVIEW_OPEN_LABEL: &str = "[ View Artifacts ]";
const ASK_RESULT_OPEN_LABEL: &str = "[ Open run ]";
const COMPLETION_RESULT_CLOSE_LABEL: &str = "[ Close ]";
const COMPLETION_RESULT_BUTTON_GAP: &str = "   ";
const COMPLETION_RESULT_DIALOG_MIN_WIDTH: u16 = 56;
const COMPLETION_RESULT_DIALOG_MAX_WIDTH: u16 = 116;
const COMPLETION_RESULT_DIALOG_MAX_HEIGHT: u16 = 34;
const FEATURE_SUGGESTIONS_ADD_LABEL: &str = "[ Add ]";
const FEATURE_SUGGESTIONS_ADDED_LABEL: &str = "[ Added ]";
const FEATURE_SUGGESTIONS_DIALOG_MIN_WIDTH: u16 = 62;
const FEATURE_SUGGESTIONS_DIALOG_MAX_WIDTH: u16 = 120;
const AUDIT_FINDING_BACKLOG_LABEL: &str = "[ Backlog ]";
const AUDIT_FINDING_ENQUEUE_LABEL: &str = "[ Enqueue ]";
const AUDIT_FINDING_QUEUED_LABEL: &str = "[ Queued ]";
const AUDIT_FINDING_ACTION_BUTTON_GAP: &str = "   ";
const AUDIT_FINDINGS_DIALOG_MIN_WIDTH: u16 = 72;
const AUDIT_FINDINGS_DIALOG_MAX_WIDTH: u16 = 124;
const USER_QUESTION_DIALOG_MIN_WIDTH: u16 = 40;
const USER_QUESTION_DIALOG_MAX_WIDTH: u16 = 120;
const USER_QUESTION_HINT: &str = "Space toggles · Enter confirms";
const USER_QUESTION_ANSWER_PLACEHOLDER: &str = "Type an answer and press Enter to submit.";
const USER_QUESTION_DETAILS_PLACEHOLDER: &str =
    "Add details or press Enter to submit without them.";
const DETAILS_TOGGLE_COLLAPSED_LABEL: &str = "[ D Details ]";
const DETAILS_TOGGLE_EXPANDED_LABEL: &str = "[ D Hide ]";
const DETAILS_TOGGLE_RESERVED_WIDTH: u16 = 13;
const RUN_LABEL_EDITOR_MIN_WIDTH: u16 = 36;
const RUN_LABEL_EDITOR_MAX_WIDTH: u16 = 76;
const RUN_LABEL_EDITOR_HEIGHT: u16 = 8;
pub(super) const ANCHORED_DIALOG_GAP: u16 = 2;
const APPROVAL_DIALOG_MIN_WIDTH: u16 = 44;
const APPROVAL_DIALOG_MAX_WIDTH: u16 = 102;
const APPROVAL_DIALOG_MAX_HEIGHT: u16 = 34;
const APPROVAL_DIALOG_CONTENT_HORIZONTAL_MARGIN: u16 = 1;
const APPROVAL_DIALOG_CONTENT_VERTICAL_MARGIN: u16 = 1;
const APPROVAL_DIALOG_FEEDBACK_LABEL_TOP_GAP: u16 = 1;
pub(in crate::tui) const DIALOG_TEXT_BOX_ROWS: u16 = 3;
const CONFIRMATION_BUTTONS: [ConfirmationButton; 2] =
    [ConfirmationButton::Confirm, ConfirmationButton::Cancel];
const STEP_FAILURE_BUTTONS: [StepFailureDialogButton; 2] = [
    StepFailureDialogButton::OpenRun,
    StepFailureDialogButton::Dismiss,
];
const STEP_PREVIEW_BUTTONS: [CompletionResultDialogButton; 2] = [
    CompletionResultDialogButton::OpenRun,
    CompletionResultDialogButton::Close,
];
const STEP_PREVIEW_BUTTONS_WITH_PREVIEW: [CompletionResultDialogButton; 3] = [
    CompletionResultDialogButton::OpenRun,
    CompletionResultDialogButton::PreviewUi,
    CompletionResultDialogButton::Close,
];
const STEP_PREVIEW_UI_LABEL: &str = "[ Preview UI ]";
const STEP_PREVIEW_BUTTONS_WITH_VISUAL: [CompletionResultDialogButton; 3] = [
    CompletionResultDialogButton::OpenRun,
    CompletionResultDialogButton::VisualSummary,
    CompletionResultDialogButton::Close,
];
const STEP_PREVIEW_VISUAL_SUMMARY_LABEL: &str = "[ Visual Summary ]";
const ASK_RESULT_BUTTONS: [CompletionResultDialogButton; 3] = [
    CompletionResultDialogButton::OpenRun,
    CompletionResultDialogButton::Continue,
    CompletionResultDialogButton::Close,
];
const APPROVAL_VIEW_DIFFS_THRESHOLD: usize = 5;
const APPROVAL_CONTINUE_LABEL: &str = "[ Continue ]";
const APPROVAL_VIEW_DIFFS_LABEL: &str = "[ View Diffs ]";
const APPROVAL_RETRY_LABEL: &str = "[ Retry ]";
const APPROVAL_BLOCK_LABEL: &str = "[ Stop ]";
const APPROVAL_BUTTON_GAP: &str = "   ";
const APPROVAL_BUTTONS_WITH_RETRY: [ApprovalButton; 3] = [
    ApprovalButton::Continue,
    ApprovalButton::Retry,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_WITHOUT_RETRY: [ApprovalButton; 2] =
    [ApprovalButton::Continue, ApprovalButton::Block];
const APPROVAL_BUTTONS_WITH_VIEW_DIFFS_AND_RETRY: [ApprovalButton; 4] = [
    ApprovalButton::Continue,
    ApprovalButton::ViewDiffs,
    ApprovalButton::Retry,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_WITH_VIEW_DIFFS: [ApprovalButton; 3] = [
    ApprovalButton::Continue,
    ApprovalButton::ViewDiffs,
    ApprovalButton::Block,
];
const APPROVAL_PREVIEW_UI_LABEL: &str = "[ Preview UI ]";
const APPROVAL_VISUAL_SUMMARY_LABEL: &str = "[ Visual Summary ]";
const APPROVAL_BUTTONS_PLAN_WITH_VISUAL: [ApprovalButton; 4] = [
    ApprovalButton::Continue,
    ApprovalButton::VisualSummary,
    ApprovalButton::Retry,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_PLAN_SPLIT_WITH_VISUAL: [ApprovalButton; 5] = [
    ApprovalButton::Continue,
    ApprovalButton::RunSubtasks,
    ApprovalButton::VisualSummary,
    ApprovalButton::Retry,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_WITH_PREVIEW_AND_RETRY: [ApprovalButton; 4] = [
    ApprovalButton::Continue,
    ApprovalButton::PreviewUi,
    ApprovalButton::Retry,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_WITH_PREVIEW: [ApprovalButton; 3] = [
    ApprovalButton::Continue,
    ApprovalButton::PreviewUi,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_WITH_VIEW_DIFFS_PREVIEW_AND_RETRY: [ApprovalButton; 5] = [
    ApprovalButton::Continue,
    ApprovalButton::ViewDiffs,
    ApprovalButton::PreviewUi,
    ApprovalButton::Retry,
    ApprovalButton::Block,
];
const APPROVAL_BUTTONS_WITH_VIEW_DIFFS_AND_PREVIEW: [ApprovalButton; 4] = [
    ApprovalButton::Continue,
    ApprovalButton::ViewDiffs,
    ApprovalButton::PreviewUi,
    ApprovalButton::Block,
];

#[derive(Debug, Clone, Copy)]
struct AuditFindingActionVisibility {
    should_open_output: bool,
    detached: bool,
    automatic_queue_now: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalDialogRevealTarget {
    Dashboard,
    CodexSession(u64),
}

mod implement;

type SelectableDialogBody = SelectableTextBody;
#[cfg(test)]
type SelectableBodyRowSource = SelectableTextRowSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskStepDialogKind {
    StepFailure,
    CompletionResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskStepDialogButtonAction {
    ApproveFix,
    TryAgain,
    OpenQueue,
    Continue,
    OpenRun,
    PreviewUi,
    VisualSummary,
    Dismiss,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskStepDialogIdentity {
    task_id: Uuid,
    step_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TaskStepDialogButtonRowAreas {
    open_run: Rect,
    secondary: Rect,
}

#[derive(Debug, Clone, Copy)]
enum TaskStepDialogButtonHit {
    StepFailure(StepFailureDialogButtonHit),
    CompletionResult(CompletionResultDialogButtonHit),
}

trait TaskStepDialogAccess {
    fn task_id(&self) -> Uuid;
    fn step_id(&self) -> &str;
    fn body_scroll(&self) -> usize;
    fn body_scroll_mut(&mut self) -> &mut usize;
}

impl TaskStepDialogKind {
    fn open_label(self) -> &'static str {
        match self {
            Self::StepFailure => STEP_FAILURE_OPEN_LABEL,
            Self::CompletionResult => STEP_PREVIEW_OPEN_LABEL,
        }
    }

    fn secondary_label(self) -> &'static str {
        match self {
            Self::StepFailure => STEP_FAILURE_DISMISS_LABEL,
            Self::CompletionResult => COMPLETION_RESULT_CLOSE_LABEL,
        }
    }

    fn button_gap(self) -> &'static str {
        match self {
            Self::StepFailure => STEP_FAILURE_BUTTON_GAP,
            Self::CompletionResult => COMPLETION_RESULT_BUTTON_GAP,
        }
    }

    fn button_row_width(self) -> u16 {
        (self.open_label().len() + self.button_gap().len() + self.secondary_label().len()) as u16
    }
}

impl CompletionResultDialog {
    pub(in crate::tui) fn supports_preview_ui(&self) -> bool {
        if matches!(self.result, CompletionResult::Git(..))
            && self
                .ui_preview_summary
                .as_ref()
                .is_some_and(|summary| summary.warning.is_none())
        {
            return true;
        }
        self.preview_available
            && match &self.result {
                CompletionResult::Implementation(result, _) => {
                    !implementation_changed_files(result).is_empty()
                }
                CompletionResult::Review(..) => true,
                CompletionResult::Git(..) => true,
                _ => false,
            }
    }

    pub(in crate::tui) fn supports_visual_summary(&self) -> bool {
        matches!(self.result, CompletionResult::Plan(_))
    }

    pub(super) fn queue_fix_origin(&self) -> Option<crate::diagnostic::Origin> {
        self.fix_origin.filter(|origin| origin.item.is_some())
    }

    pub(in crate::tui) fn buttons(&self) -> &'static [CompletionResultDialogButton] {
        use CompletionResultDialogButton::*;
        if self.fix_approval.is_some() {
            &[Close, ApproveFix]
        } else if self.queue_fix_origin().is_some() {
            &[TryAgain, Continue, OpenQueue, Close]
        } else if self.fix_origin.is_some() {
            &[Continue, Close]
        } else if self.step_id == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION {
            &[CompletionResultDialogButton::Close]
        } else if self.origin.is_some() && self.supports_visual_summary() {
            &STEP_PREVIEW_BUTTONS_WITH_VISUAL
        } else if self.origin.is_some() && self.supports_preview_ui() {
            &STEP_PREVIEW_BUTTONS_WITH_PREVIEW
        } else if self.origin.is_some() {
            &STEP_PREVIEW_BUTTONS
        } else {
            &ASK_RESULT_BUTTONS
        }
    }
}

impl TaskStepDialogIdentity {
    fn from_dialog(dialog: &impl TaskStepDialogAccess) -> Self {
        Self {
            task_id: dialog.task_id(),
            step_id: dialog.step_id().to_owned(),
        }
    }
}

impl TaskStepDialogAccess for StepFailureDialog {
    fn task_id(&self) -> Uuid {
        self.task_id
    }

    fn step_id(&self) -> &str {
        &self.step_id
    }

    fn body_scroll(&self) -> usize {
        self.body_scroll
    }

    fn body_scroll_mut(&mut self) -> &mut usize {
        &mut self.body_scroll
    }
}

impl TaskStepDialogAccess for CompletionResultDialog {
    fn task_id(&self) -> Uuid {
        self.task_id
    }

    fn step_id(&self) -> &str {
        &self.step_id
    }

    fn body_scroll(&self) -> usize {
        self.body_scroll
    }

    fn body_scroll_mut(&mut self) -> &mut usize {
        &mut self.body_scroll
    }
}

impl StepFailureDialogButton {
    fn action(self) -> TaskStepDialogButtonAction {
        match self {
            Self::OpenRun => TaskStepDialogButtonAction::OpenRun,
            Self::Dismiss => TaskStepDialogButtonAction::Dismiss,
        }
    }
}

impl CompletionResultDialogButton {
    fn action(self) -> TaskStepDialogButtonAction {
        match self {
            Self::OpenRun => TaskStepDialogButtonAction::OpenRun,
            Self::PreviewUi => TaskStepDialogButtonAction::PreviewUi,
            Self::VisualSummary => TaskStepDialogButtonAction::VisualSummary,
            Self::ApproveFix => TaskStepDialogButtonAction::ApproveFix,
            Self::TryAgain => TaskStepDialogButtonAction::TryAgain,
            Self::OpenQueue => TaskStepDialogButtonAction::OpenQueue,
            Self::Continue => TaskStepDialogButtonAction::Continue,
            Self::Close => TaskStepDialogButtonAction::Dismiss,
        }
    }
}

impl TaskStepDialogButtonHit {
    fn action(self) -> TaskStepDialogButtonAction {
        match self {
            Self::StepFailure(hit) => hit.button.action(),
            Self::CompletionResult(hit) => hit.button.action(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct DialogReading {
    width: Option<u16>,
    desired: usize,
    column: usize,
    pub(super) rendered: usize,
}

fn markdown_document_index(body: &SelectableDialogBody, row: usize) -> Option<usize> {
    body.documents
        .iter()
        .position(|(base, doc)| (*base..*base + doc.layout.len()).contains(&row))
}

fn reflow_reading(
    reading: &mut DialogReading,
    width: u16,
    body: &SelectableDialogBody,
    previous_images: Option<&model_images::Projection>,
    old: impl FnOnce(u16) -> SelectableDialogBody,
    scroll: &mut usize,
    selection: Option<&mut DialogBodySelectionState>,
) {
    // A viewport clamp is temporary. Only a user scroll replaces the saved row.
    if *scroll == reading.rendered {
        *scroll = reading.desired;
    } else {
        reading.column = 0;
    }
    reading.desired = *scroll;
    let Some(previous_width) = reading.width.replace(width) else {
        return;
    };
    let previous_images = previous_images.filter(|p| p.same_document(&body.images, previous_width));
    if previous_width == width && previous_images.is_none_or(|p| p.same_layout(&body.images)) {
        return;
    }
    if *scroll == 0 && reading.column == 0 && selection.is_none() {
        return;
    }
    let mut previous = old(previous_width);
    if let Some(layout) = previous_images {
        previous.insert_images(layout.clone(), previous_width);
    }
    let remap = |pos: SelectableTextPosition| {
        if let Some(mapped) = body.remap_position(&previous, pos) {
            return mapped;
        }
        // Markdown preview rows can share a source passage, including generated whitespace.
        // Match spans only inside the row's own document so document-local source maps from
        // separate fields cannot remap into another document.
        let document = markdown_document_index(&previous, pos.row);
        let (previous_scope, new_scope) = match document {
            Some(index) => {
                let Some((previous_base, previous_doc)) = previous.documents.get(index) else {
                    return pos;
                };
                let Some((new_base, new_doc)) = body.documents.get(index) else {
                    return pos;
                };
                let previous_source = previous_doc.source_lines.join("\n");
                let new_source = new_doc.source_lines.join("\n");
                if previous_source != new_source && !new_source.starts_with(&previous_source) {
                    return pos;
                }
                (
                    *previous_base
                        ..(*previous_base + previous_doc.layout.len()).min(previous.rows.len()),
                    *new_base..(*new_base + new_doc.layout.len()).min(body.rows.len()),
                )
            }
            None => (0..previous.rows.len(), 0..body.rows.len()),
        };
        let in_scope = |bodies: &SelectableDialogBody, row: usize| {
            document.is_some() || markdown_document_index(bodies, row).is_none()
        };
        let span = (previous_scope.start.max(pos.row)..previous_scope.end)
            .filter(|&index| in_scope(&previous, index))
            .find_map(|index| match previous.rows[index].source {
                SelectableTextRowSource::Markdown(span) => span,
                _ => None,
            });
        if let Some(span) = span {
            let overlaps = |row: &crate::tui::selectable_text::SelectableTextRow| {
                matches!(row.source, SelectableTextRowSource::Markdown(Some(s))
                    if s.end >= span.start && s.start <= span.end)
            };
            // Count displayed content within the passage, ignoring indentation
            // and spaces dropped at wrap boundaries.
            let mut remaining = 0;
            let mut after_word = false;
            let previous_end = previous_scope.end.min(pos.row.saturating_add(1));
            for index in previous_scope.start..previous_end {
                if !in_scope(&previous, index) {
                    continue;
                }
                let row = &previous.rows[index];
                if overlaps(row) {
                    let mut column = 0;
                    for ch in row.text.chars() {
                        if index == pos.row && column >= pos.column {
                            break;
                        }
                        after_word = index == pos.row && !ch.is_whitespace();
                        remaining += usize::from(!ch.is_whitespace());
                        column += ch.width().unwrap_or(0);
                    }
                }
            }
            let mut last = None;
            for index in new_scope {
                if !in_scope(body, index) {
                    continue;
                }
                let row = &body.rows[index];
                if !overlaps(row) {
                    continue;
                }
                let mut column = 0;
                for ch in row.text.chars() {
                    if !ch.is_whitespace() {
                        if remaining == 0 {
                            return SelectableTextPosition { row: index, column };
                        }
                        remaining -= 1;
                    }
                    column += ch.width().unwrap_or(0);
                    if remaining == 0 && after_word {
                        return SelectableTextPosition { row: index, column };
                    }
                }
                last = Some(SelectableTextPosition { row: index, column });
            }
            if let Some(end) = last {
                return end;
            }
        }
        pos
    };
    let position = remap(SelectableTextPosition {
        row: *scroll,
        column: reading.column,
    });
    *scroll = position.row;
    reading.desired = position.row;
    reading.column = position.column;
    if let Some(sel) = selection {
        if previous.select_all_positions() == Some((sel.anchor, sel.focus))
            && let Some((a, b)) = body.select_all_positions()
        {
            sel.anchor = a;
            sel.focus = b;
        } else {
            sel.anchor = remap(sel.anchor);
            sel.focus = remap(sel.focus);
        }
    }
}

fn render_selectable_body(
    frame: &mut Frame<'_>,
    area: Rect,
    body: &SelectableDialogBody,
    scroll: usize,
    selection: Option<&DialogBodySelectionState>,
    palette: ThemePalette,
) {
    render_selectable_text_body(
        frame,
        area,
        body,
        scroll,
        selection.map(|state| state.range()),
        palette,
    );
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct DialogWrapChar {
    byte_start: usize,
    ch: char,
    width: usize,
}

#[derive(Debug, Clone, Copy)]
struct DialogWrapBreak {
    row_end: usize,
    next_start: usize,
}

fn dialog_wrap_plain_lines(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let chars = dialog_wrap_chars(line);
        dialog_wrap_line(line, &chars, width, |_, row| lines.push(row));
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn dialog_wrap_chars(line: &str) -> Vec<DialogWrapChar> {
    line.char_indices()
        .map(|(byte_start, ch)| DialogWrapChar {
            byte_start,
            ch,
            width: UnicodeWidthChar::width(ch).unwrap_or(0),
        })
        .collect()
}

pub(in crate::tui) fn question_wrap_graphemes(line: &str) -> Vec<DialogWrapChar> {
    // Match Paragraph's cell widths and keep each grapheme intact at row breaks.
    line.grapheme_indices(true)
        .map(|(byte_start, symbol)| {
            let ch = symbol.chars().next().expect("nonempty grapheme");
            DialogWrapChar {
                byte_start,
                ch,
                width: if ch.is_control() {
                    0
                } else {
                    usize::from(symbol.cell_width())
                },
            }
        })
        .collect()
}

pub(in crate::tui) fn dialog_wrap_line(
    line: &str,
    chars: &[DialogWrapChar],
    width: usize,
    mut push: impl FnMut(usize, String),
) {
    let width = width.max(1);
    if chars.is_empty() {
        push(0, String::new());
        return;
    }

    let continuation_indent = dialog_continuation_indent_width(chars, width);
    let mut start = 0_usize;
    let mut continuation = false;
    while start < chars.len() {
        let prefix_width = if continuation {
            continuation_indent.min(width.saturating_sub(1))
        } else {
            0
        };
        let available_width = width.saturating_sub(prefix_width).max(1);
        let line_break = dialog_wrap_next_break(chars, start, available_width);
        if line_break.row_end <= start && line_break.next_start <= start {
            break;
        }
        let end = chars
            .get(line_break.row_end)
            .map_or(line.len(), |item| item.byte_start);
        let mut text = " ".repeat(prefix_width);
        text.push_str(&line[chars[start].byte_start..end]);
        push(start, text);
        start = line_break
            .next_start
            .max(line_break.row_end)
            .min(chars.len());
        continuation = true;
    }
}

fn dialog_wrap_next_break(
    chars: &[DialogWrapChar],
    start: usize,
    available_width: usize,
) -> DialogWrapBreak {
    let available_width = available_width.max(1);
    let mut used = 0_usize;
    let mut fit_end = start;
    let mut last_whitespace = None;
    let mut last_separator = None;
    let mut seen_non_whitespace = false;

    for index in start..chars.len() {
        let ch = chars[index].ch;
        let char_width = chars[index].width;
        if char_width > 0 && used > 0 && used.saturating_add(char_width) > available_width {
            break;
        }
        if char_width > 0 && used == 0 && char_width > available_width {
            fit_end = index.saturating_add(1);
            break;
        }
        used = used.saturating_add(char_width);
        fit_end = index.saturating_add(1);
        if ch.is_whitespace() {
            if seen_non_whitespace {
                last_whitespace = Some(DialogWrapBreak {
                    row_end: index,
                    next_start: skip_dialog_whitespace(chars, index.saturating_add(1)),
                });
            }
        } else {
            seen_non_whitespace = true;
            if is_dialog_separator(ch) {
                last_separator = Some(DialogWrapBreak {
                    row_end: index.saturating_add(1),
                    next_start: index.saturating_add(1),
                });
            }
        }
    }

    if fit_end >= chars.len() {
        return DialogWrapBreak {
            row_end: chars.len(),
            next_start: chars.len(),
        };
    }
    last_whitespace
        .or(last_separator)
        .filter(|line_break| line_break.row_end > start || line_break.next_start > start)
        .unwrap_or(DialogWrapBreak {
            row_end: fit_end.max(start.saturating_add(1)).min(chars.len()),
            next_start: fit_end.max(start.saturating_add(1)).min(chars.len()),
        })
}

fn skip_dialog_whitespace(chars: &[DialogWrapChar], mut index: usize) -> usize {
    while index < chars.len() && chars[index].ch.is_whitespace() {
        index = index.saturating_add(1);
    }
    index
}

fn is_dialog_separator(ch: char) -> bool {
    matches!(ch, '/' | '\\' | '-' | '_' | '.')
}

fn dialog_continuation_indent_width(chars: &[DialogWrapChar], width: usize) -> usize {
    let max_indent = width.saturating_sub(1);
    if max_indent == 0 {
        return 0;
    }
    let leading = chars
        .iter()
        .take_while(|item| item.ch.is_whitespace())
        .map(|item| item.width)
        .sum::<usize>();
    let index = chars
        .iter()
        .take_while(|item| item.ch.is_whitespace())
        .count();
    let mut indent = leading;

    if let Some(marker_width) = bullet_marker_width(chars, index) {
        indent = indent.saturating_add(marker_width);
    } else if let Some(marker_width) = numbered_marker_width(chars, index) {
        indent = indent.saturating_add(marker_width);
    }

    indent.min(max_indent)
}

fn bullet_marker_width(chars: &[DialogWrapChar], index: usize) -> Option<usize> {
    let marker = chars.get(index)?.ch;
    if !matches!(marker, '-' | '*' | '+') {
        return None;
    }
    let mut end = index.saturating_add(1);
    if !chars.get(end).is_some_and(|item| item.ch.is_whitespace()) {
        return None;
    }
    end = skip_dialog_whitespace(chars, end);
    Some(chars[index..end].iter().map(|item| item.width).sum())
}

fn numbered_marker_width(chars: &[DialogWrapChar], index: usize) -> Option<usize> {
    let mut end = index;
    while chars.get(end).is_some_and(|item| item.ch.is_ascii_digit()) {
        end = end.saturating_add(1);
    }
    if end == index
        || !chars
            .get(end)
            .is_some_and(|item| matches!(item.ch, '.' | ')'))
    {
        return None;
    }
    end = end.saturating_add(1);
    if !chars.get(end).is_some_and(|item| item.ch.is_whitespace()) {
        return None;
    }
    end = skip_dialog_whitespace(chars, end);
    Some(chars[index..end].iter().map(|item| item.width).sum())
}

fn byte_index_for_char_column(text: &str, column: usize) -> usize {
    text.char_indices()
        .nth(column)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

pub(in crate::tui) fn primary_dialog_button_style(palette: ThemePalette) -> Style {
    Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD)
}

pub(in crate::tui) fn dialog_button_style(
    focused: bool,
    semantic_style: Style,
    palette: ThemePalette,
) -> Style {
    if focused {
        palette.selection_style()
    } else {
        semantic_style
    }
}

fn render_dialog_subtask_indicator(
    frame: &mut Frame<'_>,
    popup: Rect,
    anchor: Option<&DialogAnchor>,
    palette: ThemePalette,
) {
    let Some(indicator) = anchor.and_then(|anchor| anchor.subtask_indicator) else {
        return;
    };
    if popup.width < 4 || popup.height < 2 {
        return;
    }
    let inner_x = popup.x.saturating_add(1);
    let inner_right = popup.x.saturating_add(popup.width).saturating_sub(1);
    let y = popup.y.saturating_add(popup.height).saturating_sub(1);
    if inner_right <= inner_x {
        return;
    }
    let labels = [
        format!(" Subtask {}/{} ", indicator.index, indicator.total),
        format!(" {}/{} ", indicator.index, indicator.total),
    ];
    for label in labels {
        let Ok(width) = u16::try_from(UnicodeWidthStr::width(label.as_str())) else {
            continue;
        };
        if width == 0 || width > inner_right.saturating_sub(inner_x) {
            continue;
        }
        let x = inner_right.saturating_sub(width);
        let free = (x..inner_right).all(|column| {
            let symbol = frame.buffer_mut()[(column, y)].symbol().to_owned();
            symbol == "─" || symbol == "-"
        });
        if free {
            frame
                .buffer_mut()
                .set_string(x, y, &label, palette.muted_style());
            return;
        }
    }
}

pub(in crate::tui) fn render_confirmation(
    frame: &mut Frame<'_>,
    area: Rect,
    message: &str,
    options: ConfirmationRenderOptions<'_>,
) -> Vec<ConfirmationButtonHit> {
    let ConfirmationRenderOptions {
        confirm_label,
        focused_button,
        palette,
        icon_mode,
        anchor,
        message_scroll,
        positions,
    } = options;
    let (popup, (lines, starts)) =
        confirmation_layout(area, message, anchor.as_ref(), confirm_label);
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
    clear_surface(frame, popup, palette);
    let inner = inner_panel_rect(popup);
    let (confirm, gap, cancel) = if inner.width >= confirm_label.button_row_width() {
        (confirm_label.wide(), CONFIRM_BUTTON_GAP, CANCEL_LABEL)
    } else {
        (confirm_label.compact(), " ", "Cancel")
    };
    let button_width = (confirm.len() + gap.len() + cancel.len()) as u16;
    let show_buttons = inner.height >= 2 && inner.width >= button_width;
    let body = Rect {
        height: inner.height - u16::from(show_buttons),
        ..inner
    };

    let max_scroll = lines.len().saturating_sub(usize::from(body.height));
    let mut block = panel_block("Confirm", palette);
    let scroll = if let Some(scroll) = message_scroll {
        if let Some(previous) = positions {
            previous.refit_confirmation(starts, scroll, max_scroll);
        }
        *scroll = (*scroll).min(max_scroll);
        if max_scroll > 0 {
            block = block.title_bottom(" ↑↓ scroll ");
        }
        *scroll
    } else {
        0
    };
    frame.render_widget(block, popup);
    render_dialog_subtask_indicator(frame, popup, anchor.as_ref(), palette);
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(scroll)
                .take(body.height as usize)
                .collect::<Vec<_>>(),
        )
        .alignment(Alignment::Center),
        body,
    );
    if !show_buttons {
        return Vec::new();
    }
    let mut x = centered_paragraph_x(inner.x, inner.width, button_width);
    let mut hits = Vec::new();
    for (button, label, style) in [
        (
            ConfirmationButton::Confirm,
            confirm,
            primary_dialog_button_style(palette),
        ),
        (ConfirmationButton::Cancel, cancel, palette.muted_style()),
    ] {
        let area = Rect::new(x, body.bottom(), label.len() as u16, 1);
        let style = dialog_button_style(focused_button == button, style, palette);
        frame.render_widget(Span::styled(label, style), area);
        hits.push(ConfirmationButtonHit { button, area });
        x = area.right().saturating_add(gap.len() as u16);
    }
    hits
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum ConfirmationConfirmLabel {
    #[default]
    Confirm,
    Replace,
    StartAnyway,
}

impl ConfirmationConfirmLabel {
    fn wide(self) -> &'static str {
        match self {
            Self::Confirm => CONFIRM_LABEL,
            Self::Replace => "[ Replace ]",
            Self::StartAnyway => "[ Start anyway ]",
        }
    }

    fn compact(self) -> &'static str {
        match self {
            Self::Confirm => "Confirm",
            Self::Replace => "Replace",
            Self::StartAnyway => "Start anyway",
        }
    }

    fn button_row_width(self) -> u16 {
        (self.wide().len() + CONFIRM_BUTTON_GAP.len() + CANCEL_LABEL.len()) as u16
    }
}

pub(in crate::tui) struct ConfirmationRenderOptions<'a> {
    pub(in crate::tui) confirm_label: ConfirmationConfirmLabel,
    pub(in crate::tui) positions: Option<&'a mut ReadingRows>,
    pub(in crate::tui) message_scroll: Option<&'a mut usize>,
    pub(in crate::tui) focused_button: ConfirmationButton,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) anchor: Option<DialogAnchor>,
}

pub(in crate::tui) struct StepFailureDialogRenderOptions<'a> {
    pub(in crate::tui) focused_button: StepFailureDialogButton,
    pub(in crate::tui) reading: &'a mut DialogReading,
    pub(in crate::tui) selection: Option<&'a mut DialogBodySelectionState>,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) anchor: Option<DialogAnchor>,
}

fn render_task_step_dialog_button_row(
    frame: &mut Frame<'_>,
    inner: Rect,
    button_y: u16,
    kind: TaskStepDialogKind,
    open_focused: bool,
    secondary_focused: bool,
    palette: ThemePalette,
) -> TaskStepDialogButtonRowAreas {
    let button_x = centered_paragraph_x(inner.x, inner.width, kind.button_row_width());
    let open_label = kind.open_label();
    let secondary_label = kind.secondary_label();
    let gap = kind.button_gap();
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                open_label,
                dialog_button_style(open_focused, primary_dialog_button_style(palette), palette),
            ),
            Span::raw(gap),
            Span::styled(
                secondary_label,
                dialog_button_style(secondary_focused, palette.muted_style(), palette),
            ),
        ]))
        .alignment(Alignment::Center),
        Rect {
            x: inner.x,
            y: button_y,
            width: inner.width,
            height: 1,
        },
    );

    TaskStepDialogButtonRowAreas {
        open_run: Rect {
            x: button_x,
            y: button_y,
            width: open_label.len() as u16,
            height: 1,
        },
        secondary: Rect {
            x: button_x
                .saturating_add(open_label.len() as u16)
                .saturating_add(gap.len() as u16),
            y: button_y,
            width: secondary_label.len() as u16,
            height: 1,
        },
    }
}

pub(in crate::tui) fn render_step_failure_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    dialog: &mut StepFailureDialog,
    options: StepFailureDialogRenderOptions<'_>,
) -> StepFailureDialogHits {
    let StepFailureDialogRenderOptions {
        focused_button,
        reading,
        selection,
        palette,
        icon_mode,
        anchor,
    } = options;
    let (popup, body) = fit_dialog(
        area,
        step_failure_width(area, dialog),
        STEP_FAILURE_DIALOG_MIN_WIDTH,
        anchor.as_ref(),
        DialogSizing::Workflow,
        |w| {
            let model = SelectableDialogBody::from_exact_text(
                Text::from(dialog.reason.clone()),
                w.saturating_sub(6).max(1) as usize,
            );
            Reading {
                rows: model.row_count(),
                chrome: 7,
                baseline: 8.min(area.height.saturating_sub(2)),
                title: 11,
                model,
                progress: body_progress,
            }
        },
    );
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
    clear_surface(frame, popup, palette);
    frame.render_widget(panel_block("Step failed", palette), popup);
    render_dialog_subtask_indicator(frame, popup, anchor.as_ref(), palette);

    let inner = inset_rect(inner_panel_rect(popup), 2, 1);
    if inner.width == 0 || inner.height < 3 {
        return StepFailureDialogHits::default();
    }

    let button_y = inner.y.saturating_add(inner.height).saturating_sub(1);
    let body_label_y = inner.y;
    if body_label_y < button_y {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Reason",
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ))),
            Rect {
                x: inner.x,
                y: body_label_y,
                width: inner.width,
                height: 1,
            },
        );
    }

    let body_y = body_label_y.saturating_add(1);
    let available_body_height = inner.y.saturating_add(inner.height).saturating_sub(body_y);
    let body_height = button_y
        .saturating_sub(body_y)
        .saturating_sub(u16::from(button_y.saturating_sub(body_y) > 1))
        .max(1)
        .min(available_body_height);
    let content_area = Rect {
        x: inner.x,
        y: body_y,
        width: inner.width,
        height: body_height,
    };
    let mut selection = selection;
    reflow_reading(
        reading,
        content_area.width,
        &body,
        None,
        |w| SelectableDialogBody::from_exact_text(Text::from(dialog.reason.clone()), w as usize),
        &mut dialog.body_scroll,
        selection.as_deref_mut(),
    );
    let max_scroll = body.max_scroll(content_area.height);
    dialog.body_scroll = dialog.body_scroll.min(max_scroll);
    render_selectable_body(
        frame,
        content_area,
        &body,
        dialog.body_scroll,
        selection.as_deref(),
        palette,
    );

    let button_areas = render_task_step_dialog_button_row(
        frame,
        inner,
        button_y,
        TaskStepDialogKind::StepFailure,
        focused_button == StepFailureDialogButton::OpenRun,
        focused_button == StepFailureDialogButton::Dismiss,
        palette,
    );

    StepFailureDialogHits {
        buttons: vec![
            StepFailureDialogButtonHit {
                button: StepFailureDialogButton::OpenRun,
                area: button_areas.open_run,
            },
            StepFailureDialogButtonHit {
                button: StepFailureDialogButton::Dismiss,
                area: button_areas.secondary,
            },
        ],
        body: Some(DialogBodyHit {
            dialog_area: popup,
            content_area,
            text_area: content_area,
            viewport_height: content_area.height,
            scroll: dialog.body_scroll,
            row_count: body.row_count(),
            max_scroll,
        }),
    }
}

pub(in crate::tui) struct CompletionResultDialogRenderOptions<'a> {
    pub(in crate::tui) images: Option<&'a mut model_images::Images>,
    pub(in crate::tui) plan_visual: Option<plan::PlanVisualRenderCtx<'a>>,
    pub(in crate::tui) focused_button: CompletionResultDialogButton,
    pub(in crate::tui) reading: &'a mut DialogReading,
    pub(in crate::tui) selection: Option<&'a mut DialogBodySelectionState>,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) anchor: Option<DialogAnchor>,
}

pub(in crate::tui) fn render_completion_result_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    dialog: &mut CompletionResultDialog,
    options: CompletionResultDialogRenderOptions<'_>,
) -> CompletionResultDialogHits {
    let CompletionResultDialogRenderOptions {
        mut images,
        plan_visual,
        focused_button,
        reading,
        selection,
        palette,
        icon_mode,
        anchor,
    } = options;
    let width = area
        .width
        .saturating_sub(4)
        .clamp(
            COMPLETION_RESULT_DIALOG_MIN_WIDTH,
            COMPLETION_RESULT_DIALOG_MAX_WIDTH,
        )
        .max(portrait_min_width(area))
        .min(area.width);
    let preview = dialog.origin.is_some();
    if matches!(dialog.result, CompletionResult::Plan(_)) {
        *reading = dialog.plan_reading.current;
        dialog.plan_reading.button = None;
        dialog.plan_reading.compare_button = None;
    }
    let (labels, gap): (&[&str], u16) = match width.saturating_sub(2) {
        _ if dialog.fix_approval.is_some() => (&["[ Close ]", "[ Approve ]"], 1),
        57.. if dialog.queue_fix_origin().is_some() => (
            &[
                "[ Try Again ]",
                "[ Ask follow-up ]",
                "[ Open Queue ]",
                "[ Close ]",
            ],
            1,
        ),
        _ if dialog.queue_fix_origin().is_some() => (&["Retry", "Ask", "Queue", "Close"], 1),
        27.. if dialog.fix_origin.is_some() => (&["[ Ask follow-up ]", "[ Close ]"], 1),
        _ if dialog.fix_origin.is_some() => (&["Ask", "Close"], 1),
        _ if dialog.step_id == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION => {
            (&[COMPLETION_RESULT_CLOSE_LABEL], 0)
        }
        51.. if preview && dialog.supports_visual_summary() => (
            &[
                STEP_PREVIEW_OPEN_LABEL,
                STEP_PREVIEW_VISUAL_SUMMARY_LABEL,
                COMPLETION_RESULT_CLOSE_LABEL,
            ],
            COMPLETION_RESULT_BUTTON_GAP.len() as u16,
        ),
        _ if preview && dialog.supports_visual_summary() => (&["Artifacts", "Visual", "Close"], 1),
        47.. if preview && dialog.supports_preview_ui() => (
            &[
                STEP_PREVIEW_OPEN_LABEL,
                STEP_PREVIEW_UI_LABEL,
                COMPLETION_RESULT_CLOSE_LABEL,
            ],
            COMPLETION_RESULT_BUTTON_GAP.len() as u16,
        ),
        _ if preview && dialog.supports_preview_ui() => (&["Artifacts", "Preview", "Close"], 1),
        _ if preview => (
            &[STEP_PREVIEW_OPEN_LABEL, COMPLETION_RESULT_CLOSE_LABEL],
            COMPLETION_RESULT_BUTTON_GAP.len() as u16,
        ),
        37.. => (
            &[
                ASK_RESULT_OPEN_LABEL,
                "[ Continue ]",
                COMPLETION_RESULT_CLOSE_LABEL,
            ],
            2,
        ),
        23.. => (&["Open run", "Continue", "Close"], 1),
        15.. => (&["Open", "Cont", "Close"], 1),
        w => (&["O", ">", "X"], u16::from(w >= 5)),
    };
    let row_width =
        labels.iter().map(|s| s.len() as u16).sum::<u16>() + gap * (labels.len() - 1) as u16;
    let padding = if width < row_width + 6 { 0 } else { 2 };
    let width = if let Some(history) = &dialog.history {
        let max_width = width.max(dialog_limit(area.width));
        crate::tui::tasks::history_dialog_width(
            history,
            icon_mode,
            width,
            max_width,
            |dialog_width| dialog_width.saturating_sub(2 + 2 * padding).max(1),
        )
    } else {
        width
    };
    let sizing = match &dialog.result {
        CompletionResult::Tests(result) => DialogSizing::tests(
            &result.text(palette),
            completion_result_title_line(dialog, palette, icon_mode, usize::MAX).width(),
            row_width,
            2 + 2 * padding,
        ),
        _ => DialogSizing::Workflow,
    };
    let compact = matches!(sizing, DialogSizing::Tests { .. });
    let visual_ready_ctx = if matches!(dialog.result, CompletionResult::Plan(_))
        && dialog.plan_reading.visual_expanded
    {
        plan_visual
            .as_ref()
            .filter(|ctx| matches!(ctx.state, plan_visual::PlanVisualState::Ready(_)))
    } else {
        None
    };
    if let Some(ctx) = visual_ready_ctx {
        let popup = fit_ready_visual_summary_popup(
            area,
            width,
            COMPLETION_RESULT_DIALOG_MIN_WIDTH,
            anchor.as_ref(),
            ctx,
            (palette, icon_mode),
            images.as_deref(),
        );
        render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
        clear_surface(frame, popup, palette);
        let mut selection = selection;
        if let CompletionResult::Plan(plan) = &dialog.result {
            let _ = plan.split(
                frame,
                (popup, 0),
                &dialog.title,
                &mut dialog.plan_reading,
                &mut selection,
                (palette, icon_mode),
                Some(ctx),
                images.as_deref_mut(),
            );
        }
        return CompletionResultDialogHits::default();
    }
    let (popup, (body, stacked)) = fit_dialog(
        area,
        width,
        COMPLETION_RESULT_DIALOG_MIN_WIDTH,
        anchor.as_ref(),
        sizing,
        |w| {
            let body_width = w.saturating_sub(2 + 2 * padding).max(1);
            let stacked = preview && body_width < row_width;
            let extra_button_rows = if stacked {
                labels.len().saturating_sub(1) as u16
            } else {
                0
            };
            let body = completion_body(dialog, body_width, palette, icon_mode);
            let extra = images.as_ref().map_or(0, |images| {
                images.result_space(
                    Rect::new(0, 0, body_width, area.height),
                    dialog.task_id,
                    &dialog.step_id,
                    dialog.execution,
                    &body,
                )
            });
            let layout = Reading {
                rows: body.row_count() + extra,
                chrome: 6 + extra_button_rows,
                baseline: completion_result_popup_rect(
                    area,
                    w,
                    body.row_count() + usize::from(extra_button_rows),
                    compact,
                )
                .height,
                title: completion_result_title_line(dialog, palette, icon_mode, usize::MAX).width(),
                model: (body, stacked),
                progress: |(body, _), n| body_progress(body, n),
            };
            match &dialog.result {
                CompletionResult::Plan(plan) => plan.fit_rating(
                    &dialog.plan_reading,
                    w,
                    area,
                    (palette, icon_mode),
                    plan_visual.as_ref(),
                    layout,
                ),
                _ => layout,
            }
        },
    );
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
    clear_surface(frame, popup, palette);
    let mut selection = selection;
    let extra_button_rows = if stacked {
        labels.len().saturating_sub(1) as u16
    } else {
        0
    };
    let popup = if let CompletionResult::Plan(plan) = &dialog.result {
        let Some(lower) = plan.split(
            frame,
            (popup, 7 + extra_button_rows),
            &dialog.title,
            &mut dialog.plan_reading,
            &mut selection,
            (palette, icon_mode),
            plan_visual.as_ref(),
            images.as_deref_mut(),
        ) else {
            return CompletionResultDialogHits::default();
        };
        lower
    } else {
        popup
    };

    let inner = inset_rect(
        inner_panel_rect(popup),
        padding,
        u16::from(popup.height >= 7),
    );
    let hide_buttons = inner.height < 3 && matches!(dialog.result, CompletionResult::Plan(_));
    if inner.width == 0 || (inner.height < 3 && !hide_buttons) {
        return CompletionResultDialogHits::default();
    }

    let button_y = if hide_buttons {
        inner.bottom()
    } else {
        inner
            .bottom()
            .saturating_sub(1 + extra_button_rows)
            .max(inner.y)
    };
    let body_height = if hide_buttons {
        inner.height
    } else {
        button_y
            .saturating_sub(inner.y)
            .saturating_sub(u16::from(button_y.saturating_sub(inner.y) > 1))
            .max(1)
    };
    let content_area = Rect::new(inner.x, inner.y, inner.width, body_height);
    let mut body = body;
    if let Some(images) = images.as_deref_mut()
        && !matches!(
            dialog.result,
            CompletionResult::Tests(_) | CompletionResult::Unavailable(_)
        )
    {
        images.result(
            &mut body,
            content_area,
            dialog.task_id,
            &dialog.step_id,
            dialog.execution,
            false,
        );
    }
    let rendered_row_count = body.row_count();
    let mut scroll = dialog.body_scroll;
    reflow_reading(
        reading,
        content_area.width,
        &body,
        images.as_ref().and_then(|images| images.dialog.as_ref()),
        |w| completion_body(dialog, w, palette, icon_mode),
        &mut scroll,
        selection.as_deref_mut(),
    );
    dialog.body_scroll = scroll;
    let max_scroll = body.max_scroll(content_area.height);
    dialog.body_scroll = dialog.body_scroll.min(max_scroll);
    let title = completion_result_dialog_title_line(
        dialog,
        content_area.height,
        rendered_row_count,
        max_scroll,
        popup.width.saturating_sub(2) as usize,
        palette,
        icon_mode,
    );
    let border = Block::default()
        .borders(Borders::ALL)
        .border_style(palette.border_style());
    let border = if let CompletionResult::Plan(plan) = &dialog.result {
        reading.rendered = dialog.body_scroll;
        dialog.plan_reading.current = *reading;
        plan.title(
            border,
            title,
            popup,
            &mut dialog.plan_reading,
            palette,
            icon_mode,
            false,
        )
    } else {
        border.title(title)
    };
    frame.render_widget(border, popup);
    render_dialog_subtask_indicator(frame, popup, anchor.as_ref(), palette);
    render_selectable_body(
        frame,
        content_area,
        &body,
        dialog.body_scroll,
        selection.as_deref(),
        palette,
    );

    if let Some(images) = images {
        images.paint(frame, content_area, dialog.body_scroll, &body.images, true);
    }
    let mut x = centered_paragraph_x(inner.x, inner.width, row_width);
    let mut buttons = Vec::new();
    let labels = if hide_buttons { &[][..] } else { labels };
    for (index, (&button, &label)) in dialog.buttons().iter().zip(labels).enumerate() {
        let mut y = button_y;
        if stacked {
            x = centered_paragraph_x(inner.x, inner.width, label.len() as u16);
            y += index as u16;
        }
        let area = Rect::new(
            x,
            y,
            (label.len() as u16).min(inner.right().saturating_sub(x)),
            1,
        );
        if area.width > 0 {
            let style = if button == CompletionResultDialogButton::OpenRun {
                primary_dialog_button_style(palette)
            } else if matches!(
                button,
                CompletionResultDialogButton::PreviewUi
                    | CompletionResultDialogButton::VisualSummary
            ) {
                Style::default().fg(palette.accent)
            } else {
                palette.muted_style()
            };
            frame.render_widget(
                Paragraph::new(label).style(dialog_button_style(
                    button == focused_button,
                    style,
                    palette,
                )),
                area,
            );
            buttons.push(CompletionResultDialogButtonHit { button, area });
        }
        x = x.saturating_add(area.width + gap);
    }
    CompletionResultDialogHits {
        buttons,
        body: Some(DialogBodyHit {
            dialog_area: popup,
            content_area,
            text_area: content_area,
            viewport_height: content_area.height,
            scroll: dialog.body_scroll,
            row_count: rendered_row_count,
            max_scroll,
        }),
    }
}

// Only the selected card has wrapped detail rows. Exclude wrap indentation
// and separators so the same word stays near the top after resizing.
#[derive(Default)]
pub(in crate::tui) struct CardReading {
    key: Option<(Uuid, usize)>,
    start: usize,
    offsets: Vec<usize>,
}

impl CardReading {
    fn refit(&mut self, key: (Uuid, usize), start: usize, lines: &[String], scroll: &mut usize) {
        let offset = scroll.checked_sub(self.start).and_then(|i| {
            let offset = *self.offsets.get(i)?;
            // Blank graphics rows share the following text's offset. Preserve
            // the distance from that text when the card wraps again.
            let last = self.offsets.partition_point(|&n| n <= offset) - 1;
            Some((offset, last - i))
        });
        self.offsets.clear();
        let mut count = 0;
        for line in lines {
            self.offsets.push(count);
            count += line.chars().filter(|c| !c.is_whitespace()).count();
        }
        if self.key == Some(key)
            && let Some((offset, distance)) = offset
            && !lines.is_empty()
        {
            let last = self
                .offsets
                .partition_point(|&n| n <= offset)
                .saturating_sub(1);
            let first = self.offsets.partition_point(|&n| n < self.offsets[last]);
            *scroll = start + last.saturating_sub(distance).max(first);
        }
        self.key = Some(key);
        self.start = start;
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tui) fn render_audit_findings_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    dialog: &mut AuditFindingsDialog,
    reading: &mut CardReading,
    images: &mut model_images::Images,
    anchor: Option<&DialogAnchor>,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> AuditFindingsDialogHits {
    let visible_card_count = audit_visible_card_count(dialog);
    dialog.selected = dialog.selected.min(visible_card_count.saturating_sub(1));
    let width = area.width.saturating_sub(4).clamp(
        AUDIT_FINDINGS_DIALOG_MIN_WIDTH,
        AUDIT_FINDINGS_DIALOG_MAX_WIDTH,
    );
    let (popup, (mut blocks, empty_lines)) = fit_dialog(
        area,
        width,
        AUDIT_FINDINGS_DIALOG_MIN_WIDTH,
        anchor,
        DialogSizing::Workflow,
        |w| {
            let model = audit_finding_render_blocks(dialog, w.saturating_sub(6).max(1));
            let empty_lines = if model.is_empty() {
                audit_empty_lines(dialog, w.saturating_sub(6))
            } else {
                Vec::new()
            };
            let rows = audit_finding_blocks_rendered_row_count(&model).max(empty_lines.len());
            Reading {
                rows,
                chrome: 4,
                baseline: audit_findings_popup_rect(area, w, rows).height,
                title: model
                    .iter()
                    .map(|b| {
                        display_width(&b.title)
                            + 4
                            + if b.is_gap {
                                0
                            } else {
                                AUDIT_FINDING_BACKLOG_LABEL.len()
                                    + AUDIT_FINDING_ENQUEUE_LABEL.len()
                                    + AUDIT_FINDING_ACTION_BUTTON_GAP.len()
                            }
                    })
                    .max()
                    .unwrap_or(0),
                model: (model, empty_lines),
                progress: |(blocks, empty), n| {
                    if let Some(block) = blocks.iter().find(|b| b.end() > n) {
                        let count = n.saturating_sub(block.start + 1);
                        let lines = block.detail_lines.iter().take(count).map(String::as_str);
                        (
                            block.index,
                            usize::from(n > block.start) + text_progress(lines),
                        )
                    } else {
                        (0, text_progress(empty.iter().take(n).map(String::as_str)))
                    }
                },
            }
        },
    );
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor);
    clear_surface(frame, popup, palette);

    let inner = inset_rect(inner_panel_rect(popup), 2, 1);
    if inner.width == 0 || inner.height == 0 {
        return AuditFindingsDialogHits::default();
    }

    let content_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: inner.height.max(1),
    };

    let indent = audit_finding_detail_indent_width(content_area.width.into()) as u16;
    let image_area = Rect::new(
        content_area.x + indent,
        content_area.y,
        content_area.width.saturating_sub(indent),
        content_area.height,
    );
    let mut projection = model_images::Projection::default();
    for block in &mut blocks {
        block.start = projection.map(block.start);
        if block.index == dialog.selected && !block.slots.empty() {
            projection = detail_images(
                images,
                &mut block.slots,
                &mut block.detail_lines,
                block.start + 1,
                image_area,
                dialog.summary_task_id,
                AUDIT_CODEBASE_SUMMARY_STEP_ID,
            );
        }
    }
    let rendered_row_count = audit_finding_blocks_rendered_row_count(&blocks);
    let max_scroll = rendered_row_count.saturating_sub(content_area.height as usize);

    if visible_card_count == 0 {
        let lines = empty_lines
            .into_iter()
            .map(|line| Line::from(Span::styled(line, palette.muted_style())))
            .collect::<Vec<_>>();
        let rendered_row_count = lines.len();
        let max_scroll = rendered_row_count.saturating_sub(content_area.height as usize);
        dialog.scroll = dialog.scroll.min(max_scroll);
        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .title(audit_findings_title_line(
                    dialog,
                    content_area.height,
                    rendered_row_count,
                    max_scroll,
                    palette,
                ))
                .border_style(palette.border_style()),
            popup,
        );
        render_dialog_subtask_indicator(frame, popup, anchor, palette);
        frame.render_widget(
            Paragraph::new(
                lines
                    .into_iter()
                    .skip(dialog.scroll)
                    .take(content_area.height as usize)
                    .collect::<Vec<_>>(),
            ),
            content_area,
        );
        return AuditFindingsDialogHits {
            rows: Vec::new(),
            actions: Vec::new(),
            body: Some(DialogBodyHit {
                dialog_area: popup,
                content_area,
                text_area: content_area,
                viewport_height: content_area.height,
                scroll: dialog.scroll,
                row_count: rendered_row_count,
                max_scroll,
            }),
        };
    }

    if let Some(block) = blocks.iter().find(|b| b.index == dialog.selected) {
        reading.refit(
            (dialog.summary_task_id, dialog.selected),
            block.start + 1,
            &block.detail_lines,
            &mut dialog.scroll,
        );
    }
    if let Some((selected_start, selected_end)) =
        audit_finding_selected_rendered_range(&blocks, dialog.selected)
    {
        dialog.scroll = audit_finding_scroll_to_selection(
            dialog.scroll,
            content_area.height as usize,
            selected_start,
            selected_end,
        );
    }
    dialog.scroll = dialog.scroll.min(max_scroll);

    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(audit_findings_title_line(
                dialog,
                content_area.height,
                rendered_row_count,
                max_scroll,
                palette,
            ))
            .border_style(palette.border_style()),
        popup,
    );
    render_dialog_subtask_indicator(frame, popup, anchor, palette);

    let mut row_hits = Vec::new();
    let mut action_hits = Vec::new();
    let viewport_start = dialog.scroll;
    let viewport_end = viewport_start.saturating_add(content_area.height as usize);
    for block in &blocks {
        let block_start = block.start;
        let block_end = block.end();
        let visible_start = block_start.max(viewport_start);
        let visible_end = block_end.min(viewport_end);
        if visible_start >= visible_end {
            continue;
        }

        let hit_y = content_area
            .y
            .saturating_add(visible_start.saturating_sub(viewport_start) as u16);
        row_hits.push(AuditFindingRowHit {
            index: block.index,
            area: Rect {
                x: content_area.x,
                y: hit_y,
                width: content_area.width,
                height: visible_end.saturating_sub(visible_start) as u16,
            },
        });

        let selected = block.index == dialog.selected;
        for rendered_row in visible_start..visible_end {
            let y = content_area
                .y
                .saturating_add(rendered_row.saturating_sub(viewport_start) as u16);
            let row_area = Rect {
                x: content_area.x,
                y,
                width: content_area.width,
                height: 1,
            };
            if rendered_row == block_start {
                if block.is_gap {
                    render_audit_gap_title_row(frame, row_area, block, selected, palette);
                } else if let Some(item) = dialog.findings.get(block.index) {
                    action_hits.extend(render_audit_finding_title_row(
                        frame,
                        row_area,
                        block,
                        item,
                        selected,
                        dialog.selected_action,
                        palette,
                    ));
                }
            } else {
                let detail_index = rendered_row.saturating_sub(block_start).saturating_sub(1);
                let detail = block
                    .detail_lines
                    .get(detail_index)
                    .map(String::as_str)
                    .unwrap_or("");
                render_audit_finding_detail_row(frame, row_area, detail, selected, palette);
            }
        }
    }

    images.paint(frame, image_area, dialog.scroll, &projection, true);

    AuditFindingsDialogHits {
        rows: row_hits,
        actions: action_hits,
        body: Some(DialogBodyHit {
            dialog_area: popup,
            content_area,
            text_area: content_area,
            viewport_height: content_area.height,
            scroll: dialog.scroll,
            row_count: rendered_row_count,
            max_scroll,
        }),
    }
}

#[cfg(test)]
pub(in crate::tui) fn confirmation_popup_rect(area: Rect, message: &str) -> Rect {
    confirmation_layout(area, message, None, ConfirmationConfirmLabel::Confirm).0
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ReadingRows {
    starts: Vec<(usize, usize)>,
    saved: Option<((usize, usize), usize)>,
}

impl ReadingRows {
    pub(super) fn wrap(
        line: &Line<'static>,
        width: u16,
        index: usize,
        starts: &mut Vec<(usize, usize)>,
    ) -> Vec<Line<'static>> {
        let before = starts.len();
        let rows = soft_wrap_with_offsets(line, width, |offset| starts.push((index, offset)));
        // The wrapper returns a row for empty lines without visiting a character.
        if starts.len() == before {
            starts.push((index, 0));
        }
        rows
    }

    fn refit_confirmation(
        &mut self,
        starts: Vec<(usize, usize)>,
        offset: &mut usize,
        max_scroll: usize,
    ) {
        let position = self
            .saved
            .filter(|(_, rendered)| *rendered == *offset)
            .map(|(pos, _)| pos)
            .or_else(|| self.starts.get(*offset).copied());
        if let Some(pos) = position {
            *offset = starts
                .partition_point(|start| *start <= pos)
                .saturating_sub(1);
            self.saved = Some((pos, (*offset).min(max_scroll)));
        }
        self.starts = starts;
    }

    pub(super) fn refit(&mut self, starts: Vec<(usize, usize)>, offset: &mut usize) {
        if let Some(pos) = self.starts.get(*offset) {
            *offset = starts
                .partition_point(|start| start <= pos)
                .saturating_sub(1);
        }
        self.starts = starts;
    }
}

type ConfirmationLines = (Vec<Line<'static>>, Vec<(usize, usize)>);
fn confirmation_layout(
    area: Rect,
    message: &str,
    card: Option<&DialogAnchor>,
    confirm_label: ConfirmationConfirmLabel,
) -> (Rect, ConfirmationLines) {
    let available_width = area.width.saturating_sub(2).max(1);
    let max_width = available_width.min(CONFIRM_DIALOG_MAX_WIDTH);
    let min_width = CONFIRM_DIALOG_MIN_WIDTH.min(max_width);
    let message_width = message
        .lines()
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or(0)
        .min(u16::MAX as usize) as u16;
    let content_width = message_width.max(confirm_label.button_row_width());
    let width = content_width.saturating_add(4).clamp(min_width, max_width);
    fit_reading(area, width, CONFIRM_DIALOG_MIN_WIDTH, card, |w| {
        let mut lines = Vec::new();
        let mut starts = Vec::new();
        for (i, line) in message.lines().enumerate() {
            dialog_wrap_line(
                line,
                &dialog_wrap_chars(line),
                w.saturating_sub(2) as usize,
                |start, row| {
                    starts.push((i, start));
                    lines.push(Line::from(row));
                },
            );
        }
        let rows = lines.len().max(1);
        let baseline = (rows + 4).min(area.height.saturating_sub(2).max(1) as usize) as u16;
        Reading {
            rows,
            chrome: 3,
            baseline,
            title: 7,
            model: (lines, starts),
            progress: |(_, starts), n| starts[n],
        }
    })
}

fn step_failure_width(area: Rect, dialog: &StepFailureDialog) -> u16 {
    let available_width = area.width.saturating_sub(4).max(1);
    let max_width = available_width.min(STEP_FAILURE_DIALOG_MAX_WIDTH);
    let min_width = STEP_FAILURE_DIALOG_MIN_WIDTH.min(max_width);
    let reason_width = dialog
        .reason
        .lines()
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or(0)
        .min(u16::MAX as usize) as u16;
    let desired_content_width = reason_width
        .min(STEP_FAILURE_DIALOG_MAX_WIDTH.saturating_sub(6))
        .max(step_failure_button_row_width());
    desired_content_width
        .saturating_add(6)
        .clamp(min_width, max_width)
}

fn completion_result_popup_rect(
    area: Rect,
    width: u16,
    rendered_row_count: usize,
    compact: bool,
) -> Rect {
    let available_height = area
        .height
        .saturating_sub(4)
        .clamp(8, COMPLETION_RESULT_DIALOG_MAX_HEIGHT);
    let desired_height = u16::try_from(rendered_row_count)
        .unwrap_or(u16::MAX)
        .saturating_add(6);
    let minimum = if compact { 0 } else { 8 };
    centered_rect(width, desired_height.clamp(minimum, available_height), area)
}

fn audit_findings_popup_rect(area: Rect, width: u16, rendered_row_count: usize) -> Rect {
    let available_height = area.height.saturating_sub(4).max(1);
    let desired_height = u16::try_from(rendered_row_count)
        .unwrap_or(u16::MAX)
        .saturating_add(4);
    let min_height = 9_u16.min(available_height);
    let height = desired_height.clamp(min_height, available_height);
    centered_rect(width, height, area)
}

fn commit_message_with_ui_preview_text(
    message: &CommitMessage,
    ui_preview_summary: Option<&GitStepUiPreviewSummary>,
    palette: ThemePalette,
) -> Text<'static> {
    let mut text = completion::commit_message_body_text(message);
    if let Some(summary) = ui_preview_summary {
        let style = if summary.warning.is_some() {
            Style::default().fg(palette.warning)
        } else {
            Style::default().fg(palette.muted)
        };
        text.push_line(Line::default());
        text.push_line(Line::styled(summary.status_line(), style));
    }
    text
}

fn completion_body(
    dialog: &CompletionResultDialog,
    width: u16,
    palette: ThemePalette,
    icons: IconMode,
) -> SelectableDialogBody {
    let mut body = match (&dialog.result, &dialog.ui_preview_summary) {
        (CompletionResult::Plan(plan), _) => {
            plan.approval_body(dialog.plan_reading.show_changes, width, palette, icons)
        }
        (CompletionResult::Git(message), Some(summary)) => SelectableDialogBody::from_exact_text(
            commit_message_with_ui_preview_text(message, Some(summary), palette),
            width as usize,
        ),
        _ => dialog.result.body(width, palette, icons),
    };
    if let Some(history) = &dialog.history {
        crate::tui::tasks::prepend_history(&mut body, history, icons, width);
    }
    body
}

fn completion_result_title_line(
    dialog: &CompletionResultDialog,
    palette: ThemePalette,
    icon_mode: IconMode,
    width: usize,
) -> Line<'static> {
    match dialog.difficulty {
        Some((rating, score)) => {
            let name = rating.compact(score, width, icon_mode == IconMode::Ascii);
            let value = crate::tui::dashboard::difficulty_label_spans(rating, &name, palette);
            let value_width = value.iter().map(Span::width).sum::<usize>();
            if "Difficulty: ".len() + value_width <= width {
                let mut spans = Vec::with_capacity(value.len() + 1);
                spans.push(Span::raw("Difficulty: "));
                spans.extend(value);
                Line::from(spans)
            } else {
                Line::from(value)
            }
        }
        None => match &dialog.result {
            CompletionResult::Review(review, minimum) => {
                review_verdict_title_line(review, *minimum, palette, icon_mode, false)
            }
            _ => Line::from(dialog.title.clone()),
        },
    }
}

fn completion_result_dialog_title_line(
    dialog: &CompletionResultDialog,
    viewport_height: u16,
    rendered_row_count: usize,
    max_scroll: usize,
    available_width: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> Line<'static> {
    let scroll = (max_scroll > 0).then(|| {
        let start = dialog.body_scroll.saturating_add(1);
        let end = dialog
            .body_scroll
            .saturating_add(viewport_height as usize)
            .min(rendered_row_count);
        format!(" {start}-{end}/{rendered_row_count}")
    });
    let review_title =
        dialog.difficulty.is_none() && matches!(&dialog.result, CompletionResult::Review(..));
    let mut title = if dialog.difficulty.is_none()
        && let CompletionResult::Review(review, minimum) = &dialog.result
    {
        let full = review_verdict_title_line(review, *minimum, palette, icon_mode, false);
        if full.width() <= available_width {
            full
        } else {
            review_verdict_title_line(review, *minimum, palette, icon_mode, true)
        }
    } else {
        completion_result_title_line(dialog, palette, icon_mode, available_width)
    };
    if let Some(scroll) = scroll {
        let counter_width = UnicodeWidthStr::width(scroll.as_str());
        if !review_title || title.width().saturating_add(counter_width) <= available_width {
            title
                .spans
                .push(Span::styled(scroll, palette.muted_style()));
        }
    }
    title
}

fn audit_findings_title_line(
    dialog: &AuditFindingsDialog,
    viewport_height: u16,
    rendered_row_count: usize,
    max_scroll: usize,
    palette: ThemePalette,
) -> Line<'static> {
    let mut title = Line::from(format!(
        "Audit Results: {} finding{}, {} gap{} · filter: {} · [f] toggle · [b] Backlog All · [q] Queue All",
        dialog.findings.len(),
        if dialog.findings.len() == 1 { "" } else { "s" },
        dialog.gaps.len(),
        if dialog.gaps.len() == 1 { "" } else { "s" },
        dialog.filter.label()
    ));
    if max_scroll > 0 {
        let start = dialog.scroll.saturating_add(1);
        let end = dialog
            .scroll
            .saturating_add(viewport_height as usize)
            .min(rendered_row_count);
        title.spans.push(Span::styled(
            format!(" {start}-{end}/{rendered_row_count}"),
            palette.muted_style(),
        ));
    }
    title
}

fn completion_markdown_body(
    markdown: &str,
    body_width: u16,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> SelectableDialogBody {
    SelectableDialogBody::from_markdown_preview(
        completion_markdown_preview(markdown, body_width, palette, icon_mode),
        body_width as usize,
    )
}

fn difficulty_body(
    standalone: bool,
    reason: &str,
    forecast: &model_execution::Forecast,
    width: u16,
    palette: ThemePalette,
    icons: IconMode,
) -> SelectableDialogBody {
    forecast_body(standalone, reason, forecast, width, palette, icons, None).0
}

fn forecast_body(
    standalone: bool,
    reason: &str,
    forecast: &model_execution::Forecast,
    width: u16,
    palette: ThemePalette,
    icons: IconMode,
    editor: Option<&plan::Editor>,
) -> (SelectableDialogBody, Vec<plan::CellHit>) {
    let mut ranges = Vec::new();
    let mut source = String::new();
    if standalone {
        source.push_str("## Why this rating?\n\n");
    }
    for line in reason.trim().lines() {
        source.push_str("> ");
        source.push_str(line);
        source.push('\n');
    }
    source.push('\n');
    if !forecast.rows().is_empty() {
        source.push_str(if editor.is_some_and(|e| !e.changes.is_empty()) {
            "## Selected models\n\n"
        } else {
            "## Original forecast\n\n"
        });
        let headers = model_execution::Forecast::HEADERS;
        source.push_str(&format!(
            "| {} |\n|---|---|---|---|---|\n",
            headers.join(" | ")
        ));
        for (i, row) in forecast.rows().iter().enumerate() {
            let cells = row.each_ref().map(|cell| {
                cell.replace(['\r', '\n'], " ")
                    .replace('\\', "\\\\")
                    .replace('|', "\\|")
            });
            source.push_str("| ");
            for (column, value) in cells.iter().enumerate() {
                if column > 0 {
                    source.push_str(" | ");
                }
                let start = source.len();
                source.push_str(value);
                if let Some(editor) = editor
                    && editor.active(i, column)
                {
                    let offset = match column {
                        0 => value.find('[').unwrap_or(0),
                        4 => value.find("[Reset]").unwrap_or(0),
                        _ => 0,
                    };
                    ranges.push((start + offset..source.len(), (i, column)));
                }
            }
            source.push_str(" |\n");
        }
        source.push('\n');
    }
    let preview = forecast_preview(
        source.trim_end(),
        palette,
        MarkdownPreviewOptions {
            max_width: Some(width.max(1).into()),
            ascii: icons == IconMode::Ascii,
            color: true,
        },
    );
    // Map source bytes through Markdown layout so stacked labels, padding and
    // wrapped fragments cannot become part of another cell's click target.
    let mut hits = Vec::new();
    for (y, runs) in preview.layout.iter().enumerate() {
        let mut x = 0;
        for run in runs {
            let w = run.span.width() as u16;
            if let Some(src) = &run.source
                && let Some((_, control)) = ranges
                    .iter()
                    .find(|(r, _)| r.start < src.end && r.end > src.start)
            {
                hits.push((y, x, w, *control));
            }
            x += w;
        }
    }
    let mut body = SelectableDialogBody::from_markdown_preview(preview, width.into());
    body.preserve_markdown_on_select_all();
    (body, hits)
}

fn completion_markdown_preview(
    markdown: &str,
    body_width: u16,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> crate::tui::markdown::MarkdownPreviewText {
    let lines = markdown.split('\n').map(str::to_owned).collect::<Vec<_>>();
    markdown_preview_text_with_source_map(
        &lines,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(body_width.saturating_sub(2).max(1) as usize),
            ascii: icon_mode == IconMode::Ascii,
            ..Default::default()
        },
    )
}

fn detail_lines(fields: Vec<(String, String)>, width: usize) -> (Vec<String>, model_images::Slots) {
    let mut lines = vec![];
    let mut slots = model_images::Slots::default();
    for (prefix, field) in fields {
        if !image_history::has_image(&field) {
            lines.extend(dialog_wrap_plain_lines(&(prefix + &field), width));
            continue;
        }
        // A display prefix must not turn a leading code fence into prose.
        let mut prefix = Line::raw(prefix);
        if prefix.width() >= width {
            lines.extend(dialog_wrap_plain_lines(&prefix.to_string(), width));
            prefix = Line::default();
        }
        let doc = prefixed_assistant_preview(&field, prefix, width as u16, ThemePalette::default());
        let start = lines.len();
        lines.extend(doc.text.lines.iter().map(ToString::to_string));
        slots.collect(&[(start, doc)]);
    }
    (lines, slots)
}

fn detail_images(
    images: &mut model_images::Images,
    slots: &mut model_images::Slots,
    lines: &mut Vec<String>,
    start: usize,
    area: Rect,
    task: Uuid,
    step: &str,
) -> model_images::Projection {
    slots.result = true;
    slots.embedded_only = true;
    slots.map(|r| r + start);
    let projection = images.project(
        slots,
        image_history::display::Scope::Step(task, step.to_owned(), None),
        area,
        start + lines.len(),
    );
    for (at, label, height, _) in projection.additions().rev() {
        let row = at - start;
        lines.splice(
            row..row,
            label
                .into_iter()
                .map(str::to_owned)
                .chain(std::iter::repeat_n(String::new(), height)),
        );
    }
    projection
}

#[derive(Debug, Clone)]
struct AuditFindingRenderBlock {
    index: usize,
    is_gap: bool,
    start: usize,
    title: String,
    slots: model_images::Slots,
    detail_lines: Vec<String>,
}

impl AuditFindingRenderBlock {
    fn end(&self) -> usize {
        self.start
            .saturating_add(1)
            .saturating_add(self.detail_lines.len())
    }
}

fn audit_finding_render_blocks(
    dialog: &AuditFindingsDialog,
    row_width: u16,
) -> Vec<AuditFindingRenderBlock> {
    let row_width = usize::from(row_width).max(1);
    let detail_indent = audit_finding_detail_indent_width(row_width);
    let detail_width = row_width.saturating_sub(detail_indent).max(1);
    let mut start = 0_usize;
    let mut blocks = Vec::new();
    for (index, item) in dialog.findings.iter().enumerate() {
        let block_start = if blocks.is_empty() {
            start
        } else {
            start.saturating_add(1)
        };
        let finding = &item.finding;
        let title = audit_finding_title_text(finding);
        let mut details = Vec::new();
        if index == dialog.selected {
            details.push(("Summary: ".into(), dialog.summary.clone()));
            details.extend([
                (
                    String::new(),
                    format!(
                        "{} / {} / confidence {}",
                        finding.module, finding.category, finding.confidence
                    ),
                ),
                ("Location: ".into(), finding.location.to_string()),
                ("Evidence: ".into(), finding.evidence.clone()),
                ("Impact: ".into(), finding.impact.clone()),
                ("Recommendation: ".into(), finding.recommendation.clone()),
                ("Fix prompt: ".into(), finding.fix_prompt.clone()),
            ]);
        }
        let (detail_lines, slots) = detail_lines(details, detail_width);
        let block = AuditFindingRenderBlock {
            slots,
            index,
            is_gap: false,
            start: block_start,
            title,
            detail_lines,
        };
        start = block.end();
        blocks.push(block);
    }
    if dialog.filter == AuditCardFilter::All {
        for (gap_index, gap) in dialog.gaps.iter().enumerate() {
            let index = dialog.findings.len().saturating_add(gap_index);
            let block_start = if blocks.is_empty() {
                start
            } else {
                start.saturating_add(1)
            };
            let mut details = Vec::new();
            if index == dialog.selected {
                details.extend([
                    (
                        String::new(),
                        format!(
                            "{} / {} / confidence {}",
                            gap.module, gap.category, gap.confidence
                        ),
                    ),
                    ("Observed signal: ".into(), gap.observed_signal.clone()),
                    ("Missing evidence: ".into(), gap.missing_evidence.clone()),
                    ("Potential impact: ".into(), gap.potential_impact.clone()),
                    ("Investigation: ".into(), gap.investigation.clone()),
                ]);
            }
            let (detail_lines, slots) = detail_lines(details, detail_width);
            let block = AuditFindingRenderBlock {
                slots,
                index,
                is_gap: true,
                start: block_start,
                title: format!("[gap] {}", gap.title),
                detail_lines,
            };
            start = block.end();
            blocks.push(block);
        }
    }
    blocks
}

fn audit_empty_lines(dialog: &AuditFindingsDialog, width: u16) -> Vec<String> {
    let message = dialog
        .empty_message
        .clone()
        .unwrap_or_else(|| format!("{} No actionable findings.", dialog.summary));
    dialog_wrap_plain_lines(&message, width.into())
}

fn audit_finding_rendered_row_count(dialog: &AuditFindingsDialog, row_width: u16) -> usize {
    if audit_visible_card_count(dialog) == 0 {
        return audit_empty_lines(dialog, row_width).len();
    }

    audit_finding_blocks_rendered_row_count(&audit_finding_render_blocks(dialog, row_width))
}

fn audit_visible_card_count(dialog: &AuditFindingsDialog) -> usize {
    dialog.findings.len()
        + if dialog.filter == AuditCardFilter::All {
            dialog.gaps.len()
        } else {
            0
        }
}

fn audit_card_keys(dialog: &AuditFindingsDialog) -> Vec<String> {
    dialog
        .findings
        .iter()
        .map(|item| format!("finding:{}", item.finding.title.trim().to_lowercase()))
        .chain(
            (dialog.filter == AuditCardFilter::All)
                .then_some(dialog.gaps.iter())
                .into_iter()
                .flatten()
                .map(|gap| format!("gap:{}", gap.title.trim().to_lowercase())),
        )
        .collect()
}

fn audit_finding_blocks_rendered_row_count(blocks: &[AuditFindingRenderBlock]) -> usize {
    blocks.last().map(AuditFindingRenderBlock::end).unwrap_or(0)
}

fn audit_finding_selected_rendered_range(
    blocks: &[AuditFindingRenderBlock],
    selected: usize,
) -> Option<(usize, usize)> {
    blocks
        .iter()
        .find(|block| block.index == selected)
        .map(|block| (block.start, block.end()))
}

fn audit_finding_index_at_rendered_row(
    dialog: &AuditFindingsDialog,
    row_width: u16,
    row: usize,
) -> Option<usize> {
    let ranges = audit_finding_render_blocks(dialog, row_width)
        .into_iter()
        .map(|block| (block.index, block.start, block.end()))
        .collect::<Vec<_>>();
    ExpandableCardController::<usize>::source_index_at_row(&ranges, row)
}

fn audit_finding_scroll_to_selection(
    scroll: usize,
    viewport_height: usize,
    selected_start: usize,
    selected_end: usize,
) -> usize {
    ExpandableCardController::<usize>::keep_range_visible(
        scroll,
        viewport_height,
        selected_start,
        selected_end,
    )
}

fn audit_finding_title_text(finding: &AuditCodebaseFinding) -> String {
    format!("[{}] {}", finding.severity, finding.title)
}

fn audit_finding_detail_indent_width(row_width: usize) -> usize {
    display_width("  ").min(row_width.saturating_sub(1))
}

fn render_audit_finding_title_row(
    frame: &mut Frame<'_>,
    row_area: Rect,
    block: &AuditFindingRenderBlock,
    item: &AuditFindingDialogItem,
    selected: bool,
    selected_action: AuditFindingAction,
    palette: ThemePalette,
) -> Vec<AuditFindingActionHit> {
    let row_style = audit_finding_selection_bg(selected, palette);
    let status = match item.created {
        Some(AuditFindingCreatedTask::Backlog(_)) => {
            Some((AUDIT_FINDING_BACKLOG_LABEL, AuditFindingAction::Backlog))
        }
        Some(AuditFindingCreatedTask::Queued(_)) => {
            Some((AUDIT_FINDING_QUEUED_LABEL, AuditFindingAction::Enqueue))
        }
        None => None,
    };
    if let Some((label, action)) = status {
        let label_width = display_width(label)
            .min(usize::from(row_area.width))
            .min(usize::from(u16::MAX)) as u16;
        let label_x = row_area
            .x
            .saturating_add(row_area.width.saturating_sub(label_width));
        let title_width = usize::from(row_area.width.saturating_sub(label_width));
        let title = pad_display_width(
            &truncate_display_width(&block.title, title_width),
            title_width,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(title, audit_finding_title_style(selected, palette)),
                Span::styled(label, audit_finding_status_style(selected, palette)),
            ]))
            .style(row_style),
            row_area,
        );
        return vec![AuditFindingActionHit {
            index: block.index,
            action,
            area: Rect {
                x: label_x,
                y: row_area.y,
                width: label_width,
                height: 1,
            },
            enabled: false,
        }];
    }

    let actions_width = audit_finding_action_button_row_width().min(row_area.width);
    let actions_x = row_area
        .x
        .saturating_add(row_area.width.saturating_sub(actions_width));
    let backlog_width = AUDIT_FINDING_BACKLOG_LABEL.len() as u16;
    let enqueue_width = AUDIT_FINDING_ENQUEUE_LABEL.len() as u16;
    let enqueue_x = actions_x
        .saturating_add(backlog_width)
        .saturating_add(AUDIT_FINDING_ACTION_BUTTON_GAP.len() as u16);
    let title_width = usize::from(row_area.width.saturating_sub(actions_width));
    let title = pad_display_width(
        &truncate_display_width(&block.title, title_width),
        title_width,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(title, audit_finding_title_style(selected, palette)),
            Span::styled(
                AUDIT_FINDING_BACKLOG_LABEL,
                audit_finding_action_style(
                    true,
                    selected,
                    selected_action == AuditFindingAction::Backlog,
                    palette,
                ),
            ),
            Span::raw(AUDIT_FINDING_ACTION_BUTTON_GAP),
            Span::styled(
                AUDIT_FINDING_ENQUEUE_LABEL,
                audit_finding_action_style(
                    true,
                    selected,
                    selected_action == AuditFindingAction::Enqueue,
                    palette,
                ),
            ),
        ]))
        .style(row_style),
        row_area,
    );
    vec![
        AuditFindingActionHit {
            index: block.index,
            action: AuditFindingAction::Backlog,
            area: Rect {
                x: actions_x,
                y: row_area.y,
                width: backlog_width,
                height: 1,
            },
            enabled: true,
        },
        AuditFindingActionHit {
            index: block.index,
            action: AuditFindingAction::Enqueue,
            area: Rect {
                x: enqueue_x,
                y: row_area.y,
                width: enqueue_width,
                height: 1,
            },
            enabled: true,
        },
    ]
}

fn render_audit_finding_detail_row(
    frame: &mut Frame<'_>,
    row_area: Rect,
    detail: &str,
    selected: bool,
    palette: ThemePalette,
) {
    let indent_width = audit_finding_detail_indent_width(usize::from(row_area.width));
    let detail_width = usize::from(row_area.width).saturating_sub(indent_width);
    let detail = pad_display_width(&truncate_display_width(detail, detail_width), detail_width);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" ".repeat(indent_width)),
            Span::styled(detail, audit_finding_detail_style(selected, palette)),
        ]))
        .style(audit_finding_selection_bg(selected, palette)),
        row_area,
    );
}

fn render_audit_gap_title_row(
    frame: &mut Frame<'_>,
    row_area: Rect,
    block: &AuditFindingRenderBlock,
    selected: bool,
    palette: ThemePalette,
) {
    let title = pad_display_width(
        &truncate_display_width(&block.title, usize::from(row_area.width)),
        usize::from(row_area.width),
    );
    let style = if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        palette.muted_style().add_modifier(Modifier::BOLD)
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(title, style)))
            .style(audit_finding_selection_bg(selected, palette)),
        row_area,
    );
}

fn audit_finding_title_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD)
    }
}

fn audit_finding_detail_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
    } else {
        palette.muted_style()
    }
}

fn audit_finding_action_style(
    enabled: bool,
    selected: bool,
    highlighted: bool,
    palette: ThemePalette,
) -> Style {
    if selected {
        let style = Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg);
        return if enabled && highlighted {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        };
    }
    if enabled {
        Style::default()
            .fg(palette.success)
            .add_modifier(Modifier::BOLD)
    } else {
        palette.muted_style()
    }
}

fn audit_finding_status_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
    } else {
        palette.muted_style()
    }
}

fn audit_finding_selection_bg(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default().bg(palette.selection_bg)
    } else {
        Style::default()
    }
}

fn audit_finding_action_button_row_width() -> u16 {
    (AUDIT_FINDING_BACKLOG_LABEL.len()
        + AUDIT_FINDING_ACTION_BUTTON_GAP.len()
        + AUDIT_FINDING_ENQUEUE_LABEL.len()) as u16
}

fn dedup_dialog_task_ids(task_ids: impl IntoIterator<Item = Uuid>) -> Vec<Uuid> {
    let mut seen = BTreeSet::new();
    let mut deduped = Vec::new();
    for task_id in task_ids {
        if seen.insert(task_id) {
            deduped.push(task_id);
        }
    }
    deduped
}

fn step_failure_button_row_width() -> u16 {
    TaskStepDialogKind::StepFailure.button_row_width()
}

fn centered_paragraph_x(x: u16, width: u16, content_width: u16) -> u16 {
    x.saturating_add((width / 2).saturating_sub(content_width / 2))
}

fn step_failure_dialog_for_run(run: &RecentTask) -> Option<StepFailureDialog> {
    let errors = run
        .metadata
        .steps
        .iter()
        .filter_map(|step| {
            step.error
                .as_deref()
                .map(str::trim)
                .filter(|reason| !reason.is_empty())
                .map(|reason| (step.id.clone(), reason.to_owned()))
        })
        .collect::<Vec<_>>();
    let (step_id, reason) = errors.first().cloned()?;
    Some(StepFailureDialog {
        task_id: run.metadata.id,
        task_title: task_display_name(run),
        step_id,
        reason,
        additional_error_count: errors.len().saturating_sub(1),
        body_scroll: 0,
    })
}

fn completion_result_dialog_for_run_with_usage(
    run: &RecentTask,
    usage: &BTreeMap<u32, crate::tui::task_cost::AttemptUsage>,
) -> Option<CompletionResultDialog> {
    if let Some(origin) = crate::diagnostic::origin(&run.metadata)
        && let Ok(mut report) =
            std::fs::read_to_string(run.task_dir.join(crate::task_runner::fix::REPORT))
    {
        if origin.item.is_none() {
            crate::tui::fix::hide_legacy_workflow_retry(&mut report);
        }
        let mut dialog = CompletionResultDialog::for_step_with_usage(
            run,
            "ask",
            run.metadata.latest_step_execution("ask"),
            None,
            usage,
        );
        dialog.fix_origin = Some(origin);
        dialog.title = "Fix investigation".into();
        dialog.result = CompletionResult::Markdown(report);
        return Some(dialog);
    }
    ask_execution(&run.metadata)?;
    let completion = built_in_registry()
        .ok()?
        .require(&run.metadata.workflow_id)
        .ok()?
        .completion_dialog()?;
    let completion_step_id = completion.step_id;
    let step = run.metadata.step(completion_step_id)?;
    if step.status != crate::artifacts::StepStatus::Completed {
        return None;
    }
    step.artifact.as_ref()?;
    let mut dialog = CompletionResultDialog::for_step_with_usage(
        run,
        completion_step_id,
        run.metadata.latest_step_execution(completion_step_id),
        None,
        usage,
    );
    dialog.title = completion.title.to_owned();
    Some(dialog)
}

fn dialog_limit(dimension: u16) -> u16 {
    (u32::from(dimension) * 9 / 10) as u16
}

fn portrait_min_width(area: Rect) -> u16 {
    if u32::from(area.width) < 2 * u32::from(area.height) {
        dialog_limit(area.width)
    } else {
        0
    }
}

#[derive(Clone, Copy)]
enum DialogSizing {
    Standard,
    Workflow,
    Tests { preferred: u16, minimum: u16 },
    VisualSummary { preferred: u16, minimum: u16 },
}

impl DialogSizing {
    fn tests(text: &Text<'_>, title: usize, buttons: u16, chrome: u16) -> Self {
        let minimum = buttons.saturating_add(chrome);
        let body = text.width().saturating_add(usize::from(chrome));
        let preferred = body.max(title + 2);
        Self::Tests {
            preferred: u16::try_from(preferred).unwrap_or(u16::MAX).max(minimum),
            minimum,
        }
    }
}

pub(super) fn fit_reading<T>(
    area: Rect,
    width: u16,
    minimum: u16,
    anchor: Option<&DialogAnchor>,
    measure: impl FnMut(u16) -> Reading<T>,
) -> (Rect, T) {
    fit_dialog(
        area,
        width,
        minimum,
        anchor,
        DialogSizing::Standard,
        measure,
    )
}

fn fit_ready_visual_summary_popup(
    area: Rect,
    default_width: u16,
    min_width: u16,
    anchor: Option<&DialogAnchor>,
    ctx: &plan::PlanVisualRenderCtx<'_>,
    theme: (ThemePalette, IconMode),
    images: Option<&model_images::Images>,
) -> Rect {
    let visual_wide_min = match ctx.state {
        plan_visual::PlanVisualState::Ready(record) => images.and_then(|imgs| {
            imgs.plan_visual_wide_min_width(
                dialog_limit(area.width).saturating_sub(4),
                ctx.state_dir,
                record,
            )
        }),
        _ => None,
    };
    let width = if visual_wide_min.is_some() {
        default_width.max(dialog_limit(area.width)).min(area.width)
    } else {
        default_width
    };
    let sizing = DialogSizing::VisualSummary {
        preferred: width,
        minimum: min_width.max(visual_wide_min.unwrap_or(0)),
    };
    let measure = |w: u16| {
        let (body, chrome, baseline) =
            plan::visual_summary_preview_body(ctx, w, area, theme, images);
        Reading {
            rows: body.row_count(),
            chrome,
            baseline,
            title: 0,
            model: body,
            progress: body_progress,
        }
    };
    let mut fitted = fit_dialog(area, width, min_width, anchor, sizing, measure);
    let chrome = plan::visual_summary_chrome(area);
    if anchor.is_some()
        && (fitted.0.width < width
            || fitted.1.row_count() + usize::from(chrome) > usize::from(fitted.0.height))
    {
        let centered = fit_dialog(area, width, min_width, None, sizing, measure);
        let anchored_visible = fitted.0.height.saturating_sub(chrome) as usize;
        let centered_visible = centered.0.height.saturating_sub(chrome) as usize;
        if centered.0.width > fitted.0.width
            || (centered_visible > anchored_visible && fitted.1.row_count() > anchored_visible)
        {
            fitted = centered;
        }
    }
    fitted.0
}

// Measure once per distinct width and retain the winning rendered model.
// Opposite sides share wrapping. The larger space dominates, and the
// existing placement order resolves ties when both sides fit.
fn fit_dialog<T>(
    area: Rect,
    width: u16,
    minimum: u16,
    anchor: Option<&DialogAnchor>,
    sizing: DialogSizing,
    mut measure: impl FnMut(u16) -> Reading<T>,
) -> (Rect, T) {
    let card = anchor.filter(|a| a.task_card).map(|a| a.card_area);
    let width = width.min(area.width);
    let widest = width.max(dialog_limit(area.width));
    // Enforce the floor both when measuring content and when considering
    // narrower spaces beside a card.
    let floor = portrait_min_width(area);
    let (width, widest, minimum) = match sizing {
        DialogSizing::Standard => (width, widest, minimum),
        DialogSizing::Workflow => (width.max(floor), widest, minimum.max(floor)),
        DialogSizing::Tests { preferred, minimum } => {
            // Start Tests at their natural width even if wrapping would fit.
            let preferred = preferred.max(floor).min(widest);
            (preferred, preferred, minimum.max(floor))
        }
        DialogSizing::VisualSummary { preferred, minimum } => {
            let preferred = preferred.max(floor).min(widest);
            (preferred, widest, minimum.max(floor).min(widest))
        }
    };
    let prefer_fewer_rows = matches!(
        sizing,
        DialogSizing::Tests { .. } | DialogSizing::VisualSummary { .. }
    );
    let mut layouts = vec![(width, measure(width))];
    let original = layouts[0].1.baseline.min(area.height);
    let tallest = original.max(dialog_limit(area.height));
    let mut best = None;
    let mut spaces = Vec::new();
    if let Some(c) = card {
        let stacked =
            c.y.saturating_sub(area.y)
                .max(area.bottom().saturating_sub(c.bottom()))
                .saturating_sub(ANCHORED_DIALOG_GAP);
        let side =
            c.x.saturating_sub(area.x)
                .max(area.right().saturating_sub(c.right()))
                .saturating_sub(ANCHORED_DIALOG_GAP);
        spaces.extend([
            (widest, stacked.min(tallest), true),
            (side.min(widest), tallest, true),
        ]);
    }
    spaces.push((widest, tallest, false));
    for (w, h, adjacent) in spaces {
        if adjacent && w < minimum {
            continue;
        }
        if !adjacent && best.is_some() {
            break;
        }
        let start = w.min(width);
        let mut initial = None;
        for candidate in [start, w] {
            let index = layouts
                .iter()
                .position(|(size, _)| *size == candidate)
                .unwrap_or_else(|| {
                    layouts.push((candidate, measure(candidate)));
                    layouts.len() - 1
                });
            let m = &layouts[index].1;
            let height = (m.rows + m.chrome as usize)
                .max(m.baseline as usize)
                .min(h.min(m.baseline.max(dialog_limit(area.height))) as usize)
                as u16;
            let visible = height.saturating_sub(m.chrome) as usize;
            let loss = (
                std::cmp::Reverse(if visible >= m.rows {
                    (usize::MAX, 0)
                } else {
                    (m.progress)(&m.model, visible)
                }),
                if prefer_fewer_rows { m.rows } else { 0 },
                m.title.saturating_sub(candidate.saturating_sub(2) as usize),
            );
            if initial.is_some_and(|old| loss >= old) {
                break;
            }
            initial = Some(loss);
            let mut rect = centered_rect(candidate, height, area);
            if adjacent {
                if height < m.chrome || visible < m.rows.min(5) {
                    initial = None;
                    continue;
                }
                let Some(placed) = anchored_popup_rect(area, card.unwrap(), rect) else {
                    break;
                };
                rect = placed;
            }
            let key = (
                loss,
                popup_vertical_center_distance(rect, area),
                !adjacent || card.is_none_or(|c| rect.x >= c.right() || rect.right() <= c.x),
                popup_horizontal_center_distance(rect, area),
            );
            if best.as_ref().is_none_or(|(old, _, _)| key < *old) {
                best = Some((key, rect, index));
            }
            if start == w || (visible >= m.rows && loss.2 == 0) {
                break;
            }
        }
    }
    let (_, rect, index) = best.expect("centered fallback");
    let rect = anchor
        .filter(|a| !a.task_card)
        .and_then(|a| anchored_popup_rect(area, a.card_area, rect))
        .unwrap_or(rect);
    (rect, layouts.swap_remove(index).1.model)
}

fn text_progress<'a>(lines: impl Iterator<Item = &'a str>) -> usize {
    lines
        .map(|line| line.chars().filter(|c| !c.is_whitespace()).count().max(1))
        .sum()
}

fn body_progress(body: &SelectableDialogBody, visible: usize) -> (usize, usize) {
    if let Some(SelectableTextRowSource::Exact {
        line, start_column, ..
    }) = body.rows.get(visible).map(|row| row.source)
    {
        return (line, start_column);
    }
    let lines = body.rows.iter().take(visible).map(|r| r.text.as_str());
    (0, text_progress(lines))
}

pub(super) struct Reading<T> {
    // Position of the first hidden content, comparable across wrap widths.
    pub(super) progress: fn(&T, usize) -> (usize, usize),
    pub(super) rows: usize,
    pub(super) chrome: u16,
    pub(super) baseline: u16,
    pub(super) title: usize,
    pub(super) model: T,
}

fn anchored_popup_rect(area: Rect, anchor: Rect, popup: Rect) -> Option<Rect> {
    anchored_popup_candidates(area, anchor, popup)
        .into_iter()
        .min_by_key(|candidate| {
            (
                popup_vertical_center_distance(candidate.rect, area),
                u8::from(!candidate.stacked),
                popup_horizontal_center_distance(candidate.rect, area),
                candidate.order,
            )
        })
        .map(|candidate| candidate.rect)
}

/// The adjacent placement for a fixed popup size, preferring above or
/// below the anchor over beside it. `None` means no adjacent placement
/// fits, so callers fall back to the centered popup without a connector.
pub(super) fn anchored_progress_placement(area: Rect, anchor: Rect, popup: Rect) -> Option<Rect> {
    anchored_popup_candidates(area, anchor, popup)
        .into_iter()
        .min_by_key(|candidate| {
            (
                !candidate.stacked,
                popup_vertical_center_distance(candidate.rect, area),
                popup_horizontal_center_distance(candidate.rect, area),
                candidate.order,
            )
        })
        .map(|candidate| candidate.rect)
}

fn anchored_popup_candidates(area: Rect, anchor: Rect, popup: Rect) -> Vec<AnchoredPopupCandidate> {
    if area.width == 0
        || area.height == 0
        || popup.width == 0
        || popup.height == 0
        || popup.width > area.width
        || popup.height > area.height
        || anchor.width == 0
        || anchor.height == 0
    {
        return Vec::new();
    }

    let area_right = rect_right(area);
    let area_bottom = rect_bottom(area);
    let anchor_right = rect_right(anchor);
    let anchor_bottom = rect_bottom(anchor);
    let center_y = anchor.y.saturating_add(anchor.height / 2);
    let center_x = anchor.x.saturating_add(anchor.width / 2);

    let mut candidates = Vec::with_capacity(4);
    if area_right.saturating_sub(anchor_right) >= popup.width.saturating_add(ANCHORED_DIALOG_GAP) {
        candidates.push(AnchoredPopupCandidate {
            order: 0,
            stacked: false,
            rect: Rect {
                x: anchor_right.saturating_add(ANCHORED_DIALOG_GAP),
                y: clamp_popup_axis(
                    center_y.saturating_sub(popup.height / 2),
                    area.y,
                    area_bottom.saturating_sub(popup.height),
                ),
                width: popup.width,
                height: popup.height,
            },
        });
    }
    if anchor.x.saturating_sub(area.x) >= popup.width.saturating_add(ANCHORED_DIALOG_GAP) {
        candidates.push(AnchoredPopupCandidate {
            order: 1,
            stacked: false,
            rect: Rect {
                x: anchor
                    .x
                    .saturating_sub(ANCHORED_DIALOG_GAP)
                    .saturating_sub(popup.width),
                y: clamp_popup_axis(
                    center_y.saturating_sub(popup.height / 2),
                    area.y,
                    area_bottom.saturating_sub(popup.height),
                ),
                width: popup.width,
                height: popup.height,
            },
        });
    }
    if area_bottom.saturating_sub(anchor_bottom) >= popup.height.saturating_add(ANCHORED_DIALOG_GAP)
    {
        candidates.push(AnchoredPopupCandidate {
            order: 2,
            stacked: true,
            rect: Rect {
                x: clamp_popup_axis(
                    center_x.saturating_sub(popup.width / 2),
                    area.x,
                    area_right.saturating_sub(popup.width),
                ),
                y: anchor_bottom.saturating_add(ANCHORED_DIALOG_GAP),
                width: popup.width,
                height: popup.height,
            },
        });
    }
    if anchor.y.saturating_sub(area.y) >= popup.height.saturating_add(ANCHORED_DIALOG_GAP) {
        candidates.push(AnchoredPopupCandidate {
            order: 3,
            stacked: true,
            rect: Rect {
                x: clamp_popup_axis(
                    center_x.saturating_sub(popup.width / 2),
                    area.x,
                    area_right.saturating_sub(popup.width),
                ),
                y: anchor
                    .y
                    .saturating_sub(ANCHORED_DIALOG_GAP)
                    .saturating_sub(popup.height),
                width: popup.width,
                height: popup.height,
            },
        });
    }
    candidates
}

pub(in crate::tui) fn dialog_connector_rects(anchor: Rect, popup: Rect) -> Vec<Rect> {
    let anchor_right = rect_right(anchor);
    let anchor_bottom = rect_bottom(anchor);
    let popup_right = rect_right(popup);
    let popup_bottom = rect_bottom(popup);
    if popup.x >= anchor_right {
        let width = popup.x.saturating_sub(anchor_right);
        if width == 0 {
            return Vec::new();
        }
        return vec![Rect {
            x: anchor_right,
            y: clamp_popup_axis(
                anchor.y.saturating_add(anchor.height / 2),
                popup.y,
                popup_bottom.saturating_sub(1),
            ),
            width,
            height: 1,
        }];
    }
    if popup_right <= anchor.x {
        let width = anchor.x.saturating_sub(popup_right);
        if width == 0 {
            return Vec::new();
        }
        return vec![Rect {
            x: popup_right,
            y: clamp_popup_axis(
                anchor.y.saturating_add(anchor.height / 2),
                popup.y,
                popup_bottom.saturating_sub(1),
            ),
            width,
            height: 1,
        }];
    }
    if popup.y >= anchor_bottom {
        let height = popup.y.saturating_sub(anchor_bottom);
        if height == 0 {
            return Vec::new();
        }
        return vec![Rect {
            x: clamp_popup_axis(
                anchor.x.saturating_add(anchor.width / 2),
                popup.x,
                popup_right.saturating_sub(1),
            ),
            y: anchor_bottom,
            width: 1,
            height,
        }];
    }
    if popup_bottom <= anchor.y {
        let height = anchor.y.saturating_sub(popup_bottom);
        if height == 0 {
            return Vec::new();
        }
        return vec![Rect {
            x: clamp_popup_axis(
                anchor.x.saturating_add(anchor.width / 2),
                popup.x,
                popup_right.saturating_sub(1),
            ),
            y: popup_bottom,
            width: 1,
            height,
        }];
    }
    Vec::new()
}

pub(in crate::tui) fn render_dialog_connector(
    buffer: &mut Buffer,
    rects: &[Rect],
    anchor: &DialogAnchor,
    icon_mode: IconMode,
) {
    let ascii = icon_mode == IconMode::Ascii;
    for rect in rects {
        let line = match (rect.width > rect.height, ascii) {
            (true, true) => "-",
            (true, false) => "─",
            (false, true) => "|",
            (false, false) => "│",
        };
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                buffer[(x, y)]
                    .set_symbol(line)
                    .set_style(anchor.connector_style);
            }
        }
        if !anchor.ownership_arrow || rect.is_empty() {
            continue;
        }

        // A one-cell connector has no inherent axis. Use the edge facing the card.
        let card = anchor.card_area;
        let (position, arrow) = if rect.x == card.right() {
            ((rect.x, rect.y), if ascii { "<" } else { "←" })
        } else if rect.right() == card.x {
            ((rect.right() - 1, rect.y), if ascii { ">" } else { "→" })
        } else if rect.y == card.bottom() {
            ((rect.x, rect.y), if ascii { "^" } else { "↑" })
        } else {
            ((rect.x, rect.bottom() - 1), if ascii { "v" } else { "↓" })
        };
        buffer[position].set_symbol(arrow);
    }
}

fn rect_right(rect: Rect) -> u16 {
    rect.x.saturating_add(rect.width)
}

struct AnchoredPopupCandidate {
    order: u8,
    stacked: bool,
    rect: Rect,
}

fn popup_vertical_center_distance(popup: Rect, area: Rect) -> u64 {
    let popup_center_y = doubled_center(popup.y, popup.height);
    let area_center_y = doubled_center(area.y, area.height);
    popup_center_y.abs_diff(area_center_y)
}

fn popup_horizontal_center_distance(popup: Rect, area: Rect) -> u64 {
    let popup_center_x = doubled_center(popup.x, popup.width);
    let area_center_x = doubled_center(area.x, area.width);
    popup_center_x.abs_diff(area_center_x)
}

fn doubled_center(origin: u16, length: u16) -> i64 {
    i64::from(origin) * 2 + i64::from(length)
}

fn rect_bottom(rect: Rect) -> u16 {
    rect.y.saturating_add(rect.height)
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    fn render_connector(popup: Rect, icon_mode: IconMode) -> Buffer {
        let anchor = DialogAnchor {
            task_card: true,
            card_area: Rect::new(5, 5, 3, 3),
            connector_style: Style::default(),
            ownership_arrow: true,
            subtask_indicator: None,
        };
        let rects = dialog_connector_rects(anchor.card_area, popup);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 13, 13));
        render_dialog_connector(&mut buffer, &rects, &anchor, icon_mode);
        buffer
    }

    #[test]
    fn dialog_connector_points_to_card_in_each_icon_mode_and_one_cell_gap() {
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            for gap in [1, 2] {
                let near = 2 - gap;
                let far = 8 + gap;
                for (x, y, tip, line, ascii, unicode) in [
                    (far, 5, (8, 6), (9, 6), ["<", "-"], ["←", "─"]),
                    (near, 5, (4, 6), (3, 6), [">", "-"], ["→", "─"]),
                    (5, far, (6, 8), (6, 9), ["^", "|"], ["↑", "│"]),
                    (5, near, (6, 4), (6, 3), ["v", "|"], ["↓", "│"]),
                ] {
                    let popup = Rect::new(x, y, 3, 3);
                    let actual = render_connector(popup, mode);
                    let [arrow, stroke] = if mode == IconMode::Ascii {
                        ascii
                    } else {
                        unicode
                    };
                    let mut expected = Buffer::empty(actual.area);
                    expected[tip].set_symbol(arrow);
                    if gap == 2 {
                        expected[line].set_symbol(stroke);
                    }
                    assert_eq!(actual, expected, "{mode:?} {popup:?}");
                }
            }
        }
    }

    #[test]
    fn dialog_connector_leaves_touching_and_overlapping_borders_untouched() {
        for (x, y) in [(2, 5), (8, 5), (5, 2), (5, 8), (6, 6)] {
            let actual = render_connector(Rect::new(x, y, 3, 3), IconMode::Unicode);
            assert_eq!(actual, Buffer::empty(actual.area));
        }
    }

    #[test]
    fn adaptive_question_recalculates_height_and_accounts_for_label_clipping() {
        let mut question = UserQuestionDialog {
            failed_git: false,
            failed_plan: false,
            finish_without_patch: false,
            explain: None,
            key: UserQuestionKey::Workflow {
                task_id: Uuid::nil(),
                step_id: "ask".into(),
                kind: crate::tui::state::WorkflowQuestionKind::Question,
                question_path: None,
            },
            question_path: None,
            task_id: Uuid::nil(),
            step_id: "ask".into(),
            question: format!("{}\n", "x".repeat(130)).repeat(30),
            presentation: UserQuestionPresentation::Question,
            options: vec![UserQuestionOption {
                label: "Yes".into(),
                description: "Proceed".into(),
                ..Default::default()
            }],
            checkpoint_body: None,
            ui_preview_summary: None,
            live_task_key: None,
            question_kind: None,
            restored_indices: Vec::new(),
        };
        let size = |question: &UserQuestionDialog| {
            let layout = ordinary_question_layout(
                Rect::new(0, 0, 200, 60),
                question,
                QuestionControls {
                    selected: 0,
                    editing: false,
                    header_action: 0,
                    panel: None,
                    images: None,
                    state_dir: None,
                    multi: false,
                    other_index: None,
                    checked_options: &std::collections::BTreeSet::new(),
                },
                ThemePalette::default(),
                IconMode::Ascii,
                None,
                QuestionDetailsView {
                    title: None,
                    expanded: false,
                },
            );
            (layout.popup.width, layout.popup.height)
        };
        // Capped at 120 columns and nearly full height (58 of 60 rows)
        // when the wrapped prompt overflows; content-sized otherwise.
        assert_eq!(size(&question), (120, 58));
        question.question = "Continue?".into();
        assert_eq!(size(&question), (40, 7));
        question.options[0].label = "x".repeat(120);
        assert_eq!(size(&question), (120, 7));
    }

    #[test]
    fn model_images_card_reading_keeps_each_graphics_row() {
        let mut reading = CardReading::default();
        let key = (Uuid::new_v4(), 1);
        let lines = ["before", "", "", "", "after"].map(str::to_owned);
        let mut scroll = 0;
        reading.refit(key, 5, &lines, &mut scroll);
        for row in (5..10).rev() {
            scroll = row;
            reading.refit(key, 5, &lines, &mut scroll);
            assert_eq!(scroll, row);
        }
        scroll = 9;
        reading.refit(
            key,
            3,
            &["before".into(), "".into(), "after".into()],
            &mut scroll,
        );
        assert_eq!(scroll, 5);
    }

    #[test]
    fn model_images_detail_fields_keep_leading_code_fences() {
        fn detail_document(rationale: &str) -> (Vec<String>, model_images::Slots) {
            let item = FeatureSuggestionDialogItem {
                suggestion: FeatureSuggestion {
                    title: "Example".into(),
                    rationale: rationale.to_owned(),
                    score: 80,
                    evidence: vec![],
                },
                added: false,
            };
            let mut builder = feature_suggestions::DocumentBuilder::new();
            feature_suggestions::append_detail_sections(
                &mut builder,
                &item,
                60,
                ThemePalette::default(),
                IconMode::Ascii,
            );
            (
                builder.lines.iter().map(ToString::to_string).collect(),
                builder.slots,
            )
        }
        let (lines, slots) = detail_document("```md\n[example](plot.png)\n```");
        assert!(slots.empty());
        assert!(lines.join("\n").contains("[example](plot.png)"));
        let (lines, slots) =
            detail_document("```md\n[example](plot.png)\n```\n\n[real](actual.png)");
        assert!(!slots.empty());
        assert!(lines.join("\n").contains("[example](plot.png)"));
    }

    #[test]
    fn model_images_reflow_dialog_selection_when_a_label_appears() {
        let source = "![map](https://example.org/map.png)\n\nFollowing paragraph";
        let body =
            |w| completion_markdown_body(source, w, ThemePalette::default(), IconMode::Ascii);
        let mut images = model_images::Images::default();
        let area = Rect::new(0, 0, 40, 10);
        let mut before = body(area.width);
        let mut after = before.clone();
        images.result(&mut before, area, Uuid::nil(), "plan", Some(1), true);
        images.result(&mut after, area, Uuid::nil(), "plan", Some(1), false);
        let row = before
            .rows
            .iter()
            .position(|r| r.text.contains("Following"))
            .unwrap();
        let mut scroll = row;
        let mut reading = DialogReading {
            width: Some(area.width),
            ..Default::default()
        };
        let mut selection = DialogBodySelectionState {
            target: DialogBodySelectionTarget::Approval {
                task_id: Uuid::nil(),
                step_id: "plan".into(),
            },
            anchor: DialogBodySelectionPosition { row, column: 0 },
            focus: DialogBodySelectionPosition { row, column: 9 },
            dragging: false,
            body_area: area,
            scroll,
            row_count: before.row_count(),
        };
        reflow_reading(
            &mut reading,
            area.width,
            &after,
            Some(&before.images),
            body,
            &mut scroll,
            Some(&mut selection),
        );
        assert_eq!(scroll, row + 1);
        assert_eq!(
            after.selected_text(selection.range()).as_deref(),
            Some("Following")
        );
    }

    #[test]
    fn adaptive_markdown_selection_tracks_wrapped_endpoints() {
        let source = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda";
        let body =
            |w| completion_markdown_body(source, w, ThemePalette::default(), IconMode::Ascii);
        let mut reading = DialogReading {
            width: Some(16),
            ..Default::default()
        };
        let mut selection = DialogBodySelectionState {
            target: DialogBodySelectionTarget::Approval {
                task_id: Uuid::nil(),
                step_id: "plan".into(),
            },
            anchor: DialogBodySelectionPosition { row: 0, column: 2 },
            focus: DialogBodySelectionPosition { row: 1, column: 2 },
            dragging: false,
            body_area: Rect::default(),
            scroll: 0,
            row_count: body(16).row_count(),
        };
        let wide = body(100);
        reflow_reading(
            &mut reading,
            100,
            &wide,
            None,
            body,
            &mut 0,
            Some(&mut selection),
        );
        assert_eq!(selection.anchor.column, 2);
        assert_eq!(selection.focus.column, body(16).rows[0].display_width + 2);
        assert_eq!(
            wide.selected_text(selection.range()).as_deref(),
            Some(&source[2..selection.focus.column])
        );
    }

    #[test]
    fn adaptive_reading_limits_growth_and_only_widens_for_visible_gain() {
        let area = Rect::new(0, 0, 200, 60);
        for (rows, wide_rows, expected) in [
            (4, 4, (100, 10)),
            (40, 30, (100, 46)),
            (100, 100, (100, 54)),
            (100, 50, (180, 54)),
            (100, 35, (180, 41)),
        ] {
            let mut calls = Vec::new();
            let (rect, model) = fit_reading(area, 100, 50, None, |width| {
                calls.push(width);
                Reading {
                    rows: if width == 100 { rows } else { wide_rows },
                    chrome: 6,
                    baseline: 10,
                    title: 0,
                    model: if width == 100 { rows } else { wide_rows },
                    progress: |total, n| (n * 100 / total, 0),
                }
            });
            assert_eq!((rect.width, rect.height), expected);
            assert_eq!(model, if rect.width == 100 { rows } else { wide_rows });
            assert_eq!(calls.len(), if rows <= 48 { 1 } else { 2 });
        }
        for (w, h) in [(199, 59), (1, 1), (0, 0)] {
            let (rect, _) = fit_reading(Rect::new(0, 0, w, h), 190, 50, None, |_| Reading {
                progress: |_, n| (n, 0),
                rows: 200,
                chrome: 6,
                baseline: 58,
                title: 0,
                model: (),
            });
            assert_eq!((rect.width, rect.height), (190.min(w), 58.min(h)));
        }
    }

    #[test]
    fn portrait_workflow_width_precedes_measurement_and_preserves_wider_dialogs() {
        for (columns, rows, preferred, expected) in [
            (119, 60, 52, 107),
            (120, 60, 52, 52),
            (121, 60, 52, 52),
            (200, 60, 52, 52),
            (80, 100, 52, 72),
            (80, 100, 76, 76),
            (120, 80, 52, 108),
            (160, 100, 52, 144),
            (u16::MAX, u16::MAX, 52, 58_981),
            (3, 4, 52, 3),
            (1, 1, 52, 1),
            (0, 1, 52, 0),
        ] {
            let area = Rect::new(0, 0, columns, rows);
            let (popup, ()) = fit_dialog(area, preferred, 44, None, DialogSizing::Workflow, |w| {
                assert_eq!(w, expected, "{columns}×{rows}");
                Reading {
                    rows: 1,
                    chrome: 6,
                    baseline: 8,
                    title: 0,
                    model: (),
                    progress: |_, n| (n, 0),
                }
            });
            assert_eq!(popup, centered_rect(expected, 8, area));
        }
        let confirmation = |height| {
            confirmation_layout(
                Rect::new(0, 0, 160, height),
                "OK?",
                None,
                ConfirmationConfirmLabel::Confirm,
            )
            .0
        };
        assert_eq!(confirmation(100).width, confirmation(40).width);
        assert!(confirmation(100).width < 144);
    }

    #[test]
    fn portrait_card_rejects_narrow_sides_and_requires_five_rows_or_the_whole_body() {
        let area = Rect::new(0, 0, 100, 60);
        let fit = |card_area, rows| {
            let anchor = DialogAnchor {
                card_area,
                task_card: true,
                ownership_arrow: true,
                connector_style: Style::default(),
                subtask_indicator: None,
            };
            fit_dialog(area, 76, 44, Some(&anchor), DialogSizing::Workflow, |w| {
                assert_eq!(w, 90);
                Reading {
                    rows,
                    chrome: 6,
                    baseline: 8,
                    title: 0,
                    model: (),
                    progress: |_, n| (n, 0),
                }
            })
            .0
        };
        // The 63-column space to the right would show all the text.
        let card = Rect::new(0, 0, 35, 47);
        let below = fit(card, 30);
        assert_eq!(below, Rect::new(0, 49, 90, 11));
        assert!(!dialog_connector_rects(card, below).is_empty());
        let taller = Rect::new(0, 0, 35, 48);
        assert_eq!(fit(taller, 30), centered_rect(90, 36, area));
        assert_eq!(fit(taller, 4), Rect::new(0, 50, 90, 10));
        assert_eq!(fit(Rect::new(0, 0, 8, 48), 30).x, 10);
    }

    #[test]
    fn adaptive_card_shrinks_on_each_side_and_requires_five_rows() {
        let area = Rect::new(0, 0, 100, 32);
        let fit = |card| {
            fit_reading(
                area,
                90,
                44,
                Some(&DialogAnchor {
                    task_card: true,
                    card_area: card,
                    ownership_arrow: true,
                    connector_style: Style::default(),
                    subtask_indicator: None,
                }),
                |width| Reading {
                    // Only the paragraph below the short lines rewraps.
                    progress: |_, n| (n, 0),
                    rows: if width < 90 { 120 } else { 80 },
                    chrome: 6,
                    baseline: 25,
                    title: 0,
                    model: (),
                },
            )
            .0
        };
        for card in [
            Rect::new(0, 5, 45, 22),
            Rect::new(55, 5, 45, 22),
            Rect::new(15, 0, 70, 19),
            Rect::new(15, 13, 70, 19),
        ] {
            let rect = fit(card);
            assert!(rect.width == 53 || rect.height == 11);
            assert!(!dialog_connector_rects(card, rect).is_empty());
        }
        // The side shows more short lines than the wider space below.
        assert_eq!(fit(Rect::new(0, 0, 45, 10)).width, 53);
        assert_eq!(fit(Rect::new(15, 0, 70, 20)), centered_rect(90, 28, area));
    }

    #[test]
    fn anchored_popup_rect_prefers_center_and_clamps_at_edges() {
        let area = Rect::new(0, 0, 100, 40);
        for (x, y, popup_y, expected) in [
            (70, 15, 17, (48, 14)),
            (5, 3, 2, (0, 9)),
            (85, 3, 2, (80, 9)),
            (45, 32, 2, (40, 24)),
        ] {
            let anchor = Rect::new(x, y, 10, 4);
            let popup = Rect::new(40, popup_y, 20, 6);
            let actual = anchored_popup_rect(area, anchor, popup).expect("anchored popup");
            assert_eq!((actual.x, actual.y), expected, "{anchor:?}");
        }
    }

    #[test]
    fn anchored_popup_rect_uses_side_when_stacked_placement_does_not_fit() {
        let area = Rect::new(0, 0, 100, 12);
        let anchor = Rect::new(40, 3, 10, 4);
        let popup = Rect::new(40, 2, 20, 5);

        let actual = anchored_popup_rect(area, anchor, popup).expect("anchored popup");

        assert_eq!(actual.x, 52);
        assert_eq!(actual.y, 3);
    }

    #[test]
    fn anchored_popup_rect_returns_none_when_no_adjacent_placement_fits() {
        let area = Rect::new(0, 0, 50, 20);
        let anchor = Rect::new(20, 8, 10, 4);
        let popup = Rect::new(5, 2, 40, 15);

        assert!(anchored_popup_rect(area, anchor, popup).is_none());
    }

    #[test]
    fn dialog_wrap_prefers_word_boundaries() {
        assert_eq!(
            dialog_wrap_plain_lines("alpha beta gamma", 12),
            vec!["alpha beta".to_owned(), "gamma".to_owned()]
        );
    }

    #[test]
    fn dialog_wrap_uses_separators_when_no_whitespace_fits() {
        assert_eq!(
            dialog_wrap_plain_lines("src/tui/shell/dialogs.rs", 10),
            vec![
                "src/tui/".to_owned(),
                "shell/".to_owned(),
                "dialogs.rs".to_owned()
            ]
        );
    }

    #[test]
    fn dialog_wrap_hard_splits_only_overlong_tokens() {
        assert_eq!(
            dialog_wrap_plain_lines("supercalifragilistic", 6),
            vec![
                "superc".to_owned(),
                "alifra".to_owned(),
                "gilist".to_owned(),
                "ic".to_owned()
            ]
        );
    }

    #[test]
    fn dialog_wrap_preserves_continuation_indentation() {
        assert_eq!(
            dialog_wrap_plain_lines("- alpha beta gamma", 10),
            vec![
                "- alpha".to_owned(),
                "  beta".to_owned(),
                "  gamma".to_owned()
            ]
        );
        assert_eq!(
            dialog_wrap_plain_lines("  12. alpha beta gamma", 12),
            vec![
                "  12. alpha".to_owned(),
                "      beta".to_owned(),
                "      gamma".to_owned()
            ]
        );
        assert_eq!(
            dialog_wrap_plain_lines("    alpha beta gamma", 12),
            vec![
                "    alpha".to_owned(),
                "    beta".to_owned(),
                "    gamma".to_owned()
            ]
        );
    }

    #[test]
    fn selectable_exact_wrapping_copy_ignores_generated_indent() {
        let body =
            SelectableDialogBody::from_exact_text(Text::from("- alpha beta gamma".to_owned()), 10);
        assert_eq!(
            body.rows
                .iter()
                .map(|row| row.text.as_str())
                .collect::<Vec<_>>(),
            vec!["- alpha", "  beta", "  gamma"]
        );

        let continuation_selection = DialogBodySelectionState {
            target: DialogBodySelectionTarget::StepFailure {
                task_id: Uuid::nil(),
                step_id: "build".to_owned(),
            },
            anchor: DialogBodySelectionPosition { row: 1, column: 0 },
            focus: DialogBodySelectionPosition {
                row: 1,
                column: body.rows[1].display_width,
            },
            dragging: false,
            body_area: Rect::default(),
            scroll: 0,
            row_count: body.row_count(),
        };
        assert_eq!(
            body.selected_text(continuation_selection.range())
                .as_deref(),
            Some("beta")
        );

        let (anchor, focus) = body.select_all_positions().expect("select all positions");
        let all_selection = DialogBodySelectionState {
            anchor,
            focus,
            ..continuation_selection
        };
        assert_eq!(
            body.selected_text(all_selection.range()).as_deref(),
            Some("- alpha beta gamma")
        );
    }

    #[test]
    fn selectable_markdown_rows_copy_source_lines_and_ignore_generated_blanks() {
        let source = vec![
            "# Heading".to_owned(),
            String::new(),
            "- first bullet wraps here".to_owned(),
            "- second".to_owned(),
        ];
        let body = SelectableDialogBody::from_markdown_preview(
            markdown_preview_text_with_source_map(
                &source,
                ThemePalette::default(),
                MarkdownPreviewOptions {
                    max_width: Some(12),
                    ..Default::default()
                },
            ),
            12,
        );

        assert!(body.rows.iter().any(|row| {
            row.text.is_empty() && matches!(row.source, SelectableBodyRowSource::Markdown(None))
        }));

        let heading_row = body
            .rows
            .iter()
            .position(|row| row.text.contains("Heading"))
            .expect("heading row");
        let heading_selection = DialogBodySelectionState {
            target: DialogBodySelectionTarget::Approval {
                task_id: Uuid::nil(),
                step_id: "plan".to_owned(),
            },
            anchor: DialogBodySelectionPosition {
                row: heading_row,
                column: 0,
            },
            focus: DialogBodySelectionPosition {
                row: heading_row,
                column: body.rows[heading_row].display_width,
            },
            dragging: false,
            body_area: Rect::default(),
            scroll: 0,
            row_count: body.row_count(),
        };
        assert_eq!(
            body.selected_text(heading_selection.range()).as_deref(),
            Some("# Heading")
        );

        let wrapped_bullet_row = body
            .rows
            .iter()
            .position(|row| row.text.contains("wraps"))
            .expect("wrapped bullet row");
        let wrapped_selection = DialogBodySelectionState {
            focus: DialogBodySelectionPosition {
                row: wrapped_bullet_row,
                column: body.rows[wrapped_bullet_row].display_width,
            },
            anchor: DialogBodySelectionPosition {
                row: wrapped_bullet_row,
                column: 0,
            },
            ..heading_selection
        };
        assert_eq!(
            body.selected_text(wrapped_selection.range()).as_deref(),
            Some("wraps here")
        );
    }

    fn implementation_result_for_body(
        summary: &str,
        validation_summary: &str,
    ) -> ImplementationResult {
        ImplementationResult {
            summary: summary.to_owned(),
            validation_summary: validation_summary.to_owned(),
            changed_files: vec!["src/lib.rs".to_owned()],
            file_line_stats: None,
            patch_artifact: None,
        }
    }

    fn body_rows(body: &SelectableDialogBody) -> Vec<String> {
        body.rows.iter().map(|row| row.text.clone()).collect()
    }

    #[test]
    fn implementation_checkpoint_body_follows_markdown_breaks_and_indentation() {
        let palette = ThemePalette::default();
        let result = implementation_result_for_body(
            "soft\nbreak and explicit  \nhard break and backslash\\\nnext line",
            "second field",
        );
        let body = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Cumulative,
            100,
            palette,
            IconMode::Unicode,
        );
        let rows = body_rows(&body);
        assert!(
            rows.iter()
                .any(|row| row.contains("soft break and explicit")),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row == "hard break and backslash"),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row == "next line"), "{rows:?}");
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("soft break and explicit hard break")),
            "{rows:?}"
        );

        let nested = implementation_result_for_body("- parent\n  - child\n    - grandchild", "");
        let body = implementation_checkpoint_body(
            &nested,
            ImplementationPresentation::Cumulative,
            80,
            palette,
            IconMode::Unicode,
        );
        let rows = body_rows(&body);
        let parent = rows.iter().position(|row| row.contains("parent")).unwrap();
        let child = rows.iter().position(|row| row.contains("child")).unwrap();
        let grandchild = rows
            .iter()
            .position(|row| row.contains("grandchild"))
            .unwrap();
        assert!(parent < child && child < grandchild, "{rows:?}");
        assert!(rows[child].starts_with("  "), "{rows:?}");
        assert!(rows[grandchild].starts_with("    "), "{rows:?}");
    }

    #[test]
    fn implementation_checkpoint_body_renders_fields_independently() {
        let palette = ThemePalette::default();
        let mut result = implementation_result_for_body("```\nunclosed fence", "validation okay");
        result.changed_files = vec!["src/lib.rs".to_owned()];
        let body = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Cumulative,
            80,
            palette,
            IconMode::Unicode,
        );
        let rows = body_rows(&body);
        assert!(
            rows.iter().any(|row| row.contains("unclosed fence")),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row == "validation okay"), "{rows:?}");
        assert!(
            rows.iter().any(|row| row.starts_with("Changed files (1)")),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("- src/lib.rs")),
            "{rows:?}"
        );
        assert_eq!(body.documents.len(), 2);
        let validation = body
            .documents
            .iter()
            .find(|(_, doc)| doc.source_lines.join("\n") == "validation okay")
            .expect("validation document");
        assert_eq!(
            validation.1.source_lines,
            vec!["validation okay".to_owned()]
        );
    }

    #[test]
    fn implementation_resize_keeps_generated_markdown_rows_in_their_document() {
        let palette = ThemePalette::default();
        let result = implementation_result_for_body(
            "Intro\n\n| A | B |\n|---|---|\n| one | two |",
            "Intro\n\nSecond\n\nFourth",
        );
        let wide = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Cumulative,
            80,
            palette,
            IconMode::Unicode,
        );
        let narrow = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Cumulative,
            10,
            palette,
            IconMode::Unicode,
        );
        let wide_doc_range = |index: usize| {
            let (base, doc) = &wide.documents[index];
            *base..*base + doc.layout.len()
        };
        let validation_wide = wide_doc_range(1);
        let second = validation_wide
            .clone()
            .find(|&row| wide.rows[row].text == "Second")
            .expect("validation paragraph");
        let validation_blank = second + 1;
        assert!(wide.rows[validation_blank].text.is_empty());
        let summary_wide = wide_doc_range(0);
        let intro = summary_wide
            .clone()
            .find(|&row| wide.rows[row].text == "Intro")
            .expect("summary paragraph");
        let summary_blank = intro + 1;
        assert!(wide.rows[summary_blank].text.is_empty());
        let narrow_range = |index: usize| {
            let (base, doc) = &narrow.documents[index];
            *base..*base + doc.layout.len()
        };
        let summary_range = narrow_range(0);
        let validation_range = narrow_range(1);
        let reflow = |row: usize| {
            let position = SelectableTextPosition { row, column: 0 };
            assert!(
                wide.remap_position(&wide, position).is_none(),
                "{:?}",
                wide.rows[row]
            );
            let mut reading = DialogReading {
                width: Some(80),
                desired: row,
                rendered: row,
                ..Default::default()
            };
            let mut scroll = row;
            let mut selection = DialogBodySelectionState {
                target: DialogBodySelectionTarget::Approval {
                    task_id: Uuid::nil(),
                    step_id: "implement".into(),
                },
                anchor: SelectableTextPosition { row: 0, column: 0 },
                focus: position,
                dragging: false,
                body_area: Rect::default(),
                scroll,
                row_count: wide.row_count(),
            };
            reflow_reading(
                &mut reading,
                10,
                &narrow,
                None,
                |w| {
                    implementation_checkpoint_body(
                        &result,
                        ImplementationPresentation::Cumulative,
                        w,
                        palette,
                        IconMode::Unicode,
                    )
                },
                &mut scroll,
                Some(&mut selection),
            );
            (scroll, selection)
        };

        let (scroll, selection) = reflow(validation_blank);
        assert!(
            validation_range.contains(&scroll),
            "scroll {scroll} outside {validation_range:?}: {:?}",
            body_rows(&narrow)
        );
        assert!(
            narrow.rows[scroll].text.contains("Fourth"),
            "{:?}",
            narrow.rows[scroll].text
        );
        assert!(!summary_range.contains(&scroll));
        assert!(
            validation_range.contains(&selection.focus.row),
            "focus {:?} outside {validation_range:?}",
            selection.focus
        );
        assert!(!summary_range.contains(&selection.focus.row));
        assert!(!summary_range.contains(&selection.anchor.row));

        let (scroll, selection) = reflow(summary_blank);
        assert!(
            summary_range.contains(&scroll),
            "scroll {scroll} outside {summary_range:?}: {:?}",
            body_rows(&narrow)
        );
        assert!(!validation_range.contains(&scroll));
        assert!(
            summary_range.contains(&selection.focus.row),
            "focus {:?} outside {summary_range:?}",
            selection.focus
        );
        assert!(!validation_range.contains(&selection.focus.row));
        assert!(!validation_range.contains(&selection.anchor.row));
    }

    fn implementation_refactor_result(
        changed_files: &[&str],
        stats: Option<Vec<ImplementationFileLineStats>>,
    ) -> ImplementationResult {
        ImplementationResult {
            summary: "Refactored".to_owned(),
            validation_summary: "checked".to_owned(),
            changed_files: changed_files.iter().map(|s| (*s).to_owned()).collect(),
            file_line_stats: stats,
            patch_artifact: None,
        }
    }

    fn line_stats(
        path: &str,
        deleted: u32,
        added: u32,
        modified: u32,
    ) -> ImplementationFileLineStats {
        ImplementationFileLineStats {
            path: path.to_owned(),
            deleted,
            added,
            modified,
        }
    }

    #[test]
    fn implementation_checkpoint_refactor_renders_comparison_heading_and_rows() {
        let palette = ThemePalette::default();
        let result = implementation_refactor_result(
            &["src/main.rs", "src/lib.rs", "src/config.rs"],
            Some(vec![
                line_stats("src/main.rs", 2, 3, 1),
                line_stats("src/lib.rs", 0, 2, 3),
                line_stats("src/config.rs", 0, 0, 0),
            ]),
        );
        let body = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Refactor(ImplementationBaseline::Implement),
            90,
            palette,
            IconMode::Unicode,
        );
        let rows = body_rows(&body);
        let heading = rows
            .iter()
            .find(|row| row.starts_with("Changed files"))
            .expect("heading");
        assert_eq!(heading, "Changed files (3) · vs Implement  -2  +5  ~4");
        let heading_row = body
            .rows
            .iter()
            .find(|row| row.text == *heading)
            .expect("heading row");
        let badge_style = |text: &str| {
            heading_row
                .spans
                .iter()
                .find(|span| span.content == text)
                .unwrap_or_else(|| panic!("missing badge {text}"))
                .style
        };
        assert_eq!(badge_style("-2"), Style::default().fg(palette.error));
        assert_eq!(badge_style("+5"), Style::default().fg(palette.success));
        assert_eq!(badge_style("~4"), Style::default().fg(palette.warning));
        let config_row = rows
            .iter()
            .find(|row| row.contains("src/config.rs"))
            .expect("zero row");
        assert!(!config_row.contains("-0"));
        assert!(!config_row.contains("+0"));
        assert!(!config_row.contains("~0"));
        assert!(!config_row.contains("line stats unavailable"));
        assert!(rows.iter().all(|row| !row.contains("-0")));

        let rework = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Refactor(ImplementationBaseline::Rework(2)),
            90,
            palette,
            IconMode::Unicode,
        );
        assert!(
            body_rows(&rework)
                .iter()
                .any(|row| row.starts_with("Changed files (3) · vs Rework #2  -2  +5  ~4"))
        );
    }

    #[test]
    fn implementation_checkpoint_refactor_renders_coverage_states() {
        let palette = ThemePalette::default();
        let render = |result: &ImplementationResult, baseline| {
            let body = implementation_checkpoint_body(
                result,
                ImplementationPresentation::Refactor(baseline),
                80,
                palette,
                IconMode::Unicode,
            );
            (body_rows(&body), body)
        };

        let partial = implementation_refactor_result(
            &["a.txt", "b.txt"],
            Some(vec![line_stats("a.txt", 1, 2, 3)]),
        );
        let (rows, _) = render(&partial, ImplementationBaseline::Rework(1));
        assert!(
            rows.iter()
                .any(|row| { row == "Changed files (2) · vs Rework #1  -1  +2  ~3  partial" }),
            "{rows:?}"
        );
        let missing_row = rows.iter().position(|row| row.contains("b.txt")).unwrap();
        let missing = rows[missing_row].as_str();
        assert!(missing.contains("line stats unavailable"), "{missing}");
        assert!(
            rows.iter()
                .any(|row| row.contains("a.txt") && !row.contains("unavailable"))
        );

        let none_countable = implementation_refactor_result(&["a.txt", "b.txt"], Some(Vec::new()));
        let (rows, body) = render(&none_countable, ImplementationBaseline::Implement);
        assert!(
            rows.iter()
                .any(|row| { row == "Changed files (2) · vs Implement  line stats unavailable" }),
            "{rows:?}"
        );
        let notice_rows = body
            .rows
            .iter()
            .filter(|row| row.text.contains("line stats unavailable"))
            .collect::<Vec<_>>();
        assert!(notice_rows.len() >= 3, "{rows:?}");
        let notice_style = body
            .rows
            .iter()
            .find(|row| row.text.contains("- a.txt"))
            .and_then(|row| {
                row.spans
                    .iter()
                    .find(|span| span.content == "line stats unavailable")
            })
            .map(|span| span.style)
            .expect("muted notice");
        assert_eq!(notice_style, palette.muted_style());

        let empty = implementation_refactor_result(&[], Some(Vec::new()));
        let (rows, _) = render(&empty, ImplementationBaseline::Implement);
        assert!(
            rows.iter()
                .any(|row| { row == "Changed files (0) · vs Implement  -0  +0  ~0" }),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row == "No changed files reported."));
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("line stats unavailable"))
        );

        let historical = implementation_refactor_result(&["a.txt"], None);
        let (rows, _) = render(&historical, ImplementationBaseline::Unknown);
        assert_eq!(
            rows.iter()
                .filter(|row| row.contains("line stats unavailable"))
                .count(),
            1,
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row
                == "Changed files (1) · vs accepted implementation  line stats unavailable"),
            "{rows:?}"
        );
        let file_row = rows
            .iter()
            .find(|row| row.contains("a.txt"))
            .expect("historical filename row");
        assert!(!file_row.contains("unavailable"), "{file_row}");
    }

    #[test]
    fn implementation_checkpoint_body_uses_muted_fallbacks_for_empty_fields() {
        let palette = ThemePalette::default();
        let result = implementation_result_for_body(" \n\t", "");
        let body = implementation_checkpoint_body(
            &result,
            ImplementationPresentation::Cumulative,
            80,
            palette,
            IconMode::Unicode,
        );
        for message in ["No summary reported.", "No validation summary reported."] {
            let row = body
                .rows
                .iter()
                .find(|row| row.text == message)
                .unwrap_or_else(|| panic!("missing {message}"));
            assert_eq!(row.spans[0].style, palette.muted_style());
        }
        let heading_style = Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD);
        for heading in ["Summary", "Validation summary"] {
            let row = body.rows.iter().find(|row| row.text == heading).unwrap();
            assert_eq!(row.spans[0].style, heading_style);
        }
        let rows = body_rows(&body);
        let summary = rows.iter().position(|row| row == "Summary").unwrap();
        let validation = rows
            .iter()
            .position(|row| row == "Validation summary")
            .unwrap();
        assert_eq!(rows[summary + 1], "No summary reported.");
        assert_eq!(rows[summary + 2], "");
        assert_eq!(rows[validation - 1], rows[summary + 2]);
        assert_eq!(rows[validation + 1], "No validation summary reported.");
        assert!(body.documents.is_empty());
    }

    fn conflict_checkpoint_with_stats(
        status_porcelain: &str,
        file_line_stats: Option<Vec<ImplementationFileLineStats>>,
    ) -> GitConflictResolutionCheckpoint {
        GitConflictResolutionCheckpoint {
            summary: "resolved".to_owned(),
            originally_conflicted_paths: vec!["README.md".to_owned()],
            status_porcelain: status_porcelain.to_owned(),
            file_line_stats,
        }
    }

    fn conflict_rows(result: GitConflictResolutionCheckpoint) -> SelectableDialogBody {
        ConflictPresentation::git(result)
            .body(100, ThemePalette::default(), IconMode::Unicode)
            .0
    }

    #[test]
    fn conflict_checkpoint_colors_git_status_columns_and_paths() {
        let palette = ThemePalette::default();
        let status = [
            "M  staged.rs",
            " M unstaged.rs",
            "A  staged_add.rs",
            "AM worktree_add.rs",
            "D  staged_del.rs",
            " D worktree_del.rs",
            "R  old.rs -> new.rs",
            "RM old_modified.rs -> new_modified.rs",
            "?? untracked.rs",
            "!! ignored.rs",
            "UU conflict.rs",
            "AA addadd.rs",
            "DD deldel.rs",
            "AU au.rs",
            "UA ua.rs",
            "DU du.rs",
            "UD ud.rs",
            "Z  unknown.rs",
            "M malformed.rs",
        ]
        .join("\n");
        let result = conflict_checkpoint_with_stats(&status, None);

        let body = conflict_rows(result);
        let style = |fg: Color| Style::default().fg(fg);
        let conflict_style = style(palette.error).add_modifier(Modifier::BOLD);
        let mut expected = vec![
            (
                "M  staged.rs",
                Some((style(palette.success), palette.text_style())),
            ),
            (
                " M unstaged.rs",
                Some((palette.text_style(), style(palette.warning))),
            ),
            (
                "A  staged_add.rs",
                Some((style(palette.success), palette.text_style())),
            ),
            (
                "AM worktree_add.rs",
                Some((style(palette.success), style(palette.warning))),
            ),
            (
                "D  staged_del.rs",
                Some((style(palette.error), palette.text_style())),
            ),
            (
                " D worktree_del.rs",
                Some((palette.text_style(), style(palette.error))),
            ),
            (
                "R  old.rs -> new.rs",
                Some((style(palette.renamed), palette.text_style())),
            ),
            (
                "RM old_modified.rs -> new_modified.rs",
                Some((style(palette.renamed), style(palette.warning))),
            ),
            (
                "?? untracked.rs",
                Some((style(palette.accent), style(palette.accent))),
            ),
            (
                "!! ignored.rs",
                Some((palette.muted_style(), palette.muted_style())),
            ),
            ("UU conflict.rs", Some((conflict_style, conflict_style))),
            ("AA addadd.rs", Some((conflict_style, conflict_style))),
            ("DD deldel.rs", Some((conflict_style, conflict_style))),
            ("AU au.rs", Some((conflict_style, conflict_style))),
            ("UA ua.rs", Some((conflict_style, conflict_style))),
            ("DU du.rs", Some((conflict_style, conflict_style))),
            ("UD ud.rs", Some((conflict_style, conflict_style))),
            (
                "Z  unknown.rs",
                Some((palette.text_style(), palette.text_style())),
            ),
        ];
        expected.push(("M malformed.rs", None));

        for (line_text, expected_styles) in expected {
            let line = body.rows.iter().find(|row| row.text == line_text).unwrap();
            let styles = line
                .spans
                .iter()
                .flat_map(|span| std::iter::repeat_n(span.style, span.content.chars().count()))
                .collect::<Vec<_>>();
            let mut expected = vec![palette.text_style(); line_text.chars().count()];
            if let Some((index, worktree)) = expected_styles {
                expected[0] = index;
                expected[1] = worktree;
            }
            assert_eq!(styles, expected, "{line_text}");
        }
    }

    #[test]
    fn conflict_checkpoint_aligns_stats_and_matches_quoted_and_wide_paths() {
        let palette = ThemePalette::default();
        let rows = [
            " M short.rs",
            "?? unicode/文件.rs",
            "R  \"old name.rs\" -> \"new name.rs\"",
            r#"?? "caf\303\251.rs""#,
            " M missing.rs",
        ];
        let stats = vec![
            ImplementationFileLineStats {
                path: "short.rs".to_owned(),
                deleted: 1,
                added: 0,
                modified: 0,
            },
            ImplementationFileLineStats {
                path: "unicode/文件.rs".to_owned(),
                deleted: 0,
                added: 2,
                modified: 0,
            },
            ImplementationFileLineStats {
                path: "new name.rs".to_owned(),
                deleted: 10,
                added: 3,
                modified: 5,
            },
            ImplementationFileLineStats {
                path: "café.rs".to_owned(),
                deleted: 0,
                added: 0,
                modified: 0,
            },
        ];
        let status = rows.join("\n");
        let body = conflict_rows(conflict_checkpoint_with_stats(&status, Some(stats)));
        let row = |prefix: &str| {
            body.rows
                .iter()
                .find(|r| r.text.starts_with(prefix))
                .unwrap()
        };
        let heading = row("Git changes (5)");
        assert_eq!(heading.text, "Git changes (5)  -11  +5  ~5  partial");
        assert_eq!(heading.spans[0].style.fg, Some(palette.accent));
        assert!(heading.spans[0].style.add_modifier.contains(Modifier::BOLD));

        let column = rows.iter().map(|row| row.width()).max().unwrap() + 2;
        for (name, counts) in
            rows.into_iter()
                .zip(["-1", "     +2", "-10  +3  ~5", "", "line stats unavailable"])
        {
            let actual = row(name);
            let padding = " ".repeat(column - name.width());
            assert_eq!(actual.text, format!("{name}{padding}{counts}").trim_end());
        }
        for (label, color) in [
            ("-10", palette.error),
            ("+3", palette.success),
            ("~5", palette.warning),
        ] {
            let badge = row("R  ")
                .spans
                .iter()
                .find(|s| s.content == label)
                .unwrap();
            assert_eq!(badge.style, Style::default().fg(color));
        }
        let missing = row(" M missing.rs").spans.last().unwrap();
        assert_eq!(missing.style, palette.muted_style());
    }

    #[test]
    fn conflict_checkpoint_unavailable_only_once_and_clean_totals_include_zeros() {
        for stats in [None, Some(Vec::new())] {
            let body = conflict_rows(conflict_checkpoint_with_stats("M  README.md", stats));
            let rows = body_rows(&body);
            assert!(rows.iter().any(|r| r == "M  README.md"));
            assert!(
                rows.iter()
                    .any(|r| r == "Git changes (1)  line stats unavailable")
            );
            assert_eq!(rows.join("\n").matches("line stats unavailable").count(), 1);
        }
        let clean = conflict_rows(conflict_checkpoint_with_stats("", Some(Vec::new())));
        assert!(
            body_rows(&clean)
                .join("\n")
                .contains("Git changes (0)  -0  +0  ~0\nClean")
        );
    }
}

fn clamp_popup_axis(value: u16, min: u16, max: u16) -> u16 {
    if min > max {
        return min;
    }
    value.clamp(min, max)
}

pub(in crate::tui) fn render_user_question_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    question: &UserQuestionDialog,
    options: UserQuestionDialogRenderOptions<'_>,
) -> UserQuestionDialogHits {
    let UserQuestionDialogRenderOptions {
        images,
        state_dir,
        plan_visual,
        mut panel,
        feedback,
        mut state,
        reading,
        selection,
        has_active_tasks,
        palette,
        icon_mode,
        anchor,
        focused_approval_button,
    } = options;
    if matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { .. }
            | UserQuestionPresentation::PlanApproval { .. }
            | UserQuestionPresentation::ReviewApproval { .. }
            | UserQuestionPresentation::Failure { .. }
            | UserQuestionPresentation::ConflictScopeApproval { .. }
            | UserQuestionPresentation::GitConflictResolution { .. }
    ) {
        let approval = render_approval_dialog(
            frame,
            area,
            question,
            ApprovalDialogRenderOptions {
                images,
                plan_visual,
                feedback,
                state: state.as_deref_mut(),
                selection,
                reading,
                has_active_tasks,
                palette,
                icon_mode,
                anchor,
                focused_button: focused_approval_button,
            },
        );
        let plan_model_picker = if let Some(state) = state {
            state
                .plan_reading
                .editor
                .render_picker(frame, area, palette, icon_mode)
        } else {
            None
        };
        return UserQuestionDialogHits {
            approval_buttons: approval.approval_buttons,
            approval_body: approval.approval_body,
            details_toggle: None,
            option_hits: Vec::new(),
            cursor_target: approval.cursor_target,
            model_picker: approval.model_picker.or(plan_model_picker),
            explanation: None,
            question_region: None,
        };
    }

    let text_only = is_text_only_question(question);
    let selected = state
        .as_deref()
        .map_or(0, |state| state.selected_option)
        .min(question.options.len().saturating_sub(1));
    let editing = text_only || state.as_deref().is_some_and(|state| state.editing_notes);
    let visible_panel = panel.as_deref().filter(|p| p.open && !p.loading());

    let permission_title = state.as_deref().and_then(|s| s.permission_title.clone());
    let details_available = permission_title.is_some();
    let details_expanded =
        details_available && state.as_deref().is_some_and(|s| s.details_expanded);
    let panel_header_action = panel.as_ref().map_or(0, |p| {
        let label = if p.loading() { "Explain" } else { p.action() };
        let cost = p.cost().map_or(0, |s| UnicodeWidthStr::width(s) as u16 + 1);
        label.len() as u16 + cost + if editing { 12 } else { 8 }
    });
    let details_header_action = if details_available {
        DETAILS_TOGGLE_RESERVED_WIDTH
    } else {
        0
    };
    let header_gap = u16::from(panel_header_action > 0 && details_header_action > 0);
    let multi = question
        .question_kind
        .is_some_and(HarnessQuestionKind::is_multi_select);
    let other_index = question
        .question_kind
        .and_then(HarnessQuestionKind::other_option_index);
    let checked_options = state
        .as_deref()
        .map(|state| state.checked_options.clone())
        .unwrap_or_default();
    let layout = ordinary_question_layout(
        area,
        question,
        QuestionControls {
            selected,
            editing,
            header_action: panel_header_action
                .saturating_add(details_header_action)
                .saturating_add(header_gap),
            panel: visible_panel,
            images: images.as_deref(),
            state_dir,
            multi,
            other_index,
            checked_options: &checked_options,
        },
        palette,
        icon_mode,
        anchor.as_ref(),
        QuestionDetailsView {
            title: permission_title.as_deref(),
            expanded: details_expanded,
        },
    );
    let popup = layout.popup;
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
    clear_surface(frame, popup, palette);
    let title = Line::from(Span::styled(
        layout.title,
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    ));
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(palette.border_style()),
        popup,
    );

    let mut inner = inset_rect(inner_panel_rect(popup), 2, 0);
    if inner.width == 0 || inner.height == 0 {
        render_dialog_subtask_indicator(frame, popup, anchor.as_ref(), palette);
        return UserQuestionDialogHits::default();
    }
    // Reserve the bottom blank interior row above the border (and any
    // bottom-border indicators) before placing the explanation panel or
    // answer content.
    inner.height = inner.height.saturating_sub(layout.bottom_separator_rows);

    let action_right = popup.right().saturating_sub(2);
    let header_start = popup
        .x
        .saturating_add(2 + UnicodeWidthStr::width(layout.title) as u16);
    let details_toggle = if details_available {
        let label = if details_expanded { "Hide" } else { "Details" };
        let available = action_right.saturating_sub(header_start);
        let full_label = if details_expanded {
            DETAILS_TOGGLE_EXPANDED_LABEL
        } else {
            DETAILS_TOGGLE_COLLAPSED_LABEL
        };
        let mut action = full_label.to_owned();
        if action.len() > usize::from(available) {
            action = format!("[D {label}]");
        }
        if action.len() > usize::from(available) {
            action = label.to_owned();
        }
        let width = available.min(action.len() as u16);
        let area = Rect::new(action_right - width, popup.y, width, 1);
        if width > 0 {
            frame.render_widget(
                Paragraph::new(action).style(palette.composer_accent_style()),
                area,
            );
            Some(UserQuestionDetailsToggleHit {
                key: question.key.clone(),
                task_id: question.task_id,
                step_id: question.step_id.clone(),
                area,
            })
        } else {
            None
        }
    } else {
        None
    };
    let panel_right = details_toggle
        .as_ref()
        .map_or(action_right, |hit| hit.area.x.saturating_sub(1));
    let mut explanation_hit: Option<ExplanationHit> = None;

    if let Some(p) = panel.as_mut() {
        let shortcut = if editing { "Alt+E" } else { "E" };
        let mut action = format!("[ {shortcut} {} ]", p.action());
        let right = panel_right;
        let start = header_start;
        let available = right.saturating_sub(start);
        if action.len() > usize::from(available) {
            action = format!("[{shortcut} {}]", p.action());
        }
        if action.len() > usize::from(available) {
            action = p.action().to_owned();
        }
        let width = available.min(action.len() as u16);
        p.button = Rect::new(right - width, popup.y, width, 1);
        frame.render_widget(
            Paragraph::new(action).style(palette.composer_accent_style()),
            p.button,
        );
        if let Some(cost) = p.cost() {
            let width = UnicodeWidthStr::width(cost) as u16;
            if width < available - p.button.width {
                frame.render_widget(
                    Paragraph::new(format!("{cost} ")).style(palette.text_style()),
                    Rect::new(p.button.x - width - 1, popup.y, width + 1, 1),
                );
            }
        }
        if p.loading() {
            let icon = tui_running_status_icon(icon_mode, tui_running_status_frame());
            let room = p.button.x.saturating_sub(start.saturating_add(1));
            let detailed = p.loading_status();
            let elapsed = p.loading_elapsed_status();
            if let Some(status) = [
                detailed.as_str(),
                elapsed.as_str(),
                "Generating\u{2026}",
                icon,
            ]
            .into_iter()
            .find(|s| UnicodeWidthStr::width(*s) <= usize::from(room))
            {
                let width = UnicodeWidthStr::width(status) as u16;
                frame.render_widget(
                    Paragraph::new(status)
                        .style(palette.text_style().add_modifier(Modifier::ITALIC)),
                    Rect::new(p.button.x - width - 1, popup.y, width, 1),
                );
            }
        }
        if !p.open || p.loading() {
            p.body = Rect {
                y: inner.bottom(),
                height: 0,
                ..inner
            };
            p.max = 0;
            p.viewport = 0;
        } else {
            let width = usize::from(inner.width.max(1));
            let text_height =
                usize::from(layout.explanation_text_rows).min(usize::from(inner.height));
            let doc = explain::build_panel_rows(
                p,
                width,
                text_height,
                editing,
                images.as_deref(),
                state_dir,
            );
            let total = doc.rows.len();
            let range_row = layout.explanation_range_row && text_height > 0 && total > text_height;
            let region_height = u16::try_from(text_height + usize::from(range_row))
                .unwrap_or(u16::MAX)
                .min(inner.height);
            p.apply_viewport(&doc.rows, text_height, width);
            let region_y = inner.bottom().saturating_sub(region_height);
            p.body = Rect {
                y: region_y,
                height: u16::try_from(text_height).unwrap_or(u16::MAX),
                ..inner
            };
            explanation_hit = Some(ExplanationHit {
                key: question.key.clone(),
                task_id: question.task_id,
                step_id: question.step_id.clone(),
                area: Rect {
                    y: region_y,
                    height: region_height,
                    ..inner
                },
                text_area: p.body,
                viewport_height: text_height,
                total_rows: total,
                overflows: text_height > 0 && total > text_height,
            });
            if text_height > 0 {
                let lines: Vec<Line<'static>> = doc
                    .rows
                    .iter()
                    .skip(p.offset)
                    .take(text_height)
                    .map(|row| {
                        let style = match row.style {
                            explain::PanelRowStyle::Normal => palette.text_style(),
                            explain::PanelRowStyle::Muted => palette.muted_style(),
                            explain::PanelRowStyle::Accent => palette.composer_accent_style(),
                            explain::PanelRowStyle::Blank => palette.text_style(),
                        };
                        Line::from(Span::styled(row.text.clone(), style))
                    })
                    .collect();
                frame.render_widget(Paragraph::new(lines), p.body);
                if let (Some(imgs), Some(base), Some((visual_id, diagram))) =
                    (images, state_dir, p.ready_diagram())
                {
                    let (projection, _, _) = imgs.explain_visual_projection(
                        p.body,
                        base,
                        visual_id,
                        diagram,
                        doc.caption_label_rows,
                    );
                    imgs.paint_secondary_dialog(frame, p.body, p.offset, &projection);
                }
            }
            if range_row {
                let start = p.offset + 1;
                let end = (p.offset + text_height).min(total);
                let base_range = format!(" PgUp/PgDn  {start}\u{2013}{end} of {total} ");
                let range_text = if p.has_available_diagram() {
                    let open_hint = if editing {
                        " \u{00b7} Alt+O open "
                    } else {
                        " \u{00b7} O open "
                    };
                    let with_hint = format!("{}{open_hint}", base_range.trim_end());
                    if UnicodeWidthStr::width(with_hint.as_str()) <= usize::from(inner.width) {
                        with_hint
                    } else {
                        base_range
                    }
                } else {
                    base_range
                };
                frame.render_widget(
                    Paragraph::new(range_text).style(palette.muted_style()),
                    Rect {
                        y: p.body.bottom(),
                        height: 1,
                        ..inner
                    },
                );
            }
            let reduction = region_height.saturating_add(layout.separation_rows);
            inner.height = inner.height.saturating_sub(reduction);
        }
    }
    let question_height = layout.question_height;
    // A border-title separator is a fixed framing row above the
    // scrollable question; it is not part of the question viewport.
    let question_area = Rect {
        y: inner.y.saturating_add(layout.title_separator_rows),
        height: question_height,
        ..inner
    };
    let question_lines = layout.lines;
    let max_scroll = question_lines.len().saturating_sub(question_height.into());
    let scroll = state.as_deref_mut().map_or(0, |state| {
        // Only navigation changes the source position. A larger viewport can
        // temporarily clamp the scroll, even to zero, without losing the draft.
        state.question_row_starts = layout.row_starts;
        state.approval_body_scroll = state
            .question_row_starts
            .partition_point(|&start| start <= state.question_position)
            .saturating_sub(1)
            .min(max_scroll);
        state.approval_body_scroll
    });
    let approval_body = (max_scroll > 0).then(|| ApprovalBodyHit {
        provider_button: None,
        model_button: None,
        effort_button: None,
        effort_rows: Vec::new(),
        key: question.key.clone(),
        task_id: question.task_id,
        step_id: question.step_id.clone(),
        dialog_area: popup,
        body_area: question_area,
        text_area: question_area,
        viewport_height: question_height,
        wrapped_row_count: question_lines.len(),
        scroll,
        max_scroll,
        review_checkbox_rows: Vec::new(),
        conflict_links: Vec::new(),
    });
    if approval_body.is_some() {
        frame.render_widget(
            Paragraph::new(format!(
                " PgUp/PgDn  {}–{} of {} ",
                scroll + 1,
                scroll + usize::from(question_height),
                question_lines.len()
            ))
            .style(palette.muted_style()),
            Rect {
                y: popup.bottom().saturating_sub(1),
                height: 1,
                ..inner
            },
        );
    }
    let question_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    frame.render_widget(
        Paragraph::new(
            question_lines
                .into_iter()
                .skip(scroll)
                .take(question_height.into())
                .map(|line| {
                    Line::from(Span::styled(
                        line.text,
                        if line.muted {
                            palette.muted_style()
                        } else {
                            question_style
                        },
                    ))
                })
                .collect::<Vec<_>>(),
        ),
        question_area,
    );

    let mut option_hits = Vec::new();
    let mut options_truncated = false;
    let content_bottom = inner.bottom().saturating_sub(
        layout
            .hint_height
            .saturating_add(layout.hint_separator_rows),
    );
    // The answer separator sits immediately before the first rendered
    // answer row. Allocation already reserves it only while an answer
    // row fits; re-check here so a separator never dangles above a
    // hidden answer block.
    let mut answer_gap = layout.answer_separator_rows;
    if answer_gap > 0 {
        let options_bottom_pre = content_bottom.saturating_sub(layout.editor_height);
        let answer_y = question_area.bottom().saturating_add(answer_gap);
        let renders = if question.options.is_empty() {
            answer_y < content_bottom
        } else {
            answer_y < options_bottom_pre || layout.editor_height > 0
        };
        if !renders {
            answer_gap = 0;
        }
    }
    let mut y = question_area.bottom().saturating_add(answer_gap);
    let mut cursor_target = None;
    if question.options.is_empty() {
        if y < content_bottom {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "Waiting for user input.",
                    palette.muted_style(),
                ))),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
        }
    } else {
        let options_bottom = content_bottom.saturating_sub(layout.editor_height);
        let mut remaining = options_bottom.saturating_sub(y);
        let mut first_visible = selected;
        for index in (0..=selected).rev() {
            let rows = layout.options[index].len();
            if rows > usize::from(remaining) {
                break;
            }
            remaining -= rows as u16;
            first_visible = index;
        }
        if first_visible > 0 {
            options_truncated = true;
        }
        for (index, row_lines) in layout.options.into_iter().enumerate().skip(first_visible) {
            let available = options_bottom.saturating_sub(y);
            let row_height = u16::try_from(row_lines.len()).unwrap_or(u16::MAX);
            if available == 0 || (row_height > available && index != first_visible) {
                options_truncated = true;
                break;
            }
            if row_height > available {
                options_truncated = true;
            }
            let row_height = row_height.min(available);
            let row_area = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: row_height,
            };
            frame.render_widget(
                Paragraph::new(row_lines).style(palette.text_style()),
                row_area,
            );
            if !text_only {
                option_hits.push(UserQuestionOptionHit {
                    key: question.key.clone(),
                    task_id: question.task_id,
                    step_id: question.step_id.clone(),
                    option_index: index,
                    area: row_area,
                });
            }
            y = y.saturating_add(row_height);
        }

        if let Some(state) = state
            && layout.editor_height > 0
        {
            if text_only {
                cursor_target = render_dialog_text_box(
                    frame,
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: layout.editor_height,
                    },
                    &state.notes,
                    Some(ordinary_question_editor_placeholder(question, true)),
                    palette,
                );
            } else {
                let label_height = u16::from(layout.editor_height > 1);
                frame.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::styled(
                            ordinary_question_editor_label(question),
                            Style::default()
                                .fg(palette.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            ordinary_question_editor_hint(question),
                            palette.muted_style(),
                        ),
                    ])),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: label_height,
                    },
                );
                y = y.saturating_add(label_height);
                cursor_target = render_dialog_text_box(
                    frame,
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: layout.editor_height - label_height,
                    },
                    &state.notes,
                    Some(ordinary_question_editor_placeholder(question, false)),
                    palette,
                );
            }
        }
    }
    if layout.hint_height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                USER_QUESTION_HINT,
                palette.muted_style(),
            ))),
            Rect {
                x: inner.x,
                y: inner.bottom().saturating_sub(layout.hint_height),
                width: inner.width,
                height: layout.hint_height,
            },
        );
    }
    render_dialog_subtask_indicator(frame, popup, anchor.as_ref(), palette);
    let editor_desired_height = editor_rows_needed(text_only, editing);
    let question_overflows =
        max_scroll > 0 || options_truncated || layout.editor_height < editor_desired_height;
    UserQuestionDialogHits {
        approval_buttons: Vec::new(),
        approval_body,
        details_toggle,
        option_hits,
        cursor_target,
        model_picker: None,
        explanation: explanation_hit,
        question_region: Some(QuestionRegionHit {
            key: question.key.clone(),
            task_id: question.task_id,
            step_id: question.step_id.clone(),
            area: inner,
            overflows: question_overflows,
        }),
    }
}

pub(in crate::tui) struct UserQuestionDialogRenderOptions<'a> {
    pub(in crate::tui) images: Option<&'a mut model_images::Images>,
    pub(in crate::tui) state_dir: Option<&'a Utf8Path>,
    pub(in crate::tui) plan_visual: Option<plan::PlanVisualRenderCtx<'a>>,
    pub(in crate::tui) panel: Option<&'a mut explain::Panel>,
    pub(in crate::tui) feedback: Option<&'a DialogTextEditState>,
    pub(in crate::tui) state: Option<&'a mut UserQuestionUiState>,
    pub(in crate::tui) reading: &'a mut DialogReading,
    pub(in crate::tui) selection: Option<&'a mut DialogBodySelectionState>,
    pub(in crate::tui) has_active_tasks: bool,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) anchor: Option<DialogAnchor>,
    pub(in crate::tui) focused_approval_button: Option<ApprovalButton>,
}

struct QuestionControls<'a> {
    selected: usize,
    editing: bool,
    header_action: u16,
    panel: Option<&'a explain::Panel>,
    images: Option<&'a model_images::Images>,
    state_dir: Option<&'a Utf8Path>,
    multi: bool,
    other_index: Option<usize>,
    checked_options: &'a std::collections::BTreeSet<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QuestionWrappedLine {
    text: String,
    muted: bool,
}

struct OrdinaryQuestionLayout<'a> {
    popup: Rect,
    title: &'a str,
    lines: Vec<QuestionWrappedLine>,
    row_starts: Vec<(usize, usize)>,
    options: Vec<Vec<Line<'static>>>,
    question_height: u16,
    editor_height: u16,
    hint_height: u16,
    separation_rows: u16,
    explanation_text_rows: u16,
    explanation_range_row: bool,
    // Fixed blank rows between a border title and the question area. Zero
    // when the title wrapped into the body (its separator is a scrollable
    // line) or when spacing does not apply.
    title_separator_rows: u16,
    // Blank rows between the question area and the first answer row. Zero
    // when the separator is the trailing scrollable line (wrapped title
    // with an empty body) or when no separator is rendered.
    answer_separator_rows: u16,
    // Blank rows between the last answer/editor row and the multi-select
    // hint. Zero whenever the hint is hidden or spacing does not apply.
    hint_separator_rows: u16,
    // Blank rows between the bottom-most content (answers, editor, hint,
    // waiting placeholder, or explanation panel) and the bottom border.
    bottom_separator_rows: u16,
}

struct OrdinaryRawMeasure {
    lines: Vec<QuestionWrappedLine>,
    row_starts: Vec<(usize, usize)>,
    options: Vec<Vec<Line<'static>>>,
    option_rows: usize,
    selected_option_rows: usize,
    title_overflows: bool,
    editor_rows: usize,
    title_line_count: usize,
    question_line_count: usize,
    spacing_eligible: bool,
    permission: bool,
    has_options: bool,
    answer_present: bool,
    scroll_separator_rows: usize,
    fixed_title_separator_rows: usize,
    fixed_answer_separator_rows: usize,
    fixed_bottom_separator_rows: usize,
}

struct OrdinaryAllocation {
    question_height: u16,
    editor_height: u16,
    hint_height: u16,
    hint_separator_rows: u16,
    separation_rows: u16,
    explanation_text_rows: u16,
    explanation_range_row: bool,
    hidden_rows: usize,
    title_separator_rows: u16,
    answer_separator_rows: u16,
    scroll_separator_rows: u16,
    bottom_separator_rows: u16,
    separator_omissions: usize,
}

/// Whether a dialog rendered through the ordinary question renderer is a
/// request-permission / approval dialog.
pub(in crate::tui) fn permission_question_dialog(question: &UserQuestionDialog) -> bool {
    matches!(question.presentation, UserQuestionPresentation::Question)
        && matches!(
            question.question_kind,
            Some(
                HarnessQuestionKind::CodexAppServerApproval
                    | HarnessQuestionKind::MusePermission
                    | HarnessQuestionKind::AcpPermission
            )
        )
}

/// Whether a dialog rendered through the ordinary question renderer gets
/// blank separator rows around the question body and above the bottom
/// border. Approval presentations never reach the ordinary renderer, so
/// every Question presentation is spacing-eligible.
pub(in crate::tui) fn ordinary_question_spacing_eligible(question: &UserQuestionDialog) -> bool {
    matches!(question.presentation, UserQuestionPresentation::Question)
}

fn muse_permission_dialog(question: &UserQuestionDialog) -> bool {
    matches!(
        question.question_kind,
        Some(HarnessQuestionKind::MusePermission)
    )
}

fn ordinary_question_layout<'a>(
    area: Rect,
    question: &'a UserQuestionDialog,
    controls: QuestionControls<'_>,
    palette: ThemePalette,
    icon_mode: IconMode,
    card: Option<&DialogAnchor>,
    details: QuestionDetailsView<'_>,
) -> OrdinaryQuestionLayout<'a> {
    let QuestionControls {
        selected,
        editing,
        header_action,
        panel,
        images,
        state_dir,
        multi,
        other_index,
        checked_options,
    } = controls;
    let text_only = is_text_only_question(question);
    let is_permission = permission_question_dialog(question);
    let is_muse_permission = muse_permission_dialog(question);
    let (title, body) = ordinary_question_title_and_body(question);
    let body = if is_muse_permission {
        body.strip_suffix("\nAnswer with museRequest and a one-based index.")
            .unwrap_or(body)
    } else {
        body
    };
    let body_sources = ordinary_question_body_sources(details, body);
    let spacing_eligible = ordinary_question_spacing_eligible(question);
    let measure_raw = |width: u16| {
        let content_width = width.saturating_sub(6);
        let title_overflows =
            UnicodeWidthStr::width(title) > usize::from(width.saturating_sub(2 + header_action));
        let mut lines = Vec::new();
        let mut row_starts = Vec::new();
        // Reserve source line zero for the title even when it fits in the border.
        {
            let mut wrap_title = |line: &str, muted: bool| {
                let graphemes = question_wrap_graphemes(line);
                dialog_wrap_line(line, &graphemes, content_width.into(), |start, text| {
                    lines.push(QuestionWrappedLine { text, muted });
                    row_starts.push((0, start));
                });
            };
            if title_overflows {
                wrap_title(title, false);
            }
        }
        let title_line_count = lines.len();
        {
            let mut wrap = |index, line: &str, muted: bool| {
                let graphemes = question_wrap_graphemes(line);
                dialog_wrap_line(line, &graphemes, content_width.into(), |start, text| {
                    lines.push(QuestionWrappedLine { text, muted });
                    row_starts.push((index, start));
                });
            };
            for (index, source) in body_sources.iter().enumerate() {
                wrap(index + 1, source.text, source.muted);
            }
        }
        // The layout separators own the boundary blank rows: drop
        // leading/trailing blank question rows while preserving internal
        // blanks.
        {
            let is_blank = |line: &QuestionWrappedLine| line.text.trim().is_empty();
            let first = lines[title_line_count..]
                .iter()
                .position(|line| !is_blank(line));
            match first {
                Some(first) => {
                    let last = lines[title_line_count + first..]
                        .iter()
                        .rposition(|line| !is_blank(line))
                        .map_or(title_line_count + first, |offset| {
                            title_line_count + first + offset + 1
                        });
                    let kept_lines: Vec<QuestionWrappedLine> = lines[..title_line_count]
                        .iter()
                        .chain(lines[title_line_count + first..last].iter())
                        .cloned()
                        .collect();
                    let kept_starts: Vec<(usize, usize)> = row_starts[..title_line_count]
                        .iter()
                        .copied()
                        .chain(row_starts[title_line_count + first..last].iter().copied())
                        .collect();
                    lines = kept_lines;
                    row_starts = kept_starts;
                }
                None => {
                    lines.truncate(title_line_count);
                    row_starts.truncate(title_line_count);
                }
            }
        }
        let question_line_count = lines.len() - title_line_count;

        let (options, option_rows) = if text_only {
            let option = &question.options[0];
            let lines = text_only_option_lines(question, option, content_width.into(), palette);
            let rows = lines.len().max(1);
            (vec![lines], rows)
        } else {
            let option_layout = question_option_layout(
                &question.options,
                content_width,
                icon_mode,
                multi,
                other_index,
            );
            let options = question
                .options
                .iter()
                .enumerate()
                .map(|(i, option)| {
                    let checkbox =
                        (multi && other_index != Some(i)).then_some(checked_options.contains(&i));
                    // Keep native decision labels intact even when the description column would clip them.
                    if is_muse_permission && !option.description.is_empty() {
                        let mut combined = option.clone();
                        combined.label = format!(
                            "{}: {}",
                            sanitized_user_question_label(&option.label),
                            sanitized_user_question_description(&option.description)
                        );
                        combined.description.clear();
                        return question_option_lines(
                            i,
                            &combined,
                            i == selected,
                            checkbox,
                            palette,
                            option_layout,
                        );
                    }
                    question_option_lines(
                        i,
                        option,
                        i == selected,
                        checkbox,
                        palette,
                        option_layout,
                    )
                })
                .collect::<Vec<_>>();
            let rows = options.iter().map(Vec::len).sum::<usize>().max(1);
            (options, rows)
        };
        let editor_rows = editor_rows_needed(text_only, editing);
        let selected_option_rows = options.get(selected).map_or(0, Vec::len);
        let has_options = !question.options.is_empty();
        // Selectable choices, the free-form box, and the waiting
        // placeholder are all answer blocks; only a dialog with none of
        // them rendered has no following block for a separator.
        let answer_present = has_options || question.options.is_empty();
        let (scroll_separator_rows, fixed_title_separator_rows, fixed_answer_separator_rows) =
            if !spacing_eligible {
                (0, 0, 0)
            } else if title_overflows && question_line_count > 0 {
                (1, 0, usize::from(answer_present))
            } else if title_overflows {
                (usize::from(answer_present), 0, 0)
            } else if question_line_count > 0 {
                (0, 1, usize::from(answer_present))
            } else {
                (0, 0, usize::from(answer_present))
            };
        let fixed_bottom_separator_rows = usize::from(spacing_eligible && answer_present);
        OrdinaryRawMeasure {
            lines,
            row_starts,
            options,
            option_rows,
            selected_option_rows,
            title_overflows,
            editor_rows: usize::from(editor_rows),
            title_line_count,
            question_line_count,
            spacing_eligible,
            permission: is_permission,
            has_options,
            answer_present,
            scroll_separator_rows,
            fixed_title_separator_rows,
            fixed_answer_separator_rows,
            fixed_bottom_separator_rows,
        }
    };
    let hint_desired = usize::from(multi && !text_only);
    let hint_separator_desired = usize::from(spacing_eligible && hint_desired > 0);
    let content_width_at = |width: u16| -> usize { usize::from(width.saturating_sub(6)).max(1) };
    let has_available_diagram = panel.is_some_and(|p| p.has_graphical_diagram(images, state_dir));
    let diagram_rows_at = |width: u16, fit_height: usize| -> usize {
        panel.map_or(0, |p| {
            explain::panel_diagram_row_count(
                p,
                content_width_at(width),
                fit_height,
                images,
                state_dir,
            )
        })
    };
    // Questions and permission dialogs are content-sized. The preferred width comes from
    // the longest unwrapped question line, option, title-plus-header,
    // editor placeholder, and hint, bounded by the 40-column floor and the
    // 120-column cap (or a narrower terminal).
    let floor_width = USER_QUESTION_DIALOG_MIN_WIDTH.min(area.width);
    let cap_width = USER_QUESTION_DIALOG_MAX_WIDTH.min(area.width);
    let mut popup_needed = UnicodeWidthStr::width(title) + usize::from(header_action) + 2;
    let mut content_lengths: Vec<usize> = Vec::new();
    for source in &body_sources {
        let length = UnicodeWidthStr::width(source.text);
        content_lengths.push(length);
        popup_needed = popup_needed.max(length + 6);
    }
    if let Some(p) = panel {
        // Explanation lines and diagram width contribute wider candidate
        // widths below, without widening the preferred (question-sized) width
        // when height already fits.
        for line in p.text().lines() {
            content_lengths.push(UnicodeWidthStr::width(line));
        }
        if has_available_diagram
            && let Some((_, crate::explain_visual_store::ExplainDiagramSlot::Available(asset))) =
                p.ready_diagram()
        {
            let cell_w = usize::from(images.map_or(8, |imgs| imgs.cell.0.max(1)));
            content_lengths.push((asset.width as usize).div_ceil(cell_w));
        }
    }
    let recommended_prefix =
        question_option_layout(&question.options, u16::MAX, icon_mode, multi, other_index)
            .recommended_marker_prefix_width;
    for (index, option) in question.options.iter().enumerate() {
        let length = if text_only {
            let label = text_only_option_label(question, option);
            let description = sanitized_user_question_description(&option.description);
            UnicodeWidthStr::width(label.as_str())
                + if description.is_empty() {
                    0
                } else {
                    2 + UnicodeWidthStr::width(description.as_str())
                }
        } else {
            let label = sanitized_user_question_label(&option.label);
            let description = sanitized_user_question_description(&option.description);
            let prefix = question_option_marker_prefix_width(
                index,
                recommended_prefix,
                multi && other_index != Some(index),
            );
            prefix
                + UnicodeWidthStr::width(label.as_str())
                + if description.is_empty() {
                    0
                } else {
                    2 + UnicodeWidthStr::width(description.as_str())
                }
        };
        content_lengths.push(length);
        popup_needed = popup_needed.max(length + 6);
    }
    if editor_rows_needed(text_only, editing) > 0 {
        let placeholder =
            UnicodeWidthStr::width(ordinary_question_editor_placeholder(question, text_only))
                + COMPOSER_PROMPT_PREFIX_WIDTH;
        let editor_width = if text_only {
            placeholder
        } else {
            placeholder.max(
                UnicodeWidthStr::width(ordinary_question_editor_label(question))
                    + UnicodeWidthStr::width(ordinary_question_editor_hint(question)),
            )
        };
        content_lengths.push(editor_width);
        popup_needed = popup_needed.max(editor_width + 6);
    }
    if hint_desired > 0 {
        let hint = UnicodeWidthStr::width(USER_QUESTION_HINT);
        content_lengths.push(hint);
        popup_needed = popup_needed.max(hint + 6);
    }
    let preferred_width = popup_needed
        .max(usize::from(floor_width))
        .min(usize::from(cap_width)) as u16;
    // Bounded, content-derived wider candidates: widths at which long
    // lines unwrap to one, two, or three rows, thinned to at most seven
    // intermediate widths plus the preferred width and the cap.
    let mut breaks = std::collections::BTreeSet::new();
    for length in &content_lengths {
        for divisor in [1usize, 2, 3] {
            let candidate = length.div_ceil(divisor) + 6;
            if candidate > usize::from(preferred_width) && candidate < usize::from(cap_width) {
                breaks.insert(candidate as u16);
            }
        }
    }
    let mut intermediate: Vec<u16> = breaks.into_iter().collect();
    if intermediate.len() > 7 {
        let last = intermediate.len() - 1;
        intermediate = (0..7)
            .map(|index| intermediate[index * last / 6])
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
    }
    let mut candidate_widths = vec![preferred_width];
    candidate_widths.extend(intermediate);
    if cap_width > preferred_width {
        candidate_widths.push(cap_width);
    }
    candidate_widths.dedup();
    if candidate_widths.is_empty() {
        candidate_widths.push(cap_width);
    }
    struct Candidate {
        width: u16,
        raw: OrdinaryRawMeasure,
        expl_text_rows: usize,
        expl_total: usize,
        natural_popup_height: u16,
        max_popup_height: u16,
        fits: bool,
        hidden: usize,
        separator_omissions: usize,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    for width in candidate_widths {
        let raw = measure_raw(width);
        let spacer_rows = raw.scroll_separator_rows
            + raw.fixed_title_separator_rows
            + raw.fixed_answer_separator_rows
            + raw.fixed_bottom_separator_rows
            + hint_separator_desired;
        let question_natural =
            raw.lines.len() + spacer_rows + raw.option_rows + raw.editor_rows + hint_desired;
        let max_popup_height = ordinary_max_popup_height(
            area.height,
            ordinary_question_min_inner_rows(&raw, text_only),
        );
        let max_inner = usize::from(max_popup_height.saturating_sub(2));
        let expl_text_rows = panel.map_or(0, |p| {
            explain::panel_text_row_count(p, content_width_at(width))
        });
        let expl_total = if panel.is_none() {
            0
        } else if !has_available_diagram {
            expl_text_rows + diagram_rows_at(width, 0)
        } else {
            let available_natural = max_inner.saturating_sub(question_natural + 1);
            let unconstrained = expl_text_rows + diagram_rows_at(width, usize::from(u16::MAX));
            let fitted_natural = if available_natural > 0 {
                // Find the largest exact fixed point <= available_natural (if any),
                // matching `FitMode::VisualSummary` (3/4 viewport cap).
                let mut v = unconstrained.min(available_natural).max(1);
                for _ in 0..32 {
                    let next = expl_text_rows + diagram_rows_at(width, v);
                    if next == v || next > available_natural {
                        v = next;
                        break;
                    }
                    v = next.max(1);
                }
                (v <= available_natural).then_some(v)
            } else {
                None
            };
            if let Some(natural) = fitted_natural {
                natural
            } else {
                let trial = allocate_ordinary_spaced(
                    &raw,
                    hint_desired,
                    text_only,
                    unconstrained,
                    true,
                    max_inner,
                );
                expl_text_rows + diagram_rows_at(width, usize::from(trial.explanation_text_rows))
            }
        };
        let natural_inner = question_natural + usize::from(expl_total > 0) + expl_total;
        let natural_popup_height = u16::try_from(natural_inner + 2).unwrap_or(u16::MAX);
        let fits = natural_popup_height <= max_popup_height;
        let allocation = allocate_ordinary_spaced(
            &raw,
            hint_desired,
            text_only,
            expl_total,
            has_available_diagram,
            max_inner,
        );
        candidates.push(Candidate {
            width,
            raw,
            expl_text_rows,
            expl_total,
            natural_popup_height,
            max_popup_height,
            fits,
            hidden: allocation.hidden_rows,
            separator_omissions: allocation.separator_omissions,
        });
    }
    // Attached to the task card only while the complete natural content
    // fits in adjacent space at some candidate width; otherwise center
    // using the available screen rather than restricting the explanation.
    let mut anchored_choice: Option<(usize, Rect)> = None;
    if let Some(anchor) = card.filter(|a| a.task_card) {
        for (index, candidate) in candidates.iter().enumerate() {
            if !candidate.fits {
                continue;
            }
            let size = Rect {
                x: 0,
                y: 0,
                width: candidate.width,
                height: candidate.natural_popup_height,
            };
            if let Some(placed) = anchored_popup_rect(area, anchor.card_area, size) {
                anchored_choice = Some((index, placed));
                break;
            }
        }
    }
    let (index, popup) = if let Some(choice) = anchored_choice {
        choice
    } else if let Some(index) = candidates.iter().position(|candidate| candidate.fits) {
        let candidate = &candidates[index];
        (
            index,
            centered_rect(candidate.width, candidate.natural_popup_height, area),
        )
    } else {
        let index = candidates
            .iter()
            .enumerate()
            .min_by_key(|(_, candidate)| {
                (
                    candidate.separator_omissions,
                    candidate.hidden,
                    candidate.width,
                )
            })
            .map_or(0, |(index, _)| index);
        let candidate = &candidates[index];
        (
            index,
            centered_rect(candidate.width, candidate.max_popup_height, area),
        )
    };
    let popup = if card.is_some_and(|a| !a.task_card) {
        anchored_popup_rect(area, card.unwrap().card_area, popup).unwrap_or(popup)
    } else {
        popup
    };
    let candidate = candidates.swap_remove(index);
    let inner_rows = usize::from(popup.height.saturating_sub(2));
    let mut allocation = allocate_ordinary_spaced(
        &candidate.raw,
        hint_desired,
        text_only,
        candidate.expl_total,
        has_available_diagram,
        inner_rows,
    );
    if has_available_diagram {
        let exact_total = candidate.expl_text_rows
            + diagram_rows_at(
                candidate.width,
                usize::from(allocation.explanation_text_rows),
            );
        if exact_total != candidate.expl_total {
            let next = allocate_ordinary_spaced(
                &candidate.raw,
                hint_desired,
                text_only,
                exact_total,
                has_available_diagram,
                inner_rows,
            );
            let next_vp = usize::from(next.explanation_text_rows);
            let next_total = candidate.expl_text_rows + diagram_rows_at(candidate.width, next_vp);
            // Accept the recalculated allocation only when it does not newly
            // overflow without a range row (which can happen at the 3/4 fit
            // boundary where dropping the range row expands the diagram by 1).
            if next.explanation_range_row || next_total <= next_vp {
                allocation = next;
            }
        }
    }
    let raw = candidate.raw;
    let mut lines = raw.lines;
    let mut row_starts = raw.row_starts;
    if allocation.scroll_separator_rows > 0 {
        // A wrapped title's separator scrolls with the title and question
        // as one blank line after the title rows.
        let position = raw.title_line_count.min(lines.len());
        let start = if position > 0 {
            row_starts[position - 1]
        } else {
            (0, 0)
        };
        lines.insert(
            position,
            QuestionWrappedLine {
                text: String::new(),
                muted: false,
            },
        );
        row_starts.insert(position, start);
    }
    OrdinaryQuestionLayout {
        popup,
        title: if raw.title_overflows {
            if raw.permission {
                "Permission"
            } else {
                "Question"
            }
        } else {
            title
        },
        lines,
        row_starts,
        options: raw.options,
        question_height: allocation.question_height,
        editor_height: allocation.editor_height,
        hint_height: allocation.hint_height,
        hint_separator_rows: allocation.hint_separator_rows,
        separation_rows: allocation.separation_rows,
        explanation_text_rows: allocation.explanation_text_rows,
        explanation_range_row: allocation.explanation_range_row,
        title_separator_rows: allocation.title_separator_rows,
        answer_separator_rows: allocation.answer_separator_rows,
        bottom_separator_rows: allocation.bottom_separator_rows,
    }
}

fn editor_rows_needed(text_only: bool, editing: bool) -> u16 {
    if text_only {
        DIALOG_TEXT_BOX_ROWS
    } else if editing {
        1 + DIALOG_TEXT_BOX_ROWS
    } else {
        0
    }
}

fn editor_min_rows(text_only: bool, editor_desired: usize) -> usize {
    if editor_desired == 0 {
        0
    } else if text_only {
        1
    } else {
        2
    }
}

fn ordinary_question_min_inner_rows(raw: &OrdinaryRawMeasure, text_only: bool) -> usize {
    let editor_min = editor_min_rows(text_only, raw.editor_rows);
    let active_control = if raw.editor_rows > 0 {
        editor_min
    } else if raw.spacing_eligible && !raw.has_options {
        // The waiting placeholder is the active answer control.
        1
    } else {
        raw.selected_option_rows
    };
    // Spacing-eligible dialogs with no question body need no prompt row;
    // every other layout keeps the one-row prompt floor. Separators are
    // not part of this true minimum: allocation drops them only below
    // the minimum layout that includes them.
    1.min(raw.lines.len()) + active_control
}

fn ordinary_max_popup_height(area_height: u16, min_inner_rows: usize) -> u16 {
    let screen_limit = if area_height > 2 {
        area_height - 2
    } else {
        area_height
    };
    let minimum = u16::try_from(min_inner_rows.saturating_add(2))
        .unwrap_or(u16::MAX)
        .min(area_height);
    screen_limit.max(minimum)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeparatorVisibility {
    All,
    TitleAndAnswer,
    AnswerOnly,
    None,
}

/// Allocation for spacing-eligible questions and permission dialogs.
/// Separators are retained while the configured answer layout and the
/// separators themselves fit; long question text (and secondary
/// explanation rows) shrink first. Permission dialogs keep all choices
/// visible ahead of their blank rows. Under tight height the bottom
/// separator drops before inner separators or multi-select hint framing.
/// Separator omissions are reported separately from hidden content rows.
fn allocate_ordinary_spaced(
    raw: &OrdinaryRawMeasure,
    hint_desired: usize,
    text_only: bool,
    expl_total: usize,
    has_available_diagram: bool,
    inner_rows: usize,
) -> OrdinaryAllocation {
    let to_u16 = |value: usize| u16::try_from(value).unwrap_or(u16::MAX);
    let prompt_content = raw.lines.len();
    let title_count = raw.title_line_count;
    let question_count = raw.question_line_count;
    let wrapped = raw.title_overflows;
    let fixed_title_natural = raw.fixed_title_separator_rows;
    let fixed_answer_natural = if raw.answer_present {
        raw.fixed_answer_separator_rows
    } else {
        0
    };
    let fixed_bottom_natural = if raw.answer_present {
        raw.fixed_bottom_separator_rows
    } else {
        0
    };
    let scroll_sep_natural = raw.scroll_separator_rows;
    let scroll_is_title_sep = wrapped && question_count > 0;
    let option_natural = raw.option_rows;
    let editor_desired = raw.editor_rows;
    let editor_min = editor_min_rows(text_only, editor_desired);
    let active_rows = raw.selected_option_rows;
    let active_min = if editor_desired > 0 {
        editor_min
    } else if raw.has_options {
        active_rows
    } else {
        1
    };
    // Permission dialogs keep every choice visible ahead of any blank row.
    let sep_answer_min = if raw.permission {
        if editor_desired > 0 {
            editor_min
        } else if raw.has_options {
            option_natural
        } else {
            1
        }
    } else {
        active_min
    };
    let separation_natural = usize::from(expl_total > 0);
    let hint_sep_natural = usize::from(hint_desired > 0);
    let prompt_total_natural = prompt_content + scroll_sep_natural;
    let fixed_natural = fixed_title_natural + fixed_answer_natural + fixed_bottom_natural;
    let base_min_scroll = if wrapped && question_count > 0 {
        title_count + 1
    } else if question_count == 0 && !wrapped {
        0
    } else if question_count == 0 {
        title_count
    } else {
        1.min(prompt_content)
    };
    let min_scroll_both = base_min_scroll + scroll_sep_natural;
    let min_scroll_answer = base_min_scroll
        + if scroll_is_title_sep {
            0
        } else {
            scroll_sep_natural
        };
    let all_q = min_scroll_both
        + fixed_title_natural
        + fixed_answer_natural
        + fixed_bottom_natural
        + sep_answer_min;
    let title_and_answer_q =
        min_scroll_both + fixed_title_natural + fixed_answer_natural + sep_answer_min;
    let answer_q = min_scroll_answer + fixed_answer_natural + sep_answer_min;
    let none_q = base_min_scroll + active_min;
    let all_q_with_hint = all_q + hint_sep_natural + hint_desired;
    let vis_counts = |vis: SeparatorVisibility| -> (usize, usize, usize, usize) {
        match vis {
            SeparatorVisibility::All => (
                fixed_title_natural,
                fixed_answer_natural,
                fixed_bottom_natural,
                scroll_sep_natural,
            ),
            SeparatorVisibility::TitleAndAnswer => (
                fixed_title_natural,
                fixed_answer_natural,
                0,
                scroll_sep_natural,
            ),
            SeparatorVisibility::AnswerOnly => (
                0,
                fixed_answer_natural,
                0,
                if scroll_is_title_sep {
                    0
                } else {
                    scroll_sep_natural
                },
            ),
            SeparatorVisibility::None => (0, 0, 0, 0),
        }
    };
    let choose_vis = |budget: usize| -> SeparatorVisibility {
        if budget >= all_q_with_hint {
            SeparatorVisibility::All
        } else if budget >= title_and_answer_q {
            SeparatorVisibility::TitleAndAnswer
        } else if budget >= answer_q {
            SeparatorVisibility::AnswerOnly
        } else {
            SeparatorVisibility::None
        }
    };
    let omissions = |vis: SeparatorVisibility, hint_sep: usize| -> usize {
        let (fixed_title, fixed_answer, fixed_bottom, scroll_sep) = vis_counts(vis);
        (fixed_title_natural - fixed_title)
            + (fixed_answer_natural - fixed_answer)
            + (fixed_bottom_natural - fixed_bottom)
            + (scroll_sep_natural - scroll_sep)
            + (hint_sep_natural - hint_sep)
    };
    // Returns (question_height, editor_height, hint_height, hint_sep_rows,
    // used, hidden) where `used` counts every row of the question section
    // including fixed separators and hint framing, and `hidden` counts only
    // content rows.
    let allocate_q = |budget: usize,
                      vis: SeparatorVisibility|
     -> (u16, u16, u16, usize, usize, usize) {
        let (fixed_title, fixed_answer, fixed_bottom, scroll_sep) = vis_counts(vis);
        let fixed = fixed_title + fixed_answer + fixed_bottom;
        let prompt_total = prompt_content + scroll_sep;
        let prompt_min = match vis {
            SeparatorVisibility::All | SeparatorVisibility::TitleAndAnswer => min_scroll_both,
            SeparatorVisibility::AnswerOnly => min_scroll_answer,
            SeparatorVisibility::None => base_min_scroll,
        };
        let answer_min = if matches!(vis, SeparatorVisibility::None) {
            active_min
        } else {
            sep_answer_min
        };
        let (hint, hint_sep) = if hint_desired > 0
            && budget >= prompt_min + fixed + answer_min + hint_sep_natural + hint_desired
        {
            (hint_desired, hint_sep_natural)
        } else if hint_desired > 0 && budget >= prompt_min + fixed + answer_min + hint_desired {
            (hint_desired, 0)
        } else {
            (0, 0)
        };
        let remaining = budget.saturating_sub(hint + hint_sep);
        let (prompt, editor, options_used) =
            if remaining >= prompt_total + fixed + option_natural + editor_desired {
                (prompt_total, editor_desired, option_natural)
            } else {
                let after_fixed = remaining.saturating_sub(fixed + option_natural + editor_desired);
                if after_fixed >= prompt_min {
                    (
                        after_fixed.min(prompt_total),
                        editor_desired,
                        option_natural,
                    )
                } else {
                    let prompt = prompt_min
                        .min(remaining.saturating_sub(fixed))
                        .min(prompt_total);
                    let avail = remaining.saturating_sub(fixed + prompt);
                    let editor = if editor_desired == 0 {
                        0
                    } else if avail >= editor_min.saturating_add(active_rows) {
                        editor_desired.min(avail.saturating_sub(active_rows))
                    } else {
                        editor_desired.min(avail)
                    };
                    let options_used =
                        option_natural.min(remaining.saturating_sub(fixed + prompt + editor));
                    (prompt, editor, options_used)
                }
            };
        let used = prompt + fixed + options_used + editor + hint_sep + hint;
        let visible_content = if prompt > title_count {
            prompt.saturating_sub(scroll_sep)
        } else {
            prompt
        }
        .min(prompt_content);
        let hidden = prompt_content.saturating_sub(visible_content)
            + option_natural.saturating_sub(options_used)
            + editor_desired.saturating_sub(editor)
            + hint_desired.saturating_sub(hint);
        (
            to_u16(prompt),
            to_u16(editor),
            to_u16(hint),
            hint_sep,
            used,
            hidden,
        )
    };
    let make = |vis: SeparatorVisibility,
                budget: usize,
                separation_rows: usize,
                explanation_text_rows: usize,
                explanation_range_row: bool,
                extra_hidden: usize|
     -> OrdinaryAllocation {
        let (question_height, editor_height, hint_height, hint_sep, _used, hidden) =
            allocate_q(budget, vis);
        let (fixed_title, fixed_answer, fixed_bottom, scroll_sep) = vis_counts(vis);
        OrdinaryAllocation {
            question_height,
            editor_height,
            hint_height,
            hint_separator_rows: to_u16(hint_sep),
            separation_rows: to_u16(separation_rows),
            explanation_text_rows: to_u16(explanation_text_rows),
            explanation_range_row,
            hidden_rows: hidden + extra_hidden,
            title_separator_rows: to_u16(fixed_title),
            answer_separator_rows: to_u16(fixed_answer),
            scroll_separator_rows: to_u16(scroll_sep),
            bottom_separator_rows: to_u16(fixed_bottom),
            separator_omissions: omissions(vis, hint_sep),
        }
    };
    let natural_q = prompt_total_natural
        + fixed_natural
        + option_natural
        + editor_desired
        + hint_sep_natural
        + hint_desired;
    if natural_q + separation_natural + expl_total <= inner_rows {
        return make(
            SeparatorVisibility::All,
            natural_q,
            separation_natural,
            expl_total,
            false,
            0,
        );
    }
    if expl_total == 0 {
        let vis = choose_vis(inner_rows);
        return make(vis, inner_rows, 0, 0, false, 0);
    }
    let reserve_text = if has_available_diagram {
        let target = (inner_rows / 2).max(4);
        let max_for = |q_min: usize| {
            let avail = inner_rows.saturating_sub(q_min + separation_natural);
            if expl_total <= avail {
                expl_total
            } else {
                avail.saturating_sub(1)
            }
        };
        let max_with_all = max_for(all_q_with_hint);
        let max_with_ta = max_for(title_and_answer_q);
        // Preserve `SeparatorVisibility::All` whenever it can still reserve at
        // least 3 explanation rows; only drop the bottom separator when tighter.
        let cap = if max_with_all >= 3 {
            max_with_all
        } else {
            max_with_ta.max(3)
        };
        expl_total.min(target.min(cap))
    } else {
        expl_total.min(3)
    };
    let reserve = reserve_text + usize::from(expl_total > reserve_text);
    let split_vis = if inner_rows >= all_q_with_hint + separation_natural + reserve {
        Some(SeparatorVisibility::All)
    } else if inner_rows >= title_and_answer_q + separation_natural + reserve {
        Some(SeparatorVisibility::TitleAndAnswer)
    } else {
        None
    };
    if let Some(vis) = split_vis {
        let question_budget = inner_rows - separation_natural - reserve;
        let (_, _, _, _, used, _) = allocate_q(question_budget, vis);
        let unused = question_budget.saturating_sub(used);
        let explanation_text = (reserve_text + unused).min(expl_total);
        return make(
            vis,
            question_budget,
            separation_natural,
            explanation_text,
            expl_total > explanation_text,
            expl_total.saturating_sub(explanation_text),
        );
    }
    // Extreme terminals: the bottom separator is already dropped; preserve
    // the best remaining minimum layout (inner separators first), drop the
    // explanation separation row, and give the rest to the explanation.
    // Keep the range row only when a text row remains.
    let (vis, question_budget) = if inner_rows >= title_and_answer_q {
        (SeparatorVisibility::TitleAndAnswer, title_and_answer_q)
    } else if inner_rows >= answer_q {
        (SeparatorVisibility::AnswerOnly, answer_q)
    } else {
        (SeparatorVisibility::None, none_q.min(inner_rows))
    };
    let (_, _, _, _, used, _) = allocate_q(question_budget, vis);
    let explanation_rows = inner_rows.saturating_sub(used);
    let (explanation_text, explanation_range_row) = if expl_total <= explanation_rows {
        (expl_total, false)
    } else if explanation_rows >= 2 {
        (explanation_rows - 1, true)
    } else {
        (explanation_rows, false)
    };
    make(
        vis,
        question_budget,
        0,
        explanation_text,
        explanation_range_row,
        expl_total.saturating_sub(explanation_text),
    )
}

pub(in crate::tui) fn render_dialog_text_box(
    frame: &mut Frame<'_>,
    area: Rect,
    edit: &DialogTextEditState,
    placeholder: Option<&str>,
    palette: ThemePalette,
) -> Option<Position> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let prefix_width = COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let text_width = area.width.saturating_sub(prefix_width).max(1) as usize;
    let viewport = dialog_text_viewport_at(&edit.text, text_width, edit.cursor);
    let box_style = Style::default().bg(palette.composer_bg);
    let text_style = palette.composer_style();
    let hint_style = palette.composer_hint_style();
    let height = DIALOG_TEXT_BOX_ROWS.min(area.height);
    let first_row = (viewport.cursor_row + 1).saturating_sub(usize::from(height));
    for row_index in 0..height {
        let viewport_row = first_row + usize::from(row_index);
        let mut spans = Vec::new();
        if viewport_row == viewport.marker_row {
            spans.push(Span::styled(" ", box_style));
            spans.push(Span::styled("> ", palette.composer_accent_style()));
        } else {
            spans.push(Span::styled(
                " ".repeat(COMPOSER_PROMPT_PREFIX_WIDTH),
                box_style,
            ));
        }
        if edit.text.is_empty()
            && let Some(placeholder) = placeholder
            && viewport_row == viewport.cursor_row
        {
            spans.push(Span::styled(placeholder.to_owned(), hint_style));
        } else {
            spans.push(Span::styled(
                viewport.rows[viewport_row].clone(),
                text_style,
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(box_style),
            Rect {
                x: area.x,
                y: area.y.saturating_add(row_index),
                width: area.width,
                height: 1,
            },
        );
    }
    if composer_caret_visible(edit.caret_epoch, Instant::now()) {
        let x = area
            .x
            .saturating_add(prefix_width)
            .saturating_add(viewport.cursor_col as u16)
            .min(area.x.saturating_add(area.width.saturating_sub(1)));
        let y = area
            .y
            .saturating_add((viewport.cursor_row - first_row) as u16);
        return Some(Position::new(x, y));
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DialogTextEditKeyAction {
    Submit,
    Edited,
    Ignored,
}

pub(in crate::tui) fn handle_dialog_text_edit_key(
    edit: &mut DialogTextEditState,
    key: KeyEvent,
) -> DialogTextEditKeyAction {
    match key.code {
        KeyCode::Enter if key.modifiers == KeyModifiers::SHIFT => {
            edit.insert_newline_at_cursor();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::Enter if key.modifiers.is_empty() => DialogTextEditKeyAction::Submit,
        KeyCode::Backspace => {
            edit.backspace_at_cursor();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::Delete => {
            edit.delete_at_cursor();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::Left => {
            edit.move_cursor_left();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::Right => {
            edit.move_cursor_right();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::Home => {
            edit.move_cursor_home();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::End => {
            edit.move_cursor_end();
            DialogTextEditKeyAction::Edited
        }
        KeyCode::Char(ch) if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT => {
            edit.insert_char_at_cursor(ch);
            DialogTextEditKeyAction::Edited
        }
        _ => DialogTextEditKeyAction::Ignored,
    }
}

pub(in crate::tui) fn handle_dialog_text_edit_paste(edit: &mut DialogTextEditState, text: &str) {
    let text = normalize_multiline_paste(text);
    edit.insert_str_at_cursor(&text);
}

fn question_option_marker(index: usize) -> String {
    format!("{}.", index + 1)
}

#[derive(Debug, Clone, Copy)]
struct QuestionOptionLayout {
    width: usize,
    description_column: usize,
    description_width: usize,
    recommended_marker: Option<&'static str>,
    recommended_marker_prefix_width: usize,
}

fn question_option_layout(
    options: &[UserQuestionOption],
    width: u16,
    icon_mode: IconMode,
    multi: bool,
    other_index: Option<usize>,
) -> QuestionOptionLayout {
    let width = usize::from(width);
    let recommended_marker = options
        .iter()
        .any(user_question_option_is_recommended)
        .then(|| question_option_recommended_marker(icon_mode));
    let recommended_marker_prefix_width = recommended_marker
        .map(|marker| UnicodeWidthStr::width(marker) + 1)
        .unwrap_or(0);
    let widest_prefix = options
        .iter()
        .enumerate()
        .filter_map(|(index, option)| {
            let description = sanitized_user_question_description(&option.description);
            if description.is_empty() {
                return None;
            }
            let label = sanitized_user_question_label(&option.label);
            Some(question_option_prefix_width(
                index,
                &label,
                recommended_marker_prefix_width,
                multi && other_index != Some(index),
            ))
        })
        .max()
        .unwrap_or(0);
    let minimum_description_width = width.saturating_div(3).clamp(8, 24).min(width);
    let description_column = widest_prefix.min(width.saturating_sub(minimum_description_width));
    QuestionOptionLayout {
        width,
        description_column,
        description_width: width.saturating_sub(description_column),
        recommended_marker,
        recommended_marker_prefix_width,
    }
}

fn question_option_label_lines(
    index: usize,
    label: &str,
    has_checkbox: bool,
    layout: QuestionOptionLayout,
) -> Vec<String> {
    let prefix = question_option_marker_prefix_width(
        index,
        layout.recommended_marker_prefix_width,
        has_checkbox,
    );
    dialog_wrap_plain_lines(label, layout.width.saturating_sub(prefix))
}

fn question_option_lines(
    index: usize,
    option: &UserQuestionOption,
    selected: bool,
    checkbox: Option<bool>,
    palette: ThemePalette,
    layout: QuestionOptionLayout,
) -> Vec<Line<'static>> {
    let selected_style = question_option_selected_style(palette);
    let marker_style = if selected {
        selected_style
    } else {
        Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD)
    };
    let label_style = if selected {
        selected_style
    } else {
        Style::default().fg(palette.warning)
    };
    let description_style = if selected {
        selected_style
    } else {
        palette.text_style()
    };
    let label = sanitized_user_question_label(&option.label);
    let description = sanitized_user_question_description(&option.description);
    let mut spans = vec![
        Span::styled(if selected { "> " } else { "  " }, marker_style),
        Span::styled(question_option_marker(index), marker_style),
        Span::styled(" ", label_style),
    ];
    let has_checkbox = checkbox.is_some();
    if let Some(checked) = checkbox {
        spans.push(Span::styled(
            if checked { "[x] " } else { "[ ] " },
            label_style,
        ));
    }
    if let Some(recommended_marker) = layout.recommended_marker {
        if user_question_option_is_recommended(option) {
            let recommended_marker_style = if selected {
                selected_style
            } else {
                Style::default().fg(palette.accent)
            };
            spans.push(Span::styled(
                recommended_marker.to_owned(),
                recommended_marker_style,
            ));
        } else {
            spans.push(Span::styled(
                " ".repeat(UnicodeWidthStr::width(recommended_marker)),
                label_style,
            ));
        }
        spans.push(Span::styled(" ", label_style));
    }
    let marker_width = question_option_marker_prefix_width(
        index,
        layout.recommended_marker_prefix_width,
        has_checkbox,
    );
    let (body_lines, indent) = if description.is_empty() {
        (
            question_option_label_lines(index, &label, has_checkbox, layout),
            marker_width,
        )
    } else {
        let label_width = layout
            .description_column
            .saturating_sub(marker_width)
            .saturating_sub(2);
        let label = truncate_display_width(&label, label_width);
        spans.push(Span::styled(label, label_style));
        spans.push(Span::styled(": ", label_style));
        let used = usize::from(spans_width(&spans));
        if layout.description_column > used {
            spans.push(Span::styled(
                " ".repeat(layout.description_column - used),
                label_style,
            ));
        }
        (
            question_option_description_lines(&description, layout),
            layout.description_column,
        )
    };
    let mut body_lines = body_lines.into_iter();
    if let Some(first) = body_lines.next() {
        spans.push(Span::styled(first, description_style));
    }
    let mut lines = vec![Line::from(spans)];
    lines.extend(body_lines.map(|line| {
        Line::from(vec![
            Span::styled(" ".repeat(indent), description_style),
            Span::styled(line, description_style),
        ])
    }));
    lines
}

fn question_option_selected_style(palette: ThemePalette) -> Style {
    Style::default()
        .fg(palette.selection_bg)
        .add_modifier(Modifier::BOLD)
}

fn question_option_description_lines(
    description: &str,
    layout: QuestionOptionLayout,
) -> Vec<String> {
    wrap_display_lines(description, layout.description_width.max(1), 3)
}

fn question_option_prefix_width(
    index: usize,
    label: &str,
    recommended_marker_prefix_width: usize,
    has_checkbox: bool,
) -> usize {
    question_option_marker_prefix_width(index, recommended_marker_prefix_width, has_checkbox)
        + UnicodeWidthStr::width(label)
        + 2
}

fn question_option_marker_prefix_width(
    index: usize,
    recommended_marker_prefix_width: usize,
    has_checkbox: bool,
) -> usize {
    2 + UnicodeWidthStr::width(question_option_marker(index).as_str())
        + 1
        + usize::from(has_checkbox) * 4
        + recommended_marker_prefix_width
}

fn question_option_recommended_marker(icon_mode: IconMode) -> &'static str {
    match icon_mode {
        IconMode::Ascii => "*",
        IconMode::Unicode | IconMode::Nerd => "★",
    }
}

fn wrap_display_lines(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    if text.trim().is_empty() || max_lines == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut remaining = text.trim().to_owned();
    while !remaining.is_empty() && lines.len() < max_lines {
        if UnicodeWidthStr::width(remaining.as_str()) <= width {
            lines.push(remaining);
            break;
        }
        if lines.len() + 1 == max_lines {
            lines.push(truncate_display_width(&remaining, width));
            break;
        }
        let (line, rest) = take_display_prefix(&remaining, width);
        lines.push(line);
        remaining = rest.trim_start().to_owned();
    }
    lines
}

fn take_display_prefix(text: &str, max_width: usize) -> (String, String) {
    if max_width == 0 {
        return (String::new(), text.to_owned());
    }
    let chars = dialog_wrap_chars(text);
    if chars.is_empty() {
        return (String::new(), String::new());
    }
    let line_break = dialog_wrap_next_break(&chars, 0, max_width);
    let row_end = line_break.row_end.min(chars.len());
    let next_start = line_break.next_start.min(chars.len());
    let split_at = byte_index_for_char_column(text, row_end);
    let rest_at = byte_index_for_char_column(text, next_start);
    (
        text[..split_at].trim_end().to_owned(),
        text[rest_at..].to_owned(),
    )
}

pub(in crate::tui) fn render_dialog_backdrop(
    frame: &mut Frame<'_>,
    area: Rect,
    popup: Rect,
    palette: ThemePalette,
    icon_mode: IconMode,
    anchor: Option<&DialogAnchor>,
) {
    let mut exclusions = vec![popup];
    let connector_rects = anchor
        .map(|anchor| dialog_connector_rects(anchor.card_area, popup))
        .unwrap_or_default();
    if let Some(anchor) = anchor {
        exclusions.push(anchor.card_area);
    }
    exclusions.extend(connector_rects.iter().copied());
    render_modal_backdrop(frame, area, &exclusions, palette);
    if let Some(anchor) = anchor {
        render_dialog_connector(frame.buffer_mut(), &connector_rects, anchor, icon_mode);
    }
}

fn render_modal_backdrop(
    frame: &mut Frame<'_>,
    area: Rect,
    exclusions: &[Rect],
    palette: ThemePalette,
) {
    let x_end = area.x.saturating_add(area.width);
    let y_end = area.y.saturating_add(area.height);
    let buffer = frame.buffer_mut();
    for y in area.y..y_end {
        for x in area.x..x_end {
            if exclusions.iter().any(|rect| point_in_rect(x, y, *rect)) {
                continue;
            }
            let cell = &mut buffer[(x, y)];
            cell.fg = palette.muted;
            cell.modifier.insert(Modifier::DIM);
        }
    }
}

fn live_user_question_dialog_for(app: &TuiApp, task_key: TaskKey) -> Option<UserQuestionDialog> {
    let active = app.active_tasks.get(&task_key)?;
    let task_id = active.task_id?;
    let question = active.pending_live_question.as_ref()?;
    if app
        .dismissed_user_questions
        .contains(&UserQuestionKey::question(
            task_id,
            question.step_id.clone(),
        ))
    {
        return None;
    }
    Some(UserQuestionDialog {
        failed_git: false,
        failed_plan: false,
        finish_without_patch: false,
        explain: question.explain.clone(),
        key: UserQuestionKey::question(task_id, question.step_id.clone()),
        question_path: None,
        task_id,
        step_id: question.step_id.clone(),
        question: question.question.clone(),
        presentation: UserQuestionPresentation::Question,
        options: question.options.clone(),
        checkpoint_body: None,
        ui_preview_summary: None,
        live_task_key: Some(task_key),
        question_kind: Some(question.kind),
        restored_indices: question.restored_indices.clone(),
    })
}

fn live_user_question_dialog_for_key(
    app: &TuiApp,
    key: &UserQuestionKey,
) -> Option<UserQuestionDialog> {
    app.active_tasks
        .keys()
        .copied()
        .filter_map(|task_key| live_user_question_dialog_for(app, task_key))
        .find(|dialog| dialog.key == *key)
}

fn persisted_waiting_question_value(run: &RecentTask, step_id: &str) -> Option<serde_json::Value> {
    crate::tui::projections::record_projection_load();
    let question_path = run
        .metadata
        .step(step_id)?
        .pending_question
        .as_deref()
        .map(|path| run.task_dir.join(path))?;
    read_json(question_path).ok()
}

fn question_presentation_from_value(value: &serde_json::Value) -> UserQuestionPresentation {
    value
        .get("presentation")
        .cloned()
        .map(serde_json::from_value::<UserQuestionPresentation>)
        .transpose()
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn queued_question_output_schema_title(value: &serde_json::Value) -> Option<&str> {
    value
        .get("output_schema")
        .and_then(|schema| schema.get("title"))
        .and_then(serde_json::Value::as_str)
}

fn actionable_blocked_checkpoint_presentation(
    app: &TuiApp,
    run: &RecentTask,
) -> Option<(String, UserQuestionPresentation)> {
    match app.actionable_blocked_task_recovery_in_memory(run)? {
        ActionableBlockedTaskRecovery::Checkpoint {
            step_id,
            presentation,
        } => Some((step_id, presentation)),
        ActionableBlockedTaskRecovery::AutomaticPlanSplit
        | ActionableBlockedTaskRecovery::Dependency
        | ActionableBlockedTaskRecovery::PreExecution
        | ActionableBlockedTaskRecovery::GitConflictRecovery { .. }
        | ActionableBlockedTaskRecovery::StaleHeadReplay { .. }
        | ActionableBlockedTaskRecovery::LifecycleRefreshReplayFailure { .. }
        | ActionableBlockedTaskRecovery::LiveAnswerChannelClosed { .. }
        | ActionableBlockedTaskRecovery::PatchCaptureCleanup { .. } => None,
    }
}

fn blocked_checkpoint_question(
    run: &RecentTask,
    step_id: &str,
    presentation: &UserQuestionPresentation,
    finish_without_patch: bool,
) -> String {
    let block_reason = run
        .metadata
        .step(step_id)
        .and_then(|step| step.error.as_deref())
        .unwrap_or("This task is blocked.");
    let mut question = match presentation {
        UserQuestionPresentation::PlanApproval { plan_step } if plan_step == "replan" => {
            "Replan approval was stopped. Continue to accept the revision, retry it, or keep the task blocked.".to_owned()
        }
        UserQuestionPresentation::PlanApproval { .. } => {
            "Plan approval was stopped. Continue to accept the plan, retry it, or keep the task blocked."
                .to_owned()
        }
        UserQuestionPresentation::ReviewApproval { .. } => {
            "Review blocked the workflow. Continue to accept it, request rework, or keep the task blocked."
                .to_owned()
        }
        UserQuestionPresentation::Checkpoint { .. } if finish_without_patch => {
            crate::task_runner::NO_CHANGE_QUESTION.to_owned()
        }
        UserQuestionPresentation::Checkpoint { .. } => {
            "Checkpoint was stopped. Continue to accept the artifact, retry it, or keep the task blocked."
                .to_owned()
        }
        UserQuestionPresentation::Failure { .. } if run.metadata.runtime_graph().is_some_and(|g| crate::task_runner::is_git_tool_step(&g, step_id)) => crate::task_runner::GIT_FAILURE_ACTION.into(),
        UserQuestionPresentation::Failure { .. } if run.metadata.runtime_graph().is_some_and(|g| crate::task_runner::is_workflow_plan_checkpoint_step(&g, step_id)) => format!(
            "Step failed: {block_reason}\nRetry it or keep the task blocked."
        ),
        UserQuestionPresentation::Failure { .. } => format!(
            "Step failed: {block_reason}\nContinue to skip it, retry it, or keep the task blocked."
        ),
        UserQuestionPresentation::ConflictScopeApproval { .. } => "Review the extra changes to continue, retry or keep the task blocked.".to_owned(),
        UserQuestionPresentation::GitConflictResolution { .. } => {
            "Conflict resolution was stopped. Continue to accept it or keep the task blocked."
                .to_owned()
        }
        UserQuestionPresentation::Question => "This task is blocked.".to_owned(),
    };
    if let Some(error) = &run.metadata.worktree_recovery_error {
        question.push_str(&format!("\nWorktree recovery failed: {error}"));
    }
    question
}

fn checkpoint_artifact_path(run: &RecentTask, step_id: &str) -> Utf8PathBuf {
    run.metadata
        .step(step_id)
        .and_then(|step| step.artifact.as_deref())
        .filter(|artifact| !artifact.trim().is_empty())
        .map(|artifact| run.task_dir.join(artifact))
        .unwrap_or_else(|| run.task_dir.join("missing-execution-artifact"))
}

fn checkpoint_artifact_text(path: &Utf8Path) -> Option<CheckpointBody> {
    crate::tui::projections::record_projection_load();
    let is_json = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
    if is_json {
        return read_json::<serde_json::Value>(path)
            .ok()
            .and_then(|value| serde_json::to_string_pretty(&value).ok())
            .map(CheckpointBody::Text);
    }
    fs::read_to_string(path).ok().map(CheckpointBody::Markdown)
}

fn failure_checkpoint_body_text(run: &RecentTask, step_id: &str, question: &str) -> String {
    crate::tui::projections::record_projection_load();
    let mut body = format!("Step: {}\n", step_display_name(step_id));
    if let Some(error) = run
        .metadata
        .step(step_id)
        .and_then(|step| step.error.as_deref())
        .map(str::trim)
        .filter(|error| !error.is_empty())
    {
        body.push_str("\nError:\n");
        body.push_str(error);
        body.push('\n');
    }
    if !question.trim().is_empty() {
        body.push_str("\nAction:\n");
        body.push_str(question.trim());
        body.push('\n');
    }
    for (label, file_name) in [("Stdout", "stdout.log"), ("Stderr", "stderr.log")] {
        let Some(path) = run
            .metadata
            .latest_step_execution(step_id)
            .map(|execution| run.task_dir.join(&execution.execution_dir).join(file_name))
        else {
            continue;
        };
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        body.push('\n');
        body.push_str(label);
        body.push_str(":\n");
        body.push_str(text);
        body.push('\n');
    }
    body
}

fn user_question_key(question: &UserQuestionDialog) -> UserQuestionKey {
    question.key.clone()
}

pub(in crate::tui) fn user_question_presentation_label(
    presentation: &UserQuestionPresentation,
    has_active_tasks: bool,
) -> &'static str {
    match presentation {
        UserQuestionPresentation::Question => "Question",
        UserQuestionPresentation::Checkpoint { .. } => "Workflow Checkpoint",
        UserQuestionPresentation::PlanApproval { plan_step } if plan_step == "replan" => {
            if has_active_tasks {
                "Replan"
            } else {
                "Replan Checkpoint"
            }
        }
        UserQuestionPresentation::PlanApproval { .. } if has_active_tasks => "Plan",
        UserQuestionPresentation::PlanApproval { .. } => "Plan Checkpoint",
        UserQuestionPresentation::ReviewApproval { .. } => "Review Checkpoint",
        UserQuestionPresentation::Failure { .. } => "Step Failure",
        UserQuestionPresentation::ConflictScopeApproval { .. } => "Review Extra Changes",
        UserQuestionPresentation::GitConflictResolution { .. } => "Conflict Resolution",
    }
}

fn modal_notice_kind_for_question(question: &UserQuestionDialog) -> ModalDialogNoticeKind {
    match question.presentation {
        UserQuestionPresentation::Question
            if !matches!(
                question.question_kind,
                Some(
                    HarnessQuestionKind::CodexAppServerApproval
                        | HarnessQuestionKind::AcpPermission
                )
            ) =>
        {
            ModalDialogNoticeKind::Question
        }
        _ => ModalDialogNoticeKind::Approval,
    }
}

fn modal_dialog_reveal_target_for_question(
    question: &UserQuestionDialog,
) -> ModalDialogRevealTarget {
    question
        .key
        .codex_session_identity()
        .map(|(tab_id, _)| ModalDialogRevealTarget::CodexSession(tab_id))
        .unwrap_or(ModalDialogRevealTarget::Dashboard)
}

fn approval_presentation_supports_retry(presentation: &UserQuestionPresentation) -> bool {
    !matches!(
        presentation,
        UserQuestionPresentation::GitConflictResolution { .. }
    )
}

fn approval_question_supports_view_diffs(question: &UserQuestionDialog) -> bool {
    matches!(
        (&question.presentation, question.checkpoint_body.as_ref()),
        (
            UserQuestionPresentation::Checkpoint { .. },
            Some(CheckpointBody::Implementation(result, _))
        ) if !implementation_changed_files(result).is_empty()
    )
}

pub(super) fn approval_question_supports_preview_ui(question: &UserQuestionDialog) -> bool {
    match (&question.presentation, question.checkpoint_body.as_ref()) {
        (
            UserQuestionPresentation::Checkpoint { .. },
            Some(CheckpointBody::Implementation(result, _)),
        ) => !implementation_changed_files(result).is_empty(),
        (UserQuestionPresentation::ReviewApproval { .. }, Some(CheckpointBody::Review(_))) => true,
        (UserQuestionPresentation::Checkpoint { .. }, Some(CheckpointBody::CommitMessage(_))) => {
            true
        }
        _ => false,
    }
}

fn implementation_changed_files(result: &ImplementationResult) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut paths = Vec::new();
    for path in &result.changed_files {
        let path = path.trim();
        if path.is_empty() || !seen.insert(path.to_owned()) {
            continue;
        }
        paths.push(path.to_owned());
    }
    paths
}

fn review_checklist(question: &UserQuestionDialog) -> Option<&ReviewCheckpoint> {
    match (&question.presentation, question.checkpoint_body.as_ref()) {
        (UserQuestionPresentation::ReviewApproval { .. }, Some(CheckpointBody::Review(review)))
            if !review.artifact.blockers.is_empty() =>
        {
            Some(review)
        }
        _ => None,
    }
}

fn approval_button_label(question: &UserQuestionDialog, button: ApprovalButton) -> &str {
    match button {
        ApprovalButton::RunSubtasks => question
            .plan()
            .map_or("Run subtasks", |p| p.run_label.as_str()),
        ApprovalButton::Continue
            if matches!(
                question.presentation,
                UserQuestionPresentation::ConflictScopeApproval { .. }
            ) =>
        {
            "[ Approve ]"
        }
        ApprovalButton::Continue if matches!(&question.presentation, UserQuestionPresentation::Failure { step } if step == "replan") => {
            "[ Use original plan ]"
        }
        ApprovalButton::Continue if question.plan().is_some_and(|p| p.replan_eligible) => {
            "[ Continue to Replan ]"
        }
        ApprovalButton::Continue if question.finish_without_patch => "[ Finish without patch ]",
        ApprovalButton::Continue => APPROVAL_CONTINUE_LABEL,
        ApprovalButton::ViewDiffs => APPROVAL_VIEW_DIFFS_LABEL,
        ApprovalButton::PreviewUi => APPROVAL_PREVIEW_UI_LABEL,
        ApprovalButton::VisualSummary => APPROVAL_VISUAL_SUMMARY_LABEL,
        ApprovalButton::Retry if review_checklist(question).is_some() => "[ Rework ]",
        ApprovalButton::Block if review_checklist(question).is_some() => "[ Block ]",
        ApprovalButton::Retry => APPROVAL_RETRY_LABEL,
        ApprovalButton::Block => APPROVAL_BLOCK_LABEL,
    }
}

fn approval_question_display_text(question: &str) -> std::borrow::Cow<'_, str> {
    if !question.contains("block the workflow") && !question.contains("block the task") {
        return std::borrow::Cow::Borrowed(question);
    }
    std::borrow::Cow::Owned(
        question
            .replace("block the workflow", "stop the workflow")
            .replace("block the task", "stop the task"),
    )
}

fn approval_button_base_style(button: ApprovalButton, palette: ThemePalette) -> Style {
    match button {
        ApprovalButton::Continue => primary_dialog_button_style(palette),
        ApprovalButton::RunSubtasks
        | ApprovalButton::ViewDiffs
        | ApprovalButton::PreviewUi
        | ApprovalButton::VisualSummary => Style::default().fg(palette.accent),
        ApprovalButton::Retry => Style::default().fg(palette.warning),
        ApprovalButton::Block => Style::default().fg(palette.error),
    }
}

fn holds_user_question_option_for_feedback(kind: Option<HarnessQuestionKind>) -> bool {
    !matches!(
        kind,
        Some(
            HarnessQuestionKind::CodexAppServerApproval
                | HarnessQuestionKind::AcpPermission
                | HarnessQuestionKind::AcpForm
                | HarnessQuestionKind::AcpFormQuestion { .. }
        )
    )
}

fn codex_generated_free_text_option(
    kind: Option<HarnessQuestionKind>,
    option: &UserQuestionOption,
) -> bool {
    if kind != Some(HarnessQuestionKind::CodexAppServerUserInput) {
        return false;
    }
    let label = sanitized_user_question_label(&option.label);
    let description = sanitized_user_question_description(&option.description);
    (label == "Answer" && description == USER_QUESTION_NOTES_DESCRIPTION)
        || (label == NONE_OF_THE_ABOVE_LABEL
            && !option.recommended
            && (description == USER_QUESTION_NOTES_DESCRIPTION || description.is_empty()))
}

pub(in crate::tui) fn is_text_only_question(question: &UserQuestionDialog) -> bool {
    let Some(kind) = question.question_kind else {
        return false;
    };
    let [option] = question.options.as_slice() else {
        return false;
    };
    if kind.other_option_index() == Some(0) {
        return true;
    }
    match kind {
        HarnessQuestionKind::AcpForm => matches!(
            sanitized_user_question_label(&option.label).as_str(),
            "Enter value" | "Submit form"
        ),
        HarnessQuestionKind::CodexAppServerUserInput => {
            codex_generated_free_text_option(Some(kind), option)
        }
        _ => false,
    }
}

fn text_only_option_label(question: &UserQuestionDialog, option: &UserQuestionOption) -> String {
    let label = sanitized_user_question_label(&option.label);
    if codex_generated_free_text_option(question.question_kind, option)
        && label == NONE_OF_THE_ABOVE_LABEL
    {
        "Answer".to_owned()
    } else {
        label
    }
}

fn text_only_option_lines(
    question: &UserQuestionDialog,
    option: &UserQuestionOption,
    width: usize,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let label = text_only_option_label(question, option);
    let description = sanitized_user_question_description(&option.description);
    let text = if description.is_empty() {
        label
    } else {
        format!("{label}: {description}")
    };
    dialog_wrap_plain_lines(&text, width)
        .into_iter()
        .map(|line| Line::from(Span::styled(line, palette.text_style())))
        .collect()
}

fn option_opens_notes(
    question: &UserQuestionDialog,
    index: usize,
    option: &UserQuestionOption,
) -> bool {
    if question
        .question_kind
        .is_some_and(HarnessQuestionKind::is_acp)
    {
        if let Some(other_index) = question
            .question_kind
            .and_then(HarnessQuestionKind::other_option_index)
        {
            return index == other_index;
        }
        return question.question_kind == Some(HarnessQuestionKind::AcpForm)
            && index == 0
            && matches!(option.label.as_str(), "Enter value" | "Submit form");
    }
    is_none_of_the_above(option)
}

fn ordinary_question_title_and_body(question: &UserQuestionDialog) -> (&str, &str) {
    let kind = question.question_kind;
    let text = if kind.is_some_and(HarnessQuestionKind::is_acp) || muse_permission_dialog(question)
    {
        crate::acp::strip_question_request_token(&question.question)
    } else {
        question.question.as_str()
    };
    if kind.is_some_and(HarnessQuestionKind::is_titled) {
        if let Some((title, body)) = text.trim().split_once('\n') {
            return (title.trim(), body.trim());
        }
        if matches!(
            kind,
            Some(
                HarnessQuestionKind::AcpOpenCodeQuestion { .. }
                    | HarnessQuestionKind::AcpFormQuestion { .. }
            )
        ) {
            return (text.trim(), "");
        }
    }
    if permission_question_dialog(question) {
        ("Permission", text)
    } else {
        ("Question", text)
    }
}

fn permission_title_from_body(body: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let title = value.as_object()?.get("title")?.as_str()?.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

fn permission_question_title(question: &UserQuestionDialog) -> Option<String> {
    if question.question_kind != Some(HarnessQuestionKind::AcpPermission) {
        return None;
    }
    let (_, body) = ordinary_question_title_and_body(question);
    permission_title_from_body(body)
}

#[derive(Clone, Copy)]
struct QuestionBodySourceLine<'a> {
    text: &'a str,
    muted: bool,
}

#[derive(Clone, Copy)]
struct QuestionDetailsView<'a> {
    title: Option<&'a str>,
    expanded: bool,
}

fn ordinary_question_body_sources<'a>(
    details: QuestionDetailsView<'a>,
    body: &'a str,
) -> Vec<QuestionBodySourceLine<'a>> {
    let mut lines = Vec::new();
    if let Some(title) = details.title {
        lines.extend(
            title
                .lines()
                .map(|text| QuestionBodySourceLine { text, muted: false }),
        );
        if details.expanded {
            lines.push(QuestionBodySourceLine {
                text: "",
                muted: false,
            });
            lines.push(QuestionBodySourceLine {
                text: "Details",
                muted: true,
            });
            lines.extend(
                body.lines()
                    .map(|text| QuestionBodySourceLine { text, muted: false }),
            );
        }
    } else {
        lines.extend(
            body.lines()
                .map(|text| QuestionBodySourceLine { text, muted: false }),
        );
    }
    lines
}

fn ordinary_question_editor_label(question: &UserQuestionDialog) -> &'static str {
    if question
        .question_kind
        .is_some_and(HarnessQuestionKind::is_acp_question)
    {
        "Your answer"
    } else {
        "Details (optional)"
    }
}

fn ordinary_question_editor_placeholder(
    question: &UserQuestionDialog,
    text_only: bool,
) -> &'static str {
    if text_only
        || question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_acp_question)
    {
        USER_QUESTION_ANSWER_PLACEHOLDER
    } else {
        USER_QUESTION_DETAILS_PLACEHOLDER
    }
}

fn ordinary_question_editor_hint(question: &UserQuestionDialog) -> &'static str {
    if matches!(
        question.question_kind,
        Some(
            HarnessQuestionKind::AcpForm
                | HarnessQuestionKind::AcpPermission
                | HarnessQuestionKind::CodexAppServerApproval
        )
    ) {
        if question.key.workflow_task_id().is_some() {
            "  Esc dismiss  Up/Down select"
        } else {
            "  Esc back  Up/Down select"
        }
    } else {
        "  Up/Down select"
    }
}

pub(in crate::tui) struct ApprovalDialogRenderResult {
    pub(in crate::tui) approval_buttons: Vec<ApprovalButtonHit>,
    pub(in crate::tui) approval_body: Option<ApprovalBodyHit>,
    pub(in crate::tui) cursor_target: Option<Position>,
    pub(in crate::tui) model_picker: Option<ModelPickerHit>,
}

pub(in crate::tui) struct ApprovalDialogRenderOptions<'a> {
    pub(in crate::tui) images: Option<&'a mut model_images::Images>,
    pub(in crate::tui) plan_visual: Option<plan::PlanVisualRenderCtx<'a>>,
    pub(in crate::tui) feedback: Option<&'a DialogTextEditState>,
    pub(in crate::tui) state: Option<&'a mut UserQuestionUiState>,
    pub(in crate::tui) reading: &'a mut DialogReading,
    pub(in crate::tui) selection: Option<&'a mut DialogBodySelectionState>,
    pub(in crate::tui) has_active_tasks: bool,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) anchor: Option<DialogAnchor>,
    pub(in crate::tui) focused_button: Option<ApprovalButton>,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct ApprovalDialogBodyLayout {
    pub(in crate::tui) body_viewport_height: u16,
    pub(in crate::tui) wrapped_body_row_count: usize,
    pub(in crate::tui) max_scroll: usize,
    pub(in crate::tui) body_area: Rect,
}

fn wrapped_approval_buttons(
    question: &UserQuestionDialog,
    width: u16,
) -> Vec<Vec<(ApprovalButton, &str)>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut used = 0;
    for &button in approval_dialog_buttons_for_question(question).unwrap_or_default() {
        let label = approval_button_label(question, button);
        let label = if button == ApprovalButton::RunSubtasks && width < 48 {
            "Run subtasks"
        } else if button == ApprovalButton::PreviewUi && width < 48 {
            "Preview UI"
        } else if button == ApprovalButton::VisualSummary && width < 34 {
            "Visual"
        } else if button == ApprovalButton::VisualSummary && width < 48 {
            "Visual Summary"
        } else {
            label
        };
        let len = label.len() as u16;
        if !row.is_empty() && used + len > width {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        row.push((button, label));
        used += len + 1;
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

pub(in crate::tui) fn render_approval_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    question: &UserQuestionDialog,
    options: ApprovalDialogRenderOptions<'_>,
) -> ApprovalDialogRenderResult {
    let ApprovalDialogRenderOptions {
        mut images,
        plan_visual,
        feedback,
        mut state,
        reading,
        selection,
        has_active_tasks,
        palette,
        icon_mode,
        anchor,
        focused_button,
    } = options;
    let width = area
        .width
        .saturating_sub(4)
        .clamp(APPROVAL_DIALOG_MIN_WIDTH, APPROVAL_DIALOG_MAX_WIDTH)
        .min(area.width);
    let show_question = approval_dialog_shows_footer_question(question);
    let checklist = review_checklist(question);
    let image_owner = match (&question.presentation, &question.checkpoint_body) {
        (
            UserQuestionPresentation::PlanApproval { plan_step },
            Some(CheckpointBody::Plan {
                document: Some(_),
                execution,
            }),
        ) => Some((plan_step, *execution)),
        (
            UserQuestionPresentation::Checkpoint { step },
            Some(CheckpointBody::Implementation(..) | CheckpointBody::Markdown(_)),
        ) => Some((step, None)),
        (
            UserQuestionPresentation::ReviewApproval { review_step },
            Some(CheckpointBody::Review(_)),
        ) => Some((review_step, None)),
        _ => None,
    };
    let repair = state
        .as_deref()
        .filter(|_| checklist.is_some())
        .and_then(|s| s.review.as_ref())
        .and_then(model_execution::repair_preview);
    let mut selection = selection;
    let pinned_body = |w: u16, height: u16, controls: u16, findings: usize| {
        let Some(preview) = &repair else {
            return (0u16, Vec::new());
        };
        let label = match w {
            22.. => "Rework with",
            18.. => "Rework",
            _ => "",
        };
        let mut lines = vec![Line::from(label)];
        let text = model_execution::ascii(&preview.explanation, icon_mode);
        let rows = SelectableDialogBody::from_exact_text(Text::from(text), usize::from(w)).rows;
        // Reserve borders, margins, repair row and up to three checklist lines.
        let reserved = usize::from(controls) + 5 + findings.clamp(1, 3);
        let spare = usize::from(height).saturating_sub(reserved);
        if rows.len() < spare {
            lines.extend(
                rows.into_iter()
                    .map(|row| Line::styled(row.text, palette.muted_style())),
            );
        }
        (u16::from(spare > 0), lines)
    };
    let visual_ready_ctx = if question.plan().is_some()
        && state
            .as_deref()
            .is_some_and(|s| s.plan_reading.visual_expanded)
    {
        plan_visual
            .as_ref()
            .filter(|ctx| matches!(ctx.state, plan_visual::PlanVisualState::Ready(_)))
    } else {
        None
    };
    if let Some(ctx) = visual_ready_ctx {
        let popup = fit_ready_visual_summary_popup(
            area,
            width,
            APPROVAL_DIALOG_MIN_WIDTH,
            anchor.as_ref(),
            ctx,
            (palette, icon_mode),
            images.as_deref(),
        );
        render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
        clear_surface(frame, popup, palette);
        if let (Some(plan), Some(s)) = (question.plan(), state.as_deref_mut()) {
            let plan_title =
                user_question_presentation_label(&question.presentation, has_active_tasks);
            let _ = plan.split(
                frame,
                (popup, 0),
                plan_title,
                &mut s.plan_reading,
                &mut selection,
                (palette, icon_mode),
                Some(ctx),
                images.as_deref_mut(),
            );
        }
        return ApprovalDialogRenderResult {
            approval_buttons: vec![],
            approval_body: None,
            cursor_target: None,
            model_picker: None,
        };
    }
    let measure = |width: u16| {
        let inner_width = width.saturating_sub(2).max(1);
        let content_width = inner_width
            .saturating_sub(APPROVAL_DIALOG_CONTENT_HORIZONTAL_MARGIN.saturating_mul(2))
            .max(1);
        let (body, review_checkbox_rows, conflict_links) = approval_dialog_body(
            question,
            content_width,
            palette,
            icon_mode,
            state.as_deref(),
        );

        let button_rows =
            if (checklist.is_some() || question.step_id == "replan" || question.plan().is_some())
                && feedback.is_none()
            {
                wrapped_approval_buttons(question, content_width)
            } else {
                Vec::new()
            };
        let extra = button_rows.len().saturating_sub(1) as u16;
        let controls = approval_dialog_footer_height(feedback.is_some(), show_question) + extra;
        let limit = area
            .height
            .saturating_sub(4)
            .min(APPROVAL_DIALOG_MAX_HEIGHT);
        let mut errors = state
            .as_deref()
            .filter(|_| feedback.is_some())
            .and_then(|s| s.review.as_ref()?.error.as_deref())
            .map(|error| dialog_wrap_plain_lines(error, content_width.into()))
            .unwrap_or_default();
        // Keep room for the borders, margins, repair controls and a finding.
        errors.truncate(usize::from(limit.saturating_sub(controls + 6)) + 1);
        let controls = controls + errors.len().saturating_sub(1) as u16;
        let (spacer, pinned) = pinned_body(content_width, limit, controls, body.row_count());
        let footer_height = controls + spacer + pinned.len() as u16;
        let extra = match (images.as_ref(), image_owner) {
            (Some(images), Some((step, sequence))) if checklist.is_none() => images.result_space(
                Rect::new(0, 0, content_width, limit),
                question.task_id,
                step,
                sequence,
                &body,
            ),
            _ => 0,
        };
        let wrapped_body_row_count = body.row_count() + extra;
        let desired_height = u16::try_from(wrapped_body_row_count)
            .unwrap_or(u16::MAX)
            .saturating_add(footer_height)
            .saturating_add(2)
            .saturating_add(APPROVAL_DIALOG_CONTENT_VERTICAL_MARGIN.saturating_mul(2));
        let available_height = area
            .height
            .saturating_sub(4)
            .clamp(1, APPROVAL_DIALOG_MAX_HEIGHT);
        let height = desired_height.min(available_height);
        let layout = Reading {
            rows: wrapped_body_row_count,
            chrome: footer_height + 4,
            baseline: height,
            title: 0,
            model: (
                body,
                (review_checkbox_rows, conflict_links),
                button_rows,
                footer_height,
                errors,
            ),
            progress: |(body, ..), n| body_progress(body, n),
        };
        match question.plan().zip(state.as_deref()) {
            Some((plan, s)) => plan.fit_rating(
                &s.plan_reading,
                width,
                area,
                (palette, icon_mode),
                plan_visual.as_ref(),
                layout,
            ),
            None => layout,
        }
    };
    let sizing = match &question.checkpoint_body {
        Some(CheckpointBody::Tests { result, .. }) => {
            let buttons = approval_dialog_buttons_for_question(question).unwrap_or_default();
            let labels = buttons
                .iter()
                .map(|&b| approval_button_label(question, b).len());
            let gaps = buttons.len().saturating_sub(1) * APPROVAL_BUTTON_GAP.len();
            DialogSizing::tests(
                &completion::tests_checkpoint_text(&question.question, result, palette),
                tests_checkpoint_title(question).width(),
                (labels.sum::<usize>() + gaps) as u16,
                2 + APPROVAL_DIALOG_CONTENT_HORIZONTAL_MARGIN * 2,
            )
        }
        _ => DialogSizing::Workflow,
    };
    let mut layout = fit_dialog(
        area,
        width,
        APPROVAL_DIALOG_MIN_WIDTH,
        anchor.as_ref(),
        sizing,
        measure,
    );
    // In landscape keep all findings visible if anchoring alone would force scrolling.
    if checklist.is_some()
        && portrait_min_width(area) == 0
        && anchor.is_some()
        && layout.1.0.row_count() + usize::from(layout.1.3) + 4 > usize::from(layout.0.height)
    {
        let centered = fit_reading(area, width, APPROVAL_DIALOG_MIN_WIDTH, None, measure);
        if centered.1.0.row_count() + usize::from(centered.1.3) + 4
            <= usize::from(centered.0.height)
        {
            layout = centered;
        }
    }
    let (popup, (body, (review_checkbox_rows, conflict_links), button_rows, footer_height, errors)) =
        layout;
    let wrapped_body_row_count = body.row_count();
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
    clear_surface(frame, popup, palette);
    let popup = if let (Some(plan), Some(s)) = (question.plan(), state.as_deref_mut()) {
        let plan_title = user_question_presentation_label(&question.presentation, has_active_tasks);
        let Some(lower) = plan.split(
            frame,
            (popup, footer_height + 5),
            plan_title,
            &mut s.plan_reading,
            &mut selection,
            (palette, icon_mode),
            plan_visual.as_ref(),
            images.as_deref_mut(),
        ) else {
            return ApprovalDialogRenderResult {
                approval_buttons: vec![],
                approval_body: None,
                cursor_target: None,
                model_picker: None,
            };
        };
        lower
    } else {
        popup
    };
    let inner = inner_panel_rect(popup);
    let content = inset_rect(
        inner,
        APPROVAL_DIALOG_CONTENT_HORIZONTAL_MARGIN,
        APPROVAL_DIALOG_CONTENT_VERTICAL_MARGIN,
    );
    let controls = approval_dialog_footer_height(feedback.is_some(), show_question)
        + button_rows.len().saturating_sub(1) as u16
        + errors.len().saturating_sub(1) as u16;
    let (spacer, pinned_lines) = pinned_body(
        content.width,
        popup.height,
        controls,
        wrapped_body_row_count,
    );
    let footer_height = if repair.is_some() {
        controls + spacer + pinned_lines.len() as u16
    } else {
        footer_height
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(footer_height)])
        .split(content);
    let info = Rect {
        y: chunks[1].y + spacer,
        height: chunks[1]
            .height
            .saturating_sub(spacer)
            .min(pinned_lines.len() as u16),
        ..chunks[1]
    };
    let footer = Rect {
        y: info.bottom(),
        height: chunks[1].bottom().saturating_sub(info.bottom()),
        ..chunks[1]
    };
    let chunks = [chunks[0], footer];
    frame.render_widget(
        Paragraph::new(pinned_lines).style(palette.text_style()),
        info,
    );
    let mut body = body;
    if let (Some(images), Some((step, sequence))) = (images.as_deref_mut(), image_owner) {
        images.result(
            &mut body,
            chunks[0],
            question.task_id,
            step,
            sequence,
            checklist.is_some(),
        );
    }
    let wrapped_body_row_count = body.row_count();
    let body_layout = approval_dialog_body_layout(chunks[0], wrapped_body_row_count);
    let plan_unavailable = matches!(
        question.checkpoint_body,
        Some(CheckpointBody::Plan { document: None, .. })
    );
    let scroll = if plan_unavailable {
        // Keep the plan's reading position independent of the temporary error message.
        if let Some(state) = state.as_deref_mut() {
            state.plan_reading.button = None;
            state.plan_reading.compare_button = None;
            state.plan_reading.hit = None;
            state.plan_reading.focus_rating = false;
            state.plan_reading.visual_hit = None;
            state.plan_reading.visual_header_toggle = None;
            state.plan_reading.visual_action_button = None;
            state.plan_reading.plan_collapsed = false;
            state.plan_reading.plan_collapsed_bar = None;
            state.plan_reading.focus_visual = false;
        }
        0
    } else if let Some(state) = state.as_deref_mut() {
        if question.plan().is_some() {
            *reading = state.plan_reading.current;
        }
        let mut offset = state.approval_body_scroll;
        reflow_reading(
            reading,
            chunks[0].width,
            &body,
            images.as_ref().and_then(|images| images.dialog.as_ref()),
            |w| approval_dialog_body(question, w, palette, icon_mode, Some(state)).0,
            &mut offset,
            selection.as_deref_mut(),
        );
        state.approval_body_scroll = offset;
        if let Some(draft) = state.review.as_mut()
            && std::mem::take(&mut draft.reveal_cursor)
            && let Some(&row) = review_checkbox_rows.get(draft.cursor)
        {
            let height = usize::from(body_layout.body_viewport_height).max(1);
            state.approval_body_scroll = state
                .approval_body_scroll
                .clamp((row + 1).saturating_sub(height), row);
            if state.approval_body_scroll != offset {
                reading.desired = state.approval_body_scroll;
                reading.column = 0;
            }
        }
        state.approval_body_scroll = state.approval_body_scroll.min(body_layout.max_scroll);
        state.approval_body_scroll
    } else {
        0
    };
    let (title, bottom) = approval_dialog_title_line(
        question,
        has_active_tasks,
        body_layout,
        scroll,
        state.as_deref().and_then(|state| state.review.as_ref()),
        palette,
        icon_mode,
    );
    let mut border = Block::default()
        .borders(Borders::ALL)
        .border_style(palette.border_style());
    if let Some(bottom) = bottom {
        border = border.title_bottom(bottom);
    }
    let mut buttons = [None; 3];
    if let Some(preview) = &repair
        && info.height > 0
    {
        let marker = if icon_mode == IconMode::Ascii {
            "v"
        } else {
            "▾"
        };
        let value = model_execution::ascii(&preview.effort, icon_mode);
        let provider = preview.provider;
        let model = &preview.model;
        let full = [
            format!("[{provider} {marker}]"),
            format!("[{model} {marker}]"),
            format!("Effort [{value} {marker}]"),
        ];
        let width = full
            .iter()
            .map(|s| Line::from(s.as_str()).width())
            .sum::<usize>();
        let compact = width + 18 > usize::from(info.width);
        let labels = if compact {
            ["[P]".into(), "[M]".into(), "[F]".into()]
        } else {
            full
        };
        let gap = if info.width < 11 {
            0
        } else if compact {
            1
        } else {
            3
        };
        let active = state
            .as_deref()
            .and_then(|s| s.review.as_ref())
            .and_then(|d| d.picker.as_ref())
            .map(|picker| picker.kind);
        let mut x = info.right();
        for index in (0..3).rev() {
            let label = &labels[index];
            let width = Line::from(label.as_str()).width() as u16;
            if x < info.x + width {
                break;
            }
            x -= width;
            let rect = Rect::new(x, info.y, width, 1);
            let control = match index {
                0 => ReviewControl::Provider,
                1 => ReviewControl::Model,
                _ => ReviewControl::Effort,
            };
            let style = if active == Some(control) {
                palette.text_style().add_modifier(Modifier::REVERSED)
            } else {
                palette.text_style()
            };
            frame.render_widget(Span::styled(label.clone(), style), rect);
            buttons[index] = Some(rect);
            x = x.saturating_sub(gap);
        }
    }
    let border = if let (Some(plan), Some(state)) = (question.plan(), state.as_deref_mut()) {
        reading.rendered = scroll;
        state.plan_reading.current = *reading;
        plan.title(
            border,
            title,
            popup,
            &mut state.plan_reading,
            palette,
            icon_mode,
            feedback.is_some(),
        )
    } else {
        border.title(title)
    };
    frame.render_widget(border, popup);
    render_dialog_subtask_indicator(frame, popup, anchor.as_ref(), palette);
    render_selectable_body(
        frame,
        chunks[0],
        &body,
        scroll,
        selection.as_deref(),
        palette,
    );
    if let Some(images) = images {
        images.paint(frame, chunks[0], scroll, &body.images, true);
    }
    let approval_body_hit_area = Rect {
        x: inner.x,
        y: body_layout.body_area.y,
        width: inner.width,
        height: body_layout.body_area.height,
    };
    let mut approval_body = Some(ApprovalBodyHit {
        provider_button: buttons[0],
        model_button: buttons[1],
        effort_button: buttons[2],
        effort_rows: Vec::new(),
        key: question.key.clone(),
        task_id: question.task_id,
        step_id: question.step_id.clone(),
        dialog_area: popup,
        body_area: approval_body_hit_area,
        text_area: body_layout.body_area,
        viewport_height: body_layout.body_viewport_height,
        scroll,
        wrapped_row_count: body_layout.wrapped_body_row_count,
        max_scroll: body_layout.max_scroll,
        review_checkbox_rows,
        conflict_links,
    });

    let draft = state.as_deref().and_then(|s| s.review.as_ref());
    if let Some(feedback) = feedback {
        let label_y = chunks[1]
            .y
            .saturating_add(APPROVAL_DIALOG_FEEDBACK_LABEL_TOP_GAP);
        let label_area = Rect {
            x: chunks[1].x,
            y: label_y,
            width: chunks[1].width,
            height: errors.len().max(1) as u16,
        };
        let label = if !errors.is_empty() {
            Text::styled(errors.join("\n"), Style::default().fg(palette.error))
        } else if checklist.is_some() {
            Text::styled("Rework feedback (optional)", palette.muted_style())
        } else if matches!(question.checkpoint_body, Some(CheckpointBody::Review(_))) {
            Text::styled("Retry feedback (required)", palette.muted_style())
        } else {
            Text::styled("Reject feedback  Esc dismiss", palette.muted_style())
        };
        frame.render_widget(
            Paragraph::new(label)
                .style(palette.text_style())
                .alignment(Alignment::Center),
            label_area,
        );
        let input_area = Rect {
            x: chunks[1].x,
            y: label_area.bottom(),
            width: chunks[1].width,
            height: DIALOG_TEXT_BOX_ROWS
                .min(chunks[1].bottom().saturating_sub(label_area.bottom())),
        };
        let mut cursor_target = render_dialog_text_box(frame, input_area, feedback, None, palette);
        if state
            .as_deref()
            .is_some_and(|s| s.plan_reading.focus_rating || s.plan_reading.focus_visual)
        {
            cursor_target = None;
        }
        if draft.is_some_and(|d| d.picker.is_some()) {
            let model_picker = render_rework_picker(
                frame,
                area,
                popup,
                draft,
                repair.as_ref(),
                approval_body.as_mut(),
                palette,
                icon_mode,
            );
            cursor_target = None;
            return ApprovalDialogRenderResult {
                approval_buttons: Vec::new(),
                approval_body,
                cursor_target,
                model_picker,
            };
        }
        return ApprovalDialogRenderResult {
            approval_buttons: Vec::new(),
            approval_body,
            cursor_target,
            model_picker: None,
        };
    }

    let buttons = approval_dialog_buttons_for_question(question).unwrap_or(&[]);
    let focused_button = focused_button.unwrap_or_else(|| approval_dialog_default_button(question));
    let footer = chunks[1];
    let mut labels: Vec<_> = buttons
        .iter()
        .map(|&button| (button, approval_button_label(question, button)))
        .collect();
    let gaps = buttons.len().saturating_sub(1) as u16;
    let mut label_width: u16 = labels.iter().map(|(_, label)| label.len() as u16).sum();
    let mut gap = APPROVAL_BUTTON_GAP.len() as u16;
    if label_width + gaps * gap > footer.width {
        gap = 1;
    }
    if label_width + gaps * gap > footer.width {
        label_width = 0;
        for (_, label) in &mut labels {
            *label = label.trim_matches(['[', ']', ' ']);
            label_width += label.len() as u16;
        }
    }
    let button_width = label_width + gaps * gap;
    if show_question {
        frame.render_widget(
            Paragraph::new(Line::from(question.question.as_str()))
                .style(palette.text_style())
                .alignment(Alignment::Center),
            Rect {
                height: footer.height.saturating_sub(1),
                ..footer
            },
        );
    }
    // Paint each button in its hit rectangle.
    let mut approval_buttons = Vec::with_capacity(buttons.len());
    if !button_rows.is_empty() {
        let top = footer.bottom().saturating_sub(button_rows.len() as u16);
        for (i, row) in button_rows.iter().enumerate() {
            let y = top + i as u16;
            if y < footer.y {
                continue;
            }
            let width = row
                .iter()
                .map(|(_, label)| label.len() as u16 + 1)
                .sum::<u16>()
                .saturating_sub(1);
            let mut x = centered_paragraph_x(footer.x, footer.width, width);
            for &(button, label) in row {
                let style = dialog_button_style(
                    focused_button == button,
                    approval_button_base_style(button, palette),
                    palette,
                );
                let area = Rect::new(x, y, (label.len() as u16).min(footer.width), 1);
                frame.render_widget(Span::styled(label, style), area);
                approval_buttons.push(ApprovalButtonHit { button, area });
                x = area.right().saturating_add(1);
            }
        }
    } else if footer.height > 0 && button_width <= footer.width {
        let mut x = centered_paragraph_x(footer.x, footer.width, button_width);
        for (button, label) in labels {
            let area = Rect::new(x, footer.bottom() - 1, label.len() as u16, 1);
            let style = dialog_button_style(
                focused_button == button,
                approval_button_base_style(button, palette),
                palette,
            );
            frame.render_widget(Span::styled(label, style), area);
            approval_buttons.push(ApprovalButtonHit { button, area });
            x = area.right().saturating_add(gap);
        }
    }
    let model_picker = render_rework_picker(
        frame,
        area,
        popup,
        draft,
        repair.as_ref(),
        approval_body.as_mut(),
        palette,
        icon_mode,
    );
    ApprovalDialogRenderResult {
        approval_buttons,
        approval_body,
        cursor_target: None,
        model_picker,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_rework_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    _popup: Rect,
    draft: Option<&ReviewDraft>,
    repair: Option<&model_execution::RepairPreview>,
    hit: Option<&mut ApprovalBodyHit>,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> Option<ModelPickerHit> {
    let d = draft?;
    let picker = d.picker.as_ref()?;
    let hit = hit?;
    let recommendation = d.recommendation();
    let auto = repair.map_or("Provider", |preview| preview.auto_target.as_str());
    let reason = if d.levels().is_empty() {
        "Provider managed or unavailable".into()
    } else if let Some(v) = &recommendation {
        format!(
            "{} · {} → {auto}",
            v.reason,
            v.baseline
                .as_deref()
                .map_or("Provider", review_effort_label)
        )
    } else {
        "Unavailable".into()
    };
    let kind = picker.kind;
    let effort = kind == ReviewControl::Effort;
    let mut labels = d.labels(kind);
    let empty = labels.is_empty();
    if empty {
        labels.push("No matching models".into());
    }
    if effort {
        labels[0] = format!("Auto · {auto}");
    }
    let selected = picker.index.map(|index| {
        if empty {
            0
        } else {
            index.min(labels.len().saturating_sub(1))
        }
    });
    let title = match kind {
        ReviewControl::Effort => " Rework effort ".into(),
        ReviewControl::Provider => " Rework provider ".into(),
        ReviewControl::Model => format!(" Rework model / {} ", picker.query),
    };
    let scope = if effort {
        "This repair only"
    } else {
        "Applies to future Implement work on this task"
    };
    let base_title = match kind {
        ReviewControl::Effort => " Rework effort ",
        ReviewControl::Provider => " Rework provider ",
        ReviewControl::Model => " Rework model /  ",
    };
    let mut width_labels = d.unfiltered_labels(kind);
    if effort && !width_labels.is_empty() {
        width_labels[0] = format!("Auto · {auto}");
    }
    let width_label_refs = width_labels.iter().map(String::as_str).collect::<Vec<_>>();
    let fixed_texts: Vec<&str> = if effort {
        vec![scope, reason.as_str(), "No matching models"]
    } else {
        vec![scope, "No matching models"]
    };
    let w = picker_width(&width_label_refs, base_title, &fixed_texts, 2);
    let desired_height = u16::try_from(labels.len())
        .unwrap_or(u16::MAX)
        .saturating_add(3)
        .saturating_add(u16::from(effort));
    let anchor = match kind {
        ReviewControl::Provider => hit.provider_button,
        ReviewControl::Model => hit.model_button,
        ReviewControl::Effort => hit.effort_button,
    };
    let menu = anchored_picker_rect(anchor, w, desired_height, 4, area);
    let options_rows = usize::from(menu.height.saturating_sub(3));
    let visible = if effort {
        options_rows
    } else {
        options_rows.max(1)
    };
    let start = (selected.unwrap_or_default() + 1).saturating_sub(visible);
    // The Auto explanation is the first casualty of a shortened picker:
    // it is shown only when every option also fits beside it.
    let show_reason = effort && start == 0 && options_rows > labels.len();
    let available_rows = usize::from(
        menu.bottom()
            .saturating_sub(1)
            .saturating_sub(menu.y.saturating_add(1)),
    );
    let visible_count = if empty {
        0
    } else {
        labels
            .len()
            .saturating_sub(start)
            .min(visible)
            .min(available_rows)
    };
    let mut block = Block::default().borders(Borders::ALL).title(title);
    let mut model_picker = None;
    if kind == ReviewControl::Model {
        let state = if picker.query.trim().is_empty() {
            ModelPickerQueryState::Browse
        } else if empty {
            ModelPickerQueryState::NoMatch
        } else {
            ModelPickerQueryState::Filtered
        };
        let hint = ModelPickerHint {
            query: &picker.query,
            state,
            editable: false,
            typing: false,
            above: !empty && start > 0,
            below: !empty && start.saturating_add(visible_count) < labels.len(),
            ascii: icon_mode == IconMode::Ascii,
        };
        if let Some(line) = model_picker_bottom_title(hint, palette, menu.width) {
            block = block.title_bottom(line);
        }
        if menu.width > 0 && menu.height > 0 {
            model_picker = Some(ModelPickerHit {
                kind: ModelPickerKind::ReworkModel,
                area: menu,
            });
        }
    }
    clear_surface(frame, menu, palette);
    frame.render_widget(block, menu);
    let mut y = menu.y + 1;
    frame.render_widget(
        Span::styled(scope, palette.muted_style()),
        Rect::new(
            menu.x + 1,
            menu.bottom().saturating_sub(2),
            menu.width.saturating_sub(2),
            1,
        ),
    );
    for (i, label) in labels.into_iter().enumerate().skip(start).take(visible) {
        if y >= menu.bottom().saturating_sub(1) {
            break;
        }
        let rect = Rect::new(menu.x + 1, y, menu.width.saturating_sub(2), 1);
        let highlighted = !empty && selected == Some(i);
        let style = if highlighted {
            palette.selection_style()
        } else {
            palette.text_style()
        };
        frame.render_widget(
            Span::styled(
                format!("{} {label}", if highlighted { "●" } else { " " }),
                style,
            ),
            rect,
        );
        if !empty {
            hit.effort_rows.push((rect, i));
        }
        y += 1;
        if show_reason && i == 0 && y < menu.bottom().saturating_sub(2) {
            frame.render_widget(
                Span::styled(reason.clone(), palette.muted_style()),
                Rect { y, ..rect },
            );
            y += 1;
        }
    }
    model_picker
}

pub(in crate::tui) fn approval_dialog_body_layout(
    body_area: Rect,
    wrapped_body_row_count: usize,
) -> ApprovalDialogBodyLayout {
    let body_viewport_height = body_area.height;
    let max_scroll = wrapped_body_row_count.saturating_sub(body_viewport_height as usize);
    ApprovalDialogBodyLayout {
        body_viewport_height,
        wrapped_body_row_count,
        max_scroll,
        body_area,
    }
}

fn approval_dialog_shows_footer_question(question: &UserQuestionDialog) -> bool {
    !question.question.trim().is_empty()
        && !matches!(
            question.presentation,
            UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. }
        )
}

fn approval_dialog_footer_height(feedback_active: bool, show_question: bool) -> u16 {
    if feedback_active {
        APPROVAL_DIALOG_FEEDBACK_LABEL_TOP_GAP + 1 + DIALOG_TEXT_BOX_ROWS
    } else {
        2 + u16::from(show_question)
    }
}

fn tests_checkpoint_title(question: &UserQuestionDialog) -> Line<'static> {
    let step_id = match &question.presentation {
        UserQuestionPresentation::Checkpoint { step } => step.as_str(),
        _ => question.step_id.as_str(),
    };
    Line::from(completion::result_title(step_id))
}

fn approval_dialog_title_line(
    question: &UserQuestionDialog,
    has_active_tasks: bool,
    body_layout: ApprovalDialogBodyLayout,
    scroll: usize,
    draft: Option<&ReviewDraft>,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> (Line<'static>, Option<Line<'static>>) {
    let mut bottom = None;
    let mut title = match question.checkpoint_body.as_ref() {
        Some(CheckpointBody::Implementation(_, ImplementationPresentation::Refactor(_))) => {
            Line::from("Refactor Results")
        }
        Some(CheckpointBody::Implementation(..)) => Line::from("Implementation Result"),
        Some(CheckpointBody::Tests { .. }) => tests_checkpoint_title(question),
        Some(CheckpointBody::CommitMessage(_)) => Line::from(GIT_COMMIT_MESSAGE_TITLE),
        Some(CheckpointBody::GitConflictResolution(_)) => Line::from("Conflict Resolution"),
        Some(CheckpointBody::Review(review)) => {
            review_verdict_title_line(&review.artifact, review.minimum, palette, icon_mode, false)
        }
        Some(
            CheckpointBody::Plan { .. }
            | CheckpointBody::Markdown(_)
            | CheckpointBody::Text(_)
            | CheckpointBody::ConflictScope(..),
        )
        | None => {
            let title = user_question_presentation_label(&question.presentation, has_active_tasks);
            Line::from(title)
        }
    };
    let selection = review_checklist(question).map(|review| {
        let total = review.artifact.blockers.len();
        let count = draft.map_or_else(
            || {
                review
                    .artifact
                    .blockers
                    .iter()
                    .filter(|b| b.impact.qualifies(review.minimum))
                    .count()
            },
            |d| d.checked.iter().filter(|&&v| v).count(),
        );
        format!("{count} of {total} selected")
    });
    let width = usize::from(body_layout.body_area.width);
    let selection_width = selection.as_ref().map_or(0, |text| 3 + text.len());
    let progress = (body_layout.max_scroll > 0).then(|| {
        let start = scroll.saturating_add(1);
        let end = scroll
            .saturating_add(body_layout.body_viewport_height as usize)
            .min(body_layout.wrapped_body_row_count);
        format!(" {start}-{end}/{}", body_layout.wrapped_body_row_count)
    });
    let width = width.saturating_sub(progress.as_ref().map_or(0, String::len));
    let mut reviewer = None;
    if let Some(CheckpointBody::Review(review)) = question.checkpoint_body.as_ref() {
        let compact =
            review_verdict_title_line(&review.artifact, review.minimum, palette, icon_mode, true);
        if let Some(by) = draft.and_then(|d| d.reviewed_by.as_deref()) {
            let by = model_execution::ascii(by, icon_mode);
            let full = format!("Reviewed by {by}");
            let fits = |left: &Line, right: &str| {
                left.width() + selection_width + 3 + Line::from(right).width() <= width
            };
            if fits(&title, &full) {
                reviewer = Some(full);
            } else if fits(&title, &by) {
                reviewer = Some(by);
            } else if fits(&compact, &by) {
                title = compact.clone();
                reviewer = Some(by);
            }
        }
        if title.width() + selection_width > width {
            title = compact;
        }
    }
    if let Some(selection) = selection {
        if title.width() + selection_width <= width {
            title.push_span(Span::styled(" ─ ", palette.border_style()));
            title.push_span(selection);
        } else {
            bottom = Some(title);
            title = Line::from(selection);
        }
    }
    if let Some(progress) = progress {
        title.push_span(Span::styled(progress, palette.muted_style()));
    }
    if let Some(by) = reviewer {
        let gap = usize::from(body_layout.body_area.width)
            .saturating_sub(title.width() + Line::from(by.as_str()).width());
        title.push_span(Span::styled(
            format!(" {} ", "─".repeat(gap.saturating_sub(2))),
            palette.border_style(),
        ));
        title.push_span(Span::styled(by, palette.muted_style()));
    }
    (title, bottom)
}

fn approval_dialog_body(
    question: &UserQuestionDialog,
    body_width: u16,
    palette: ThemePalette,
    icon_mode: IconMode,
    state: Option<&UserQuestionUiState>,
) -> (SelectableDialogBody, Vec<usize>, Vec<ConflictLink>) {
    let body = match question.checkpoint_body.as_ref() {
        Some(CheckpointBody::Plan {
            document: Some(plan),
            ..
        }) => plan.approval_body(
            state.is_some_and(|s| s.plan_reading.show_changes),
            body_width,
            palette,
            icon_mode,
        ),
        Some(CheckpointBody::Implementation(result, presentation)) => {
            implementation_checkpoint_body(result, *presentation, body_width, palette, icon_mode)
        }
        Some(CheckpointBody::Tests { result, .. }) => SelectableDialogBody::from_exact_text(
            completion::tests_checkpoint_text(&question.question, result, palette),
            body_width as usize,
        ),
        Some(CheckpointBody::CommitMessage(message)) => SelectableDialogBody::from_exact_text(
            commit_message_with_ui_preview_text(
                message,
                question.ui_preview_summary.as_ref(),
                palette,
            ),
            body_width as usize,
        ),
        Some(
            CheckpointBody::GitConflictResolution(result)
            | CheckpointBody::ConflictScope(Ok(result), _),
        ) => {
            let (body, links) = result.body(body_width, palette, icon_mode);
            return (body, Vec::new(), links);
        }
        Some(CheckpointBody::Review(review)) => {
            let draft = state.and_then(|state| state.review.as_ref());
            let (body, rows) = review_dialog_body(review, body_width, palette, draft);
            return (body, rows, Vec::new());
        }
        Some(
            CheckpointBody::Markdown(body)
            | CheckpointBody::Text(body)
            | CheckpointBody::ConflictScope(Err(body), _),
        ) => {
            if matches!(
                question.presentation,
                UserQuestionPresentation::ReviewApproval { .. }
                    | UserQuestionPresentation::Failure { .. }
                    | UserQuestionPresentation::ConflictScopeApproval { .. }
                    | UserQuestionPresentation::GitConflictResolution { .. }
            ) {
                SelectableDialogBody::from_exact_text(Text::from(body.clone()), body_width as usize)
            } else {
                completion_markdown_body(body, body_width, palette, icon_mode)
            }
        }
        Some(CheckpointBody::Plan { document: None, .. }) | None => {
            SelectableDialogBody::from_exact_text(
                Text::from("Checkpoint artifact could not be loaded."),
                body_width as usize,
            )
        }
    };
    (body, Vec::new(), Vec::new())
}

fn implementation_checkpoint_body(
    result: &ImplementationResult,
    presentation: impl std::borrow::Borrow<ImplementationPresentation>,
    width: u16,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> SelectableDialogBody {
    let mut body = CheckpointBuilder::new(&result.summary, width, palette, icon_mode);
    body.markdown(
        "Validation summary",
        &result.validation_summary,
        "No validation summary reported.",
    );
    let files = &result.changed_files;
    let by_path = result.file_line_stats.as_ref().map(|stats| {
        stats
            .iter()
            .map(|stats| (stats.path.as_str(), stats))
            .collect::<BTreeMap<_, _>>()
    });
    let stats = by_path.as_ref().map_or_else(LineStats::default, |stats| {
        let mut seen = BTreeSet::new();
        LineStats::measure(
            files
                .iter()
                .filter(|file| seen.insert(file.as_str()))
                .map(|file| stats.get(file.as_str()).copied()),
        )
    });
    let title = format!("Changed files ({})", files.len());
    body.push(match presentation.borrow() {
        ImplementationPresentation::Cumulative => {
            checkpoint_subsection_heading(format!("{title} · cumulative"), palette)
        }
        ImplementationPresentation::Refactor(baseline) => {
            let comparison = match baseline {
                ImplementationBaseline::Implement => "vs Implement".to_owned(),
                ImplementationBaseline::Rework(number) => format!("vs Rework #{number}"),
                ImplementationBaseline::Unknown => "vs accepted implementation".to_owned(),
            };
            stats.heading(format!("{title} · {comparison}"), palette)
        }
    });
    if files.is_empty() {
        body.push(Line::from(Span::styled(
            "No changed files reported.",
            palette.muted_style(),
        )));
    }
    let longest = files
        .iter()
        .map(|f| f.width() + 2)
        .max()
        .unwrap_or_default();
    let column = stats.column(width, longest);
    for file in files {
        let label = Line::from(vec![
            Span::styled("- ", palette.muted_style()),
            Span::styled(
                file.clone(),
                palette.text_style().add_modifier(Modifier::UNDERLINED),
            ),
        ]);
        let slots = by_path.as_ref().map_or_else(Line::default, |rows| {
            stats.slots(rows.get(file.as_str()).copied(), palette)
        });
        body.text.push_aligned(label, slots, column);
    }
    body.finish()
}

fn review_severity_color(impact: ReviewImpact, palette: ThemePalette) -> Color {
    match impact {
        ReviewImpact::High => palette.error,
        ReviewImpact::Medium => palette.warning,
        ReviewImpact::Low => palette.muted,
    }
}

fn prefixed_assistant_preview(
    field: &str,
    prefix: Line<'static>,
    width: u16,
    palette: ThemePalette,
) -> MarkdownPreviewText {
    let indent = prefix.width();
    let mut preview = assistant_preview(
        field,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(usize::from(width).saturating_sub(indent).max(1)),
            ..Default::default()
        },
    );
    if let (Some(line), Some(runs)) = (preview.text.lines.first_mut(), preview.layout.first_mut()) {
        runs.splice(
            0..0,
            prefix
                .spans
                .iter()
                .map(|s| Run::decoration(s.content.to_string(), s.style)),
        );
        line.spans.splice(0..0, prefix.spans);
    }
    preview
}

fn review_dialog_body(
    review: &ReviewCheckpoint,
    body_width: u16,
    palette: ThemePalette,
    draft: Option<&ReviewDraft>,
) -> (SelectableDialogBody, Vec<usize>) {
    let mut builder = ExactTextBuilder::new(usize::from(body_width));
    let mut checkbox_rows = Vec::new();
    let mut documents = vec![];
    let mut focus = None;
    let colors = palette.review_focus;
    if review.artifact.blockers.is_empty() {
        builder.push_block([Line::styled("No findings.", palette.muted_style())], None);
    }
    for (position, row) in review.artifact.checklist().iter().enumerate() {
        if position > 0 {
            builder.push_block([Line::default()], None);
        }
        let checked = draft
            .and_then(|d| d.checked.get(position))
            .copied()
            .unwrap_or_else(|| row.impact.qualifies(review.minimum));
        let focused = position == draft.map_or(0, |d| d.cursor);
        let severity = match (row.impact, focused) {
            (ReviewImpact::High, true) => colors.high,
            (ReviewImpact::Medium, true) => colors.medium,
            (ReviewImpact::Low, true) => colors.low,
            (impact, false) => review_severity_color(impact, palette),
        };
        let mut issue = row.issue.trim().lines();
        let mut first = Line::from(vec![
            Span::raw(if checked { "[x] " } else { "[ ] " }),
            Span::styled(
                format!("{:<10}", format!("[{}]", row.impact.label())),
                severity,
            ),
        ]);
        let indent = first.width();
        let rows = if image_history::has_image(row.issue) {
            let mut doc = prefixed_assistant_preview(row.issue.trim(), first, body_width, palette);
            let lines = std::mem::take(&mut doc.text.lines);
            documents.push((builder.line_count(), doc));
            builder.push_block(lines, Some(indent))
        } else {
            first.push_span(issue.next().unwrap_or_default().to_owned());
            let lines = std::iter::once(first).chain(issue.map(|line| Line::from(line.to_owned())));
            builder.push_block(lines, Some(indent))
        };
        checkbox_rows.push(rows.start);
        if focused {
            let style = Style::default()
                .fg(colors.text)
                .bg(colors.background)
                .add_modifier(Modifier::BOLD);
            focus = Some((rows, style));
        }
    }
    let mut body = builder.finish();
    body.focus = focus;
    for (line, doc) in documents {
        body.attach_markdown(line, doc);
    }
    (body, checkbox_rows)
}

fn review_checkpoint_verdict_parts(
    review: &ReviewResultV3,
    minimum: crate::workflows::types::ReviewMinimum,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> (&'static str, &'static str, Style) {
    if review.is_blocking(minimum) {
        (
            "Review found blocking issues",
            review_block_icon(icon_mode),
            Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            "Review passed",
            review_pass_icon(icon_mode),
            Style::default()
                .fg(palette.success)
                .add_modifier(Modifier::BOLD),
        )
    }
}

pub(super) fn review_verdict_title_line(
    review: &ReviewResultV3,
    minimum: crate::workflows::types::ReviewMinimum,
    palette: ThemePalette,
    icon_mode: IconMode,
    compact: bool,
) -> Line<'static> {
    let (label, icon, style) = review_checkpoint_verdict_parts(review, minimum, palette, icon_mode);
    if compact {
        let verdict = if review.is_blocking(minimum) {
            "Blocked"
        } else {
            "Passed"
        };
        Line::from(Span::styled(
            format!("{verdict} · Minimum {}", minimum.label()),
            style,
        ))
    } else {
        Line::from(Span::styled(
            format!("{icon} {label} · Minimum {}", minimum.label()),
            style,
        ))
    }
}

fn review_pass_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "[pass]",
        IconMode::Unicode => "✓",
        IconMode::Nerd => "",
    }
}

fn review_block_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "[block]",
        IconMode::Unicode => "!",
        IconMode::Nerd => "",
    }
}

fn task_step_dialog_focus_target(
    kind: TaskStepDialogKind,
    identity: &TaskStepDialogIdentity,
) -> DialogButtonFocusTarget {
    match kind {
        TaskStepDialogKind::StepFailure => DialogButtonFocusTarget::StepFailure {
            task_id: identity.task_id,
            step_id: identity.step_id.clone(),
        },
        TaskStepDialogKind::CompletionResult => DialogButtonFocusTarget::CompletionResult {
            task_id: identity.task_id,
            step_id: identity.step_id.clone(),
        },
    }
}

fn task_step_dialog_modal_key(
    kind: TaskStepDialogKind,
    identity: &TaskStepDialogIdentity,
) -> VisibleNonQuestionModal {
    match kind {
        TaskStepDialogKind::StepFailure => VisibleNonQuestionModal::StepFailure {
            task_id: identity.task_id,
            step_id: identity.step_id.clone(),
        },
        TaskStepDialogKind::CompletionResult => VisibleNonQuestionModal::CompletionResult {
            task_id: identity.task_id,
            step_id: identity.step_id.clone(),
        },
    }
}

fn task_step_body_selection_target(
    kind: TaskStepDialogKind,
    identity: &TaskStepDialogIdentity,
) -> DialogBodySelectionTarget {
    match kind {
        TaskStepDialogKind::StepFailure => DialogBodySelectionTarget::StepFailure {
            task_id: identity.task_id,
            step_id: identity.step_id.clone(),
        },
        TaskStepDialogKind::CompletionResult => DialogBodySelectionTarget::CompletionResult {
            task_id: identity.task_id,
            step_id: identity.step_id.clone(),
        },
    }
}

fn task_step_modal_ids(
    kind: TaskStepDialogKind,
    key: &VisibleNonQuestionModal,
) -> Option<(Uuid, &str)> {
    match (kind, key) {
        (
            TaskStepDialogKind::StepFailure,
            VisibleNonQuestionModal::StepFailure { task_id, step_id },
        )
        | (
            TaskStepDialogKind::CompletionResult,
            VisibleNonQuestionModal::CompletionResult { task_id, step_id },
        ) => Some((*task_id, step_id.as_str())),
        _ => None,
    }
}

fn task_step_dialog_matches(
    dialog: &impl TaskStepDialogAccess,
    task_id: Uuid,
    step_id: &str,
) -> bool {
    dialog.task_id() == task_id && dialog.step_id() == step_id
}

fn active_task_step_dialog_index<'a, D>(
    kind: TaskStepDialogKind,
    visible_modal: Option<&VisibleNonQuestionModal>,
    mut dialogs: impl Iterator<Item = &'a D>,
    has_dialogs: bool,
) -> Option<usize>
where
    D: TaskStepDialogAccess + 'a,
{
    if let Some((task_id, step_id)) = visible_modal.and_then(|key| task_step_modal_ids(kind, key))
        && let Some(index) =
            dialogs.position(|dialog| task_step_dialog_matches(dialog, task_id, step_id))
    {
        return Some(index);
    }
    has_dialogs.then_some(0)
}

fn step_failure_dialog_modal_key(dialog: &StepFailureDialog) -> VisibleNonQuestionModal {
    let identity = TaskStepDialogIdentity::from_dialog(dialog);
    task_step_dialog_modal_key(TaskStepDialogKind::StepFailure, &identity)
}

pub(in crate::tui) fn step_failure_body_selection_target(
    dialog: &StepFailureDialog,
) -> DialogBodySelectionTarget {
    let identity = TaskStepDialogIdentity::from_dialog(dialog);
    task_step_body_selection_target(TaskStepDialogKind::StepFailure, &identity)
}

fn completion_result_dialog_modal_key(dialog: &CompletionResultDialog) -> VisibleNonQuestionModal {
    let identity = TaskStepDialogIdentity::from_dialog(dialog);
    task_step_dialog_modal_key(TaskStepDialogKind::CompletionResult, &identity)
}

pub(in crate::tui) fn completion_result_body_selection_target(
    dialog: &CompletionResultDialog,
) -> DialogBodySelectionTarget {
    let identity = TaskStepDialogIdentity::from_dialog(dialog);
    task_step_body_selection_target(TaskStepDialogKind::CompletionResult, &identity)
}

fn feature_suggestions_dialog_modal_key(
    dialog: &FeatureSuggestionsDialog,
) -> VisibleNonQuestionModal {
    VisibleNonQuestionModal::FeatureSuggestions {
        task_id: dialog.task_id,
    }
}

fn audit_findings_dialog_modal_key(dialog: &AuditFindingsDialog) -> VisibleNonQuestionModal {
    VisibleNonQuestionModal::AuditFindings {
        summary_task_id: dialog.summary_task_id,
    }
}

fn feature_suggestion_backlog_prompt(suggestion: &FeatureSuggestion) -> String {
    format!(
        "{}\n\n{}",
        suggestion.title.trim(),
        suggestion.rationale.trim()
    )
}

fn approval_dialog_focus_target(question: &UserQuestionDialog) -> DialogButtonFocusTarget {
    DialogButtonFocusTarget::UserQuestion(question.key.clone())
}

pub(in crate::tui) fn approval_body_selection_target(
    question: &UserQuestionDialog,
) -> DialogBodySelectionTarget {
    DialogBodySelectionTarget::Approval {
        task_id: question.task_id,
        step_id: question.step_id.clone(),
    }
}

fn tests_retry_required(question: &UserQuestionDialog) -> bool {
    matches!(
        question.checkpoint_body,
        Some(CheckpointBody::Tests {
            retry_required: true,
            ..
        })
    )
}

fn approval_dialog_buttons_for_question(
    question: &UserQuestionDialog,
) -> Option<&'static [ApprovalButton]> {
    if !matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { .. }
            | UserQuestionPresentation::PlanApproval { .. }
            | UserQuestionPresentation::ReviewApproval { .. }
            | UserQuestionPresentation::Failure { .. }
            | UserQuestionPresentation::ConflictScopeApproval { .. }
            | UserQuestionPresentation::GitConflictResolution { .. }
    ) {
        return None;
    }
    let unreadable_review = matches!(
        question.presentation,
        UserQuestionPresentation::ConflictScopeApproval { .. }
    ) && question.conflict_review().is_none_or(|r| !r.verified);
    if question.plan().is_some_and(|p| p.split.is_some())
        && matches!(
            question.presentation,
            UserQuestionPresentation::PlanApproval { .. }
        )
    {
        return Some(&APPROVAL_BUTTONS_PLAN_SPLIT_WITH_VISUAL);
    }
    if question.failed_git
        || question.failed_plan
        || unreadable_review
        || tests_retry_required(question)
    {
        return Some(&[ApprovalButton::Retry, ApprovalButton::Block]);
    }
    if question.plan().is_some()
        && matches!(
            question.presentation,
            UserQuestionPresentation::PlanApproval { .. }
        )
    {
        return Some(&APPROVAL_BUTTONS_PLAN_WITH_VISUAL);
    }
    match (
        approval_question_supports_view_diffs(question),
        approval_question_supports_preview_ui(question),
        approval_presentation_supports_retry(&question.presentation),
    ) {
        (true, true, true) => Some(&APPROVAL_BUTTONS_WITH_VIEW_DIFFS_PREVIEW_AND_RETRY),
        (true, true, false) => Some(&APPROVAL_BUTTONS_WITH_VIEW_DIFFS_AND_PREVIEW),
        (true, false, true) => Some(&APPROVAL_BUTTONS_WITH_VIEW_DIFFS_AND_RETRY),
        (true, false, false) => Some(&APPROVAL_BUTTONS_WITH_VIEW_DIFFS),
        (false, true, true) => Some(&APPROVAL_BUTTONS_WITH_PREVIEW_AND_RETRY),
        (false, true, false) => Some(&APPROVAL_BUTTONS_WITH_PREVIEW),
        (false, false, true) => Some(&APPROVAL_BUTTONS_WITH_RETRY),
        (false, false, false) => Some(&APPROVAL_BUTTONS_WITHOUT_RETRY),
    }
}

fn approval_dialog_default_button(question: &UserQuestionDialog) -> ApprovalButton {
    if question.failed_git || question.failed_plan {
        return ApprovalButton::Retry;
    }
    if matches!(
        question.presentation,
        UserQuestionPresentation::ReviewApproval { .. }
    ) {
        return match question.checkpoint_body.as_ref() {
            Some(CheckpointBody::Review(review))
                if !review.artifact.is_blocking(review.minimum) =>
            {
                ApprovalButton::Continue
            }
            _ => ApprovalButton::Retry,
        };
    }
    ApprovalButton::Continue
}

fn approval_dialog_default_button_index(
    question: &UserQuestionDialog,
    buttons: &[ApprovalButton],
) -> usize {
    let default_button = approval_dialog_default_button(question);
    buttons
        .iter()
        .position(|button| *button == default_button)
        .unwrap_or(0)
}

impl TuiApp {
    pub(in crate::tui) fn render_task_label_editor(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(editor) = self.task_label_editor.as_ref() else {
            return;
        };
        let width = area
            .width
            .saturating_sub(4)
            .clamp(RUN_LABEL_EDITOR_MIN_WIDTH, RUN_LABEL_EDITOR_MAX_WIDTH);
        let height = RUN_LABEL_EDITOR_HEIGHT
            .min(area.height.saturating_sub(2))
            .max(6);
        let popup = centered_rect(width, height, area);
        render_dialog_backdrop(frame, area, popup, self.palette, self.icon_mode, None);
        clear_surface(frame, popup, self.palette);
        frame.render_widget(
            Block::default()
                .title("Labels")
                .borders(Borders::ALL)
                .border_style(self.palette.focus_border_style()),
            popup,
        );
        let inner = inset_rect(popup, 2, 1);
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(DIALOG_TEXT_BOX_ROWS),
                Constraint::Min(0),
            ])
            .split(inner);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("task ", self.palette.muted_style()),
                Span::styled(editor.task_id.to_string(), self.palette.text_style()),
            ])),
            rows[0],
        );
        let cursor_target = render_dialog_text_box(
            frame,
            rows[1],
            &editor.edit,
            Some("review blocked"),
            self.palette,
        );
        self.set_cursor_target(cursor_target);
    }

    pub(in crate::tui) fn handle_task_label_editor_key(&mut self, key: KeyEvent) {
        let Some(mut editor) = self.task_label_editor.take() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {}
            _ => match handle_dialog_text_edit_key(&mut editor.edit, key) {
                DialogTextEditKeyAction::Submit => {
                    if let Err(error) =
                        self.save_task_label_editor(editor.task_id, editor.edit.trimmed_text())
                    {
                        self.error_message = Some(format!("{error:#}"));
                        self.task_label_editor = Some(editor);
                    }
                }
                DialogTextEditKeyAction::Edited | DialogTextEditKeyAction::Ignored => {
                    self.task_label_editor = Some(editor);
                }
            },
        }
    }

    pub(in crate::tui) fn handle_task_label_editor_paste(&mut self, text: &str) {
        if let Some(editor) = &mut self.task_label_editor {
            handle_dialog_text_edit_paste(&mut editor.edit, text);
        }
    }

    fn save_task_label_editor(&mut self, task_id: Uuid, text: String) -> Result<()> {
        let parsed = parse_label_tokens(&text)?;
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let metadata = store.update_labels(|labels| set_task_labels(labels, parsed))?;
        self.refresh_tasks();
        self.status_message = Some(format!(
            "task {task_id} labels: {}",
            display_labels(&metadata.labels)
        ));
        Ok(())
    }

    pub(in crate::tui) fn clear_dialog_body_selection(&mut self) {
        self.dialog_body_selection = None;
    }

    pub(in crate::tui) fn clear_dialog_body_selection_target(
        &mut self,
        target: &DialogBodySelectionTarget,
    ) {
        if self
            .dialog_body_selection
            .as_ref()
            .is_some_and(|selection| {
                &selection.target == target
                    || matches!(
                        &selection.target,
                        DialogBodySelectionTarget::Rating(t)
                            | DialogBodySelectionTarget::VisualSummary(t)
                            if t.as_ref() == target
                    )
            })
        {
            self.dialog_body_selection = None;
        }
    }

    pub(in crate::tui) fn sync_dialog_body_selection_geometry(
        &mut self,
        target: DialogBodySelectionTarget,
        text_area: Rect,
        scroll: usize,
        row_count: usize,
    ) {
        let Some(selection) = self.dialog_body_selection.as_mut() else {
            return;
        };
        if selection.target != target {
            self.dialog_body_selection = None;
            return;
        }
        selection.body_area = text_area;
        selection.scroll = scroll;
        selection.row_count = row_count;
        if row_count == 0 {
            self.dialog_body_selection = None;
            return;
        }
        let last_row = row_count.saturating_sub(1);
        selection.anchor.row = selection.anchor.row.min(last_row);
        selection.focus.row = selection.focus.row.min(last_row);
    }

    pub(in crate::tui) fn handle_dialog_body_selection_key(&mut self, key: KeyEvent) -> bool {
        if is_ctrl_char(key, 'a') {
            self.select_all_active_dialog_body();
            return true;
        }
        if is_ctrl_char(key, 'c') {
            self.copy_active_dialog_body_selection();
            return true;
        }
        false
    }

    fn select_all_active_dialog_body(&mut self) {
        let Some((target, body, text_area, scroll, row_count)) = self.active_dialog_body_model()
        else {
            self.status_message = Some("select dialog text first".to_owned());
            return;
        };
        let Some((anchor, focus)) = body.select_all_positions() else {
            self.status_message = Some("select dialog text first".to_owned());
            return;
        };
        self.dialog_body_selection = Some(DialogBodySelectionState {
            target,
            anchor,
            focus,
            dragging: false,
            body_area: text_area,
            scroll,
            row_count,
        });
    }

    fn visible_dialog_body_model_for_target(
        &self,
        target: &DialogBodySelectionTarget,
    ) -> Option<(
        DialogBodySelectionTarget,
        SelectableDialogBody,
        Rect,
        usize,
        usize,
    )> {
        self.active_dialog_body_model()
            .filter(|(active_target, ..)| active_target == target)
    }

    pub(super) fn review_effort_picker_open(&self) -> bool {
        let Some(question) = self.pending_user_question_dialog() else {
            return false;
        };
        self.user_question_state.as_ref().is_some_and(|state| {
            state.key == question.key
                && state
                    .review
                    .as_ref()
                    .is_some_and(|draft| draft.picker.is_some())
        })
    }

    fn approval_review_checkbox_position_at(
        &self,
        hit: &ApprovalBodyHit,
        question: &UserQuestionDialog,
        column: u16,
        row: u16,
    ) -> Option<usize> {
        if !matches!(
            question.presentation,
            UserQuestionPresentation::ReviewApproval { .. }
        ) || !point_in_rect(column, row, hit.text_area)
            || hit.key != question.key
            || self.plan_approval_feedback.is_some()
            || column.saturating_sub(hit.text_area.x) >= 3
        {
            return None;
        }
        let rendered_row = hit
            .scroll
            .saturating_add(row.saturating_sub(hit.text_area.y) as usize);
        hit.review_checkbox_rows
            .iter()
            .position(|&r| r == rendered_row)
    }

    pub(in crate::tui) fn dialog_body_right_click_copy_target(
        &self,
        target: &DialogBodySelectionTarget,
        column: u16,
        row: u16,
    ) -> Option<DialogBodySelectionTarget> {
        let (active_target, _, text_area, _, _) =
            self.visible_dialog_body_model_for_target(target)?;
        if !point_in_rect(column, row, text_area) {
            return None;
        }
        if matches!(active_target, DialogBodySelectionTarget::Approval { .. })
            && self.review_effort_picker_open()
        {
            return None;
        }
        if matches!(active_target, DialogBodySelectionTarget::Approval { .. })
            && self
                .pending_user_question_dialog()
                .zip(self.layout.approval_body_hit.as_ref())
                .is_some_and(|(question, hit)| {
                    self.approval_review_checkbox_position_at(hit, &question, column, row)
                        .is_some()
                })
        {
            return None;
        }
        Some(active_target)
    }

    pub(in crate::tui) fn copy_dialog_body_selection(&mut self, target: DialogBodySelectionTarget) {
        if self.subtasks.is_none() {
            self.refresh_step_preview_histories();
        }
        let Some((active_target, body, _, _, _)) =
            self.visible_dialog_body_model_for_target(&target)
        else {
            self.status_message = Some("select dialog text first".to_owned());
            return;
        };
        let Some(selection) = self
            .dialog_body_selection
            .as_ref()
            .filter(|selection| selection.target == active_target && selection.has_selection())
        else {
            self.status_message = Some("select dialog text first".to_owned());
            return;
        };
        let Some(text) = body
            .selected_text(selection.range())
            .filter(|text| !text.is_empty())
        else {
            self.status_message = Some("select dialog text first".to_owned());
            return;
        };
        match set_clipboard_text(&text) {
            Ok(()) => {
                self.error_message = None;
                self.status_message = Some("copied dialog text".to_owned());
            }
            Err(error) => {
                self.error_message = Some(format!("clipboard unavailable: {error:#}"));
            }
        }
    }

    fn copy_active_dialog_body_selection(&mut self) {
        let Some((target, _, _, _, _)) = self.active_dialog_body_model() else {
            self.status_message = Some("select dialog text first".to_owned());
            return;
        };
        self.copy_dialog_body_selection(target);
    }

    pub(in crate::tui) fn handle_dialog_body_selection_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        let Some((target, body, text_area, scroll, row_count)) = self.active_dialog_body_model()
        else {
            return false;
        };
        let Some(position) = body.position_at(text_area, scroll, column, row) else {
            return false;
        };
        self.mouse.file_press = self.dialog_file_at(&body, position);
        self.dialog_body_selection = Some(DialogBodySelectionState {
            target,
            anchor: position,
            focus: position,
            dragging: true,
            body_area: text_area,
            scroll,
            row_count,
        });
        true
    }

    fn dialog_file_at(
        &self,
        body: &SelectableDialogBody,
        position: SelectableTextPosition,
    ) -> Option<DialogFilePress> {
        if self.layout.displayed_conflict_review.is_some() {
            return self.conflict_file_at(body, position);
        }
        self.implement_file_at(body, position.row)
            .map(DialogFilePress::Implement)
    }

    pub(in crate::tui) fn release_dialog_file(&mut self, column: u16, row: u16) {
        let Some(press) = self.mouse.file_press.take() else {
            return;
        };
        let Some((target, body, area, scroll, _)) = self.active_dialog_body_model() else {
            return;
        };
        if !self
            .dialog_body_selection
            .as_ref()
            .is_some_and(|s| s.dragging && s.target == target && !s.has_selection())
            || body
                .position_at(area, scroll, column, row)
                .and_then(|p| self.dialog_file_at(&body, p))
                .as_ref()
                != Some(&press)
        {
            return;
        }
        match press {
            DialogFilePress::Implement(file) => self.open_implement_file(file, target),
            DialogFilePress::Conflict { destination, .. } => {
                self.clear_dialog_body_selection_target(&target);
                self.scroll_to_dialog_heading(destination);
            }
        }
    }

    pub(in crate::tui) fn handle_dialog_body_selection_mouse_drag(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        let Some(selection) = self.dialog_body_selection.as_ref() else {
            return false;
        };
        if !selection.dragging {
            return false;
        }
        let target = selection.target.clone();
        self.mouse.file_press = None;
        let anchor = selection.anchor;
        let Some((_, body, text_area, scroll, row_count)) = self
            .active_dialog_body_model()
            .filter(|(active_target, _, _, _, _)| *active_target == target)
        else {
            self.dialog_body_selection = None;
            return true;
        };
        if let Some(position) = body.position_at(text_area, scroll, column, row) {
            let focus = body.drag_position_from(anchor, position);
            if let Some(selection) = self.dialog_body_selection.as_mut() {
                selection.focus = focus;
                selection.body_area = text_area;
                selection.scroll = scroll;
                selection.row_count = row_count;
            }
        }
        true
    }

    pub(in crate::tui) fn finish_dialog_body_selection_drag(&mut self) {
        if let Some(selection) = self.dialog_body_selection.as_mut() {
            selection.dragging = false;
        }
    }

    fn visual_summary_dialog_body_model(
        &self,
        reading: &PlanReading,
        key: plan_visual::PlanVisualKey,
        target: DialogBodySelectionTarget,
    ) -> Option<(
        DialogBodySelectionTarget,
        SelectableDialogBody,
        Rect,
        usize,
        usize,
    )> {
        let hit = reading.visual_hit.as_ref()?;
        let state = self.plan_visuals.get(&key)?;
        let mut body =
            plan::visual_summary_body(state, hit.text_area.width, self.palette, self.icon_mode);
        if let Some(layout) = &reading.visual_projection {
            body.insert_images(layout.clone(), hit.text_area.width);
        }
        let row_count = body.row_count();
        Some((
            reading.target(target),
            body,
            hit.text_area,
            hit.scroll,
            row_count,
        ))
    }

    fn active_task_step_dialog_body_model(
        &self,
        kind: TaskStepDialogKind,
    ) -> Option<(
        DialogBodySelectionTarget,
        SelectableDialogBody,
        Rect,
        usize,
        usize,
    )> {
        match kind {
            TaskStepDialogKind::StepFailure => {
                let dialog = self.pending_step_failure_dialog()?;
                let hit = self.layout.step_failure_body_hit.as_ref()?;
                let identity = TaskStepDialogIdentity::from_dialog(dialog);
                let target = task_step_body_selection_target(kind, &identity);
                let body = SelectableDialogBody::from_exact_text(
                    Text::from(dialog.reason.clone()),
                    hit.text_area.width as usize,
                );
                let row_count = body.row_count();
                Some((target, body, hit.text_area, hit.scroll, row_count))
            }
            TaskStepDialogKind::CompletionResult => {
                let dialog = self.pending_completion_result_dialog()?;
                if let CompletionResult::Plan(plan) = &dialog.result {
                    if dialog.plan_reading.focus_visual {
                        let key = plan_visual::plan_visual_key_for_completion(dialog)?;
                        return self.visual_summary_dialog_body_model(
                            &dialog.plan_reading,
                            key,
                            completion_result_body_selection_target(dialog),
                        );
                    }
                    if dialog.plan_reading.focus_rating {
                        let hit = dialog.plan_reading.hit.as_ref()?;
                        let body =
                            plan.rating_body(hit.text_area.width, self.palette, self.icon_mode);
                        return Some((
                            dialog
                                .plan_reading
                                .target(completion_result_body_selection_target(dialog)),
                            body,
                            hit.text_area,
                            hit.scroll,
                            hit.row_count,
                        ));
                    }
                }
                let hit = self.layout.completion_result_body_hit.as_ref()?;
                let identity = TaskStepDialogIdentity::from_dialog(dialog);
                let target = task_step_body_selection_target(kind, &identity);
                let mut body =
                    completion_body(dialog, hit.text_area.width, self.palette, self.icon_mode);
                if let Some(layout) = &self.images.dialog {
                    body.insert_images(layout.clone(), hit.text_area.width);
                }
                let row_count = body.row_count();
                Some((target, body, hit.text_area, hit.scroll, row_count))
            }
        }
    }

    pub(in crate::tui) fn scroll_to_dialog_heading(&mut self, row: usize) {
        match self.current_visible_modal_dialog() {
            Some(VisibleModalDialog::CompletionResult) => {
                if !self.scroll_to_visual_heading(true, row)
                    && !self.scroll_to_rating_heading(true, row)
                {
                    self.set_completion_result_dialog_scroll(row);
                }
            }
            Some(VisibleModalDialog::StepFailure) => self.set_step_failure_dialog_scroll(row),
            _ => {
                if !self.scroll_to_visual_heading(false, row)
                    && !self.scroll_to_rating_heading(false, row)
                    && let Some(question) = self.pending_user_question_dialog()
                {
                    self.set_approval_body_scroll(&question, row);
                }
            }
        }
    }

    pub(in crate::tui) fn active_dialog_body_model(
        &self,
    ) -> Option<(
        DialogBodySelectionTarget,
        SelectableDialogBody,
        Rect,
        usize,
        usize,
    )> {
        if let Some(child) = &self.subtasks {
            let body = child.body.as_ref()?;
            return Some((
                child.target.clone(),
                body.clone(),
                child.area,
                child.scroll,
                body.row_count(),
            ));
        }
        match self.current_visible_modal_dialog()? {
            VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                if let Some(question) = self.pending_user_question_dialog()
                    && matches!(
                        question.presentation,
                        UserQuestionPresentation::Checkpoint { .. }
                            | UserQuestionPresentation::PlanApproval { .. }
                            | UserQuestionPresentation::ReviewApproval { .. }
                            | UserQuestionPresentation::Failure { .. }
                            | UserQuestionPresentation::ConflictScopeApproval { .. }
                            | UserQuestionPresentation::GitConflictResolution { .. }
                    )
                {
                    let target = approval_body_selection_target(&question);
                    if let Some(plan) = question.plan()
                        && let Some(r) = self.user_question_state.as_ref().map(|s| &s.plan_reading)
                    {
                        if r.focus_visual {
                            let key = plan_visual::plan_visual_key_for_question(&question)?;
                            return self.visual_summary_dialog_body_model(r, key, target);
                        }
                        if r.focus_rating {
                            let hit = r.hit.as_ref()?;
                            let body = plan
                                .editable_body(
                                    &r.editor,
                                    hit.text_area.width,
                                    self.palette,
                                    self.icon_mode,
                                )
                                .0;
                            return Some((
                                r.target(target),
                                body,
                                hit.text_area,
                                hit.scroll,
                                hit.row_count,
                            ));
                        }
                    }
                    let hit = self.layout.approval_body_hit.as_ref()?;
                    let (mut body, ..) = approval_dialog_body(
                        &question,
                        hit.text_area.width,
                        self.palette,
                        self.icon_mode,
                        self.user_question_state.as_ref(),
                    );
                    if let Some(layout) = &self.images.dialog {
                        body.insert_images(layout.clone(), hit.text_area.width);
                    }
                    let row_count = body.row_count();
                    return Some((target, body, hit.text_area, hit.scroll, row_count));
                }
            }
            VisibleModalDialog::StepFailure => {
                return self.active_task_step_dialog_body_model(TaskStepDialogKind::StepFailure);
            }
            VisibleModalDialog::CompletionResult => {
                return self
                    .active_task_step_dialog_body_model(TaskStepDialogKind::CompletionResult);
            }
            VisibleModalDialog::Confirmation
            | VisibleModalDialog::FeatureSuggestions
            | VisibleModalDialog::AuditFindings => {}
        }
        None
    }

    fn ensure_dialog_button_focus(
        &mut self,
        target: DialogButtonFocusTarget,
        button_count: usize,
    ) -> usize {
        self.ensure_dialog_button_focus_with_default(target, button_count, 0)
    }

    fn ensure_dialog_button_focus_with_default(
        &mut self,
        target: DialogButtonFocusTarget,
        button_count: usize,
        default_index: usize,
    ) -> usize {
        if button_count == 0 {
            return 0;
        }
        let reset = self
            .dialog_button_focus
            .as_ref()
            .is_none_or(|focus| focus.target != target);
        if reset {
            self.dialog_button_focus = Some(DialogButtonFocus {
                target,
                button_index: default_index.min(button_count.saturating_sub(1)),
            });
        }
        let focus = self
            .dialog_button_focus
            .as_mut()
            .expect("dialog button focus was initialized");
        focus.button_index = focus.button_index.min(button_count.saturating_sub(1));
        focus.button_index
    }

    fn move_dialog_button_focus(
        &mut self,
        target: DialogButtonFocusTarget,
        button_count: usize,
        delta: isize,
    ) -> usize {
        self.move_dialog_button_focus_from_default(target, button_count, 0, delta)
    }

    fn move_dialog_button_focus_from_default(
        &mut self,
        target: DialogButtonFocusTarget,
        button_count: usize,
        default_index: usize,
        delta: isize,
    ) -> usize {
        if button_count == 0 {
            return 0;
        }
        let current =
            self.ensure_dialog_button_focus_with_default(target, button_count, default_index);
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current
                .saturating_add(delta as usize)
                .min(button_count.saturating_sub(1))
        };
        let focus = self
            .dialog_button_focus
            .as_mut()
            .expect("dialog button focus was initialized");
        focus.button_index = next;
        next
    }

    pub(in crate::tui) fn clear_dialog_button_focus_target(
        &mut self,
        target: &DialogButtonFocusTarget,
    ) {
        if self
            .dialog_button_focus
            .as_ref()
            .is_some_and(|focus| &focus.target == target)
        {
            self.dialog_button_focus = None;
        }
    }

    pub(in crate::tui) fn clear_dialog_button_focus(&mut self) {
        self.dialog_button_focus = None;
    }

    fn restore_composer_focus_after_modal_dismissal(&mut self) {
        if self.pending_modal_dialog_count() == 0 {
            self.restore_composer_draft_focus();
        }
    }

    fn restore_composer_draft_focus(&mut self) {
        if !self.composer_visible() || self.composer.prompt.trim().is_empty() {
            return;
        }
        self.focus_pane = FocusPane::Composer;
        self.composer.focus = ComposerFocus::Prompt;
        self.composer.cursor = self.composer.prompt.len();
        self.composer.reset_caret_blink();
    }

    pub(in crate::tui) fn focused_confirmation_button(
        &mut self,
        message: &str,
    ) -> ConfirmationButton {
        let default_index = if self
            .confirmation
            .as_ref()
            .is_some_and(|(_, action)| action.requires_default_cancel())
        {
            1
        } else {
            0
        };
        let index = self.ensure_dialog_button_focus_with_default(
            DialogButtonFocusTarget::Confirmation(message.to_owned()),
            CONFIRMATION_BUTTONS.len(),
            default_index,
        );
        CONFIRMATION_BUTTONS[index]
    }

    fn move_confirmation_button_focus(&mut self, message: &str, delta: isize) {
        let default_index = if self
            .confirmation
            .as_ref()
            .is_some_and(|(_, action)| action.requires_default_cancel())
        {
            1
        } else {
            0
        };
        self.move_dialog_button_focus_from_default(
            DialogButtonFocusTarget::Confirmation(message.to_owned()),
            CONFIRMATION_BUTTONS.len(),
            default_index,
            delta,
        );
    }

    fn task_step_dialog_focus(
        &self,
        kind: TaskStepDialogKind,
    ) -> Option<(DialogButtonFocusTarget, usize)> {
        let (identity, count) = match kind {
            TaskStepDialogKind::StepFailure => (
                TaskStepDialogIdentity::from_dialog(self.pending_step_failure_dialog()?),
                STEP_FAILURE_BUTTONS.len(),
            ),
            TaskStepDialogKind::CompletionResult => {
                let dialog = self.pending_completion_result_dialog()?;
                (
                    TaskStepDialogIdentity::from_dialog(dialog),
                    dialog.buttons().len(),
                )
            }
        };
        Some((task_step_dialog_focus_target(kind, &identity), count))
    }

    fn focused_task_step_dialog_button_index(&mut self, kind: TaskStepDialogKind) -> Option<usize> {
        let (target, count) = self.task_step_dialog_focus(kind)?;
        Some(self.ensure_dialog_button_focus(target, count))
    }

    fn move_task_step_dialog_button_focus(&mut self, kind: TaskStepDialogKind, delta: isize) {
        let Some((target, count)) = self.task_step_dialog_focus(kind) else {
            return;
        };
        self.move_dialog_button_focus(target, count, delta);
    }

    fn focused_task_step_dialog_action(
        &mut self,
        kind: TaskStepDialogKind,
    ) -> TaskStepDialogButtonAction {
        match kind {
            TaskStepDialogKind::StepFailure => self.focused_step_failure_dialog_button().action(),
            TaskStepDialogKind::CompletionResult => {
                self.focused_completion_result_dialog_button().action()
            }
        }
    }

    pub(in crate::tui) fn focused_step_failure_dialog_button(&mut self) -> StepFailureDialogButton {
        let Some(index) =
            self.focused_task_step_dialog_button_index(TaskStepDialogKind::StepFailure)
        else {
            return StepFailureDialogButton::OpenRun;
        };
        STEP_FAILURE_BUTTONS[index]
    }

    fn move_step_failure_dialog_button_focus(&mut self, delta: isize) {
        self.move_task_step_dialog_button_focus(TaskStepDialogKind::StepFailure, delta);
    }

    pub(in crate::tui) fn focused_completion_result_dialog_button(
        &mut self,
    ) -> CompletionResultDialogButton {
        let Some(index) =
            self.focused_task_step_dialog_button_index(TaskStepDialogKind::CompletionResult)
        else {
            return CompletionResultDialogButton::OpenRun;
        };
        self.pending_completion_result_dialog()
            .map_or(CompletionResultDialogButton::OpenRun, |dialog| {
                dialog.buttons()[index]
            })
    }

    fn move_completion_result_dialog_button_focus(&mut self, delta: isize) {
        self.move_task_step_dialog_button_focus(TaskStepDialogKind::CompletionResult, delta);
    }

    pub(in crate::tui) fn focused_approval_button_for_question(
        &mut self,
        question: &UserQuestionDialog,
        button_row_visible: bool,
    ) -> Option<ApprovalButton> {
        if !button_row_visible {
            return None;
        }
        let buttons = approval_dialog_buttons_for_question(question)?;
        let default_index = approval_dialog_default_button_index(question, buttons);
        let index = self.ensure_dialog_button_focus_with_default(
            approval_dialog_focus_target(question),
            buttons.len(),
            default_index,
        );
        buttons.get(index).copied()
    }

    fn move_approval_button_focus(&mut self, question: &UserQuestionDialog, delta: isize) {
        let Some(buttons) = approval_dialog_buttons_for_question(question) else {
            return;
        };
        let default_index = approval_dialog_default_button_index(question, buttons);
        self.move_dialog_button_focus_from_default(
            approval_dialog_focus_target(question),
            buttons.len(),
            default_index,
            delta,
        );
    }

    fn focused_approval_action_button(&mut self, question: &UserQuestionDialog) -> ApprovalButton {
        self.focused_approval_button_for_question(question, true)
            .unwrap_or_else(|| approval_dialog_default_button(question))
    }

    pub(in crate::tui) fn enqueue_step_failure_dialog_for_task(&mut self, task_id: Uuid) {
        let Some(dialog) = self
            .recent_task(task_id)
            .and_then(step_failure_dialog_for_run)
        else {
            return;
        };
        self.step_failure_dialogs.push_back(dialog);
    }

    pub(in crate::tui) fn pending_step_failure_dialog(&self) -> Option<&StepFailureDialog> {
        self.active_step_failure_dialog_index()
            .and_then(|index| self.step_failure_dialogs.get(index))
    }

    pub(in crate::tui) fn pending_step_failure_dialog_mut(
        &mut self,
    ) -> Option<&mut StepFailureDialog> {
        self.active_step_failure_dialog_index()
            .and_then(|index| self.step_failure_dialogs.get_mut(index))
    }

    fn active_step_failure_dialog_index(&self) -> Option<usize> {
        active_task_step_dialog_index(
            TaskStepDialogKind::StepFailure,
            self.visible_non_question_modal.as_ref(),
            self.step_failure_dialogs.iter(),
            !self.step_failure_dialogs.is_empty(),
        )
    }

    fn remove_active_task_step_dialog(
        &mut self,
        kind: TaskStepDialogKind,
    ) -> Option<TaskStepDialogIdentity> {
        match kind {
            TaskStepDialogKind::StepFailure => {
                let index = self.active_step_failure_dialog_index()?;
                self.step_failure_dialogs
                    .remove(index)
                    .map(|dialog| TaskStepDialogIdentity::from_dialog(&dialog))
            }
            TaskStepDialogKind::CompletionResult => {
                let index = self.active_completion_result_dialog_index()?;
                let dialog = self.completion_result_dialogs.remove(index)?;
                self.cancel_plan_visual_for_dialog_close(
                    dialog.task_id,
                    &dialog.step_id,
                    dialog.execution,
                );
                Some(TaskStepDialogIdentity::from_dialog(&dialog))
            }
        }
    }

    fn clear_removed_task_step_dialog_state(
        &mut self,
        kind: TaskStepDialogKind,
        identity: &TaskStepDialogIdentity,
    ) {
        let target = task_step_dialog_focus_target(kind, identity);
        let selection_target = task_step_body_selection_target(kind, identity);
        let modal_key = task_step_dialog_modal_key(kind, identity);
        self.clear_dialog_button_focus_target(&target);
        self.clear_dialog_body_selection_target(&selection_target);
        self.clear_visible_non_question_modal_key(&modal_key);
    }

    fn dismiss_task_step_dialog(&mut self, kind: TaskStepDialogKind) {
        let preview =
            kind == TaskStepDialogKind::CompletionResult && self.visible_step_preview().is_some();
        let Some(identity) = self.remove_active_task_step_dialog(kind) else {
            return;
        };
        self.clear_removed_task_step_dialog_state(kind, &identity);
        self.sync_modal_dialog_reveal_override();
        if preview && !self.modal_dialogs_visible() {
            self.restore_composer_draft_focus();
        } else {
            self.restore_composer_focus_after_modal_dismissal();
        }
    }

    fn open_task_step_dialog_run(&mut self, kind: TaskStepDialogKind, execution: Option<u32>) {
        let Some(identity) = self.remove_active_task_step_dialog(kind) else {
            return;
        };
        self.clear_removed_task_step_dialog_state(kind, &identity);
        match kind {
            TaskStepDialogKind::CompletionResult => {
                self.open_task_execution_output(identity.task_id, execution);
            }
            TaskStepDialogKind::StepFailure => {
                self.open_dashboard_task_step_output_tab(identity.task_id, &identity.step_id);
            }
        }
        self.sync_modal_dialog_reveal_override();
    }

    fn move_task_step_dialog_button_focus_for_kind(
        &mut self,
        kind: TaskStepDialogKind,
        delta: isize,
    ) {
        match kind {
            TaskStepDialogKind::StepFailure => self.move_step_failure_dialog_button_focus(delta),
            TaskStepDialogKind::CompletionResult => {
                self.move_completion_result_dialog_button_focus(delta);
            }
        }
    }

    fn perform_task_step_dialog_action(
        &mut self,
        kind: TaskStepDialogKind,
        action: TaskStepDialogButtonAction,
    ) {
        match (kind, action) {
            (TaskStepDialogKind::StepFailure, TaskStepDialogButtonAction::OpenRun) => {
                self.open_step_failure_dialog_run();
            }
            (TaskStepDialogKind::StepFailure, TaskStepDialogButtonAction::Dismiss) => {
                self.dismiss_step_failure_dialog();
            }
            (TaskStepDialogKind::StepFailure, TaskStepDialogButtonAction::PreviewUi)
            | (TaskStepDialogKind::StepFailure, TaskStepDialogButtonAction::VisualSummary) => {}
            (_, TaskStepDialogButtonAction::ApproveFix) => {
                if self.ensure_workspace_owner("approve Fix changes")
                    && let Some(sender) = self
                        .pending_completion_result_dialog()
                        .and_then(|d| d.fix_approval.as_ref())
                {
                    if sender.try_send(()).is_err() {
                        self.error_message = Some("Fix review expired".into());
                    }
                    self.dismiss_completion_result_dialog();
                }
            }
            (_, TaskStepDialogButtonAction::TryAgain) => {
                if let Some(origin) = self
                    .pending_completion_result_dialog()
                    .and_then(CompletionResultDialog::queue_fix_origin)
                    && let Some(tx) = self.runtime_tx.clone()
                    && self.launch_fix(Some(origin), &tx)
                {
                    self.dismiss_completion_result_dialog();
                }
            }
            (_, TaskStepDialogButtonAction::OpenQueue) => {
                if let Some(item) = self
                    .pending_completion_result_dialog()
                    .and_then(|d| d.fix_origin?.item)
                    && self.open_fix_queue_item(item)
                {
                    self.dismiss_completion_result_dialog();
                }
            }
            (_, TaskStepDialogButtonAction::Continue) => {
                if let Some(dialog) = self.pending_completion_result_dialog() {
                    let id = dialog.task_id;
                    self.dismiss_completion_result_dialog();
                    self.continue_ask(id);
                }
            }
            (TaskStepDialogKind::CompletionResult, TaskStepDialogButtonAction::OpenRun) => {
                self.open_completion_result_dialog_run();
            }
            (TaskStepDialogKind::CompletionResult, TaskStepDialogButtonAction::PreviewUi) => {
                if let Some(dialog) = self.pending_completion_result_dialog().cloned()
                    && dialog.supports_preview_ui()
                    && let Some(tx) = self.runtime_tx.clone()
                    && let Some(destination) = self.capture_completion_preview_return(&dialog)
                {
                    let source = crate::ui_preview_store::UiPreviewSourceSpec::TaskStep {
                        task_id: dialog.task_id,
                        step_id: dialog.step_id.clone(),
                        execution_sequence: dialog.execution,
                        title_hint: dialog.step_id.clone(),
                    };
                    if self.open_dialog_ui_preview(
                        dialog.ui_preview_summary.as_ref(),
                        source,
                        destination,
                        &tx,
                    ) {
                        self.dismiss_completion_result_dialog();
                    }
                }
            }
            (TaskStepDialogKind::CompletionResult, TaskStepDialogButtonAction::VisualSummary) => {
                self.toggle_plan_visual_button(true);
            }
            (TaskStepDialogKind::CompletionResult, TaskStepDialogButtonAction::Dismiss) => {
                self.dismiss_completion_result_dialog();
            }
        }
    }

    fn task_step_dialog_viewport_height_for_kind(&self, kind: TaskStepDialogKind) -> u16 {
        match kind {
            TaskStepDialogKind::StepFailure => self.step_failure_dialog_viewport_height(),
            TaskStepDialogKind::CompletionResult => self.completion_result_dialog_viewport_height(),
        }
    }

    fn task_step_dialog_max_scroll_for_kind(&self, kind: TaskStepDialogKind) -> usize {
        match kind {
            TaskStepDialogKind::StepFailure => self.step_failure_dialog_max_scroll(),
            TaskStepDialogKind::CompletionResult => self.completion_result_dialog_max_scroll(),
        }
    }

    fn scroll_task_step_dialog_by_rows_for_kind(&mut self, kind: TaskStepDialogKind, delta: isize) {
        match kind {
            TaskStepDialogKind::StepFailure => self.scroll_step_failure_dialog_by_rows(delta),
            TaskStepDialogKind::CompletionResult => {
                self.scroll_completion_result_dialog_by_rows(delta);
            }
        }
    }

    fn set_task_step_dialog_scroll_for_kind(&mut self, kind: TaskStepDialogKind, scroll: usize) {
        match kind {
            TaskStepDialogKind::StepFailure => self.set_step_failure_dialog_scroll(scroll),
            TaskStepDialogKind::CompletionResult => {
                self.set_completion_result_dialog_scroll(scroll);
            }
        }
    }

    fn handle_task_step_dialog_key(&mut self, kind: TaskStepDialogKind, key: KeyEvent) {
        if self.handle_dialog_body_selection_key(key) {
            return;
        }
        match key.code {
            KeyCode::Left => self.move_task_step_dialog_button_focus_for_kind(kind, -1),
            KeyCode::Right => self.move_task_step_dialog_button_focus_for_kind(kind, 1),
            KeyCode::Enter => {
                let action = self.focused_task_step_dialog_action(kind);
                self.perform_task_step_dialog_action(kind, action);
            }
            KeyCode::Esc => {
                self.perform_task_step_dialog_action(kind, TaskStepDialogButtonAction::Dismiss);
            }
            KeyCode::Up => self.scroll_task_step_dialog_by_rows_for_kind(kind, -1),
            KeyCode::Down => self.scroll_task_step_dialog_by_rows_for_kind(kind, 1),
            KeyCode::PageUp => {
                let amount = self.task_step_dialog_viewport_height_for_kind(kind).max(1) as isize;
                self.scroll_task_step_dialog_by_rows_for_kind(kind, -amount);
            }
            KeyCode::PageDown => {
                let amount = self.task_step_dialog_viewport_height_for_kind(kind).max(1) as isize;
                self.scroll_task_step_dialog_by_rows_for_kind(kind, amount);
            }
            KeyCode::Home => self.set_task_step_dialog_scroll_for_kind(kind, 0),
            KeyCode::End => {
                let max_scroll = self.task_step_dialog_max_scroll_for_kind(kind);
                self.set_task_step_dialog_scroll_for_kind(kind, max_scroll);
            }
            _ => {}
        }
    }

    fn task_step_dialog_button_hit_at_for_kind(
        &self,
        kind: TaskStepDialogKind,
        column: u16,
        row: u16,
    ) -> Option<TaskStepDialogButtonHit> {
        match kind {
            TaskStepDialogKind::StepFailure => self
                .step_failure_dialog_button_hit_at(column, row)
                .map(TaskStepDialogButtonHit::StepFailure),
            TaskStepDialogKind::CompletionResult => self
                .completion_result_dialog_button_hit_at(column, row)
                .map(TaskStepDialogButtonHit::CompletionResult),
        }
    }

    fn task_step_dialog_hit_at_for_kind(
        &self,
        kind: TaskStepDialogKind,
        column: u16,
        row: u16,
    ) -> Option<DialogBodyHit> {
        match kind {
            TaskStepDialogKind::StepFailure => self.step_failure_dialog_hit_at(column, row),
            TaskStepDialogKind::CompletionResult => {
                self.completion_result_dialog_hit_at(column, row)
            }
        }
    }

    fn handle_task_step_dialog_mouse_down(
        &mut self,
        kind: TaskStepDialogKind,
        column: u16,
        row: u16,
    ) -> bool {
        let Some(dialog_hit) = self.task_step_dialog_hit_at_for_kind(kind, column, row) else {
            return false;
        };
        if let Some(button_hit) = self.task_step_dialog_button_hit_at_for_kind(kind, column, row) {
            self.perform_task_step_dialog_action(kind, button_hit.action());
        }
        point_in_rect(column, row, dialog_hit.dialog_area)
    }

    fn scroll_task_step_dialog_by_mouse(
        &mut self,
        kind: TaskStepDialogKind,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        let Some(hit) = self.task_step_dialog_hit_at_for_kind(kind, column, row) else {
            return false;
        };
        if point_in_rect(column, row, hit.content_area) {
            self.scroll_task_step_dialog_by_rows_for_kind(kind, delta.saturating_mul(3));
        }
        true
    }

    fn task_step_dialog_button_hit_at(
        &self,
        kind: TaskStepDialogKind,
        column: u16,
        row: u16,
    ) -> Option<TaskStepDialogButtonHit> {
        match kind {
            TaskStepDialogKind::StepFailure => self
                .layout
                .step_failure_button_hits
                .iter()
                .find(|hit| point_in_rect(column, row, hit.area))
                .copied()
                .map(TaskStepDialogButtonHit::StepFailure),
            TaskStepDialogKind::CompletionResult => self
                .layout
                .completion_result_button_hits
                .iter()
                .find(|hit| point_in_rect(column, row, hit.area))
                .copied()
                .map(TaskStepDialogButtonHit::CompletionResult),
        }
    }

    fn task_step_dialog_body_hit(&self, kind: TaskStepDialogKind) -> Option<DialogBodyHit> {
        match kind {
            TaskStepDialogKind::StepFailure => self.layout.step_failure_body_hit.clone(),
            TaskStepDialogKind::CompletionResult => self.layout.completion_result_body_hit.clone(),
        }
    }

    fn task_step_dialog_hit_at(
        &self,
        kind: TaskStepDialogKind,
        column: u16,
        row: u16,
    ) -> Option<DialogBodyHit> {
        self.task_step_dialog_body_hit(kind)
            .filter(|hit| point_in_rect(column, row, hit.dialog_area))
    }

    fn task_step_dialog_viewport_height(&self, kind: TaskStepDialogKind) -> u16 {
        self.task_step_dialog_body_hit(kind)
            .map(|hit| hit.viewport_height)
            .unwrap_or(1)
    }

    fn task_step_dialog_max_scroll(&self, kind: TaskStepDialogKind) -> usize {
        self.task_step_dialog_body_hit(kind)
            .map(|hit| hit.max_scroll)
            .unwrap_or(0)
    }

    fn with_pending_task_step_dialog_mut<R>(
        &mut self,
        kind: TaskStepDialogKind,
        f: impl FnOnce(&mut dyn TaskStepDialogAccess) -> R,
    ) -> Option<R> {
        match kind {
            TaskStepDialogKind::StepFailure => {
                let index = self.active_step_failure_dialog_index()?;
                let dialog = self.step_failure_dialogs.get_mut(index)?;
                Some(f(dialog))
            }
            TaskStepDialogKind::CompletionResult => {
                let index = self.active_completion_result_dialog_index()?;
                let dialog = self.completion_result_dialogs.get_mut(index)?;
                Some(f(dialog))
            }
        }
    }

    fn scroll_task_step_dialog_by_rows(&mut self, kind: TaskStepDialogKind, delta: isize) {
        let max_scroll = self.task_step_dialog_max_scroll(kind);
        self.with_pending_task_step_dialog_mut(kind, |dialog| {
            let current = dialog.body_scroll();
            let next = if delta.is_negative() {
                current.saturating_sub(delta.unsigned_abs())
            } else {
                current.saturating_add(delta as usize).min(max_scroll)
            };
            *dialog.body_scroll_mut() = next;
        });
    }

    fn set_task_step_dialog_scroll(&mut self, kind: TaskStepDialogKind, scroll: usize) {
        let max_scroll = self.task_step_dialog_max_scroll(kind);
        self.with_pending_task_step_dialog_mut(kind, |dialog| {
            *dialog.body_scroll_mut() = scroll.min(max_scroll);
        });
    }

    pub(in crate::tui) fn dismiss_step_failure_dialog(&mut self) {
        self.dismiss_task_step_dialog(TaskStepDialogKind::StepFailure);
    }

    fn open_step_failure_dialog_run(&mut self) {
        self.open_task_step_dialog_run(TaskStepDialogKind::StepFailure, None);
    }

    pub(in crate::tui) fn handle_step_failure_dialog_key(&mut self, key: KeyEvent) {
        self.handle_task_step_dialog_key(TaskStepDialogKind::StepFailure, key);
    }

    pub(in crate::tui) fn handle_step_failure_dialog_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        self.handle_task_step_dialog_mouse_down(TaskStepDialogKind::StepFailure, column, row)
    }

    pub(in crate::tui) fn scroll_step_failure_dialog_by_mouse(
        &mut self,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        self.scroll_task_step_dialog_by_mouse(TaskStepDialogKind::StepFailure, column, row, delta)
    }

    pub(in crate::tui) fn step_failure_dialog_button_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<StepFailureDialogButtonHit> {
        match self.task_step_dialog_button_hit_at(TaskStepDialogKind::StepFailure, column, row)? {
            TaskStepDialogButtonHit::StepFailure(hit) => Some(hit),
            TaskStepDialogButtonHit::CompletionResult(_) => None,
        }
    }

    pub(in crate::tui) fn step_failure_dialog_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DialogBodyHit> {
        self.task_step_dialog_hit_at(TaskStepDialogKind::StepFailure, column, row)
    }

    fn step_failure_dialog_viewport_height(&self) -> u16 {
        self.task_step_dialog_viewport_height(TaskStepDialogKind::StepFailure)
    }

    fn step_failure_dialog_max_scroll(&self) -> usize {
        self.task_step_dialog_max_scroll(TaskStepDialogKind::StepFailure)
    }

    fn scroll_step_failure_dialog_by_rows(&mut self, delta: isize) {
        self.scroll_task_step_dialog_by_rows(TaskStepDialogKind::StepFailure, delta);
    }

    fn set_step_failure_dialog_scroll(&mut self, scroll: usize) {
        self.set_task_step_dialog_scroll(TaskStepDialogKind::StepFailure, scroll);
    }

    pub(in crate::tui) fn show_step_preview(&mut self, dialog: CompletionResultDialog) {
        self.completion_result_dialogs
            .retain(|pending| !pending.same_result(&dialog));
        self.clear_dialog_button_focus();
        self.clear_dialog_body_selection();
        self.visible_non_question_modal = Some(completion_result_dialog_modal_key(&dialog));
        self.completion_result_dialogs.push_front(dialog);
        self.refresh_step_preview_histories();
    }

    fn visible_step_preview(&self) -> Option<&CompletionResultDialog> {
        let dialog = self.completion_result_dialogs.front()?;
        let visible = match dialog.origin?.scope {
            TaskDetailHitScope::Dashboard => self.dashboard_visible_in_any_pane(),
            TaskDetailHitScope::ArchivedTasks => self.archived_tasks_visible_in_any_pane(),
            TaskDetailHitScope::Tab => false,
        };
        visible.then_some(dialog)
    }

    #[allow(dead_code)]
    pub(in crate::tui) fn prepare_completion(run: &RecentTask) -> Option<CompletionResultDialog> {
        completion_result_dialog_for_run_with_usage(run, &BTreeMap::new())
    }

    pub(in crate::tui) fn prepare_completion_with_usage(
        run: &RecentTask,
        usage: &BTreeMap<u32, crate::tui::task_cost::AttemptUsage>,
    ) -> Option<CompletionResultDialog> {
        completion_result_dialog_for_run_with_usage(run, usage)
    }

    pub(in crate::tui) fn enqueue_completion_result_dialog_for_task(&mut self, task_id: Uuid) {
        let dialog = if self.runtime_tx.is_some() {
            self.task_dashboard_projection
                .snapshot()
                .completions
                .get(&task_id)
                .cloned()
        } else {
            let usage = self.execution_usage_map(task_id);
            self.recent_task(task_id)
                .and_then(|run| completion_result_dialog_for_run_with_usage(run, &usage))
        };
        let Some(dialog) = dialog else {
            return;
        };
        if !self
            .completion_result_dialogs
            .iter()
            .any(|d| d.same_result(&dialog))
        {
            self.completion_result_dialogs.push_back(dialog);
        }
    }

    pub(in crate::tui) fn pending_completion_result_dialog(
        &self,
    ) -> Option<&CompletionResultDialog> {
        self.active_completion_result_dialog_index()
            .and_then(|index| self.completion_result_dialogs.get(index))
    }

    pub(in crate::tui) fn pending_completion_result_dialog_mut(
        &mut self,
    ) -> Option<&mut CompletionResultDialog> {
        self.active_completion_result_dialog_index()
            .and_then(|index| self.completion_result_dialogs.get_mut(index))
    }

    pub(in crate::tui) fn active_completion_result_dialog_index(&self) -> Option<usize> {
        active_task_step_dialog_index(
            TaskStepDialogKind::CompletionResult,
            self.visible_non_question_modal.as_ref(),
            self.completion_result_dialogs.iter(),
            !self.completion_result_dialogs.is_empty(),
        )
    }

    pub(in crate::tui) fn dismiss_completion_result_dialog(&mut self) {
        self.dismiss_task_step_dialog(TaskStepDialogKind::CompletionResult);
    }

    fn open_completion_result_dialog_run(&mut self) {
        let execution = self
            .pending_completion_result_dialog()
            .and_then(|d| d.execution);
        self.open_task_step_dialog_run(TaskStepDialogKind::CompletionResult, execution);
    }

    pub(in crate::tui) fn handle_completion_result_dialog_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        let comparison_available = self
            .pending_completion_result_dialog()
            .is_some_and(|dialog| {
                matches!(&dialog.result, CompletionResult::Plan(plan) if plan.has_comparison())
            });
        if self.plan_dialog_key(true, key, comparison_available) {
            return;
        }
        if comparison_available
            && key.kind == KeyEventKind::Press
            && (key.modifiers - KeyModifiers::SHIFT).is_empty()
            && matches!(key.code, KeyCode::Char('v' | 'V'))
        {
            self.toggle_replan_comparison(true);
            return;
        }
        self.handle_task_step_dialog_key(TaskStepDialogKind::CompletionResult, key);
    }

    pub(in crate::tui) fn handle_completion_result_dialog_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        self.handle_task_step_dialog_mouse_down(TaskStepDialogKind::CompletionResult, column, row)
    }

    pub(in crate::tui) fn scroll_completion_result_dialog_by_mouse(
        &mut self,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        self.scroll_task_step_dialog_by_mouse(
            TaskStepDialogKind::CompletionResult,
            column,
            row,
            delta,
        )
    }

    pub(in crate::tui) fn completion_result_dialog_button_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<CompletionResultDialogButtonHit> {
        match self.task_step_dialog_button_hit_at(
            TaskStepDialogKind::CompletionResult,
            column,
            row,
        )? {
            TaskStepDialogButtonHit::StepFailure(_) => None,
            TaskStepDialogButtonHit::CompletionResult(hit) => Some(hit),
        }
    }

    pub(in crate::tui) fn completion_result_dialog_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DialogBodyHit> {
        self.task_step_dialog_hit_at(TaskStepDialogKind::CompletionResult, column, row)
    }

    fn completion_result_dialog_viewport_height(&self) -> u16 {
        self.task_step_dialog_viewport_height(TaskStepDialogKind::CompletionResult)
    }

    fn completion_result_dialog_max_scroll(&self) -> usize {
        self.task_step_dialog_max_scroll(TaskStepDialogKind::CompletionResult)
    }

    fn scroll_completion_result_dialog_by_rows(&mut self, delta: isize) {
        self.scroll_task_step_dialog_by_rows(TaskStepDialogKind::CompletionResult, delta);
    }

    fn set_completion_result_dialog_scroll(&mut self, scroll: usize) {
        self.set_task_step_dialog_scroll(TaskStepDialogKind::CompletionResult, scroll);
    }

    pub(in crate::tui) fn pending_feature_suggestions_dialog(
        &self,
    ) -> Option<&FeatureSuggestionsDialog> {
        self.active_feature_suggestions_dialog_index()
            .and_then(|index| self.feature_suggestions_dialogs.get(index))
    }

    pub(in crate::tui) fn pending_feature_suggestions_dialog_mut(
        &mut self,
    ) -> Option<&mut FeatureSuggestionsDialog> {
        self.active_feature_suggestions_dialog_index()
            .and_then(|index| self.feature_suggestions_dialogs.get_mut(index))
    }

    fn active_feature_suggestions_dialog_index(&self) -> Option<usize> {
        if let Some(VisibleNonQuestionModal::FeatureSuggestions { task_id }) =
            self.visible_non_question_modal.as_ref()
            && let Some(index) = self
                .feature_suggestions_dialogs
                .iter()
                .position(|dialog| dialog.task_id == *task_id)
        {
            return Some(index);
        }
        (!self.feature_suggestions_dialogs.is_empty()).then_some(0)
    }

    fn dismiss_feature_suggestions_dialog(&mut self) {
        let Some(index) = self.active_feature_suggestions_dialog_index() else {
            return;
        };
        let Some(dialog) = self.feature_suggestions_dialogs.remove(index) else {
            return;
        };
        let modal_key = feature_suggestions_dialog_modal_key(&dialog);
        self.clear_visible_non_question_modal_key(&modal_key);
        self.sync_modal_dialog_reveal_override();
        self.restore_composer_focus_after_modal_dismissal();
    }

    pub(in crate::tui) fn handle_feature_suggestions_dialog_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match key.code {
            KeyCode::Esc => self.dismiss_feature_suggestions_dialog(),
            KeyCode::Up => self.move_feature_suggestions_selection(-1),
            KeyCode::Down => self.move_feature_suggestions_selection(1),
            KeyCode::PageUp => self.scroll_feature_suggestions_page(-1),
            KeyCode::PageDown => self.scroll_feature_suggestions_page(1),
            KeyCode::Char('f') => self.toggle_feature_suggestions_filter(),
            KeyCode::Char('a') => self.confirm_add_all_visible_feature_suggestions(),
            KeyCode::Enter => {
                let selected = self
                    .pending_feature_suggestions_dialog()
                    .and_then(|dialog| {
                        feature_suggestions::visible_indices(dialog)
                            .contains(&dialog.selected)
                            .then_some(dialog.selected)
                    });
                if let Some(index) = selected
                    && let Err(error) = self.add_feature_suggestion_to_backlog(index, app_tx)
                {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn handle_feature_suggestions_dialog_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(dialog_hit) = self.feature_suggestions_dialog_hit_at(column, row) else {
            return false;
        };
        if self
            .layout
            .feature_suggestion_filter_all_hit
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            self.set_feature_suggestions_filter(FeatureSuggestionFilter::All);
        } else if self
            .layout
            .feature_suggestion_filter_sourced_hit
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            self.set_feature_suggestions_filter(FeatureSuggestionFilter::Sourced);
        } else if self
            .layout
            .feature_suggestion_add_all_hit
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            self.confirm_add_all_visible_feature_suggestions();
        } else if let Some(hit) = self.feature_suggestion_add_hit_at(column, row) {
            self.select_feature_suggestion_index(hit.index);
            if let Err(error) = self.add_feature_suggestion_to_backlog(hit.index, app_tx) {
                self.error_message = Some(format!("{error:#}"));
            }
        } else if let Some(hit) = self.feature_suggestion_row_hit_at(column, row) {
            self.select_feature_suggestion_index(hit.index);
        }
        point_in_rect(column, row, dialog_hit.dialog_area)
    }

    fn select_feature_suggestion_index(&mut self, index: usize) {
        if let Some(dialog) = self.pending_feature_suggestions_dialog_mut() {
            let index = index.min(dialog.features.len().saturating_sub(1));
            if index != dialog.selected {
                dialog.selected = index;
                dialog.detail_scroll = 0;
                dialog.detail_selected = Some(index);
                dialog.reveal_selection = true;
            }
        }
    }

    pub(in crate::tui) fn scroll_feature_suggestions_dialog_by_mouse(
        &mut self,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        if self
            .feature_suggestions_dialog_hit_at(column, row)
            .is_none()
        {
            return false;
        }
        let Some(info) = self.layout.feature_suggestions_layout_info else {
            return true;
        };
        let step = delta.saturating_mul(3);
        let in_list = self
            .layout
            .feature_suggestion_list_area
            .is_some_and(|area| point_in_rect(column, row, area));
        let in_detail = self
            .layout
            .feature_suggestion_detail_area
            .is_some_and(|area| point_in_rect(column, row, area));
        if let Some(dialog) = self.pending_feature_suggestions_dialog_mut() {
            if info.split && in_list {
                dialog.list_scroll = feature_suggestions::scroll_by(
                    dialog.list_scroll,
                    step,
                    info.list_row_count,
                    info.list_viewport,
                );
            } else if info.split && in_detail {
                dialog.detail_scroll = feature_suggestions::scroll_by(
                    dialog.detail_scroll,
                    step,
                    info.detail_row_count,
                    info.detail_viewport,
                );
            } else if !info.split && in_list {
                dialog.scroll = feature_suggestions::scroll_by(
                    dialog.scroll,
                    step,
                    info.combined_row_count,
                    info.combined_viewport,
                );
                dialog.detail_scroll = feature_suggestions::inline_detail_scroll(
                    dialog.scroll,
                    info.detail_start,
                    info.detail_row_count,
                    info.detail_viewport,
                );
            }
        }
        true
    }

    fn scroll_feature_suggestions_page(&mut self, direction: isize) {
        let Some(info) = self.layout.feature_suggestions_layout_info else {
            return;
        };
        if let Some(dialog) = self.pending_feature_suggestions_dialog_mut() {
            if info.split {
                let viewport = info.detail_viewport.max(1);
                dialog.detail_scroll = feature_suggestions::scroll_by(
                    dialog.detail_scroll,
                    direction.saturating_mul(viewport as isize),
                    info.detail_row_count,
                    viewport,
                );
            } else {
                let viewport = info.combined_viewport.max(1);
                dialog.scroll = feature_suggestions::scroll_by(
                    dialog.scroll,
                    direction.saturating_mul(viewport as isize),
                    info.combined_row_count,
                    viewport,
                );
                dialog.detail_scroll = feature_suggestions::inline_detail_scroll(
                    dialog.scroll,
                    info.detail_start,
                    info.detail_row_count,
                    info.detail_viewport,
                );
            }
        }
    }

    pub(in crate::tui) fn feature_suggestion_add_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<FeatureSuggestionAddHit> {
        self.layout
            .feature_suggestion_add_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn feature_suggestion_row_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<FeatureSuggestionRowHit> {
        self.layout
            .feature_suggestion_row_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn feature_suggestions_dialog_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DialogBodyHit> {
        self.layout
            .feature_suggestions_body_hit
            .as_ref()
            .filter(|hit| point_in_rect(column, row, hit.dialog_area))
            .cloned()
    }

    fn move_feature_suggestions_selection(&mut self, delta: isize) {
        let info = self.layout.feature_suggestions_layout_info;
        let Some(dialog) = self.pending_feature_suggestions_dialog_mut() else {
            return;
        };
        let visible = feature_suggestions::visible_indices(dialog);
        if visible.is_empty() {
            dialog.selected = 0;
            return;
        }
        let position = visible
            .iter()
            .position(|index| *index == dialog.selected)
            .unwrap_or(0);
        let new_position = if delta < 0 {
            position.saturating_sub(delta.unsigned_abs())
        } else {
            position
                .saturating_add(delta as usize)
                .min(visible.len() - 1)
        };
        let selected = visible[new_position];
        if selected != dialog.selected {
            dialog.selected = selected;
            dialog.detail_scroll = 0;
            dialog.detail_selected = Some(selected);
            dialog.reveal_selection = true;
        }
        if let Some(info) = info.filter(|info| info.split)
            && let Some((start, end)) = feature_suggestions::entry_row_range(
                dialog,
                &visible,
                dialog.selected,
                info.list_width as usize,
            )
        {
            dialog.list_scroll = feature_suggestions::ensure_visible(
                dialog.list_scroll,
                info.list_viewport,
                start,
                end,
            );
        }
    }

    fn toggle_feature_suggestions_filter(&mut self) {
        let target = match self
            .pending_feature_suggestions_dialog()
            .map(|dialog| dialog.filter)
        {
            Some(FeatureSuggestionFilter::All) => FeatureSuggestionFilter::Sourced,
            Some(FeatureSuggestionFilter::Sourced) => FeatureSuggestionFilter::All,
            None => return,
        };
        self.set_feature_suggestions_filter(target);
    }

    fn set_feature_suggestions_filter(&mut self, filter: FeatureSuggestionFilter) {
        let Some(dialog) = self.pending_feature_suggestions_dialog_mut() else {
            return;
        };
        if dialog.filter == filter {
            return;
        }
        let previous = dialog.selected;
        dialog.filter = filter;
        let visible = feature_suggestions::visible_indices(dialog);
        if !visible.contains(&previous) {
            dialog.selected = visible.first().copied().unwrap_or(0);
        }
        dialog.reveal_selection = true;
        if dialog.selected != previous {
            dialog.detail_scroll = 0;
            dialog.detail_selected = Some(dialog.selected);
        }
    }

    fn add_feature_suggestion_to_backlog(
        &mut self,
        index: usize,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(dialog_index) = self.active_feature_suggestions_dialog_index() else {
            return Ok(());
        };
        let Some((added, prompt)) = self
            .feature_suggestions_dialogs
            .get(dialog_index)
            .and_then(|dialog| dialog.features.get(index))
            .map(|item| {
                (
                    item.added,
                    feature_suggestion_backlog_prompt(&item.suggestion),
                )
            })
        else {
            return Ok(());
        };
        if added {
            return Ok(());
        }
        if !self.ensure_workspace_owner("add feature suggestions to backlog") {
            bail!("passive TUI cannot add feature suggestions to backlog");
        }
        let workflow_id = self.composer.workflow_id.clone();
        let added = add_backlog_item(&self.state_dir, prompt, workflow_id, Vec::new(), &[])?;
        if let Some(dialog) = self.feature_suggestions_dialogs.get_mut(dialog_index)
            && let Some(item) = dialog.features.get_mut(index)
        {
            item.added = true;
            dialog.selected = index.min(dialog.features.len().saturating_sub(1));
        }
        self.refresh_backlog();
        if let Some(backlog_index) = self
            .backlog_items
            .iter()
            .position(|existing| existing.id == added.id)
        {
            self.backlog_selected_line = backlog_index;
            self.backlog_scroll = backlog_index;
        }
        self.spawn_local_tracker_issue_create(added.id, &added.workflow_id, Some(app_tx));
        self.status_message = Some("added feature suggestion to backlog".to_owned());
        Ok(())
    }

    fn confirm_add_all_visible_feature_suggestions(&mut self) {
        let Some(dialog) = self.pending_feature_suggestions_dialog() else {
            return;
        };
        let count = feature_suggestions::visible_indices(dialog)
            .into_iter()
            .filter(|index| dialog.features.get(*index).is_some_and(|item| !item.added))
            .count();
        if count == 0 {
            self.status_message = Some("no visible unadded feature suggestions".to_owned());
            return;
        }
        let message = format!("Add all {count} visible, unadded feature suggestion(s) to Backlog?");
        self.confirmation = Some((
            message.clone(),
            ConfirmAction::AddVisibleFeatureSuggestions {
                task_id: dialog.task_id,
            },
        ));
        self.visible_non_question_modal = Some(VisibleNonQuestionModal::Confirmation { message });
    }

    pub(in crate::tui) fn add_all_visible_feature_suggestions(
        &mut self,
        task_id: Uuid,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let indices = self
            .feature_suggestions_dialogs
            .iter()
            .find(|dialog| dialog.task_id == task_id)
            .map(|dialog| {
                feature_suggestions::visible_indices(dialog)
                    .into_iter()
                    .filter(|index| dialog.features.get(*index).is_some_and(|item| !item.added))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut added = 0;
        for index in indices {
            self.add_feature_suggestion_to_backlog(index, app_tx)?;
            added += 1;
        }
        self.status_message = Some(format!("added {added} visible feature suggestion(s)"));
        Ok(())
    }

    pub(in crate::tui) fn pending_audit_findings_dialog(&self) -> Option<&AuditFindingsDialog> {
        self.active_audit_findings_dialog_index()
            .and_then(|index| self.audit_findings_dialogs.get(index))
    }

    pub(in crate::tui) fn pending_audit_findings_dialog_mut(
        &mut self,
    ) -> Option<&mut AuditFindingsDialog> {
        self.active_audit_findings_dialog_index()
            .and_then(|index| self.audit_findings_dialogs.get_mut(index))
    }

    fn active_audit_findings_dialog_index(&self) -> Option<usize> {
        if let Some(VisibleNonQuestionModal::AuditFindings { summary_task_id }) =
            self.visible_non_question_modal.as_ref()
            && let Some(index) = self
                .audit_findings_dialogs
                .iter()
                .position(|dialog| dialog.summary_task_id == *summary_task_id)
        {
            return Some(index);
        }
        (!self.audit_findings_dialogs.is_empty()).then_some(0)
    }

    fn dismiss_audit_findings_dialog(&mut self) {
        let Some(index) = self.active_audit_findings_dialog_index() else {
            return;
        };
        let Some(dialog) = self.audit_findings_dialogs.remove(index) else {
            return;
        };
        let modal_key = audit_findings_dialog_modal_key(&dialog);
        self.clear_visible_non_question_modal_key(&modal_key);
        self.sync_modal_dialog_reveal_override();
        self.restore_composer_focus_after_modal_dismissal();
    }

    pub(in crate::tui) fn handle_audit_findings_dialog_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match key.code {
            KeyCode::Esc => self.dismiss_audit_findings_dialog(),
            KeyCode::Up => self.move_audit_findings_selection(-1),
            KeyCode::Down => self.move_audit_findings_selection(1),
            KeyCode::Char('f') => self.toggle_audit_findings_filter(),
            KeyCode::Char('b') => {
                self.confirm_visible_audit_findings_batch(AuditFindingAction::Backlog)
            }
            KeyCode::Char('q') => {
                self.confirm_visible_audit_findings_batch(AuditFindingAction::Enqueue)
            }
            KeyCode::Left | KeyCode::Right => self.toggle_audit_finding_selected_action(),
            KeyCode::Enter => {
                if let Err(error) = self.accept_selected_audit_finding_action(app_tx) {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn handle_audit_findings_dialog_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(dialog_hit) = self.audit_findings_dialog_hit_at(column, row) else {
            return false;
        };
        if let Some(hit) = self.audit_finding_action_hit_at(column, row) {
            if let Some(dialog) = self.pending_audit_findings_dialog_mut() {
                dialog.selected = hit
                    .index
                    .min(audit_visible_card_count(dialog).saturating_sub(1));
                dialog.selected_action = hit.action;
            }
            if hit.enabled {
                let summary_task_id = self
                    .pending_audit_findings_dialog()
                    .map(|dialog| dialog.summary_task_id);
                if let Some(summary_task_id) = summary_task_id
                    && let Err(error) = self.run_audit_finding_action(
                        summary_task_id,
                        hit.index,
                        hit.action,
                        app_tx,
                    )
                {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
        } else if let Some(hit) = self.audit_finding_row_hit_at(column, row)
            && let Some(dialog) = self.pending_audit_findings_dialog_mut()
        {
            dialog.selected = hit
                .index
                .min(audit_visible_card_count(dialog).saturating_sub(1));
            dialog.selected_action = AuditFindingAction::Backlog;
        }
        point_in_rect(column, row, dialog_hit.dialog_area)
    }

    pub(in crate::tui) fn scroll_audit_findings_dialog_by_mouse(
        &mut self,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        let Some(hit) = self.audit_findings_dialog_hit_at(column, row) else {
            return false;
        };
        if point_in_rect(column, row, hit.content_area) {
            self.scroll_audit_findings_rendered_rows(
                delta.saturating_mul(3),
                hit.content_area.width,
                hit.viewport_height as usize,
            );
        }
        true
    }

    pub(in crate::tui) fn audit_finding_action_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<AuditFindingActionHit> {
        self.layout
            .audit_finding_action_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn audit_finding_row_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<AuditFindingRowHit> {
        self.layout
            .audit_finding_row_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn audit_findings_dialog_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DialogBodyHit> {
        self.layout
            .audit_findings_body_hit
            .as_ref()
            .filter(|hit| point_in_rect(column, row, hit.dialog_area))
            .cloned()
    }

    fn move_audit_findings_selection(&mut self, delta: isize) {
        let hit = self.layout.audit_findings_body_hit.clone();
        let viewport_height = hit
            .as_ref()
            .map(|hit| hit.viewport_height as usize)
            .unwrap_or(1)
            .max(1);
        let row_width = hit.as_ref().map(|hit| hit.content_area.width).unwrap_or(1);
        let Some(dialog) = self.pending_audit_findings_dialog_mut() else {
            return;
        };
        let keys = audit_card_keys(dialog);
        let len = keys.len();
        if len == 0 {
            dialog.selected = 0;
            dialog.scroll = 0;
            return;
        }
        let mut controller = ExpandableCardController::default();
        controller.update_visible(&keys, Clone::clone, |_| true);
        debug_assert_eq!(controller.visible_indices().len(), len);
        controller.select_source_index(&keys, dialog.selected, Clone::clone);
        controller.set_scroll(dialog.scroll);
        if let Some(selected) = controller.move_selection(&keys, delta, Clone::clone) {
            dialog.selected = selected;
        }
        dialog.scroll = controller.scroll();
        dialog.selected_action = AuditFindingAction::Backlog;
        let blocks = audit_finding_render_blocks(dialog, row_width);
        if let Some((selected_start, selected_end)) =
            audit_finding_selected_rendered_range(&blocks, dialog.selected)
        {
            dialog.scroll = audit_finding_scroll_to_selection(
                dialog.scroll,
                viewport_height,
                selected_start,
                selected_end,
            );
        }
        let rendered_row_count = audit_finding_blocks_rendered_row_count(&blocks);
        dialog.scroll = dialog
            .scroll
            .min(rendered_row_count.saturating_sub(viewport_height));
    }

    fn toggle_audit_findings_filter(&mut self) {
        let Some(dialog) = self.pending_audit_findings_dialog_mut() else {
            return;
        };
        let selected_key = audit_card_keys(dialog).get(dialog.selected).cloned();
        dialog.filter = match dialog.filter {
            AuditCardFilter::Actionable => AuditCardFilter::All,
            AuditCardFilter::All => AuditCardFilter::Actionable,
        };
        let keys = audit_card_keys(dialog);
        let retained =
            selected_key.and_then(|key| keys.iter().position(|candidate| *candidate == key));
        dialog.selected = retained.unwrap_or(0);
        dialog.selected_action = AuditFindingAction::Backlog;
        if retained.is_none() {
            dialog.scroll = 0;
        }
    }

    fn scroll_audit_findings_rendered_rows(
        &mut self,
        delta: isize,
        row_width: u16,
        viewport_height: usize,
    ) {
        let projection = self.images.dialog.clone().unwrap_or_default();
        let Some(dialog) = self.pending_audit_findings_dialog_mut() else {
            return;
        };
        let viewport_height = viewport_height.max(1);
        let rendered_row_count = audit_finding_rendered_row_count(dialog, row_width);
        let max_scroll = projection
            .map(rendered_row_count)
            .saturating_sub(viewport_height);
        dialog.scroll = if delta.is_negative() {
            dialog.scroll.saturating_sub(delta.unsigned_abs())
        } else {
            dialog.scroll.saturating_add(delta as usize).min(max_scroll)
        };
        if let Some(index) =
            audit_finding_index_at_rendered_row(dialog, row_width, projection.unmap(dialog.scroll))
        {
            dialog.selected = index.min(audit_visible_card_count(dialog).saturating_sub(1));
            dialog.selected_action = AuditFindingAction::Backlog;
        }
    }

    fn toggle_audit_finding_selected_action(&mut self) {
        if let Some(dialog) = self.pending_audit_findings_dialog_mut()
            && dialog.selected < dialog.findings.len()
        {
            dialog.selected_action = match dialog.selected_action {
                AuditFindingAction::Backlog => AuditFindingAction::Enqueue,
                AuditFindingAction::Enqueue => AuditFindingAction::Backlog,
            };
        }
    }

    fn accept_selected_audit_finding_action(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some((summary_task_id, finding_index, action)) = self
            .pending_audit_findings_dialog()
            .filter(|dialog| dialog.selected < dialog.findings.len())
            .map(|dialog| {
                (
                    dialog.summary_task_id,
                    dialog.selected,
                    dialog.selected_action,
                )
            })
        else {
            return Ok(());
        };
        self.run_audit_finding_action(summary_task_id, finding_index, action, app_tx)
    }

    fn confirm_visible_audit_findings_batch(&mut self, action: AuditFindingAction) {
        let Some(dialog) = self.pending_audit_findings_dialog() else {
            return;
        };
        let count = dialog
            .findings
            .iter()
            .filter(|item| {
                item.created.is_none()
                    && Self::audit_codebase_finding_is_valid_for_action(&item.finding)
                    && audit_codebase_finding_meets_min_severity(&item.finding, dialog.min_severity)
            })
            .count();
        if count == 0 {
            self.status_message = Some("no visible eligible uncreated audit findings".to_owned());
            return;
        }
        let label = match action {
            AuditFindingAction::Backlog => "add to Backlog",
            AuditFindingAction::Enqueue => "queue",
        };
        let message = format!("{label} all {count} visible, eligible, uncreated audit finding(s)?");
        self.confirmation = Some((
            message.clone(),
            ConfirmAction::BatchAuditFindings {
                summary_task_id: dialog.summary_task_id,
                action,
            },
        ));
        self.visible_non_question_modal = Some(VisibleNonQuestionModal::Confirmation { message });
    }

    pub(in crate::tui) fn run_visible_audit_findings_batch(
        &mut self,
        summary_task_id: Uuid,
        action: AuditFindingAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let indices = self
            .audit_findings_dialogs
            .iter()
            .find(|dialog| dialog.summary_task_id == summary_task_id)
            .map(|dialog| {
                dialog
                    .findings
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        item.created.is_none()
                            && Self::audit_codebase_finding_is_valid_for_action(&item.finding)
                            && audit_codebase_finding_meets_min_severity(
                                &item.finding,
                                dialog.min_severity,
                            )
                    })
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut created = 0;
        for index in indices {
            self.run_audit_finding_action(summary_task_id, index, action, app_tx)?;
            created += 1;
        }
        self.status_message = Some(format!(
            "processed {created} visible audit finding(s) with {}",
            match action {
                AuditFindingAction::Backlog => "Backlog",
                AuditFindingAction::Enqueue => "Queue",
            }
        ));
        Ok(())
    }

    pub(in crate::tui) fn run_audit_finding_action(
        &mut self,
        summary_task_id: Uuid,
        finding_index: usize,
        action: AuditFindingAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        self.run_audit_finding_action_with_visibility(
            summary_task_id,
            finding_index,
            action,
            app_tx,
            AuditFindingActionVisibility {
                should_open_output: false,
                detached: true,
                automatic_queue_now: false,
            },
        )
    }

    pub(in crate::tui) fn run_audit_finding_action_detached(
        &mut self,
        summary_task_id: Uuid,
        finding_index: usize,
        action: AuditFindingAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        self.run_audit_finding_action_with_visibility(
            summary_task_id,
            finding_index,
            action,
            app_tx,
            AuditFindingActionVisibility {
                should_open_output: false,
                detached: true,
                automatic_queue_now: true,
            },
        )
    }

    fn run_audit_finding_action_with_visibility(
        &mut self,
        summary_task_id: Uuid,
        finding_index: usize,
        action: AuditFindingAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        visibility: AuditFindingActionVisibility,
    ) -> Result<()> {
        if let Some(dialog) = self
            .audit_findings_dialogs
            .iter_mut()
            .find(|dialog| dialog.summary_task_id == summary_task_id)
        {
            dialog.selected = finding_index.min(dialog.findings.len().saturating_sub(1));
            dialog.selected_action = action;
        }
        match action {
            AuditFindingAction::Backlog => {
                self.create_audit_finding_backlog_task(summary_task_id, finding_index, app_tx)?;
            }
            AuditFindingAction::Enqueue => {
                self.queue_audit_finding_fix_task(
                    summary_task_id,
                    finding_index,
                    app_tx,
                    visibility,
                )?;
            }
        }
        self.visible_non_question_modal =
            Some(VisibleNonQuestionModal::AuditFindings { summary_task_id });
        Ok(())
    }

    fn audit_finding_context(
        &self,
        summary_task_id: Uuid,
        finding_index: usize,
    ) -> Option<(
        Utf8PathBuf,
        String,
        TaskOptions,
        AuditCodebaseFinding,
        Option<AuditFindingCreatedTask>,
    )> {
        self.audit_findings_dialogs
            .iter()
            .find(|dialog| dialog.summary_task_id == summary_task_id)
            .and_then(|dialog| {
                dialog.findings.get(finding_index).map(|item| {
                    (
                        dialog.target.clone(),
                        dialog.workflow_id.clone(),
                        dialog.options.clone(),
                        item.finding.clone(),
                        item.created.clone(),
                    )
                })
            })
    }

    fn audit_codebase_finding_is_valid_for_action(finding: &AuditCodebaseFinding) -> bool {
        [
            finding.title.as_str(),
            finding.severity.as_str(),
            finding.confidence.as_str(),
            finding.module.as_str(),
            finding.category.as_str(),
            finding.evidence.as_str(),
            finding.location.path.as_str(),
            finding.impact.as_str(),
            finding.recommendation.as_str(),
            finding.fix_prompt.as_str(),
        ]
        .into_iter()
        .all(|value| !value.trim().is_empty())
    }

    fn create_audit_finding_backlog_task(
        &mut self,
        summary_task_id: Uuid,
        finding_index: usize,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some((_, workflow_id, _, finding, created)) =
            self.audit_finding_context(summary_task_id, finding_index)
        else {
            return Ok(());
        };
        if !Self::audit_codebase_finding_is_valid_for_action(&finding) {
            return Ok(());
        }
        if created.is_some() {
            return Ok(());
        }
        if !self.ensure_workspace_owner("add audit findings to backlog") {
            bail!("passive TUI cannot add audit findings to backlog");
        }
        let prompt = finding.fix_prompt;
        let added = add_backlog_item(
            &self.state_dir,
            prompt,
            workflow_id,
            vec![summary_task_id],
            &[],
        )?;
        self.mark_audit_finding_created(
            summary_task_id,
            finding_index,
            AuditFindingCreatedTask::Backlog(added.id),
        );
        self.refresh_backlog();
        if let Some(backlog_index) = self
            .backlog_items
            .iter()
            .position(|existing| existing.id == added.id)
        {
            self.backlog_selected_line = backlog_index;
            self.backlog_scroll = backlog_index;
        }
        self.spawn_local_tracker_issue_create(added.id, &added.workflow_id, Some(app_tx));
        self.status_message = Some("added audit finding to backlog".to_owned());
        Ok(())
    }

    fn queue_audit_finding_fix_task(
        &mut self,
        summary_task_id: Uuid,
        finding_index: usize,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        visibility: AuditFindingActionVisibility,
    ) -> Result<()> {
        let Some((target, workflow_id, options, finding, created)) =
            self.audit_finding_context(summary_task_id, finding_index)
        else {
            return Ok(());
        };
        if !Self::audit_codebase_finding_is_valid_for_action(&finding) {
            return Ok(());
        }
        if created.is_some() {
            return Ok(());
        }
        if !self
            .workflows
            .iter()
            .any(|workflow| workflow.id == workflow_id)
        {
            bail!("unknown workflow '{workflow_id}'");
        }
        if !self.ensure_workspace_owner("queue audit finding fix tasks") {
            bail!("passive TUI cannot queue audit finding fix tasks");
        }
        let prompt = finding.fix_prompt;
        let depends_on = dedup_dialog_task_ids(
            options
                .depends_on()
                .iter()
                .copied()
                .chain([summary_task_id]),
        );
        let options = options.with_depends_on(depends_on);
        let mut fix_metadata = serde_json::json!({
            "summary_task_id": summary_task_id.to_string(),
            "finding_index": finding_index,
        });
        if visibility.automatic_queue_now {
            fix_metadata["automatic_queue_now"] = serde_json::json!(true);
        }
        let input = WorkflowInput {
            user_prompt: prompt.clone(),
            target,
            input: Some(serde_json::json!({
                "audit_codebase_fix": fix_metadata
            })),
            image_attachments: Vec::new(),
        };
        let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                &workflow_id,
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )?;
        let task_id = outcome.task_id;
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            self.mark_audit_finding_created(
                summary_task_id,
                finding_index,
                AuditFindingCreatedTask::Queued(task_id),
            );
            self.spawn_local_tracker_issue_create(task_id, &workflow_id, Some(app_tx));
            self.status_message = Some(format!("audit finding fix task {task_id} blocked"));
            return Ok(());
        }
        let manifest = TuiLaunchManifest::start_workflow(workflow_id.clone(), input, 1, options);
        self.enqueue_prepared_task(
            outcome,
            workflow_id.clone(),
            Some(prompt),
            None,
            visibility.should_open_output,
            visibility.detached,
            &manifest,
            app_tx,
        )?;
        self.mark_audit_finding_created(
            summary_task_id,
            finding_index,
            AuditFindingCreatedTask::Queued(task_id),
        );
        self.spawn_local_tracker_issue_create(task_id, &workflow_id, Some(app_tx));
        self.status_message = Some(format!("queued audit finding fix task {task_id}"));
        Ok(())
    }

    fn mark_audit_finding_created(
        &mut self,
        summary_task_id: Uuid,
        finding_index: usize,
        created: AuditFindingCreatedTask,
    ) {
        if let Some(dialog) = self
            .audit_findings_dialogs
            .iter_mut()
            .find(|dialog| dialog.summary_task_id == summary_task_id)
            && let Some(item) = dialog.findings.get_mut(finding_index)
        {
            dialog.selected_action = match created {
                AuditFindingCreatedTask::Backlog(_) => AuditFindingAction::Backlog,
                AuditFindingCreatedTask::Queued(_) => AuditFindingAction::Enqueue,
            };
            item.created = Some(created);
            dialog.selected = finding_index.min(dialog.findings.len().saturating_sub(1));
        }
    }

    pub(in crate::tui) fn ensure_user_question_state(
        &mut self,
        question: &UserQuestionDialog,
    ) -> &mut UserQuestionUiState {
        let key = user_question_key(question);
        let text_only = is_text_only_question(question);
        let (review, execution) = match &question.checkpoint_body {
            Some(CheckpointBody::Review(r)) => (Some(r), None),
            Some(CheckpointBody::Plan { execution, .. }) => (None, *execution),
            _ => (None, None),
        };
        let reset = !matches!(
            self.user_question_state.as_ref(),
            Some(state) if state.key == key && state.plan_reading.execution == execution
                && state.review.as_ref().map(|d| &d.checkpoint) == review
                && state.acp_request.as_deref() == question.acp_request_token()
        );
        if reset {
            let saved = self
                .saved_user_question_drafts
                .get(&key)
                .filter(|draft| draft.plan_reading.execution == execution)
                .filter(|draft| draft.review.as_ref().map(|d| &d.checkpoint) == review)
                .filter(|draft| draft.acp_request.as_deref() == question.acp_request_token())
                .cloned();
            if saved.is_none()
                && (review.is_some()
                    || matches!(question.checkpoint_body, Some(CheckpointBody::Plan { .. }))
                    || self
                        .user_question_state
                        .as_ref()
                        .is_some_and(|state| state.key == key && state.review.is_some()))
            {
                self.plan_approval_feedback = None;
                self.clear_dialog_body_selection_target(&approval_body_selection_target(question));
            }
            let mut draft = saved.clone().unwrap_or_else(UserQuestionDraftState::new);
            if saved.is_none() {
                if question
                    .question_kind
                    .and_then(HarnessQuestionKind::other_option_index)
                    == Some(0)
                {
                    draft.editing_notes = true;
                }
                let len = question.options.len();
                let other = question
                    .question_kind
                    .and_then(HarnessQuestionKind::other_option_index);
                if question
                    .question_kind
                    .is_some_and(HarnessQuestionKind::is_multi_select)
                {
                    draft.checked_options = question
                        .restored_indices
                        .iter()
                        .copied()
                        .filter(|&index| index < len && Some(index) != other)
                        .collect();
                } else if let Some(&index) = question.restored_indices.first()
                    && index < len
                {
                    draft.selected_option = index;
                }
            }
            if text_only {
                draft.editing_notes = true;
            }
            draft.plan_reading.execution = execution;
            draft.plan_reading.focus_rating = false;
            draft.plan_reading.focus_visual = false;
            draft.plan_reading.plan_collapsed = false;
            draft.plan_reading.plan_collapsed_bar = None;
            draft.plan_reading.visual_hit = None;
            draft.plan_reading.visual_header_toggle = None;
            draft.plan_reading.visual_action_button = None;
            draft.plan_reading.visual_diagram_targets.clear();
            let visual_state = plan_visual::plan_visual_key_for_question(question)
                .and_then(|k| self.plan_visuals.get(&k));
            if visual_state.is_none() {
                draft.plan_reading.visual_expanded = false;
                draft.plan_reading.visual_user_collapsed = false;
            } else if draft.plan_reading.visual_expanded
                && matches!(visual_state, Some(plan_visual::PlanVisualState::Ready(_)))
            {
                draft.plan_reading.focus_visual = true;
                draft.plan_reading.plan_collapsed = true;
            }
            if saved.is_none() {
                draft.plan_reading.editor.refactor =
                    question.plan().and_then(|p| p.refactor_override);
                draft.plan_reading.expanded = true;
            }
            draft.acp_request = question.acp_request_token().map(str::to_owned);
            if saved.is_none() {
                draft.review = review.map(|checkpoint| ReviewDraft {
                    pending: None,
                    choices: Default::default(),
                    reviewed_by: self.recent_task(question.task_id).and_then(|run| {
                        let e = run.metadata.latest_step_execution(&question.step_id)?;
                        Some(model_execution::request_label(
                            model_execution::main(&run.metadata, e)?,
                            None,
                            self.icon_mode,
                        ))
                    }),
                    effort: None,
                    picker: None,
                    context: None,
                    checkpoint: checkpoint.clone(),
                    checked: checkpoint
                        .artifact
                        .checklist()
                        .iter()
                        .map(|row| row.impact.qualifies(checkpoint.minimum))
                        .collect(),
                    cursor: 0,
                    reveal_cursor: false,
                    error: None,
                });
            }
            draft.selected_option = if question.options.is_empty() {
                0
            } else {
                draft
                    .selected_option
                    .min(question.options.len().saturating_sub(1))
            };
            let permission_title = permission_question_title(question);
            self.user_question_state = Some(UserQuestionUiState::new(
                key.clone(),
                draft,
                permission_title,
            ));
        }
        let state = self
            .user_question_state
            .as_mut()
            .expect("user question state was initialized");
        if text_only {
            state.draft.editing_notes = true;
        }
        if question.plan().is_some()
            && let Some(choices) = self
                .dashboard_task_projections
                .get(&question.task_id)
                .and_then(|p| p.plan_models.as_ref())
        {
            state.plan_reading.editor.choices = Some(choices.clone());
        }
        if let Some(draft) = state.review.as_mut()
            && let Some(context) = self
                .dashboard_task_projections
                .get(&question.task_id)
                .and_then(|p| p.review_efforts.get(&question.step_id))
            && !std::sync::Arc::ptr_eq(&draft.choices, &context.choices)
            && let Some(task) = self
                .recent_tasks
                .iter()
                .find(|t| t.metadata.id == question.task_id)
        {
            draft.refresh_choices(context, &task.metadata);
        }
        if question.options.is_empty() {
            state.selected_option = 0;
        } else {
            state.selected_option = state
                .selected_option
                .min(question.options.len().saturating_sub(1));
        }
        if question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_multi_select)
        {
            let other = question
                .question_kind
                .and_then(HarnessQuestionKind::other_option_index);
            let len = question.options.len();
            state
                .checked_options
                .retain(|&index| index < len && Some(index) != other);
        } else {
            state.checked_options.clear();
        }
        state
    }

    pub(in crate::tui) fn stash_current_user_question_state(&mut self) {
        let Some(state) = self.user_question_state.as_ref() else {
            return;
        };
        self.saved_user_question_drafts
            .insert(state.key.clone(), state.draft.clone());
    }

    fn dismiss_user_question_dialog(&mut self, question: &UserQuestionDialog) {
        self.cancel_plan_visual_for_question(question);
        let selection_target = approval_body_selection_target(question);
        self.clear_dialog_body_selection_target(&selection_target);
        if question.key.workflow_task_id().is_some() {
            let feedback = self.plan_approval_feedback.take();
            let state = self.ensure_user_question_state(question);
            state.editing_notes = false;
            if let Some(feedback) = feedback.filter(|feedback| feedback.key == question.key) {
                state.notes = feedback.edit;
            }
            if let Some(review) = state.review.as_mut() {
                review.error = None;
                review.reveal_cursor = false;
                review.picker = None;
            }
        }
        self.stash_current_user_question_state();
        let key = user_question_key(question);
        if let Some(task_key) = question.live_task_key {
            self.dismiss_live_user_question_dialog(task_key, &key);
        } else {
            self.dismissed_user_questions.insert(key.clone());
        }
        self.release_protected_user_question(&key);
        self.user_question_state = None;
        self.sync_modal_dialog_reveal_override();
        self.restore_composer_focus_after_modal_dismissal();
    }

    fn dismiss_live_user_question_dialog(&mut self, task_key: TaskKey, key: &UserQuestionKey) {
        self.dismissed_user_questions.insert(key.clone());
        if let Some(active) = self.active_tasks.get_mut(&task_key)
            && let Some(task_id) = active.task_id
            && let Some(next) = active.queued_live_questions.pop_front()
        {
            // A queued request can reuse the very same task and step.
            let next_key = UserQuestionKey::question(task_id, next.step_id.clone());
            self.dismissed_user_questions.remove(&next_key);
            self.saved_user_question_drafts.remove(&next_key);
            active.pending_live_question = Some(next);
        }
    }

    pub(in crate::tui) fn pending_unprotected_user_question_dialog(
        &self,
    ) -> Option<UserQuestionDialog> {
        if let Some(dialog) = self.pending_codex_session_user_question_dialog() {
            return Some(dialog);
        }

        if let Some(dialog) = self.pending_live_user_question_dialog() {
            return Some(dialog);
        }

        self.pending_persisted_user_question_dialog()
    }

    pub(in crate::tui) fn pending_user_question_dialog(&self) -> Option<UserQuestionDialog> {
        let mut dialog = self
            .protected_user_question_dialog()
            .or_else(|| self.pending_unprotected_user_question_dialog())?;
        if (!self.owns_workspace() || self.plan_approval_feedback.is_some())
            && let Some(CheckpointBody::Plan {
                document: Some(p), ..
            }) = &mut dialog.checkpoint_body
        {
            p.split = None;
        }
        Some(dialog)
    }

    pub(in crate::tui) fn select_visible_modal_dialog(&mut self) -> Option<VisibleModalDialog> {
        if !self.modal_dialogs_visible() {
            self.visible_non_question_modal = None;
            self.worktree_prune_confirmation_anchor = None;
            return None;
        }
        let dashboard_visible = self.dashboard_visible_in_any_pane();

        if self.protected_user_question_dialog().is_some() {
            return Some(VisibleModalDialog::ProtectedUserQuestion);
        }
        if self.protected_user_question_key.is_some() {
            self.protected_user_question_key = None;
        }
        if let Some(dialog) = self.visible_step_preview() {
            self.visible_non_question_modal = Some(completion_result_dialog_modal_key(dialog));
            return Some(VisibleModalDialog::CompletionResult);
        }

        let confirmation_visible = self.confirmation_host_visible(dashboard_visible);

        if let Some(latched) = self.visible_non_question_modal.clone() {
            if self.visible_non_question_modal_backed(&latched) {
                let host_visible = match &latched {
                    VisibleNonQuestionModal::Confirmation { .. } => confirmation_visible,
                    _ => dashboard_visible,
                };
                if host_visible {
                    return Some(latched.dialog());
                }
            } else {
                self.visible_non_question_modal = None;
            }
        }

        if let Some((message, action)) = &self.confirmation
            && confirmation_visible
        {
            if !matches!(action, ConfirmAction::PruneIdleWorktrees) {
                self.worktree_prune_confirmation_anchor = None;
            }
            self.visible_non_question_modal = Some(VisibleNonQuestionModal::Confirmation {
                message: message.clone(),
            });
            return Some(VisibleModalDialog::Confirmation);
        }
        let visible_question = if dashboard_visible {
            self.pending_unprotected_user_question_dialog()
        } else {
            self.pending_codex_session_user_question_dialog()
        };
        if visible_question.is_some() {
            return Some(VisibleModalDialog::UserQuestion);
        }
        if !dashboard_visible {
            return None;
        }
        if let Some(dialog) = self.step_failure_dialogs.front() {
            self.visible_non_question_modal = Some(step_failure_dialog_modal_key(dialog));
            return Some(VisibleModalDialog::StepFailure);
        }
        if let Some(dialog) = self.completion_result_dialogs.front() {
            self.visible_non_question_modal = Some(completion_result_dialog_modal_key(dialog));
            return Some(VisibleModalDialog::CompletionResult);
        }
        if let Some(dialog) = self.feature_suggestions_dialogs.front() {
            self.visible_non_question_modal = Some(feature_suggestions_dialog_modal_key(dialog));
            return Some(VisibleModalDialog::FeatureSuggestions);
        }
        if let Some(dialog) = self.audit_findings_dialogs.front() {
            self.visible_non_question_modal = Some(audit_findings_dialog_modal_key(dialog));
            return Some(VisibleModalDialog::AuditFindings);
        }
        None
    }

    pub(in crate::tui) fn current_visible_modal_dialog(&self) -> Option<VisibleModalDialog> {
        if !self.modal_dialogs_visible() {
            return None;
        }
        let dashboard_visible = self.dashboard_visible_in_any_pane();
        let confirmation_visible = self.confirmation_host_visible(dashboard_visible);
        if self.protected_user_question_dialog().is_some() {
            return Some(VisibleModalDialog::ProtectedUserQuestion);
        }
        if self.visible_step_preview().is_some() {
            return Some(VisibleModalDialog::CompletionResult);
        }
        if let Some(latched) = self.visible_non_question_modal.as_ref()
            && self.visible_non_question_modal_backed(latched)
            && match latched {
                VisibleNonQuestionModal::Confirmation { .. } => confirmation_visible,
                _ => dashboard_visible,
            }
        {
            return Some(latched.dialog());
        }
        if confirmation_visible {
            return Some(VisibleModalDialog::Confirmation);
        }
        let visible_question = if dashboard_visible {
            self.pending_unprotected_user_question_dialog()
        } else {
            self.pending_codex_session_user_question_dialog()
        };
        if visible_question.is_some() {
            return Some(VisibleModalDialog::UserQuestion);
        }
        if !dashboard_visible {
            return None;
        }
        if self.step_failure_dialogs.front().is_some() {
            return Some(VisibleModalDialog::StepFailure);
        }
        if self.completion_result_dialogs.front().is_some() {
            return Some(VisibleModalDialog::CompletionResult);
        }
        if self.feature_suggestions_dialogs.front().is_some() {
            return Some(VisibleModalDialog::FeatureSuggestions);
        }
        if self.audit_findings_dialogs.front().is_some() {
            return Some(VisibleModalDialog::AuditFindings);
        }
        None
    }

    pub(in crate::tui) fn clear_visible_non_question_modal(&mut self) {
        self.visible_non_question_modal = None;
    }

    pub(in crate::tui) fn clear_visible_non_question_modal_key(
        &mut self,
        key: &VisibleNonQuestionModal,
    ) {
        if self
            .visible_non_question_modal
            .as_ref()
            .is_some_and(|visible| visible == key)
        {
            self.visible_non_question_modal = None;
        }
    }

    fn task_step_dialog_backed(
        &self,
        kind: TaskStepDialogKind,
        task_id: Uuid,
        step_id: &str,
    ) -> bool {
        match kind {
            TaskStepDialogKind::StepFailure => self
                .step_failure_dialogs
                .iter()
                .any(|dialog| task_step_dialog_matches(dialog, task_id, step_id)),
            TaskStepDialogKind::CompletionResult => self
                .completion_result_dialogs
                .iter()
                .any(|dialog| task_step_dialog_matches(dialog, task_id, step_id)),
        }
    }

    fn visible_non_question_modal_backed(&self, key: &VisibleNonQuestionModal) -> bool {
        match key {
            VisibleNonQuestionModal::Confirmation { message } => self
                .confirmation
                .as_ref()
                .is_some_and(|(current, _)| current == message),
            VisibleNonQuestionModal::StepFailure { task_id, step_id } => {
                self.task_step_dialog_backed(TaskStepDialogKind::StepFailure, *task_id, step_id)
            }
            VisibleNonQuestionModal::CompletionResult { task_id, step_id } => self
                .task_step_dialog_backed(TaskStepDialogKind::CompletionResult, *task_id, step_id),
            VisibleNonQuestionModal::FeatureSuggestions { task_id } => self
                .feature_suggestions_dialogs
                .iter()
                .any(|dialog| dialog.task_id == *task_id),
            VisibleNonQuestionModal::AuditFindings { summary_task_id } => self
                .audit_findings_dialogs
                .iter()
                .any(|dialog| dialog.summary_task_id == *summary_task_id),
        }
    }

    pub(in crate::tui) fn modal_dialog_notice(&self) -> Option<ModalDialogNotice> {
        let count = self.pending_modal_dialog_count();
        if count == 0 || self.modal_dialogs_visible() {
            return None;
        }
        Some(ModalDialogNotice {
            kind: self.pending_modal_dialog_notice_kind()?,
            count,
        })
    }

    fn immediate_confirmation(&self) -> bool {
        match &self.confirmation {
            Some((
                _,
                ConfirmAction::DiscardChat { .. }
                | ConfirmAction::ReplaceGlobalDefaults
                | ConfirmAction::StartTrackerBacklogAnyway { .. },
            )) => true,
            Some((
                _,
                ConfirmAction::KillCodexSession { .. }
                | ConfirmAction::ClosePane { .. }
                | ConfirmAction::QuitWithLiveTerminals
                | ConfirmAction::QuitAfterAbortAllTasks
                | ConfirmAction::QuitWithLiveInteractive,
            )) => self.tabs.iter().any(|tab| self.has_unsent_chat(tab)),
            _ => false,
        }
    }

    pub(in crate::tui) fn modal_dialogs_visible(&self) -> bool {
        if self.immediate_confirmation() {
            return true;
        }
        if self
            .active_tab_id()
            .and_then(|id| self.tab_by_id(id))
            .is_some_and(|t| matches!(&t.kind,MainTabKind::File(f) if f.link_origin.is_some()))
        {
            return false;
        }
        if self.visible_step_preview().is_some() && self.protected_user_question_dialog().is_none()
        {
            return true;
        }
        self.pending_modal_dialog_count() > 0
            && self.pending_modal_dialog_host_visible()
            && (self.modal_dialog_reveal_override || self.composer.prompt.trim().is_empty())
    }

    pub(in crate::tui) fn reveal_pending_modal_dialogs(&mut self) {
        if self.pending_modal_dialog_count() == 0 {
            self.modal_dialog_reveal_override = false;
            return;
        }
        match self.pending_modal_dialog_reveal_target() {
            Some(ModalDialogRevealTarget::Dashboard) => {
                self.open_existing_dashboard_or_create();
            }
            Some(ModalDialogRevealTarget::CodexSession(tab_id)) => {
                self.activate_tab_by_id(tab_id);
                self.restore_dismissed_codex_session_question_for_tab(tab_id);
            }
            None => {
                self.modal_dialog_reveal_override = false;
                return;
            }
        }
        self.modal_dialog_reveal_override = true;
        self.clear_transient_overlays();
    }

    fn confirmation_host_visible(&self, dashboard_visible: bool) -> bool {
        let Some((_, action)) = &self.confirmation else {
            return false;
        };
        if dashboard_visible || self.immediate_confirmation() {
            return true;
        }
        matches!(action, ConfirmAction::StopAcpTurn { tab_id, .. } if self
            .pane_tree
            .active_tab_ids()
            .into_iter()
            .any(|visible_tab_id| visible_tab_id == *tab_id))
    }

    fn pending_modal_dialog_host_visible(&self) -> bool {
        let dashboard_visible = self.dashboard_visible_in_any_pane();
        let confirmation_visible = self.confirmation_host_visible(dashboard_visible);
        if let Some(question) = self.protected_user_question_dialog() {
            return match modal_dialog_reveal_target_for_question(&question) {
                ModalDialogRevealTarget::Dashboard => dashboard_visible,
                ModalDialogRevealTarget::CodexSession(tab_id) => self
                    .pane_tree
                    .active_tab_ids()
                    .into_iter()
                    .any(|visible_tab_id| visible_tab_id == tab_id),
            };
        }
        if let Some(latched) = self.visible_non_question_modal.as_ref()
            && self.visible_non_question_modal_backed(latched)
            && match latched {
                VisibleNonQuestionModal::Confirmation { .. } => confirmation_visible,
                _ => dashboard_visible,
            }
        {
            return true;
        }
        if confirmation_visible {
            return true;
        }
        if self.pending_codex_session_user_question_dialog().is_some() {
            return true;
        }
        dashboard_visible
            && (self.pending_live_user_question_dialog().is_some()
                || self.pending_persisted_user_question_dialog().is_some()
                || self.step_failure_dialogs.front().is_some()
                || self.completion_result_dialogs.front().is_some()
                || self.feature_suggestions_dialogs.front().is_some()
                || self.audit_findings_dialogs.front().is_some())
    }

    fn pending_modal_dialog_reveal_target(&self) -> Option<ModalDialogRevealTarget> {
        if let Some(question) = self.protected_user_question_dialog() {
            return Some(modal_dialog_reveal_target_for_question(&question));
        }
        if let Some((tab_id, _)) = self
            .protected_user_question_key
            .as_ref()
            .filter(|key| {
                self.pending_codex_session_user_question_keys()
                    .contains(key)
            })
            .and_then(|key| key.codex_session_identity())
        {
            return Some(ModalDialogRevealTarget::CodexSession(tab_id));
        }
        if let Some((_, action)) = &self.confirmation {
            return Some(match action {
                ConfirmAction::StopAcpTurn { tab_id, .. }
                    if !self.dashboard_visible_in_any_pane() =>
                {
                    ModalDialogRevealTarget::CodexSession(*tab_id)
                }
                _ => ModalDialogRevealTarget::Dashboard,
            });
        }
        if let Some(question) = self.pending_codex_session_user_question_dialog_including_hidden() {
            return Some(modal_dialog_reveal_target_for_question(&question));
        }
        if self.pending_live_user_question_dialog().is_some()
            || self.pending_persisted_user_question_dialog().is_some()
            || self.step_failure_dialogs.front().is_some()
            || self.completion_result_dialogs.front().is_some()
            || self.feature_suggestions_dialogs.front().is_some()
            || self.audit_findings_dialogs.front().is_some()
        {
            return Some(ModalDialogRevealTarget::Dashboard);
        }
        None
    }

    pub(in crate::tui) fn sync_modal_dialog_reveal_override(&mut self) {
        if self.pending_modal_dialog_count() == 0 {
            self.modal_dialog_reveal_override = false;
            self.visible_non_question_modal = None;
        }
    }

    pub(in crate::tui) fn pending_modal_dialog_count(&self) -> usize {
        let protected_count = usize::from(self.protected_user_question_dialog().is_some());
        protected_count
            + usize::from(self.confirmation.is_some())
            + self.pending_codex_session_user_question_dialog_count()
            + self.pending_unprotected_user_question_dialog_count()
            + self.step_failure_dialogs.len()
            + self.completion_result_dialogs.len()
            + self.feature_suggestions_dialogs.len()
            + self.audit_findings_dialogs.len()
    }

    fn pending_modal_dialog_notice_kind(&self) -> Option<ModalDialogNoticeKind> {
        if let Some(question) = self.protected_user_question_dialog() {
            return Some(modal_notice_kind_for_question(&question));
        }
        if self.confirmation.is_some() {
            return Some(ModalDialogNoticeKind::Confirmation);
        }
        if let Some(question) = self.pending_codex_session_user_question_dialog_including_hidden() {
            return Some(modal_notice_kind_for_question(&question));
        }
        if let Some(question) = self.pending_unprotected_user_question_dialog() {
            return Some(modal_notice_kind_for_question(&question));
        }
        if self.pending_step_failure_dialog().is_some() {
            return Some(ModalDialogNoticeKind::StepFailure);
        }
        if self.pending_completion_result_dialog().is_some() {
            return Some(ModalDialogNoticeKind::CompletionResult);
        }
        if self.pending_feature_suggestions_dialog().is_some() {
            return Some(ModalDialogNoticeKind::FeatureSuggestions);
        }
        if self.pending_audit_findings_dialog().is_some() {
            return Some(ModalDialogNoticeKind::AuditFindings);
        }
        None
    }

    fn pending_codex_session_user_question_dialog_count(&self) -> usize {
        let protected = self.protected_user_question_key.as_ref();
        self.pending_codex_session_user_question_keys()
            .into_iter()
            .filter(|key| Some(key) != protected)
            .count()
    }

    fn pending_codex_session_user_question_dialog_including_hidden(
        &self,
    ) -> Option<UserQuestionDialog> {
        self.tabs.iter().find_map(|tab| {
            let MainTabKind::CodexSession(session) = &tab.kind else {
                return None;
            };
            let (turn_generation, pending) =
                match (&session.pending_question, session.active_turn_generation) {
                    (Some(pending), Some(generation)) => (generation, pending),
                    (None, _) => match (
                        session.opencode_background.dialogs.front(),
                        session.opencode_background.dialog_keys.front(),
                    ) {
                        (Some(pending), Some(key)) => (*key, pending),
                        _ => return None,
                    },
                    _ => return None,
                };
            Some(UserQuestionDialog {
                failed_git: false,
                failed_plan: false,
                finish_without_patch: false,
                explain: pending.explain.clone(),
                key: UserQuestionKey::codex_session(tab.id, turn_generation),
                question_path: None,
                task_id: Uuid::nil(),
                step_id: format!("codex-session-{}-{}", tab.id, turn_generation),
                question: pending.question.clone(),
                presentation: UserQuestionPresentation::Question,
                options: pending.options.clone(),
                checkpoint_body: None,
                ui_preview_summary: None,
                live_task_key: None,
                question_kind: Some(pending.kind),
                restored_indices: pending.restored_indices.clone(),
            })
        })
    }

    fn pending_unprotected_user_question_dialog_count(&self) -> usize {
        let protected = self.protected_user_question_key.as_ref();
        let mut count = 0;
        for active in self.active_tasks.values() {
            let Some(task_id) = active.task_id else {
                continue;
            };
            if let Some(question) = &active.pending_live_question {
                let key = UserQuestionKey::question(task_id, question.step_id.clone());
                if Some(&key) != protected && !self.dismissed_user_questions.contains(&key) {
                    count += 1;
                }
            }
            for question in &active.queued_live_questions {
                let key = UserQuestionKey::question(task_id, question.step_id.clone());
                if Some(&key) != protected && !self.dismissed_user_questions.contains(&key) {
                    count += 1;
                }
            }
        }
        for run in &self.recent_tasks {
            if let Some((key, _)) = self.visible_restored_blocked_question(run) {
                if Some(&key) != protected {
                    count += 1;
                }
                continue;
            }
            if run.metadata.status != TaskStatus::WaitingForUser {
                continue;
            }
            for step in &run.metadata.steps {
                if step.status != crate::artifacts::StepStatus::WaitingForUser {
                    continue;
                }
                let Some(key) = self.waiting_question_key(run, step) else {
                    continue;
                };
                if Some(&key) != protected && !self.dismissed_user_questions.contains(&key) {
                    count += 1;
                }
            }
        }
        count
    }

    pub(in crate::tui) fn protected_user_question_waiter_count(&self) -> usize {
        let Some(protected) = self.protected_user_question_key.as_ref() else {
            return 0;
        };
        let mut count = 0;
        for key in self.pending_codex_session_user_question_keys() {
            if !self.dismissed_user_questions.contains(&key) && protected != &key {
                count += 1;
            }
        }
        for active in self.active_tasks.values() {
            let Some(task_id) = active.task_id else {
                continue;
            };
            if let Some(question) = &active.pending_live_question {
                let key = UserQuestionKey::question(task_id, question.step_id.clone());
                if !self.dismissed_user_questions.contains(&key) && protected != &key {
                    count += 1;
                }
            }
            for question in &active.queued_live_questions {
                let key = UserQuestionKey::question(task_id, question.step_id.clone());
                if !self.dismissed_user_questions.contains(&key) || protected == &key {
                    count += 1;
                }
            }
        }
        for run in &self.recent_tasks {
            if run.metadata.status != TaskStatus::WaitingForUser {
                continue;
            }
            for step in &run.metadata.steps {
                if step.status != crate::artifacts::StepStatus::WaitingForUser {
                    continue;
                }
                let Some(key) = self.waiting_question_key(run, step) else {
                    continue;
                };
                if !self.dismissed_user_questions.contains(&key) && protected != &key {
                    count += 1;
                }
            }
        }
        count
    }

    fn pending_persisted_user_question_dialog(&self) -> Option<UserQuestionDialog> {
        let selected = self
            .selected_task_card
            .and_then(|selection| match selection {
                TaskCardSelection::Recent(task_id) => self.recent_tasks.iter().find(|run| {
                    run.metadata.id == task_id && self.task_has_visible_persisted_question(run)
                }),
                TaskCardSelection::Session(_) => None,
                TaskCardSelection::Active(task_key) => self
                    .active_tasks
                    .get(&task_key)
                    .and_then(|active| active.task_id)
                    .and_then(|task_id| {
                        self.recent_tasks.iter().find(|run| {
                            run.metadata.id == task_id
                                && self.task_has_visible_persisted_question(run)
                        })
                    }),
            });
        let run = selected.or_else(|| {
            self.recent_tasks
                .iter()
                .filter(|run| {
                    run.metadata.status == TaskStatus::WaitingForUser
                        && self.task_has_visible_waiting_question(run)
                })
                .min_by_key(|run| run.metadata.created_at)
        })?;
        let step = self.visible_persisted_question_step(run)?;
        self.persisted_user_question_dialog(run, &step.id)
    }

    pub(in crate::tui) fn protected_user_question_dialog(&self) -> Option<UserQuestionDialog> {
        let protected = self.protected_user_question_key.as_ref()?;
        if self.dismissed_user_questions.contains(protected) {
            return None;
        }
        if let Some((tab_id, turn_generation)) = protected.codex_session_identity() {
            return self
                .codex_session_user_question_dialog_for(tab_id)
                .filter(|dialog| {
                    dialog.key == *protected
                        && dialog
                            .key
                            .codex_session_identity()
                            .is_some_and(|(_, generation)| generation == turn_generation)
                });
        }
        if let Some(dialog) = live_user_question_dialog_for_key(self, protected) {
            return Some(dialog);
        }
        let (task_id, step_id, _) = protected.workflow_identity()?;
        self.recent_tasks
            .iter()
            .find(|run| run.metadata.id == task_id && self.task_has_visible_persisted_question(run))
            .and_then(|run| self.persisted_user_question_dialog(run, step_id))
            .filter(|dialog| user_question_key(dialog) == *protected)
    }

    pub(in crate::tui) fn protect_user_question_dialog(&mut self, question: &UserQuestionDialog) {
        self.protected_user_question_key = Some(question.key.clone());
    }

    pub(in crate::tui) fn release_protected_user_question(&mut self, key: &UserQuestionKey) {
        if self
            .pending_user_question_submission
            .as_ref()
            .is_some_and(|pending| &pending.key == key)
        {
            self.pending_user_question_submission = None;
        }
        self.clear_dialog_button_focus_target(&DialogButtonFocusTarget::UserQuestion(key.clone()));
        if self
            .protected_user_question_key
            .as_ref()
            .is_some_and(|protected| protected == key)
        {
            self.protected_user_question_key = None;
        }
    }

    pub(in crate::tui) fn restore_dismissed_user_question(&mut self, key: &UserQuestionKey) {
        self.dismissed_user_questions.remove(key);
        self.modal_dialog_reveal_override = true;
    }

    pub(in crate::tui) fn clear_transient_overlays(&mut self) {
        self.dashboard_progress_dialog = None;
        self.subtask_details = None;
        self.git_view.menu = None;
        self.progress_dialog = None;
        self.command_palette = None;
        self.review_picker = None;
        self.ui_preview_picker = None;
        self.branch_picker = None;
        self.project_picker = None;
        self.settings.popover = None;
        self.settings.prompts.confirmation = None;
        self.restore_committed_theme();
        self.charts.picker = None;
        self.composer.popover = None;
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.harness_limits_overlay = None;
    }

    fn persisted_user_question_dialog(
        &self,
        run: &RecentTask,
        step_id: &str,
    ) -> Option<UserQuestionDialog> {
        let dialog = self
            .dashboard_task_projections
            .get(&run.metadata.id)?
            .questions
            .get(step_id)?;
        let step = run.metadata.step(step_id)?;
        (step.pending_question == dialog.question_path
            && dialog.key == UserQuestionKey::new(run.metadata.id, step, &dialog.presentation))
        .then(|| dialog.as_ref().clone())
    }

    pub(in crate::tui) fn prepare_question_dialog(
        run: &RecentTask,
        step_id: &str,
        recovery: Option<&ActionableBlockedTaskRecovery>,
    ) -> Option<UserQuestionDialog> {
        let finish_without_patch = run.metadata.pending_no_change_approval(step_id).is_some();
        let persisted = match run.metadata.status {
            TaskStatus::WaitingForUser => {
                let value = persisted_waiting_question_value(run, step_id)?;
                let question = value
                    .get("question")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("This workflow is waiting for user input.")
                    .to_owned();
                let presentation = question_presentation_from_value(&value);
                let question_kind = value
                    .get("question_kind")
                    .cloned()
                    .map(serde_json::from_value::<HarnessQuestionKind>)
                    .transpose()
                    .ok()
                    .flatten();
                let options = value
                    .get("options")
                    .cloned()
                    .map(serde_json::from_value::<Vec<UserQuestionOption>>)
                    .transpose()
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                Some((question, presentation, question_kind, options, Some(value)))
            }
            TaskStatus::Blocked => {
                let ActionableBlockedTaskRecovery::Checkpoint {
                    step_id: blocked,
                    presentation,
                } = recovery?
                else {
                    return None;
                };
                if blocked != step_id {
                    return None;
                }
                let presentation = presentation.clone();
                let question =
                    blocked_checkpoint_question(run, step_id, &presentation, finish_without_patch);
                Some((question, presentation, None, Vec::new(), None))
            }
            _ => None,
        }?;
        let (mut question, presentation, question_kind, options, value) = persisted;
        let failed_git = matches!(presentation, UserQuestionPresentation::Failure { .. })
            && run
                .metadata
                .runtime_graph()
                .is_some_and(|g| crate::task_runner::is_git_tool_step(&g, step_id));
        let failed_plan = matches!(presentation, UserQuestionPresentation::Failure { .. })
            && run
                .metadata
                .runtime_graph()
                .is_some_and(|g| crate::task_runner::is_workflow_plan_checkpoint_step(&g, step_id));
        if failed_git {
            question =
                crate::task_runner::git_failure_question(&run.task_dir, &run.metadata, step_id);
        } else if failed_plan && value.is_some() {
            question = format!("Step '{step_id}' failed. Retry it or stop the workflow.");
        }
        let restored_indices = value
            .as_ref()
            .and_then(|value| value.get("restored_indices"))
            .cloned()
            .map(serde_json::from_value::<Vec<usize>>)
            .transpose()
            .ok()
            .flatten()
            .unwrap_or_default();
        let checkpoint_body = match &presentation {
            UserQuestionPresentation::Checkpoint { step } => {
                let graph_step = run
                    .metadata
                    .graph
                    .as_ref()
                    .and_then(|graph| graph.step(crate::artifacts::configuration_id(step)));
                let queued_schema_title =
                    value.as_ref().and_then(queued_question_output_schema_title);
                let execution = run.metadata.latest_step_execution(step);
                if completion::is_tests_result(graph_step, step, queued_schema_title) {
                    let result = match completion::load_tests_result(run, execution) {
                        Ok(result) => TestsDialogResult::Available(result),
                        Err(error) => {
                            TestsDialogResult::Unavailable(format!("Result unavailable. {error:#}"))
                        }
                    };
                    let retry_required = run.metadata.in_plan_group()
                        && !matches!(&result, TestsDialogResult::Available(tests) if tests.passed);
                    if retry_required && value.is_none() {
                        question = crate::task_runner::GROUP_TESTS_FAILED.to_owned();
                    }
                    Some(CheckpointBody::Tests {
                        result,
                        retry_required,
                    })
                } else {
                    let artifact_path = checkpoint_artifact_path(run, step);
                    let output_type_title = queued_schema_title.map(str::to_owned).or_else(|| {
                        graph_step
                            .and_then(|step| step.output_type_title())
                            .map(str::to_owned)
                    });
                    match output_type_title.as_deref() {
                        Some("ImplementationResult") => {
                            match read_json::<ImplementationResult>(&artifact_path) {
                                Ok(result) => {
                                    let presentation =
                                        completion::implementation_presentation_for_execution(
                                            &run.metadata,
                                            step,
                                            execution,
                                        );
                                    Some(CheckpointBody::Implementation(result, presentation))
                                }
                                Err(_) => checkpoint_artifact_text(&artifact_path),
                            }
                        }
                        Some("CommitMessage") => match read_json::<CommitMessage>(&artifact_path) {
                            Ok(message) if validate_commit_message_contract(&message).is_ok() => {
                                Some(CheckpointBody::CommitMessage(message))
                            }
                            _ => checkpoint_artifact_text(&artifact_path),
                        },
                        _ => checkpoint_artifact_text(&artifact_path),
                    }
                }
            }
            UserQuestionPresentation::PlanApproval { plan_step } => {
                Some(CheckpointBody::plan_approval(run, plan_step))
            }
            UserQuestionPresentation::ReviewApproval { review_step } => {
                let artifact_path = checkpoint_artifact_path(run, review_step);
                let step = run
                    .metadata
                    .graph
                    .as_ref()
                    .and_then(|graph| graph.step(review_step));
                match step.and_then(|step| {
                    read_json(artifact_path)
                        .and_then(|value| parse_review_artifact(step, value))
                        .ok()
                }) {
                    Some(review) => Some(CheckpointBody::Review(ReviewCheckpoint::new(
                        &run.metadata,
                        review_step,
                        review,
                    )?)),
                    None => Some(CheckpointBody::Text(
                        "Review artifact could not be parsed.".to_owned(),
                    )),
                }
            }
            UserQuestionPresentation::Failure { step } => {
                let display_question = approval_question_display_text(&question);
                let body = failure_checkpoint_body_text(run, step, display_question.as_ref());
                Some(CheckpointBody::Text(body))
            }
            UserQuestionPresentation::ConflictScopeApproval { step } => {
                let result = crate::task_runner::verified_conflict_review(
                    &run.task_dir,
                    &run.metadata,
                    step,
                )
                .map(|review| Arc::new(ConflictPresentation::extra(review)))
                .map_err(|error| format!("Unable to verify the saved proposal. {error:#}"));
                Some(match run.metadata.step(step)?.retry_state.conflict_review {
                    Some(review) => CheckpointBody::ConflictScope(result, review),
                    // Verification requires the saved review, so keep the
                    // explanation visible instead of hiding the question.
                    None => CheckpointBody::Text(result.err().unwrap_or_else(|| {
                        "Unable to verify the saved proposal. missing conflict review".to_owned()
                    })),
                })
            }
            UserQuestionPresentation::GitConflictResolution { step } => {
                let artifact_path = run
                    .metadata
                    .step(step)
                    .and_then(|step| {
                        step.auxiliary_artifacts.iter().rev().find(|artifact| {
                            artifact.path.ends_with("conflict_resolution_result.json")
                        })
                    })
                    .map(|artifact| run.task_dir.join(&artifact.path))
                    .unwrap_or_else(|| run.task_dir.join("missing-conflict-resolution-result"));
                match read_json::<GitConflictResolutionCheckpoint>(artifact_path) {
                    Ok(result) => Some(CheckpointBody::GitConflictResolution(Arc::new(
                        ConflictPresentation::git(result),
                    ))),
                    Err(_) => Some(CheckpointBody::Text(
                        "Conflict resolution artifact could not be parsed.".to_owned(),
                    )),
                }
            }
            UserQuestionPresentation::Question => None,
        };
        let ui_preview_summary = run
            .metadata
            .latest_step_execution(step_id)
            .and_then(|record| record.ui_preview.as_ref())
            .map(|preview_ref| GitStepUiPreviewSummary::from_ref(&run.task_dir, preview_ref));
        Some(UserQuestionDialog {
            failed_git,
            failed_plan,
            finish_without_patch,
            explain: value
                .as_ref()
                .and_then(|v| serde_json::from_value(v.get("explain")?.clone()).ok()),
            key: UserQuestionKey::new(run.metadata.id, run.metadata.step(step_id)?, &presentation),
            question_path: run.metadata.step(step_id)?.pending_question.clone(),
            task_id: run.metadata.id,
            step_id: step_id.to_owned(),
            question,
            presentation,
            options,
            checkpoint_body,
            ui_preview_summary,
            live_task_key: None,
            question_kind,
            restored_indices,
        })
    }

    fn pending_live_user_question_dialog(&self) -> Option<UserQuestionDialog> {
        let selected = self
            .selected_task_card
            .and_then(|selection| match selection {
                TaskCardSelection::Active(task_key) => Some(task_key),
                TaskCardSelection::Recent(_) | TaskCardSelection::Session(_) => None,
            })
            .and_then(|task_key| live_user_question_dialog_for(self, task_key));
        selected.or_else(|| {
            self.active_tasks
                .keys()
                .copied()
                .find_map(|task_key| live_user_question_dialog_for(self, task_key))
        })
    }

    pub(in crate::tui) fn task_has_visible_waiting_question(&self, run: &RecentTask) -> bool {
        self.visible_waiting_question_step(run).is_some()
    }

    fn task_has_visible_persisted_question(&self, run: &RecentTask) -> bool {
        self.visible_persisted_question_step(run).is_some()
    }

    fn visible_persisted_question_step<'b>(
        &self,
        run: &'b RecentTask,
    ) -> Option<&'b crate::artifacts::StepTaskMetadata> {
        self.visible_waiting_question_step(run).or_else(|| {
            self.visible_restored_blocked_question(run)
                .map(|(_, step)| step)
        })
    }

    pub(in crate::tui) fn resume_task_or_reopen_user_input(
        &mut self,
        task_id: Uuid,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("resume tasks") {
            bail!("passive TUI cannot resume tasks");
        }
        if let Some(key) = self.pending_workflow_prompt(task_id) {
            if self
                .recent_task(task_id)
                .is_some_and(|run| run.metadata.status == TaskStatus::Blocked)
            {
                self.restored_blocked_questions.insert(key.clone());
                self.status_message = Some(format!("blocked checkpoint waiting on {task_id}"));
            } else {
                self.status_message = Some(format!("waiting for user input on {task_id}"));
            }
            self.confirmation = None;
            self.plan_approval_feedback = None;
            self.restore_dismissed_user_question(&key);
            self.protected_user_question_key = Some(key);
            return Ok(());
        }
        let Some(run) = self.recent_task(task_id) else {
            bail!("task {task_id} metadata unavailable");
        };
        let status = run.metadata.status;
        let has_stale_running_step = run
            .metadata
            .steps
            .iter()
            .any(|step| step.status == crate::artifacts::StepStatus::Running);
        match status {
            TaskStatus::Stopped | TaskStatus::Failed | TaskStatus::WaitingForDependencies => {
                self.launch_resume_task(task_id, app_tx)
            }
            TaskStatus::Blocked
                if self
                    .recent_task(task_id)
                    .is_some_and(|run| self.dashboard_task_card_resume_action_available(run)) =>
            {
                self.launch_resume_task(task_id, app_tx)
            }
            TaskStatus::WaitingForUser if has_stale_running_step => {
                self.launch_resume_task(task_id, app_tx)
            }
            TaskStatus::WaitingForUser => {
                self.status_message = Some("waiting task has no user input dialog".to_owned());
                Ok(())
            }
            _ => bail!("only stopped, failed, waiting, or reworkable blocked tasks can be resumed"),
        }
    }

    fn waiting_question_key(
        &self,
        run: &RecentTask,
        step: &crate::artifacts::StepTaskMetadata,
    ) -> Option<UserQuestionKey> {
        let dialog = self
            .dashboard_task_projections
            .get(&run.metadata.id)?
            .questions
            .get(&step.id)?;
        if dialog.question_path != step.pending_question {
            return None;
        }
        let presentation = &dialog.presentation;
        let task_id = run.metadata.id;
        // Live requests have a durable copy for recovery. Only the live channel
        // owns the prompt, including while the runner records a sent answer.
        if *presentation == UserQuestionPresentation::Question
            && self.active_tasks.values().any(|active| {
                active.task_id == Some(task_id)
                    && (active.submitted_live_question_path == step.pending_question
                        || active
                            .pending_live_question
                            .iter()
                            .chain(&active.queued_live_questions)
                            .any(|question| question.step_id == step.id))
            })
        {
            return None;
        }
        Some(UserQuestionKey::new(task_id, step, presentation))
    }

    pub(in crate::tui) fn pending_workflow_prompt(&self, task_id: Uuid) -> Option<UserQuestionKey> {
        if let Some(question) = self
            .active_tasks
            .values()
            .filter(|active| active.task_id == Some(task_id))
            .find_map(|active| active.pending_live_question.as_ref())
        {
            return Some(UserQuestionKey::question(task_id, question.step_id.clone()));
        }
        let run = self.recent_task(task_id)?;
        match run.metadata.status {
            TaskStatus::WaitingForUser => run
                .metadata
                .steps
                .iter()
                .filter(|step| step.status == crate::artifacts::StepStatus::WaitingForUser)
                .find_map(|step| self.waiting_question_key(run, step)),
            TaskStatus::Blocked => {
                let (step_id, presentation) =
                    actionable_blocked_checkpoint_presentation(self, run)?;
                Some(UserQuestionKey::new(
                    task_id,
                    run.metadata.step(&step_id)?,
                    &presentation,
                ))
            }
            _ => None,
        }
    }

    pub(in crate::tui) fn visible_waiting_question_step<'b>(
        &self,
        run: &'b RecentTask,
    ) -> Option<&'b crate::artifacts::StepTaskMetadata> {
        run.metadata.steps.iter().find(|step| {
            if step.status != crate::artifacts::StepStatus::WaitingForUser {
                return false;
            }
            self.waiting_question_key(run, step)
                .is_some_and(|key| !self.dismissed_user_questions.contains(&key))
        })
    }

    fn visible_restored_blocked_question<'b>(
        &self,
        run: &'b RecentTask,
    ) -> Option<(UserQuestionKey, &'b crate::artifacts::StepTaskMetadata)> {
        if run.metadata.status != TaskStatus::Blocked || self.restored_blocked_questions.is_empty()
        {
            return None;
        }
        let (step_id, presentation) = actionable_blocked_checkpoint_presentation(self, run)?;
        let step = run.metadata.step(&step_id)?;
        let key = UserQuestionKey::new(run.metadata.id, step, &presentation);
        if !self.restored_blocked_questions.contains(&key)
            || self.dismissed_user_questions.contains(&key)
        {
            return None;
        }
        Some((key, step))
    }

    pub(in crate::tui) fn handle_user_question_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        if key.kind != KeyEventKind::Press {
            return Ok(());
        }
        let Some(question) = self.pending_user_question_dialog() else {
            return Ok(());
        };
        if question.plan().is_some() {
            let comparison_available = question.step_id == "replan"
                && question.plan().is_some_and(|plan| plan.has_comparison());
            if self.plan_dialog_key(false, key, comparison_available) {
                return Ok(());
            }
        }
        if question.step_id == "replan"
            && question.plan().is_some()
            && self.plan_approval_feedback.is_none()
            && (key.modifiers - KeyModifiers::SHIFT).is_empty()
            && matches!(key.code, KeyCode::Char('v' | 'V'))
        {
            if question.plan().is_some_and(|plan| plan.has_comparison()) {
                self.ensure_user_question_state(&question);
                self.toggle_replan_comparison(false);
            }
            return Ok(());
        }
        if let Some(id) = question.explain_id()
            && !self.user_question_submission_pending_for(&question.key)
        {
            let editing = is_text_only_question(&question)
                || self.ensure_user_question_state(&question).editing_notes;
            if matches!(key.code, KeyCode::Char('e' | 'E'))
                && ((key.modifiers - KeyModifiers::SHIFT) == KeyModifiers::ALT
                    || (!editing && (key.modifiers - KeyModifiers::SHIFT).is_empty()))
            {
                self.explain_action(&question, app_tx);
                return Ok(());
            }
            if matches!(key.code, KeyCode::Char('o' | 'O'))
                && ((key.modifiers - KeyModifiers::SHIFT) == KeyModifiers::ALT
                    || (!editing && (key.modifiers - KeyModifiers::SHIFT).is_empty()))
                && let Some((source, digest)) = self
                    .explanations
                    .get(&id)
                    .filter(|panel| panel.open && !panel.loading())
                    .and_then(|panel| panel.diagram_open_target(&self.state_dir))
            {
                self.open_registered_image(source, Some(digest));
                return Ok(());
            }
            let explanation_overflows = self
                .layout
                .explanation_hit
                .as_ref()
                .filter(|hit| hit.key == question.key)
                .map_or_else(
                    || {
                        self.explanations
                            .get(&id)
                            .is_some_and(|panel| panel.open && panel.max > 0)
                    },
                    |hit| hit.overflows,
                );
            if let Some(panel) = self.explanations.get_mut(&id)
                && panel.open
            {
                match key.code {
                    KeyCode::Esc => {
                        panel.close();
                        return Ok(());
                    }
                    KeyCode::PageUp | KeyCode::PageDown
                        if !panel.loading() && explanation_overflows =>
                    {
                        panel.scroll_page(if key.code == KeyCode::PageUp { -1 } else { 1 });
                        return Ok(());
                    }
                    _ => {}
                }
            }
        }
        let editing = self.plan_approval_feedback.is_some();
        if !self.user_question_submission_pending_for(&question.key)
            && review_checklist(&question).is_some()
            && let Some(d) = self.ensure_user_question_state(&question).review.as_mut()
        {
            if let Some(picker) = &d.picker {
                let count = d.labels(picker.kind).len().max(1);
                let picker = d.picker.as_mut().unwrap();
                let i = picker.index;
                match key.code {
                    KeyCode::Down | KeyCode::Right => {
                        picker.index = Some(i.map_or(0, |i| (i + 1) % count));
                    }
                    KeyCode::Up | KeyCode::Left => {
                        picker.index = Some((i.unwrap_or_default() + count - 1) % count);
                    }
                    KeyCode::Enter => {
                        if let Some(i) = i {
                            self.choose_rework_option(i);
                        }
                    }
                    KeyCode::Esc => d.picker = None,
                    KeyCode::Char(c) if picker.kind == ReviewControl::Model => {
                        picker.query.push(c);
                        picker.index = Some(0);
                    }
                    KeyCode::Backspace if picker.kind == ReviewControl::Model => {
                        picker.query.pop();
                        picker.index = Some(0);
                    }
                    _ => (),
                }
                return Ok(());
            }
            if !editing
                && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
                && let KeyCode::Char(c) = key.code
            {
                let kind = match c.to_ascii_lowercase() {
                    'p' => Some(ReviewControl::Provider),
                    'm' => Some(ReviewControl::Model),
                    'f' => Some(ReviewControl::Effort),
                    _ => None,
                };
                if let Some(kind) = kind {
                    d.open_picker(kind);
                    return Ok(());
                }
            }
        }
        // Releasing the protected prompt also cancels its unsent delayed answer.
        if key.code == KeyCode::Esc && question.key.workflow_task_id().is_some() {
            self.dismiss_user_question_dialog(&question);
            return Ok(());
        }
        if self.user_question_submission_pending_for(&question.key) {
            if key.code == KeyCode::Esc {
                self.pending_user_question_submission = None;
            }
            return Ok(());
        }
        if matches!(key.code, KeyCode::Char('d' | 'D'))
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
            && matches!(question.presentation, UserQuestionPresentation::Question)
            && question.question_kind == Some(HarnessQuestionKind::AcpPermission)
        {
            let can_toggle = {
                let state = self.ensure_user_question_state(&question);
                !state.editing_notes && state.permission_title.is_some()
            };
            if can_toggle {
                self.toggle_permission_details(&question);
                return Ok(());
            }
        }
        if self.handle_dialog_body_selection_key(key) {
            return Ok(());
        }
        let editing_feedback = self
            .plan_approval_feedback
            .as_ref()
            .is_some_and(|feedback| feedback.key == question.key);
        if editing_feedback {
            if matches!(
                question.presentation,
                UserQuestionPresentation::Checkpoint { .. }
                    | UserQuestionPresentation::PlanApproval { .. }
                    | UserQuestionPresentation::ReviewApproval { .. }
                    | UserQuestionPresentation::Failure { .. }
                    | UserQuestionPresentation::ConflictScopeApproval { .. }
                    | UserQuestionPresentation::GitConflictResolution { .. }
            ) && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
                && self.handle_approval_scroll_key(&question, key, true)
            {
                return Ok(());
            }
            let action = if let Some(feedback) = self.plan_approval_feedback.as_mut() {
                handle_dialog_text_edit_key(&mut feedback.edit, key)
            } else {
                DialogTextEditKeyAction::Ignored
            };
            self.sync_review_note();
            if action == DialogTextEditKeyAction::Submit {
                if !self.ensure_workspace_owner("answer task questions") {
                    return Ok(());
                }
                let feedback_text = self
                    .plan_approval_feedback
                    .as_ref()
                    .map(|feedback| feedback.edit.trimmed_text())
                    .unwrap_or_default();
                let reason = self.answer_resume_reason(question.task_id);
                if let Some(state) = self.user_question_state.as_mut()
                    && let Some(draft) = state.draft.review.as_mut()
                {
                    let indices = draft.indices();
                    let retry = draft.checkpoint.artifact.blockers.is_empty();
                    if indices.is_empty() && feedback_text.is_empty() {
                        draft.error = Some(if retry {
                            "Enter feedback to retry Review.".into()
                        } else {
                            "Select a finding or enter feedback.".into()
                        });
                        return Ok(());
                    }
                    if let Err(error) = crate::task_runner::submit_review_rework(
                        &self.state_dir,
                        question.task_id,
                        &question.step_id,
                        crate::task_runner::ReviewSubmission {
                            model: draft.pending.as_ref(),
                            effort: draft.effort.as_deref(),
                            checkpoint: &draft.checkpoint,
                            selected_indices: &indices,
                            feedback: &feedback_text,
                        },
                    ) {
                        let action = if retry { "Retry" } else { "Rework" };
                        draft.error = Some(format!("{action} failed: {error}"));
                        self.error_message = Some(format!("{action} failed: {error:#}"));
                        return Ok(());
                    }
                    self.error_message = None;
                } else {
                    let original = self
                        .plan_approval_feedback
                        .as_ref()
                        .unwrap()
                        .original
                        .clone();
                    if !self.saved_question_is_current(&original)? {
                        self.plan_approval_feedback = None;
                        return Ok(());
                    }
                    reject_checkpoint(
                        &self.state_dir,
                        question.task_id,
                        &question.step_id,
                        &feedback_text,
                        CheckpointSource::Dashboard(
                            self.layout.displayed_conflict_review,
                            None,
                            question.question_path.clone(),
                        ),
                    )?;
                }
                self.cancel_plan_visual_for_question(&question);
                self.plan_approval_feedback = None;
                let selection_target = approval_body_selection_target(&question);
                self.clear_dialog_body_selection_target(&selection_target);
                let key_id = user_question_key(&question);
                self.dismissed_user_questions.remove(&key_id);
                self.restored_blocked_questions.remove(&key_id);
                self.release_protected_user_question(&key_id);
                self.user_question_state = None;
                self.saved_user_question_drafts.remove(&key_id);
                self.refresh_tasks();
                self.launch_resume_with_reason(question.task_id, reason, app_tx)?;
            }
            return Ok(());
        }
        if matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Char(' '))
            && let Some(draft) = self.ensure_user_question_state(&question).review.as_mut()
            && !draft.checked.is_empty()
        {
            match key.code {
                KeyCode::Up => draft.cursor = draft.cursor.saturating_sub(1),
                KeyCode::Down => draft.cursor = (draft.cursor + 1).min(draft.checked.len() - 1),
                _ => draft.toggle(draft.cursor),
            }
            draft.reveal_cursor = true;
            self.clear_dialog_body_selection_target(&approval_body_selection_target(&question));
            return Ok(());
        }
        if matches!(
            question.presentation,
            UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. }
        ) {
            match key.code {
                KeyCode::Left => {
                    self.move_approval_button_focus(&question, -1);
                    return Ok(());
                }
                KeyCode::Right => {
                    self.move_approval_button_focus(&question, 1);
                    return Ok(());
                }
                _ => {}
            }
        }
        if matches!(
            question.presentation,
            UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. }
        ) && matches!(key.code, KeyCode::Char('v' | 'V'))
        {
            self.handle_approval_button_action(
                &question,
                ApprovalButton::ViewDiffs,
                app_tx,
                log_tx,
            )?;
            return Ok(());
        }
        if matches!(
            question.presentation,
            UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. }
        ) && key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && self.focused_approval_action_button(&question) == ApprovalButton::ViewDiffs
        {
            self.handle_approval_button_action(
                &question,
                ApprovalButton::ViewDiffs,
                app_tx,
                log_tx,
            )?;
            return Ok(());
        }
        match (&question.presentation, key.code) {
            (UserQuestionPresentation::Question, KeyCode::PageUp | KeyCode::PageDown) => {
                self.handle_approval_scroll_key(&question, key, true);
            }
            (UserQuestionPresentation::Question, _) if !question.options.is_empty() => {
                self.handle_ordinary_user_question_key(&question, key, app_tx, log_tx)?;
            }
            (
                UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. },
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End,
            ) => {
                self.handle_approval_scroll_key(&question, key, false);
            }
            (_, KeyCode::Esc) => {
                self.dismiss_user_question_dialog(&question);
            }
            (
                UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. },
                KeyCode::Enter,
            ) if key.modifiers.is_empty() => {
                let button = self.focused_approval_action_button(&question);
                self.handle_approval_button_action(&question, button, app_tx, log_tx)?;
            }
            (
                UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. },
                KeyCode::Char('c' | 'C' | 'a' | 'A'),
            ) => {
                self.handle_approval_button_action(
                    &question,
                    ApprovalButton::Continue,
                    app_tx,
                    log_tx,
                )?;
            }
            (
                UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. },
                KeyCode::Char('r' | 'R'),
            ) => {
                self.handle_approval_button_action(
                    &question,
                    ApprovalButton::Retry,
                    app_tx,
                    log_tx,
                )?;
            }
            (
                UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. },
                KeyCode::Char('s' | 'S'),
            ) => {
                self.handle_approval_button_action(
                    &question,
                    ApprovalButton::Block,
                    app_tx,
                    log_tx,
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    fn sync_review_note(&mut self) {
        if let Some(state) = self.user_question_state.as_mut()
            && let Some(draft) = state.draft.review.as_mut()
            && let Some(feedback) = self.plan_approval_feedback.as_ref()
        {
            draft.error = None;
            state.draft.notes.clone_from(&feedback.edit);
        }
    }

    pub(in crate::tui) fn handle_user_question_paste(&mut self, text: &str) {
        if let Some(state) = &mut self.user_question_state
            && state.plan_reading.editor.filter(text)
        {
            return;
        }
        if self
            .user_question_state
            .as_ref()
            .is_some_and(|s| s.plan_reading.focus_rating || s.plan_reading.focus_visual)
        {
            return;
        }
        let Some(question) = self.pending_user_question_dialog() else {
            return;
        };
        if self.user_question_submission_pending_for(&question.key) {
            return;
        }
        if let Some(picker) = self
            .user_question_state
            .as_mut()
            .filter(|state| state.key == question.key)
            .and_then(|state| state.review.as_mut()?.picker.as_mut())
        {
            if picker.kind == ReviewControl::Model {
                picker.query.push_str(text.trim());
                picker.index = Some(0);
            }
            return;
        }
        let editing_feedback = self
            .plan_approval_feedback
            .as_ref()
            .is_some_and(|feedback| feedback.key == question.key);
        if editing_feedback {
            if let Some(feedback) = self.plan_approval_feedback.as_mut() {
                handle_dialog_text_edit_paste(&mut feedback.edit, text);
                self.sync_review_note();
            }
            return;
        }
        if !matches!(question.presentation, UserQuestionPresentation::Question) {
            return;
        }
        if self.ensure_user_question_state(&question).editing_notes {
            let state = self.ensure_user_question_state(&question);
            handle_dialog_text_edit_paste(&mut state.notes, text);
        }
    }

    fn handle_ordinary_user_question_key(
        &mut self,
        question: &UserQuestionDialog,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        if question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_acp)
            && !self.question_matches_display(question)
        {
            return Ok(());
        }
        let multi = question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_multi_select);
        let text_only = is_text_only_question(question);
        let other_index = question
            .question_kind
            .and_then(HarnessQuestionKind::other_option_index);
        let state = self.ensure_user_question_state(question);
        match key.code {
            KeyCode::Esc if !text_only && state.editing_notes => state.editing_notes = false,
            KeyCode::Esc => self.dismiss_user_question_dialog(question),
            KeyCode::Up | KeyCode::Down if text_only => {}
            KeyCode::Up | KeyCode::Down => {
                state.editing_notes = false;
                let delta = if key.code == KeyCode::Up { -1 } else { 1 };
                state.selected_option =
                    move_index(state.selected_option, question.options.len(), delta);
            }
            KeyCode::Char(' ') if multi && !state.editing_notes => {
                let index = state.selected_option;
                if other_index != Some(index) && index < question.options.len() {
                    state.editing_notes = false;
                    if !state.checked_options.insert(index) {
                        state.checked_options.remove(&index);
                    }
                }
            }
            _ if state.editing_notes => {
                if handle_dialog_text_edit_key(&mut state.notes, key)
                    == DialogTextEditKeyAction::Submit
                {
                    let index = state.selected_option;
                    let notes = state.notes.text.clone();
                    let checked = state.checked_options.iter().copied().collect::<Vec<_>>();
                    if multi {
                        if notes.trim().is_empty() {
                            return Ok(());
                        }
                        self.answer_user_question_selection(
                            question,
                            index,
                            checked,
                            Some(notes),
                            app_tx,
                            log_tx,
                        )?;
                    } else {
                        self.answer_user_question_option(
                            question,
                            index,
                            Some(notes),
                            app_tx,
                            log_tx,
                        )?;
                    }
                }
            }
            KeyCode::Enter if multi => {
                let index = state.selected_option;
                if other_index == Some(index) {
                    state.editing_notes = true;
                } else {
                    let checked = state.checked_options.iter().copied().collect::<Vec<_>>();
                    if checked.is_empty() {
                        return Ok(());
                    }
                    let index = checked[0];
                    self.answer_user_question_selection(
                        question, index, checked, None, app_tx, log_tx,
                    )?;
                }
            }
            KeyCode::Enter => {
                let index = state.selected_option;
                self.activate_user_question_option(question, index, app_tx, log_tx)?;
            }
            KeyCode::Char(ch) if ch.is_ascii_digit() => {
                let Some(digit) = ch.to_digit(10) else {
                    return Ok(());
                };
                let Some(index) = digit.checked_sub(1).map(|digit| digit as usize) else {
                    return Ok(());
                };
                self.activate_user_question_option(question, index, app_tx, log_tx)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(in crate::tui) fn scroll_approval_body_by_mouse(&mut self, delta: isize) {
        let Some(question) = self.pending_user_question_dialog() else {
            return;
        };
        let Some(hit) = &self.layout.approval_body_hit else {
            return;
        };
        // A wheel step must not skip text in a one- or two-row question.
        let rows = if matches!(question.presentation, UserQuestionPresentation::Question) {
            hit.viewport_height.min(3)
        } else {
            3
        };
        self.scroll_approval_body_by_rows(&question, delta.saturating_mul(rows as isize));
    }

    fn choose_rework_option(&mut self, index: usize) {
        if let Some(state) = self.user_question_state.as_mut()
            && let Some((id, step, _)) = state.key.workflow_identity()
            && let Some(preview) = self
                .dashboard_task_projections
                .get(&id)
                .and_then(|p| p.review_efforts.get(step))
            && let Some(task) = self.recent_tasks.iter().find(|t| t.metadata.id == id)
            && let Some(draft) = &mut state.draft.review
        {
            draft.choose(index, preview, &task.metadata);
        }
    }

    pub(in crate::tui) fn handle_review_checkbox_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        if let Some(hit) = &self.layout.approval_body_hit
            && let Some(state) = self.user_question_state.as_mut()
            && state.key == hit.key
            && let Some(d) = state.draft.review.as_mut()
        {
            if d.picker.is_some() {
                if let Some((_, index)) = hit
                    .effort_rows
                    .iter()
                    .find(|(rect, _)| point_in_rect(column, row, *rect))
                {
                    self.choose_rework_option(*index)
                } else {
                    d.picker = None
                }
                return true;
            }
            for (rect, kind) in [
                (hit.provider_button, ReviewControl::Provider),
                (hit.model_button, ReviewControl::Model),
                (hit.effort_button, ReviewControl::Effort),
            ] {
                if rect.is_some_and(|r| point_in_rect(column, row, r)) {
                    d.open_picker(kind);
                    return true;
                }
            }
        }
        let Some(hit) = self.approval_body_hit_at(column, row) else {
            return false;
        };
        let Some(question) = self.pending_user_question_dialog() else {
            return false;
        };
        let Some(position) =
            self.approval_review_checkbox_position_at(&hit, &question, column, row)
        else {
            return false;
        };
        if let Some(draft) = self.ensure_user_question_state(&question).review.as_mut()
            && position < draft.checked.len()
        {
            draft.toggle(position);
            self.clear_dialog_body_selection_target(&approval_body_selection_target(&question));
            return true;
        }
        false
    }

    fn handle_approval_scroll_key(
        &mut self,
        question: &UserQuestionDialog,
        key: KeyEvent,
        feedback_active: bool,
    ) -> bool {
        let viewport_height = self
            .layout
            .approval_body_hit
            .as_ref()
            .filter(|hit| hit.key == question.key)
            .map(|hit| hit.viewport_height.max(1) as isize)
            .unwrap_or(1);
        match key.code {
            KeyCode::Up if !feedback_active => self.scroll_approval_body_by_rows(question, -1),
            KeyCode::Down if !feedback_active => self.scroll_approval_body_by_rows(question, 1),
            KeyCode::PageUp => self.scroll_approval_body_by_rows(question, -viewport_height),
            KeyCode::PageDown => self.scroll_approval_body_by_rows(question, viewport_height),
            KeyCode::Home => self.set_approval_body_scroll(question, 0),
            KeyCode::End => {
                let max_scroll = self
                    .layout
                    .approval_body_hit
                    .as_ref()
                    .filter(|hit| hit.key == question.key)
                    .map(|hit| hit.max_scroll)
                    .unwrap_or(0);
                self.set_approval_body_scroll(question, max_scroll);
            }
            _ => return false,
        }
        true
    }

    fn scroll_approval_body_by_rows(&mut self, question: &UserQuestionDialog, delta: isize) {
        let max_scroll = self
            .layout
            .approval_body_hit
            .as_ref()
            .filter(|hit| hit.key == question.key)
            .map(|hit| hit.max_scroll)
            .unwrap_or(0);
        let state = self.ensure_user_question_state(question);
        let current = state.approval_body_scroll;
        state.approval_body_scroll = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta as usize).min(max_scroll)
        };
        if let Some(&position) = state.question_row_starts.get(state.approval_body_scroll)
            && state.approval_body_scroll != current
        {
            state.question_position = if state.approval_body_scroll == 0 {
                (0, 0)
            } else {
                position
            };
        }
    }

    fn set_approval_body_scroll(&mut self, question: &UserQuestionDialog, scroll: usize) {
        let max_scroll = self
            .layout
            .approval_body_hit
            .as_ref()
            .filter(|hit| hit.key == question.key)
            .map(|hit| hit.max_scroll)
            .unwrap_or(scroll);
        self.ensure_user_question_state(question)
            .approval_body_scroll = scroll.min(max_scroll);
    }

    fn activate_user_question_option(
        &mut self,
        question: &UserQuestionDialog,
        index: usize,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        if !self.question_matches_display(question) {
            return Ok(());
        }
        let Some(option) = question.options.get(index) else {
            return Ok(());
        };
        let state = self.ensure_user_question_state(question);
        state.selected_option = index;
        if option_opens_notes(question, index, option) {
            state.editing_notes = true;
            return Ok(());
        }
        if question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_multi_select)
        {
            if !state.checked_options.remove(&index) {
                state.checked_options.insert(index);
            }
            return Ok(());
        }
        if index != state.initial_selected_option
            && holds_user_question_option_for_feedback(question.question_kind)
        {
            if let Some(panel) = question
                .explain_id()
                .and_then(|id| self.explanations.get_mut(&id))
            {
                panel.close();
            }
            self.pending_user_question_submission = Some(PendingUserQuestionSubmission {
                question_id: question.explain.as_ref().map(|e| e.id),
                key: question.key.clone(),
                acp_request_token: question.acp_request_token().map(str::to_owned),
                selected_option: index,
                deadline: Instant::now() + USER_QUESTION_SUBMISSION_FEEDBACK,
            });
            return Ok(());
        }
        self.answer_user_question_option(question, index, None, app_tx, log_tx)
    }

    pub(in crate::tui) fn user_question_submission_pending_for(
        &self,
        key: &UserQuestionKey,
    ) -> bool {
        self.pending_user_question_submission
            .as_ref()
            .is_some_and(|pending| &pending.key == key)
    }

    pub(in crate::tui) fn pending_user_question_submission_deadline(&self) -> Option<Instant> {
        self.pending_user_question_submission
            .as_ref()
            .map(|pending| pending.deadline)
    }

    pub(in crate::tui) fn cancel_stale_pending_user_question_submission(&mut self) -> bool {
        let Some(pending) = self.pending_user_question_submission.as_ref() else {
            return false;
        };
        let visible = matches!(
            self.current_visible_modal_dialog(),
            Some(VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion)
        );
        let still_current = visible
            && self.pending_user_question_dialog().is_some_and(|question| {
                question.key == pending.key
                    && question.explain.as_ref().map(|e| e.id) == pending.question_id
                    && question.acp_request_token() == pending.acp_request_token.as_deref()
            });
        if still_current {
            return false;
        }
        self.pending_user_question_submission = None;
        true
    }

    pub(in crate::tui) fn service_pending_user_question_submission(
        &mut self,
        now: Instant,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if self.cancel_stale_pending_user_question_submission() {
            return Ok(true);
        }
        let Some(pending) = self.pending_user_question_submission.as_ref() else {
            return Ok(false);
        };
        if now < pending.deadline {
            return Ok(false);
        }
        let pending = pending.clone();
        let Some(question) = self.pending_user_question_dialog() else {
            self.pending_user_question_submission = None;
            return Ok(true);
        };
        self.answer_user_question_option(&question, pending.selected_option, None, app_tx, log_tx)?;
        self.pending_user_question_submission = None;
        Ok(true)
    }

    pub(in crate::tui) fn handle_approval_button_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        let Some(hit) = self.approval_button_hit_at(column, row) else {
            return Ok(false);
        };
        let Some(question) = self.pending_user_question_dialog() else {
            return Ok(false);
        };
        if !matches!(
            question.presentation,
            UserQuestionPresentation::Checkpoint { .. }
                | UserQuestionPresentation::PlanApproval { .. }
                | UserQuestionPresentation::ReviewApproval { .. }
                | UserQuestionPresentation::Failure { .. }
                | UserQuestionPresentation::ConflictScopeApproval { .. }
                | UserQuestionPresentation::GitConflictResolution { .. }
        ) {
            return Ok(false);
        }
        self.handle_approval_button_action(&question, hit.button, app_tx, log_tx)?;
        Ok(true)
    }

    pub(in crate::tui) fn handle_user_question_details_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        let Some(hit) = self.layout.details_toggle_hit.clone() else {
            return false;
        };
        if !point_in_rect(column, row, hit.area) {
            return false;
        }
        let Some(question) = self.pending_user_question_dialog() else {
            return false;
        };
        if hit.key != question.key
            || hit.task_id != question.task_id
            || hit.step_id != question.step_id
            || self.layout.displayed_acp_request.as_deref() != question.acp_request_token()
            || question.question_kind != Some(HarnessQuestionKind::AcpPermission)
        {
            return false;
        }
        if self.user_question_submission_pending_for(&question.key) {
            return true;
        }
        let can_toggle = {
            let state = self.ensure_user_question_state(&question);
            state.permission_title.is_some()
        };
        if !can_toggle {
            return false;
        }
        self.toggle_permission_details(&question);
        true
    }

    fn toggle_permission_details(&mut self, question: &UserQuestionDialog) -> bool {
        if question.question_kind != Some(HarnessQuestionKind::AcpPermission)
            || self.user_question_submission_pending_for(&question.key)
        {
            return false;
        }
        {
            let state = self.ensure_user_question_state(question);
            if state.permission_title.is_none() {
                return false;
            }
            state.details_expanded = !state.details_expanded;
            state.approval_body_scroll = 0;
            state.question_position = (0, 0);
        }
        let target = approval_body_selection_target(question);
        self.clear_dialog_body_selection_target(&target);
        true
    }

    pub(in crate::tui) fn handle_user_question_option_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        let Some(hit) = self.user_question_option_hit_at(column, row) else {
            return Ok(false);
        };
        let Some(question) = self.pending_user_question_dialog() else {
            return Ok(false);
        };
        if question.key != hit.key {
            return Ok(false);
        }
        if !matches!(question.presentation, UserQuestionPresentation::Question) {
            return Ok(false);
        }
        self.activate_user_question_option(&question, hit.option_index, app_tx, log_tx)?;
        Ok(true)
    }

    fn handle_approval_button_action(
        &mut self,
        question: &UserQuestionDialog,
        button: ApprovalButton,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        _log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        if self.splitting.is_some() {
            return Ok(());
        }
        if !approval_dialog_buttons_for_question(question)
            .is_some_and(|buttons| buttons.contains(&button))
        {
            return Ok(());
        }
        if button == ApprovalButton::RunSubtasks {
            self.submit_split();
            return Ok(());
        }
        if button == ApprovalButton::VisualSummary {
            self.toggle_plan_visual_button(false);
            return Ok(());
        }
        if button != ApprovalButton::ViewDiffs
            && button != ApprovalButton::PreviewUi
            && !self.ensure_workspace_owner("answer task questions")
        {
            return Ok(());
        }
        if button != ApprovalButton::ViewDiffs
            && button != ApprovalButton::PreviewUi
            && !self.saved_question_is_current(question)?
        {
            return Ok(());
        }
        let key_id = user_question_key(question);
        match button {
            ApprovalButton::RunSubtasks | ApprovalButton::VisualSummary => unreachable!(),
            ApprovalButton::Continue => {
                let reason = self.answer_resume_reason(question.task_id);
                let blocking_override = review_checklist(question)
                    .is_some_and(|review| review.artifact.is_blocking(review.minimum));
                let result = if blocking_override {
                    override_blocking_review_approval(
                        &self.state_dir,
                        question.task_id,
                        &question.step_id,
                    )
                } else {
                    if question.plan().is_some() {
                        self.ensure_user_question_state(question);
                    }
                    let changes = self
                        .user_question_state
                        .as_ref()
                        .and_then(|state| state.plan_reading.submission(question.plan()?));
                    crate::task_runner::accept_with_models(
                        &self.state_dir,
                        question.task_id,
                        &question.step_id,
                        CheckpointSource::Dashboard(
                            self.layout.displayed_conflict_review,
                            self.live_automation
                                .borrow()
                                .get("plan_implement_review")
                                .and_then(|m| m.get("plan"))
                                .copied(),
                            question.question_path.clone(),
                        ),
                        changes,
                    )
                };
                if let Err(error) = result {
                    self.error_message = Some(format!("{error:#}"));
                    return Ok(());
                }
                self.cancel_plan_visual_for_question(question);
                let selection_target = approval_body_selection_target(question);
                self.clear_dialog_body_selection_target(&selection_target);
                self.dismissed_user_questions.remove(&key_id);
                self.restored_blocked_questions.remove(&key_id);
                self.release_protected_user_question(&key_id);
                self.user_question_state = None;
                self.saved_user_question_drafts.remove(&key_id);
                self.refresh_tasks();
                if !blocking_override && matches!(question.step_id.as_str(), "plan" | "replan") {
                    self.spawn_tracker_plan_sync(question.task_id, Some(app_tx));
                }
                self.launch_resume_with_reason(question.task_id, reason, app_tx)?;
                if blocking_override {
                    self.status_message = Some(
                        "blocking review override persisted; workflow queued to continue"
                            .to_owned(),
                    );
                }
            }
            ApprovalButton::ViewDiffs => {
                if !approval_question_supports_view_diffs(question) {
                    self.status_message =
                        Some("no implementation result diffs are available".to_owned());
                    return Ok(());
                }
                let changed_files = question
                    .checkpoint_body
                    .as_ref()
                    .and_then(|body| match body {
                        CheckpointBody::Implementation(result, _) => {
                            Some(implementation_changed_files(result))
                        }
                        _ => None,
                    })
                    .unwrap_or_default();
                if changed_files.len() > APPROVAL_VIEW_DIFFS_THRESHOLD {
                    self.confirmation = Some((
                        format!("Open {} implementation diff tabs?", changed_files.len()),
                        ConfirmAction::ViewImplementationDiffs {
                            task_id: question.task_id,
                            step_id: question.step_id.clone(),
                            question_key: key_id.clone(),
                        },
                    ));
                    self.dismiss_user_question_dialog(question);
                    return Ok(());
                }
                match self
                    .open_implementation_checkpoint_diff_tabs(question.task_id, &question.step_id)
                {
                    Ok(opened) => {
                        self.dismiss_user_question_dialog(question);
                        self.status_message = Some(format!(
                            "opened {opened} implementation diff tab{}",
                            if opened == 1 { "" } else { "s" }
                        ));
                    }
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                    }
                }
            }
            ApprovalButton::PreviewUi => {
                if !approval_question_supports_preview_ui(question) {
                    self.status_message = Some("no UI changes are available to preview".to_owned());
                    return Ok(());
                }
                let Some(destination) = self.capture_approval_preview_return(question) else {
                    self.error_message = Some("UI preview is unavailable for this dialog".into());
                    return Ok(());
                };
                let task_id = question.task_id;
                let step_id = match &question.presentation {
                    UserQuestionPresentation::Checkpoint { step } => step.clone(),
                    _ => question.step_id.clone(),
                };
                let execution_sequence = self
                    .recent_task(task_id)
                    .and_then(|run| run.metadata.latest_step_execution(&step_id))
                    .map(|exec| exec.sequence);
                let source = crate::ui_preview_store::UiPreviewSourceSpec::TaskStep {
                    task_id,
                    step_id: step_id.clone(),
                    execution_sequence,
                    title_hint: step_id,
                };
                if self.open_dialog_ui_preview(
                    question.ui_preview_summary.as_ref(),
                    source,
                    destination,
                    app_tx,
                ) {
                    self.dismiss_user_question_dialog(question);
                }
            }
            ApprovalButton::Retry => {
                if !approval_presentation_supports_retry(&question.presentation) {
                    self.status_message =
                        Some("retry is unsupported for conflict resolution checkpoints".to_owned());
                    return Ok(());
                }
                let edit = self.ensure_user_question_state(question).notes.clone();
                self.plan_approval_feedback = Some(PlanApprovalFeedback {
                    original: question.clone(),
                    key: question.key.clone(),
                    edit,
                });
            }
            ApprovalButton::Block => {
                self.cancel_plan_visual_for_question(question);
                let selection_target = approval_body_selection_target(question);
                self.clear_dialog_body_selection_target(&selection_target);
                dismiss_checkpoint_for_dashboard(
                    &self.state_dir,
                    question.task_id,
                    &question.step_id,
                    self.layout.displayed_conflict_review,
                    question.question_path.clone(),
                )?;
                if let Some(key) = self.active_task_key_for_task_id(question.task_id) {
                    self.detach_scheduled_task(key, question.task_id);
                }
                self.dismissed_user_questions.remove(&key_id);
                self.restored_blocked_questions.remove(&key_id);
                self.release_protected_user_question(&key_id);
                self.plan_approval_feedback = None;
                self.user_question_state = None;
                self.saved_user_question_drafts.remove(&key_id);
                self.refresh_tasks();
                self.try_start_queued_tasks(app_tx);
                self.status_message = Some(format!("task {} blocked", question.task_id));
            }
        }
        Ok(())
    }

    fn saved_question_is_current(&mut self, displayed: &UserQuestionDialog) -> Result<bool> {
        let store = ArtifactStore::find_from(&self.state_dir, displayed.task_id)?;
        let run = RecentTask {
            task_dir: store.root().to_owned(),
            metadata: store.read_metadata()?,
        };
        let recovery = if run.metadata.status == TaskStatus::Blocked {
            actionable_blocked_task_recovery(&store, &run.metadata)
        } else {
            None
        };
        let current = Self::prepare_question_dialog(&run, &displayed.step_id, recovery.as_ref());
        if current.is_some_and(|current| {
            current.key == displayed.key
                && current.question_path == displayed.question_path
                && current.failed_git == displayed.failed_git
                && current.failed_plan == displayed.failed_plan
                && current.question == displayed.question
                && current.explain == displayed.explain
                && current.question_kind == displayed.question_kind
                && current.options == displayed.options
                && current.presentation == displayed.presentation
                && current.checkpoint_body == displayed.checkpoint_body
                && current.restored_indices == displayed.restored_indices
        }) {
            return Ok(true);
        }
        self.request_workflow_refresh(false);
        self.status_message = Some("The question changed. Review it before answering.".into());
        Ok(false)
    }

    fn question_matches_display(&mut self, question: &UserQuestionDialog) -> bool {
        if self.layout.displayed_acp_request.as_deref() != question.acp_request_token()
            || (self.layout.displayed_question_path.is_some()
                && self.layout.displayed_question_path != question.question_path)
        {
            self.user_question_state = None;
            self.status_message =
                Some("The request changed. Review the current question before answering.".into());
            return false;
        }
        true
    }

    fn answer_user_question_option(
        &mut self,
        question: &UserQuestionDialog,
        index: usize,
        notes: Option<String>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        self.answer_user_question_selection(question, index, Vec::new(), notes, app_tx, log_tx)
    }

    fn answer_user_question_selection(
        &mut self,
        question: &UserQuestionDialog,
        index: usize,
        selected_indices: Vec<usize>,
        notes: Option<String>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        _log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("answer task questions") {
            return Ok(());
        }
        let multi = question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_multi_select);
        let other_index = question
            .question_kind
            .and_then(HarnessQuestionKind::other_option_index);
        let Some(option) = question.options.get(index) else {
            return Ok(());
        };
        let notes = notes
            .map(|notes| notes.trim().to_owned())
            .filter(|notes| !notes.is_empty());
        if notes.is_none() && (is_text_only_question(question) || other_index == Some(index)) {
            return Ok(());
        }
        let key_id = user_question_key(question);
        let primary_index = if multi && notes.is_some() {
            other_index.unwrap_or(index)
        } else {
            index
        };
        let primary_option = question.options.get(primary_index).unwrap_or(option);
        let mut answer_payload =
            user_question_answer_payload(primary_index, primary_option, notes.as_deref());
        if multi {
            answer_payload["indices"] = serde_json::json!(
                selected_indices
                    .iter()
                    .map(|index| index + 1)
                    .collect::<Vec<_>>()
            );
            answer_payload["answers"] = serde_json::json!(
                selected_indices
                    .iter()
                    .filter_map(|&index| question.options.get(index))
                    .map(|option| sanitized_user_question_label(&option.label))
                    .collect::<Vec<_>>()
            );
        }
        if !self.question_matches_display(question) {
            return Ok(());
        }
        if let Some(token) = &self.layout.displayed_acp_request {
            answer_payload["acpRequest"] = serde_json::json!(token);
        }
        let selected_indices = if multi { selected_indices } else { Vec::new() };
        if let Some((tab_id, turn_generation)) = key_id.codex_session_identity() {
            let session_label = self
                .tab_by_id(tab_id)
                .and_then(|tab| match &tab.kind {
                    MainTabKind::CodexSession(session) => Some(session.harness.label()),
                    _ => None,
                })
                .unwrap_or("Codex");
            let answer = HarnessLiveAnswer {
                selected_index: primary_index,
                selected_indices,
                answer: answer_payload,
                notes,
            };
            let answer_text =
                if question.question_kind == Some(HarnessQuestionKind::CodexAppServerApproval) {
                    codex_approval_answer_text(&answer, &question.options)
                } else {
                    codex_live_answer_text(&answer, &question.options)
                };
            self.answer_codex_session_user_question(tab_id, turn_generation, answer, &answer_text)?;
            self.status_message = Some(format!("sent {session_label} session response"));
            if let Some(id) = question.explain_id() {
                self.explanations.remove(&id);
            }
            self.dismissed_user_questions.remove(&key_id);
            self.release_protected_user_question(&key_id);
            self.user_question_state = None;
            self.saved_user_question_drafts.remove(&key_id);
            self.sync_modal_dialog_reveal_override();
            return Ok(());
        }
        if let Some(task_key) = question.live_task_key {
            let submitted_path = if task_root(&self.state_dir, question.task_id).try_exists()? {
                ArtifactStore::find_from(&self.state_dir, question.task_id)?
                    .read_metadata()?
                    .step(&question.step_id)
                    .and_then(|step| step.pending_question.clone())
            } else {
                None
            };
            if let Some(active) = self.active_tasks.get_mut(&task_key) {
                let answer = HarnessLiveAnswer {
                    selected_index: primary_index,
                    selected_indices,
                    answer: answer_payload,
                    notes,
                };
                let Some(sender) = &active.live_answer_sender else {
                    bail!("active task has no live answer channel");
                };
                sender
                    .send(answer)
                    .map_err(|_| anyhow!("live answer channel closed"))?;
                active.submitted_live_question_path = submitted_path;
                active.pending_live_question = active.queued_live_questions.pop_front();
                active.last_activity_at = Some(OffsetDateTime::now_utc());
            }
            self.release_protected_user_question(&key_id);
            self.user_question_state = None;
            self.saved_user_question_drafts.remove(&key_id);
            if let Some(id) = question.explain_id() {
                self.explanations.remove(&id);
            }
            self.status_message = Some(match question.question_kind {
                Some(HarnessQuestionKind::CodexUpdate) => "sent Codex update choice".to_owned(),
                _ => "sent live answer".to_owned(),
            });
            self.request_workflow_refresh(false);
            self.sync_modal_dialog_reveal_override();
            return Ok(());
        }
        if question
            .question_kind
            .is_some_and(HarnessQuestionKind::is_acp)
        {
            answer_payload = crate::acp::encode_dialog_selection(answer_payload);
        }
        if !self.saved_question_is_current(question)? {
            return Ok(());
        }
        let reason = self.answer_resume_reason(question.task_id);
        let Some(outcome) = answer_user_step_if_current(
            &self.state_dir,
            question.task_id,
            &question.step_id,
            question.question_path.as_deref(),
            answer_payload,
        )?
        else {
            self.user_question_state = None;
            self.refresh_tasks();
            self.status_message =
                Some("The question changed. Review the current question before answering.".into());
            return Ok(());
        };
        if let Some(id) = question.explain_id() {
            self.explanations.remove(&id);
        }
        self.dismissed_user_questions.remove(&key_id);
        self.release_protected_user_question(&key_id);
        self.user_question_state = None;
        self.saved_user_question_drafts.remove(&key_id);
        self.refresh_tasks();
        if outcome.status != TaskStatus::WaitingForUser {
            self.launch_resume_with_reason(question.task_id, reason, app_tx)?;
        }
        self.sync_modal_dialog_reveal_override();
        Ok(())
    }

    fn cancel_confirmed_action(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::ViewImplementationDiffs { question_key, .. } => {
                self.restore_dismissed_user_question(&question_key);
            }
            ConfirmAction::ContinueLimitRisk { task_key } => {
                if let Err(error) = self.stop_queued_run(task_key) {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            ConfirmAction::OpenCodePostureSwitch { .. } => {
                if let Some((_, responder)) = self.pending_opencode_posture_switch.take() {
                    let _ = responder.send(false);
                }
            }
            ConfirmAction::FreshChatWithBackground { .. } => {
                self.pending_opencode_fresh = None;
            }
            ConfirmAction::SwitchWorktreeWithBackground { .. } => {
                self.pending_opencode_worktree_switch = None;
            }
            ConfirmAction::ClearChatWithBackground { .. } | ConfirmAction::ClearMuseChat { .. } => {
                self.pending_clear_chat_done = None;
            }
            _ => {}
        }
        self.show_next_pending_limit_confirmation();
    }

    fn dismiss_confirmation_modal(&mut self, message: &str) {
        self.confirmation_scroll = 0;
        self.confirmation_rows = ReadingRows::default();
        let modal_key = VisibleNonQuestionModal::Confirmation {
            message: message.to_owned(),
        };
        self.clear_dialog_button_focus_target(&DialogButtonFocusTarget::Confirmation(
            message.to_owned(),
        ));
        self.clear_visible_non_question_modal_key(&modal_key);
    }

    fn take_confirmation(&mut self) -> Option<(String, ConfirmAction)> {
        self.worktree_prune_confirmation_anchor = None;
        let (message, action) = self.confirmation.take()?;
        self.dismiss_confirmation_modal(&message);
        Some((message, action))
    }

    pub(in crate::tui) fn handle_confirmation_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        match key.code {
            KeyCode::Up => self.confirmation_scroll = self.confirmation_scroll.saturating_sub(1),
            KeyCode::Down => self.confirmation_scroll = self.confirmation_scroll.saturating_add(1),
            KeyCode::Home => self.confirmation_scroll = 0,
            KeyCode::End => self.confirmation_scroll = usize::MAX,
            KeyCode::Left => {
                if let Some((message, _)) = &self.confirmation {
                    let message = message.clone();
                    self.move_confirmation_button_focus(&message, -1);
                }
            }
            KeyCode::Right => {
                if let Some((message, _)) = &self.confirmation {
                    let message = message.clone();
                    self.move_confirmation_button_focus(&message, 1);
                }
            }
            KeyCode::Enter => {
                let button = self
                    .confirmation
                    .as_ref()
                    .map(|(message, _)| message.clone())
                    .map(|message| self.focused_confirmation_button(&message))
                    .unwrap_or(ConfirmationButton::Confirm);
                match button {
                    ConfirmationButton::Confirm => {
                        if let Some((_, action)) = self.take_confirmation() {
                            return self.execute_confirmed(action, app_tx, log_tx);
                        }
                    }
                    ConfirmationButton::Cancel => {
                        if let Some((_, action)) = self.take_confirmation() {
                            self.cancel_confirmed_action(action);
                            self.restore_composer_focus_after_modal_dismissal();
                        }
                    }
                }
            }
            KeyCode::Esc => {
                if let Some((_, action)) = self.take_confirmation() {
                    self.cancel_confirmed_action(action);
                }
                self.restore_composer_focus_after_modal_dismissal();
            }
            KeyCode::Char('q') => {
                if self
                    .confirmation
                    .as_ref()
                    .is_some_and(|(_, action)| action.is_quit_action())
                    && let Some((_, action)) = self.take_confirmation()
                {
                    return self.execute_confirmed(action, app_tx, log_tx);
                }
                return Ok(self.request_quit());
            }
            _ => {}
        }
        Ok(false)
    }

    pub(in crate::tui) fn handle_confirmation_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        let Some(hit) = self.confirmation_button_hit_at(column, row) else {
            return Ok(false);
        };
        match hit.button {
            ConfirmationButton::Confirm => {
                if let Some((_, action)) = self.take_confirmation() {
                    self.execute_confirmed(action, app_tx, log_tx)
                } else {
                    Ok(false)
                }
            }
            ConfirmationButton::Cancel => {
                if let Some((_, action)) = self.take_confirmation() {
                    self.cancel_confirmed_action(action);
                }
                self.restore_composer_focus_after_modal_dismissal();
                Ok(false)
            }
        }
    }
}
