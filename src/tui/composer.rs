use super::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

mod difficulty;
mod file_mentions;
mod prompt;
mod slash;
pub(in crate::tui) mod steering;
mod workflow_profiles;

pub(super) use self::file_mentions::*;
pub(super) use self::prompt::*;
pub(super) use self::slash::*;
pub(super) use self::workflow_profiles::*;

impl CodexSessionTab {
    pub(super) fn live_status(
        &self,
        icons: IconMode,
        frame: usize,
        palette: ThemePalette,
        width: usize,
    ) -> Option<Line<'static>> {
        let muse_background = self.harness == InteractiveHarness::Muse
            && !self.status.is_running()
            && muse_background_active(self);
        let background_only =
            !self.status.is_running() && (self.opencode_background.has_active() || muse_background);
        if (!self.status.is_running() && !background_only) || width == 0 {
            return None;
        }
        let running = tui_running_status_icon(icons, frame);
        let (icon, label, count) = if self.cancellation_token.is_cancelled() && !background_only {
            (running, " Stopping", 0)
        } else if self.pending_question.is_some()
            || (background_only && !self.opencode_background.dialogs.is_empty())
        {
            ("?", " Waiting for input", 0)
        } else if self.active_options.as_ref().is_some_and(|o| o.compact) {
            (running, " Compacting", 0)
        } else if background_only {
            (
                running,
                " Working",
                if self.harness == InteractiveHarness::Muse {
                    self.active_tools
                } else {
                    self.opencode_background.tools
                },
            )
        } else {
            (running, " Working", self.active_tools)
        };
        let accent = Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD);
        let base = Style::default().fg(palette.text);
        let mut line = Line::from(Span::styled(icon, accent));
        let available = width.checked_sub(line.width())?;
        if count == 0 {
            if label.len() <= available {
                line.push_span(Span::styled(label, base));
            }
        } else {
            let number = count.to_string();
            let unit = if count == 1 { " tool" } else { " tools" };
            let prefix = " Working · ";
            let full = display_width(prefix) + number.len();
            if full <= available {
                line.push_span(Span::styled(prefix, base));
                line.push_span(Span::styled(number, accent));
                if full + unit.len() <= available {
                    line.push_span(Span::styled(unit, base));
                }
            } else if number.len() < available {
                line.push_span(Span::styled(" ", base));
                line.push_span(Span::styled(number, accent));
            }
        }
        Some(line)
    }
}

pub(super) const COMPOSER_HEADER_ROWS: u16 = 1;
pub(super) const COMPOSER_HEIGHT: u16 = COMPOSER_HEADER_ROWS + COMPOSER_PROMPT_ROWS;
pub(super) const COMPOSER_PROMPT_ROWS: u16 = 3;
pub(super) const COMPOSER_WORKFLOW_PREVIEW_ROWS: u16 = 4;
pub(super) const COMPOSER_WORKFLOW_HEIGHT: u16 =
    COMPOSER_HEADER_ROWS + COMPOSER_WORKFLOW_PREVIEW_ROWS + COMPOSER_PROMPT_ROWS;
pub(super) const COMPOSER_CONTEXT_RESERVE_ROWS: u16 = 5;
pub(super) const DEFAULT_COMPOSER_WORKFLOW: &str = "plan_implement_review";

const COMPOSER_PROMPT_ROW_COUNT: usize = COMPOSER_PROMPT_ROWS as usize;
pub(super) const COMPOSER_PROMPT_PREFIX_WIDTH: usize = 3;
pub(super) const COMPOSER_CARET_BLINK_INTERVAL: Duration = Duration::from_millis(500);
const COMPOSER_HINT: &str = "Ask Forgra to work on this repository";
const INTERACTIVE_HEADER_ACTION_LABEL: &str = "Plan ready";
const INTERACTIVE_HEADER_ACTION_SEPARATOR: &str = " | ";
const INTERACTIVE_HEADER_FIELD_SEPARATOR: &str = " / ";
const INTERACTIVE_HEADER_RIGHT_GAP_PREFERRED: usize = 3;
const INTERACTIVE_HEADER_RIGHT_GAP_MIN: usize = 1;
const COLLAPSED_PASTE_MIN_LINES: usize = 3;
const PROMPT_HISTORY_LIMIT: usize = 100;
pub(super) const AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD: usize = 100;
pub(super) const AUDIT_CODEBASE_MODULES_TITLE: &str = "Module Detection";
pub(super) const COMPOSER_IMAGE_ATTACHMENT_LIMIT: usize = 5;
pub(super) const COMPOSER_IMAGE_ATTACHMENT_MAX_BYTES: usize = 20 * 1024 * 1024;
pub(super) const COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE: &str = "No image found on clipboard";
#[cfg(any(windows, test))]
pub(super) const COMPOSER_CLIPBOARD_NO_IMAGE_FEEDBACK: Duration = Duration::from_secs(3);

fn composer_image_attachment_limit_message() -> String {
    format!("image attachment limit is {COMPOSER_IMAGE_ATTACHMENT_LIMIT}")
}

pub(super) fn composer_newline_shortcut(key: KeyEvent) -> bool {
    key.code == KeyCode::Enter
        && (key.modifiers.contains(KeyModifiers::SHIFT)
            || key.modifiers.contains(KeyModifiers::ALT))
}

pub(super) fn composer_paste_shortcut(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
        || key.code == KeyCode::Insert && key.modifiers.contains(KeyModifiers::SHIFT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerMode {
    Workflow,
    Interactive,
}

#[derive(Debug, Clone, Copy)]
struct ComposerModeInfo {
    mode: ComposerMode,
    id: &'static str,
    label: &'static str,
}

const COMPOSER_MODE_INFOS: &[ComposerModeInfo] = &[
    ComposerModeInfo {
        mode: ComposerMode::Workflow,
        id: "workflow",
        label: "Workflow",
    },
    ComposerModeInfo {
        mode: ComposerMode::Interactive,
        id: "interactive",
        label: "Interactive",
    },
];

impl ComposerMode {
    pub(super) fn all() -> impl Iterator<Item = Self> {
        COMPOSER_MODE_INFOS.iter().map(|info| info.mode)
    }

    #[cfg(test)]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        COMPOSER_MODE_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.mode))
    }

    pub(super) fn id(self) -> &'static str {
        self.info().id
    }

    pub(super) fn label(self) -> &'static str {
        self.info().label
    }

    fn info(self) -> &'static ComposerModeInfo {
        COMPOSER_MODE_INFOS
            .iter()
            .find(|info| info.mode == self)
            .expect("all composer modes have metadata")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerFocus {
    Prompt,
    Mode,
    Target,
    Model,
    Effort,
    Speed,
    ReplanDifficulty,
    Implement,
    RefactorDifficulty,
    Review,
}

impl ComposerFocus {
    fn workflow_step(self) -> Option<&'static str> {
        match self {
            Self::ReplanDifficulty => Some("replan"),
            Self::Implement => Some("implement"),
            Self::RefactorDifficulty => Some("refactor"),
            Self::Review => Some("review"),
            _ => None,
        }
    }
}

const INTERACTIVE_COMPOSER_FOCUS_ORDER: &[ComposerFocus] = &[
    ComposerFocus::Prompt,
    ComposerFocus::Mode,
    ComposerFocus::Target,
    ComposerFocus::Model,
    ComposerFocus::Effort,
    ComposerFocus::Speed,
];
const WORKFLOW_COMPOSER_FOCUS_ORDER: &[ComposerFocus] = &[
    ComposerFocus::Prompt,
    ComposerFocus::Mode,
    ComposerFocus::Target,
    ComposerFocus::ReplanDifficulty,
    ComposerFocus::Implement,
    ComposerFocus::RefactorDifficulty,
    ComposerFocus::Review,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerChip {
    Mode,
    Target,
    Model,
    Effort,
    Speed,
}

#[derive(Debug, Clone)]
pub(super) struct ComposerControlHit {
    pub(super) control: ComposerChip,
    pub(super) x_start: u16,
    pub(super) x_end: u16,
    pub(super) y: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InteractiveHeaderFieldKind {
    Provider,
    Model,
    Effort,
    Speed,
    Mode,
    Access,
}

#[derive(Debug, Clone)]
struct InteractiveHeaderField {
    kind: InteractiveHeaderFieldKind,
    chip: Option<ComposerChip>,
    label: String,
    style: Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerWorkflowField {
    Difficulty,
    Automation,
    Harness,
    Model,
    Effort,
}

#[derive(Debug, Clone)]
pub(super) struct ComposerWorkflowFieldHit {
    pub(super) workflow_id: String,
    pub(super) step_id: String,
    pub(super) field: ComposerWorkflowField,
    pub(super) area: Rect,
}

#[derive(Debug, Clone)]
pub(super) struct ComposerWorkflowTitleHit {
    pub(super) workflow_id: String,
    pub(super) step_id: String,
    pub(super) area: Rect,
}

#[derive(Debug, Clone)]
pub(super) struct ComposerWorkflowCollapseHit {
    pub(super) workflow_id: String,
    pub(super) step_id: String,
    pub(super) area: Rect,
}

struct ComposerWorkflowPreviewRender<'a> {
    workflow_id: &'a str,
    area: Rect,
    scroll_x: usize,
    scroll_y: usize,
}

impl ComposerWorkflowPreviewRender<'_> {
    fn visible_row(&self, columns: Range<usize>, row: usize) -> Option<Rect> {
        let start = columns.start.max(self.scroll_x);
        let end = columns
            .end
            .min(self.scroll_x + usize::from(self.area.width));
        if start >= end || row >= usize::from(self.area.height) {
            return None;
        }
        Some(Rect::new(
            self.area.x + (start - self.scroll_x) as u16,
            self.area.y + row as u16,
            (end - start) as u16,
            1,
        ))
    }
}

struct ComposerWorkflowPreviewData {
    workflow_id: String,
    graph: WorkflowGraph,
    composer_layout: ComposerWorkflowGraphLayout,
    scroll_x: usize,
    scroll_y: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) enum AgentSelection {
    #[default]
    Inherit,
    ProviderDefault,
    Explicit(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct ComposerTargetConfig {
    pub(super) agent_selection: AgentSelection,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) codex_service_tier: Option<CodexServiceTierOverride>,
    pub(super) model_presets: Vec<String>,
}

impl ComposerTargetConfig {
    pub(super) fn select_model_and_reset_effort(&mut self, model: Option<String>) -> bool {
        if self.model == model {
            return false;
        }
        self.model = model;
        self.effort = None;
        true
    }
    pub(super) fn harness_options(&self) -> HarnessOptions {
        HarnessOptions {
            opencode_agent: match &self.agent_selection {
                AgentSelection::Explicit(name) => Some(name.clone()),
                _ => None,
            },
            model: normalized_optional_value(self.model.as_deref()),
            effort: normalized_optional_value(self.effort.as_deref()),
            codex_service_tier: self.codex_service_tier,
            codex_sandbox: None,
            approval_policy: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerConfig {
    pub(super) mode: ComposerMode,
    pub(super) workflow_id: String,
    pub(super) interactive_harness: InteractiveHarness,
    pub(super) interactive_preset: InteractivePreset,
    pub(super) targets: BTreeMap<InteractiveHarness, ComposerTargetConfig>,
    pub(super) role_overrides: BTreeMap<HarnessRole, HarnessProfile>,
}

impl Default for ComposerConfig {
    fn default() -> Self {
        Self {
            mode: ComposerMode::Workflow,
            workflow_id: DEFAULT_COMPOSER_WORKFLOW.to_owned(),
            interactive_harness: InteractiveHarness::Codex,
            interactive_preset: InteractivePreset::Default,
            targets: BTreeMap::new(),
            role_overrides: BTreeMap::new(),
        }
    }
}

pub(super) use crate::workflows::types::PngAttachment as ComposerImageAttachment;

#[derive(Debug, Clone)]
pub(super) enum RecoveredCommand {
    FreshSkill(String),
    FreshAttachments,
    LiteralSlash(InteractivePreset, String),
    ReviewClarification,
}

#[derive(Debug, Clone)]
pub(super) struct FailedChatInput {
    pub(super) preset: InteractivePreset,
    pub(super) command: Option<RecoveredCommand>,
    pub(super) text_files: Vec<opencode::Snapshot>,
    pub(super) review: Option<ReviewTarget>,
    pub(super) corrections_before: usize,
    pub(super) submitted_at: Instant,
    pub(super) prompt: String,
    pub(super) pastes: Vec<CollapsedPasteBlock>,
    pub(super) images: Vec<ComposerImageAttachment>,
}

#[derive(Debug, Clone)]
pub(super) struct ComposerState {
    pub(super) recovered_review: Option<ReviewTarget>,
    pub(super) recovered_command: Option<RecoveredCommand>,
    pub(super) displayed_permissions: Option<permissions::Displayed>,
    pub(super) text_files: Vec<opencode::Snapshot>,
    pub(super) opencode_approval: Option<ApprovalPolicy>,
    // None follows the Chats default-mode approval setting; Some is an
    // explicit per-chat pin that survives setting changes and reopening.
    pub(super) chat_approval: Option<ApprovalPolicy>,
    // Retain the private prompt through trust checks and failed first sends.
    // An edited or unrelated draft must never inherit the hidden conversation.
    pub(super) ask_implementation: Option<(String, String)>,
    pub(super) implementation_target: Option<(InteractiveHarness, ComposerTargetConfig)>,
    pub(super) failed_inputs: Vec<FailedChatInput>,
    pub(super) prompt: String,
    pub(super) cursor: usize,
    pub(super) selection: Option<ComposerTextSelection>,
    pub(super) selection_preferred_column: Option<ComposerSelectionColumn>,
    pub(super) collapsed_pastes: Vec<CollapsedPasteBlock>,
    pub(super) prompt_render_cache: Option<ComposerPromptRenderCache>,
    #[cfg(test)]
    pub(super) prompt_render_cache_generation: u64,
    pub(super) image_attachments: Vec<ComposerImageAttachment>,
    pub(super) focus: ComposerFocus,
    pub(super) caret_epoch: Instant,
    pub(super) mode: ComposerMode,
    pub(super) workflow_id: String,
    pub(super) interactive_harness: InteractiveHarness,
    pub(super) interactive_preset: InteractivePreset,
    pub(super) targets: BTreeMap<InteractiveHarness, ComposerTargetConfig>,
    pub(super) role_overrides: BTreeMap<HarnessRole, HarnessProfile>,
    pub(super) workflow_preview_scroll_x: usize,
    workflow_preview_manual_scroll: bool,
    pub(super) workflow_preview_reveal_step: Option<(String, String)>,
    pub(super) workflow_preview_reveal_scroll: Option<usize>,
    pub(super) popover: Option<ComposerPopover>,
    pub(super) slash_completion: Option<SlashCommandCompletion>,
    pub(super) file_completion: Option<FileMentionCompletion>,
    pub(super) prompt_history: Vec<String>,
    pub(super) history_index: Option<usize>,
    pub(super) history_draft: Option<String>,
}

#[derive(Clone, PartialEq)]
pub(super) enum SubmissionIntent {
    Replay,
    Replacement,
    Compact,
    ProviderCommand,
    Review(ReviewTarget),
    Automatic,
    Queue,
}

#[derive(Default)]
pub(super) struct LaunchConfirmation<'a> {
    pub chat: Option<opencode::Confirmation<'a>>,
    pub review: Option<&'a opencode::ReviewTrust>,
}

enum DraftCommand<'a> {
    Inline(ChatModeInput<'a>),
    Session(SubmissionIntent),
    Known(SlashCommandMetadata),
}

fn interactive_builtin(command: &SlashCommandMetadata) -> bool {
    match command.kind {
        SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::InteractiveSelector { .. }
        | SlashCommandKind::Exit => true,
        SlashCommandKind::Acp => matches!(command.name.as_str(), "/clear" | "/fresh" | "/compact"),
        _ => false,
    }
}

impl ComposerState {
    pub(super) fn chat_selections(&self) -> HarnessOptions {
        let mut settings = self.active_target_config().harness_options();
        settings.approval_policy = self.chat_approval;
        settings
    }
    pub(super) fn from_config_with_history(
        config: ComposerConfig,
        prompt_history: Vec<String>,
    ) -> Self {
        Self {
            text_files: vec![],
            prompt: String::new(),
            cursor: 0,
            selection: None,
            selection_preferred_column: None,
            ask_implementation: None,
            implementation_target: None,
            recovered_review: None,
            recovered_command: None,
            displayed_permissions: None,
            opencode_approval: None,
            chat_approval: None,
            failed_inputs: Vec::new(),
            collapsed_pastes: Vec::new(),
            prompt_render_cache: None,
            #[cfg(test)]
            prompt_render_cache_generation: 0,
            image_attachments: Vec::new(),
            focus: ComposerFocus::Prompt,
            caret_epoch: Instant::now(),
            mode: config.mode,
            workflow_id: config.workflow_id,
            interactive_harness: config.interactive_harness,
            interactive_preset: config.interactive_preset,
            targets: config.targets,
            role_overrides: config.role_overrides,
            workflow_preview_scroll_x: 0,
            workflow_preview_manual_scroll: false,
            workflow_preview_reveal_step: None,
            workflow_preview_reveal_scroll: None,
            popover: None,
            slash_completion: None,
            file_completion: None,
            prompt_history: normalize_prompt_history(prompt_history),
            history_index: None,
            history_draft: None,
        }
    }

    pub(super) fn config(&self) -> ComposerConfig {
        ComposerConfig {
            mode: self.mode,
            workflow_id: self.workflow_id.clone(),
            interactive_harness: self.interactive_harness,
            interactive_preset: self.interactive_preset,
            targets: self.targets.clone(),
            role_overrides: self.role_overrides.clone(),
        }
    }

    fn active_harness(&self) -> InteractiveHarness {
        match self.mode {
            ComposerMode::Workflow => InteractiveHarness::Codex,
            ComposerMode::Interactive => self.interactive_harness,
        }
    }

    pub(super) fn active_target_config(&self) -> ComposerTargetConfig {
        self.targets
            .get(&self.active_harness())
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn active_target_config_mut(&mut self) -> &mut ComposerTargetConfig {
        let harness = self.active_harness();
        self.targets.entry(harness).or_default()
    }

    pub(super) fn reset_caret_blink(&mut self) {
        self.caret_epoch = Instant::now();
    }

    pub(super) fn set_prompt(&mut self, prompt: String) {
        self.recovered_command = None;
        self.prompt = prompt;
        self.cursor = self.prompt.len();
        self.clear_selection();
        self.collapsed_pastes.clear();
        self.clear_history_browse();
        self.reset_caret_blink();
    }

    pub(super) fn clear_prompt(&mut self) {
        self.recovered_command = None;
        self.prompt.clear();
        self.cursor = 0;
        self.clear_selection();
        self.collapsed_pastes.clear();
        self.file_completion = None;
        self.clear_history_browse();
    }

    pub(super) fn clear_submitted_prompt_and_attachments(&mut self) {
        self.displayed_permissions = None;
        self.clear_prompt();
        self.text_files.clear();
        self.image_attachments.clear();
    }

    fn insert_text_at_cursor(&mut self, text: &str) {
        self.insert_text_at_cursor_with_collapsed_lines(text, None);
    }

    fn attach_png(&mut self, mut png: ComposerImageAttachment) -> Result<(), String> {
        if self.image_attachments.len() >= COMPOSER_IMAGE_ATTACHMENT_LIMIT {
            return Err(composer_image_attachment_limit_message());
        }
        if png.size_bytes > COMPOSER_IMAGE_ATTACHMENT_MAX_BYTES as u64
            || png.png_bytes.len() > COMPOSER_IMAGE_ATTACHMENT_MAX_BYTES
        {
            return Err("image attachment PNG is over 20 MB".into());
        }
        png.name = format!("image-{}.png", self.image_attachments.len() + 1);
        self.image_attachments.push(png);
        self.slash_completion = None;
        self.file_completion = None;
        self.reset_caret_blink();
        Ok(())
    }

    fn paste_text(&mut self, text: &str) -> bool {
        // Windows may include paired Win32 Enter reports inside bracketed paste.
        #[cfg(windows)]
        let replaced;
        #[cfg(windows)]
        let text = {
            const ENTER_PAIR: &str = "\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_";
            if text.contains(ENTER_PAIR) {
                replaced = text.replace(ENTER_PAIR, "\r\n");
                replaced.as_str()
            } else {
                text
            }
        };
        let text = normalize_multiline_paste(text);
        if text.is_empty() {
            return false;
        }
        let line_count = normalized_physical_line_count(&text);
        if line_count >= COLLAPSED_PASTE_MIN_LINES {
            self.insert_collapsed_paste_at_cursor(&text, line_count);
        } else {
            self.insert_text_at_cursor(&text);
        }
        true
    }

    fn insert_collapsed_paste_at_cursor(&mut self, text: &str, line_count: usize) {
        self.insert_text_at_cursor_with_collapsed_lines(text, Some(line_count));
    }

    fn insert_text_at_cursor_with_collapsed_lines(
        &mut self,
        text: &str,
        collapsed_line_count: Option<usize>,
    ) {
        if text.is_empty() {
            return;
        }
        self.selection_preferred_column = None;
        if let Some((start, end)) = self.expanded_selection_range() {
            self.replace_text_range(start, end, text);
            self.cursor = start + text.len();
            self.clear_selection();
            if let Some(line_count) = collapsed_line_count {
                self.collapsed_pastes.push(CollapsedPasteBlock {
                    start,
                    end: start + text.len(),
                    line_count,
                });
                self.sort_collapsed_pastes();
            }
            return;
        }
        self.clamp_cursor();
        self.snap_cursor_after_collapsed_block();
        self.detach_history_browse_for_edit();
        let start = self.cursor;
        self.shift_collapsed_pastes_for_insert(start, text.len());
        self.prompt.insert_str(self.cursor, text);
        self.cursor += text.len();
        if let Some(line_count) = collapsed_line_count {
            self.collapsed_pastes.push(CollapsedPasteBlock {
                start,
                end: start + text.len(),
                line_count,
            });
            self.sort_collapsed_pastes();
        }
    }

    fn insert_text_at(&mut self, index: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        self.selection_preferred_column = None;
        let index = clamp_to_char_boundary(&self.prompt, index);
        self.detach_history_browse_for_edit();
        self.shift_collapsed_pastes_for_insert(index, text.len());
        self.prompt.insert_str(index, text);
    }

    pub(super) fn snapshot_input(&self, corrections_before: usize) -> FailedChatInput {
        FailedChatInput {
            preset: self.interactive_preset,
            command: self.recovered_command.clone(),
            text_files: self.text_files.clone(),
            review: None,
            corrections_before,
            submitted_at: Instant::now(),
            prompt: self.prompt.clone(),
            pastes: self.collapsed_pastes.clone(),
            images: self.image_attachments.clone(),
        }
    }

    pub(super) fn restore_input(&mut self, input: FailedChatInput) {
        self.interactive_preset = input.preset.persistent();
        self.displayed_permissions = None;
        self.recovered_review = input.review;
        self.set_prompt(input.prompt);
        self.recovered_command = input.command;
        self.collapsed_pastes = input.pastes;
        self.text_files = input.text_files;
        self.image_attachments = input.images;
        self.file_completion = None;
        self.slash_completion = None;
    }

    pub(super) fn has_chat_input(&self) -> bool {
        !self.prompt.is_empty() || !self.image_attachments.is_empty() || !self.text_files.is_empty()
    }

    fn selector_end(&self) -> usize {
        self.prompt.len()
            - slash_command_line(&self.prompt).map_or(0, |line| {
                split_slash_command_line(line).1.trim_start().len()
            })
    }

    pub(super) fn strip_selector(&mut self, end: usize) {
        // The selector and prompt may have arrived in the same multiline paste.
        for block in &mut self.collapsed_pastes {
            if block.start < end && end < block.end {
                block.start = end;
                block.line_count = normalized_physical_line_count(&self.prompt[end..block.end]);
            }
        }
        self.replace_text_range(0, end, "");
        self.cursor = self.prompt.len();
        self.clear_selection();
    }

    fn replace_text_range(&mut self, start: usize, end: usize, replacement: &str) {
        let start = clamp_to_char_boundary(&self.prompt, start);
        let end = clamp_to_char_boundary(&self.prompt, end).max(start);
        self.selection_preferred_column = None;
        self.detach_history_browse_for_edit();
        self.prompt.replace_range(start..end, replacement);
        self.shift_collapsed_pastes_for_replace(start, end, replacement.len());
    }

    fn replace_selection_with_text(&mut self, replacement: &str) -> bool {
        let Some((start, end)) = self.expanded_selection_range() else {
            self.clear_selection();
            return false;
        };
        self.replace_text_range(start, end, replacement);
        self.cursor = start + replacement.len();
        self.clear_selection();
        true
    }

    fn remove_selection(&mut self) -> bool {
        self.replace_selection_with_text("")
    }

    fn remove_last_image_attachment(&mut self) -> bool {
        self.image_attachments.pop().is_some()
    }

    fn clear_history_browse(&mut self) {
        self.history_index = None;
        self.history_draft = None;
    }

    fn detach_history_browse_for_edit(&mut self) {
        if self.history_index.is_some() {
            self.clear_history_browse();
        }
    }

    fn clamp_cursor(&mut self) {
        self.cursor = clamp_to_char_boundary(&self.prompt, self.cursor);
    }

    fn insert_char_at_cursor(&mut self, ch: char) {
        self.selection_preferred_column = None;
        if self.replace_selection_with_text(&ch.to_string()) {
            return;
        }
        self.clamp_cursor();
        self.snap_cursor_after_collapsed_block();
        self.detach_history_browse_for_edit();
        self.shift_collapsed_pastes_for_insert(self.cursor, ch.len_utf8());
        self.prompt.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    fn insert_newline_at_cursor(&mut self) {
        self.insert_char_at_cursor('\n');
    }

    fn backspace_at_cursor(&mut self) -> bool {
        if self.remove_selection() {
            return true;
        }
        self.clamp_cursor();
        if let Some(index) = self.collapsed_paste_for_backspace(self.cursor) {
            return self.remove_collapsed_paste(index);
        }
        let Some(previous) = previous_char_boundary(&self.prompt, self.cursor) else {
            return false;
        };
        self.replace_text_range(previous, self.cursor, "");
        self.cursor = previous;
        true
    }

    fn move_cursor_left(&mut self) {
        self.reset_selection_preferred_column();
        if self.collapse_selection_to_start() {
            return;
        }
        self.clamp_cursor();
        if let Some(previous) = self.previous_composer_unit(self.cursor) {
            self.cursor = previous;
        }
    }

    fn move_cursor_right(&mut self) {
        self.reset_selection_preferred_column();
        if self.collapse_selection_to_end() {
            return;
        }
        self.clamp_cursor();
        if let Some(next) = self.next_composer_unit(self.cursor) {
            self.cursor = next;
        }
    }

    fn move_cursor_home(&mut self) {
        self.reset_selection_preferred_column();
        self.clear_selection();
        self.cursor = 0;
    }

    fn move_cursor_end(&mut self) {
        self.reset_selection_preferred_column();
        self.clear_selection();
        self.cursor = self.prompt.len();
    }

    fn collapse_selection_to_start(&mut self) -> bool {
        let Some((start, _)) = self.expanded_selection_range() else {
            return false;
        };
        self.cursor = start;
        self.clear_selection();
        true
    }

    fn collapse_selection_to_end(&mut self) -> bool {
        let Some((_, end)) = self.expanded_selection_range() else {
            return false;
        };
        self.cursor = end;
        self.clear_selection();
        true
    }

    fn previous_composer_unit(&self, index: usize) -> Option<usize> {
        let index = clamp_to_char_boundary(&self.prompt, index);
        let blocks = composer_valid_collapsed_pastes(self);
        for block in &blocks {
            if index > block.start && index <= block.end {
                return Some(block.start);
            }
        }
        let segment_start = blocks
            .iter()
            .filter(|block| block.end <= index)
            .map(|block| block.end)
            .max()
            .unwrap_or(0);
        self.prompt[segment_start..index]
            .grapheme_indices(true)
            .next_back()
            .map(|(offset, _)| segment_start + offset)
    }

    fn next_composer_unit(&self, index: usize) -> Option<usize> {
        let index = clamp_to_char_boundary(&self.prompt, index);
        let blocks = composer_valid_collapsed_pastes(self);
        for block in &blocks {
            if index >= block.start && index < block.end {
                return Some(block.end);
            }
        }
        let segment_end = blocks
            .iter()
            .filter(|block| block.start >= index)
            .map(|block| block.start)
            .min()
            .unwrap_or(self.prompt.len());
        self.prompt[index..segment_end]
            .grapheme_indices(true)
            .next()
            .map(|(_, grapheme)| index + grapheme.len())
    }

    fn selection_extension_endpoints(&mut self) -> (usize, usize) {
        if let Some(selection) = self.selection {
            let anchor = clamp_to_char_boundary(&self.prompt, selection.anchor);
            let focus = clamp_to_char_boundary(&self.prompt, selection.focus);
            self.cursor = focus;
            return (anchor, focus);
        }
        self.clamp_cursor();
        self.snap_cursor_after_collapsed_block();
        (self.cursor, self.cursor)
    }

    fn set_selection_focus_keep_anchor(&mut self, anchor: usize, focus: usize) {
        let anchor = clamp_to_char_boundary(&self.prompt, anchor);
        let focus = clamp_to_char_boundary(&self.prompt, focus);
        self.cursor = focus;
        if anchor == focus {
            self.selection = None;
            self.selection_preferred_column = None;
        } else {
            self.selection = Some(ComposerTextSelection {
                anchor,
                focus,
                dragging: false,
            });
        }
    }

    fn extend_selection_left(&mut self) {
        let (anchor, focus) = self.selection_extension_endpoints();
        let focus = self.previous_composer_unit(focus).unwrap_or(focus);
        self.set_selection_focus_keep_anchor(anchor, focus);
        self.reset_selection_preferred_column();
    }

    fn extend_selection_right(&mut self) {
        let (anchor, focus) = self.selection_extension_endpoints();
        let focus = self.next_composer_unit(focus).unwrap_or(focus);
        self.set_selection_focus_keep_anchor(anchor, focus);
        self.reset_selection_preferred_column();
    }

    fn extend_selection_home(&mut self) {
        let (anchor, _) = self.selection_extension_endpoints();
        self.set_selection_focus_keep_anchor(anchor, 0);
        self.reset_selection_preferred_column();
    }

    fn extend_selection_end(&mut self) {
        let (anchor, _) = self.selection_extension_endpoints();
        let prompt_len = self.prompt.len();
        self.set_selection_focus_keep_anchor(anchor, prompt_len);
        self.reset_selection_preferred_column();
    }

    pub(super) fn reset_selection_preferred_column(&mut self) {
        self.selection_preferred_column = None;
    }

    pub(super) fn observe_composer_prompt_width(&mut self, prompt_width: usize) {
        if let Some(preferred) = self.selection_preferred_column
            && preferred.prompt_width != prompt_width
        {
            self.selection_preferred_column = None;
        }
    }

    fn vertical_selection_preferred_column(
        &mut self,
        prompt_width: usize,
        current_column: usize,
    ) -> usize {
        let column = self
            .selection_preferred_column
            .filter(|preferred| preferred.prompt_width == prompt_width)
            .map(|preferred| preferred.column)
            .unwrap_or(current_column);
        self.selection_preferred_column = Some(ComposerSelectionColumn {
            column,
            prompt_width,
        });
        column
    }

    fn recall_previous_prompt(&mut self) -> bool {
        if self.prompt_history.is_empty() {
            return false;
        }
        let index = match self.history_index {
            Some(index) => index.saturating_sub(1),
            None => {
                self.history_draft = Some(self.prompt.clone());
                self.prompt_history.len() - 1
            }
        };
        self.recall_prompt_history_index(index);
        true
    }

    fn recall_next_prompt(&mut self) -> bool {
        let Some(index) = self.history_index else {
            return false;
        };
        if index + 1 < self.prompt_history.len() {
            self.recall_prompt_history_index(index + 1);
        } else {
            self.prompt = self.history_draft.take().unwrap_or_default();
            self.cursor = self.prompt.len();
            self.history_index = None;
            self.selection_preferred_column = None;
        }
        true
    }

    fn recall_prompt_history_index(&mut self, index: usize) {
        let index = index.min(self.prompt_history.len().saturating_sub(1));
        self.prompt = self.prompt_history[index].clone();
        self.cursor = self.prompt.len();
        self.clear_selection();
        self.collapsed_pastes.clear();
        self.history_index = Some(index);
    }

    pub(super) fn record_prompt_history(&mut self, prompt: String) -> bool {
        if prompt.trim().is_empty() {
            return false;
        }
        let before = self.prompt_history.clone();
        self.prompt_history.retain(|entry| entry != &prompt);
        self.prompt_history.push(prompt);
        trim_prompt_history(&mut self.prompt_history);
        if self.history_index.is_some() {
            self.history_index = self
                .prompt_history
                .iter()
                .position(|entry| entry == &self.prompt)
                .or_else(|| self.prompt_history.len().checked_sub(1));
        }
        self.prompt_history != before
    }

    fn shift_collapsed_pastes_for_insert(&mut self, index: usize, len: usize) {
        if len == 0 {
            return;
        }
        for block in &mut self.collapsed_pastes {
            if block.start >= index {
                block.start += len;
                block.end += len;
            }
        }
    }

    fn shift_collapsed_pastes_for_replace(&mut self, start: usize, end: usize, new_len: usize) {
        let old_len = end.saturating_sub(start);
        if old_len == 0 {
            self.shift_collapsed_pastes_for_insert(start, new_len);
            return;
        }
        let delta = new_len as isize - old_len as isize;
        self.collapsed_pastes.retain_mut(|block| {
            if block.end <= start {
                true
            } else if block.start >= end {
                block.start = block.start.saturating_add_signed(delta);
                block.end = block.end.saturating_add_signed(delta);
                true
            } else {
                false
            }
        });
    }

    fn remove_collapsed_paste(&mut self, index: usize) -> bool {
        let Some(block) = self.collapsed_pastes.get(index).cloned() else {
            return false;
        };
        self.selection_preferred_column = None;
        self.detach_history_browse_for_edit();
        self.prompt.drain(block.start..block.end);
        self.cursor = block.start;
        self.collapsed_pastes.remove(index);
        let removed_len = block.end.saturating_sub(block.start);
        for later in &mut self.collapsed_pastes {
            if later.start >= block.end {
                later.start = later.start.saturating_sub(removed_len);
                later.end = later.end.saturating_sub(removed_len);
            }
        }
        true
    }

    fn collapsed_paste_for_backspace(&self, cursor: usize) -> Option<usize> {
        self.collapsed_pastes
            .iter()
            .position(|block| cursor > block.start && cursor <= block.end)
    }

    fn snap_cursor_after_collapsed_block(&mut self) {
        if let Some(block) = self
            .collapsed_pastes
            .iter()
            .find(|block| self.cursor > block.start && self.cursor < block.end)
        {
            self.cursor = block.end;
        }
    }

    fn sort_collapsed_pastes(&mut self) {
        self.collapsed_pastes
            .sort_by_key(|block| (block.start, block.end));
    }

    pub(super) fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_preferred_column = None;
    }

    fn clear_selection_if_collapsed(&mut self) {
        if self.selection.as_ref().is_some_and(|selection| {
            !selection.dragging && !selection.has_selection_in(&self.prompt)
        }) {
            self.selection = None;
            self.selection_preferred_column = None;
        }
    }

    fn select_range(&mut self, start: usize, end: usize) {
        let start = clamp_to_char_boundary(&self.prompt, start);
        let end = clamp_to_char_boundary(&self.prompt, end);
        self.selection_preferred_column = None;
        if start == end {
            self.clear_selection();
            self.cursor = end;
            return;
        }
        self.selection = Some(ComposerTextSelection {
            anchor: start,
            focus: end,
            dragging: false,
        });
        self.cursor = end;
    }

    fn select_all(&mut self) -> bool {
        self.selection_preferred_column = None;
        if self.prompt.is_empty() {
            self.clear_selection();
            self.cursor = 0;
            return false;
        }
        self.selection = Some(ComposerTextSelection {
            anchor: 0,
            focus: self.prompt.len(),
            dragging: false,
        });
        self.cursor = self.prompt.len();
        true
    }

    fn begin_selection_drag(&mut self, anchor: usize) {
        let anchor = clamp_to_char_boundary(&self.prompt, anchor);
        self.selection_preferred_column = None;
        self.selection = Some(ComposerTextSelection {
            anchor,
            focus: anchor,
            dragging: true,
        });
        self.cursor = anchor;
    }

    fn update_selection_focus(&mut self, focus: usize) -> bool {
        let focus = clamp_to_char_boundary(&self.prompt, focus);
        let Some(selection) = &mut self.selection else {
            return false;
        };
        selection.focus = focus;
        self.cursor = focus;
        self.selection_preferred_column = None;
        true
    }

    pub(super) fn finish_selection_drag(&mut self) {
        if let Some(selection) = &mut self.selection {
            selection.dragging = false;
        }
        self.selection_preferred_column = None;
        self.clear_selection_if_collapsed();
    }

    fn selection_range(&self) -> Option<(usize, usize)> {
        self.selection
            .as_ref()
            .and_then(|selection| selection.range_in(&self.prompt))
    }

    fn expanded_selection_range(&self) -> Option<(usize, usize)> {
        let (mut start, mut end) = self.selection_range()?;
        for block in composer_valid_collapsed_pastes(self) {
            if start < block.end && end > block.start {
                start = start.min(block.start);
                end = end.max(block.end);
            }
        }
        (start < end).then_some((start, end))
    }

    fn selected_text(&self) -> Option<&str> {
        let (start, end) = self.expanded_selection_range()?;
        self.prompt.get(start..end)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ComposerTextSelection {
    pub(super) anchor: usize,
    pub(super) focus: usize,
    pub(super) dragging: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ComposerSelectionColumn {
    pub(super) column: usize,
    pub(super) prompt_width: usize,
}

impl ComposerTextSelection {
    fn range_in(self, prompt: &str) -> Option<(usize, usize)> {
        let anchor = clamp_to_char_boundary(prompt, self.anchor);
        let focus = clamp_to_char_boundary(prompt, self.focus);
        let (start, end) = if anchor <= focus {
            (anchor, focus)
        } else {
            (focus, anchor)
        };
        (start < end).then_some((start, end))
    }

    fn has_selection_in(self, prompt: &str) -> bool {
        self.range_in(prompt).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CollapsedPasteBlock {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) line_count: usize,
}

pub(super) enum ChatApprovalAction {
    Select(Option<ApprovalPolicy>),
    Forget,
}

#[derive(Debug, Clone)]
pub(super) enum ComposerPopover {
    Difficulty(difficulty::DifficultyPicker),
    Mode {
        selected: usize,
    },
    Target {
        selected: usize,
    },
    Model {
        open_effort_after_selection: bool,
        value: String,
        selected_preset: Option<usize>,
    },
    Effort {
        value: String,
        selected_entry: Option<usize>,
    },
    Speed {
        selected: usize,
    },
    WorkflowHarness {
        step_id: String,
        selected: usize,
    },
    WorkflowModel {
        step_id: String,
        value: String,
        selected_entry: Option<usize>,
    },
    WorkflowEffort {
        step_id: String,
        value: String,
        selected_entry: Option<usize>,
    },
    WorkflowSpeed {
        step_id: String,
        selected: usize,
    },
    ChatApproval {
        selected: usize,
    },
    WorkflowApproval {
        step_id: String,
        selected: usize,
    },
    WorkflowTitleMenu {
        step_id: String,
        selected: usize,
    },
    WorkflowSkill {
        step_id: String,
        selected: usize,
    },
    WorkflowProfiles {
        step_id: String,
        scroll: usize,
        return_focus: ComposerFocus,
    },
    WorkflowCommand {
        step_id: String,
        command_index: usize,
        value: String,
    },
    WorkflowAddCommand {
        step_id: String,
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerWorkflowTitleMenuEntry {
    label: String,
    action: ComposerWorkflowTitleMenuAction,
    trailing_action: Option<ComposerWorkflowTitleMenuAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ComposerWorkflowTitleMenuAction {
    ViewProfiles,
    UseManualSettings,
    UseProfiles,
    EditHarness,
    EditModel,
    EditEffort,
    EditSpeed(CodexServiceTier),
    EditApproval(ApprovalPolicy),
    AskTrust(bool),
    EditSkill,
    ResetSkill,
    EditCommand(usize),
    RemoveCommand(usize),
    AddCommand,
    ToggleDeliveryBranching,
    ToggleDeliveryPush,
    ToggleDeliveryPullRequest,
}

pub(super) struct PlanImplementation<'a> {
    pub origin: PlanOrigin,
    pub choice: PlanChoice,
    pub foreground: bool,
    pub confirmation: Option<opencode::Confirmation<'a>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteractiveLaunchOptions {
    #[serde(skip)]
    pub(super) opencode_approval: Option<ApprovalPolicy>,
    #[serde(skip)]
    pub(super) permissions: Option<Box<permissions::Snapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) agent_selection: Option<AgentSelection>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) provider_command: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) text_files: Vec<opencode::Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) review: Option<ReviewTarget>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) compact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) selections: Option<HarnessOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) native_thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) submitted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) display_prompt: Option<String>,
    pub(super) prompt: String,
    pub(super) skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) skill_source: Option<crate::skills::PinnedSkillSource>,
    pub(super) preset: InteractivePreset,
    pub(super) harness_options: HarnessOptions,
    pub(super) image_attachments: Vec<HarnessImageAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ForEachSource {
    Literal,
    Prompt { prompt: String },
}

impl ForEachSource {
    fn label(&self) -> &'static str {
        match self {
            Self::Literal => "literal",
            Self::Prompt { .. } => "from_prompt",
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ForEachResolvedBatch {
    pub(super) batch_id: Uuid,
    pub(super) workflow_id: String,
    pub(super) target: Utf8PathBuf,
    pub(super) options: TaskOptions,
    pub(super) source: ForEachSource,
    pub(super) items: Vec<String>,
    pub(super) prompt_template: String,
    pub(super) serial: bool,
    pub(super) max_items: usize,
}

#[derive(Debug, Clone)]
pub(super) struct ForEachExtractorRequest {
    pub(super) batch_id: Uuid,
    pub(super) workflow_id: String,
    pub(super) target: Utf8PathBuf,
    pub(super) options: TaskOptions,
    pub(super) source_prompt: String,
    pub(super) prompt_template: String,
    pub(super) serial: bool,
    pub(super) max_items: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct AuditCodebaseExtractorRequest {
    pub(super) target: Utf8PathBuf,
    pub(super) options: TaskOptions,
    pub(super) focus: String,
    pub(super) deep: bool,
    pub(super) max_modules: usize,
    pub(super) yes: bool,
    #[serde(default)]
    pub(super) findings_action: AuditFindingsAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) min_severity: Option<AuditSeverity>,
    pub(super) selected_workflow_id: String,
    pub(super) selected_workflow_options: TaskOptions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AuditCodebaseModuleReview {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) paths: Vec<String>,
    pub(super) rationale: String,
    pub(super) module_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AuditCategory {
    pub(super) slug: &'static str,
    pub(super) title: &'static str,
    pub(super) prompt_focus: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AuditCodebaseBatch {
    pub(super) extractor_task_id: Uuid,
    pub(super) request: AuditCodebaseExtractorRequest,
    pub(super) modules: Vec<AuditCodebaseModuleReview>,
    pub(super) categories: Vec<AuditCategory>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuditCodebaseTaskKind {
    Inventory,
    PromptRefinement,
    Audit,
}

#[derive(Debug, Clone)]
struct AuditCodebaseTaskRef {
    task_id: Uuid,
    title: String,
    task_dir: Utf8PathBuf,
    kind: AuditCodebaseTaskKind,
}

impl TuiLaunchManifest {
    pub(super) fn with_audit_codebase_request(
        mut self,
        request: AuditCodebaseExtractorRequest,
    ) -> Self {
        self.audit_codebase =
            Some(serde_json::to_value(request).expect("audit codebase request serializes"));
        self
    }

    pub(super) fn audit_codebase_request(&self) -> Option<AuditCodebaseExtractorRequest> {
        self.audit_codebase
            .as_ref()
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }
}

pub(super) fn audit_codebase_request_for_workflow(
    workflow_id: &str,
    manifest: &TuiLaunchManifest,
) -> Option<AuditCodebaseExtractorRequest> {
    (workflow_id == AUDIT_CODEBASE_MODULES_WORKFLOW_ID)
        .then(|| manifest.audit_codebase_request())
        .flatten()
}

impl TuiApp {
    pub(super) fn composer_visible(&self) -> bool {
        self.shared_composer_expanded || self.chat_composer.is_some()
    }

    pub(super) fn reconcile_shared_composer(&mut self) {
        let location = (self.active_pane_id, self.active_pane_tab_id());
        if self.shared_composer_location == Some(location) {
            return;
        }
        self.shared_composer_location = Some(location);
        self.clear_composer_layout_hits();
        self.layout.popover_hits.clear();
        self.shared_composer_expanded = self.active_core_view() == Some(MainView::Dashboard);
        if self.chat_composer.is_none() && !self.shared_composer_expanded {
            self.dismiss_shared_composer_menus();
        }
        if self.focus_pane == FocusPane::Composer
            && !self.shared_composer_expanded
            && !self.focused_codex_session_embeds_composer()
        {
            self.focus_pane = FocusPane::Main;
        }
    }

    fn dismiss_shared_composer_menus(&mut self) {
        self.composer.popover = None;
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.finish_selection_drag();
        self.layout.popover_hits.clear();
    }

    pub(super) fn set_shared_composer_expanded(&mut self, expanded: bool) {
        self.shared_composer_expanded = expanded;
        self.clear_composer_layout_hits();
        self.dismiss_shared_composer_menus();
        if expanded {
            self.focus_pane = FocusPane::Composer;
            self.composer.focus = ComposerFocus::Prompt;
            self.composer.reset_caret_blink();
        } else {
            self.focus_pane = FocusPane::Main;
        }
    }

    pub(super) fn global_composer_visible(&self) -> bool {
        !self.focused_codex_session_embeds_composer()
    }

    pub(super) fn focused_codex_session_embeds_composer(&self) -> bool {
        matches!(self.focus_pane, FocusPane::Main | FocusPane::Composer)
            && matches!(
                self.active_pane_tab().map(|tab| &tab.kind),
                Some(MainTabKind::CodexSession(tab)) if !tab.transcript_only
            )
    }

    pub(super) fn clear_composer_layout_hits(&mut self) {
        self.layout.reply_hit = None;
        self.layout.plan_ready_hit = None;
        self.layout.composer_toggle = None;
        self.layout.composer = None;
        self.layout.composer_access = None;
        self.layout.pending_header_permissions = None;
        self.layout.composer_prompt = None;
        self.layout.commit_cancel = None;
        self.layout.composer_control_hits.clear();
        self.layout.codex_composer_control_hits.clear();
        self.layout.composer_dialog_notice_hit = None;
        self.layout.composer_workflow_field_hits.clear();
        self.layout.composer_workflow_title_hits.clear();
        self.layout.composer_workflow_collapse_hits.clear();
        self.layout.composer_workflow_profile_hits.clear();
        self.layout.composer_workflow_profiles_dialog = None;
        self.layout.composer_workflow_preview_area = None;
    }

    pub(super) fn render_composer(&mut self, frame: &mut Frame<'_>, area: Rect) {
        if self.composer_visible() {
            self.render_composer_with_prompt_right_gutter(frame, area, 0);
        } else {
            self.clear_composer_layout_hits();
            self.layout.composer = Some(area);
            self.render_shared_header(frame, area, true);
        }
    }

    fn render_shared_header(&mut self, frame: &mut Frame<'_>, area: Rect, compact: bool) {
        if area.is_empty() {
            return;
        }
        let arrow = match (self.icon_mode, self.shared_composer_expanded) {
            (IconMode::Ascii, true) => "v",
            (IconMode::Ascii, false) => "^",
            (_, true) => "▼",
            (_, false) => "▲",
        };
        let label = if area.width >= 3 {
            format!("[{arrow}]")
        } else {
            arrow.to_owned()
        };
        let width = display_width(&label) as u16;
        let toggle = Rect::new(area.right() - width, area.y, width, 1);
        frame.render_widget(
            Paragraph::new("").style(self.palette.composer_style()),
            Rect::new(area.x, area.y, area.width, 1),
        );
        self.layout.composer_toggle = Some(toggle);
        frame.render_widget(
            Paragraph::new(label).style(self.palette.composer_accent_style()),
            toggle,
        );
        let mut left = Rect::new(area.x, area.y, area.width - width, 1);
        let generating = compact && self.dashboard_composer_busy();
        // Reserve the spinner, [Cancel] and a gap before the notice.
        let notice_width = left.width.saturating_sub(if generating { 10 } else { 0 });
        if notice_width > 0
            && let Some(spans) = self.composer_dialog_notice_spans()
        {
            let spans = truncate_spans_to_width(spans, notice_width);
            let width = spans_width(&spans);
            let notice = Rect::new(left.right() - width, left.y, width, 1);
            self.layout.composer_dialog_notice_hit = Some(notice);
            frame.render_widget(Paragraph::new(Line::from(spans)), notice);
            left.width = (left.width - width).saturating_sub(1);
        }
        if generating {
            self.render_commit_generation(frame, left);
            return;
        }
        let line = if !compact {
            self.composer_header_line(left, left.y)
        } else if self.composer.has_chat_input() {
            Line::from(" Composer · Draft")
        } else {
            Line::from(" Composer")
        };
        frame.render_widget(
            Paragraph::new(line).style(self.palette.composer_style()),
            left,
        );
    }

    pub(super) fn render_composer_with_prompt_right_gutter(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        prompt_right_gutter: u16,
    ) -> Rect {
        self.clear_composer_layout_hits();
        self.layout.composer = Some(area);
        let attachment_rows = u16::from(
            !self.composer.image_attachments.is_empty() || !self.composer.text_files.is_empty(),
        );
        let preview_rows = if self.composer.mode == ComposerMode::Workflow {
            // In short panes, make room for the attachment row and an editable line.
            COMPOSER_WORKFLOW_PREVIEW_ROWS.min(
                area.height
                    .saturating_sub(COMPOSER_HEADER_ROWS + 2 * attachment_rows),
            )
        } else {
            0
        };
        let [header, preview, images, prompt] = Layout::vertical([
            Constraint::Length(COMPOSER_HEADER_ROWS),
            Constraint::Length(preview_rows),
            Constraint::Length(attachment_rows),
            Constraint::Min(0),
        ])
        .areas(area);
        if self.dashboard_composer_busy() && prompt.is_empty() {
            self.render_shared_header(frame, area, true);
            return area;
        }
        let workflow_id = self.composer.workflow_id.clone();
        let prepared_preview = if self.composer.mode == ComposerMode::Workflow {
            Some(self.prepare_composer_workflow_preview(&workflow_id, area.width))
        } else {
            None
        };
        if self.chat_composer.is_none() {
            self.render_shared_header(frame, header, false);
        } else if !header.is_empty() {
            let line = self.composer_header_line(header, header.y);
            frame.render_widget(
                Paragraph::new(line).style(self.palette.composer_style()),
                header,
            );
        }
        if !preview.is_empty() {
            self.layout.composer_workflow_preview_area = Some(preview);
            match &prepared_preview {
                Some(Ok(prepared)) => {
                    self.render_prepared_composer_workflow_preview(frame, preview, prepared)
                }
                Some(Err(error)) => {
                    frame.render_widget(
                        Paragraph::new(Line::from(Span::styled(
                            format!(" workflow preview unavailable: {error}"),
                            self.palette.muted_style(),
                        ))),
                        preview,
                    );
                }
                None => {}
            }
        }
        if attachment_rows > 0 && !images.is_empty() {
            let chips = self.composer_image_chips(images.width);
            frame.render_widget(
                Paragraph::new(chips).style(self.palette.composer_accent_style()),
                images,
            );
        }

        frame.render_widget(
            Paragraph::new("").style(Style::default().bg(self.palette.composer_bg)),
            prompt,
        );
        let editable = Rect {
            width: prompt.width.saturating_sub(prompt_right_gutter),
            ..prompt
        };
        if self.dashboard_composer_busy() {
            self.layout.composer_control_hits.clear();
            self.layout.composer_workflow_field_hits.clear();
            self.layout.composer_workflow_title_hits.clear();
            self.layout.composer_workflow_collapse_hits.clear();
            self.layout.composer_workflow_profile_hits.clear();
            self.layout.composer_workflow_profiles_dialog = None;
            self.layout.composer_workflow_preview_area = None;
            self.render_commit_generation(frame, editable);
            return prompt;
        }
        self.layout.composer_prompt = Some(editable);
        self.render_composer_prompt(frame, editable);
        prompt
    }

    fn render_commit_generation(&mut self, frame: &mut Frame<'_>, area: Rect) {
        if area.is_empty() {
            return;
        }
        let icon = tui_running_status_icon(self.icon_mode, tui_running_status_frame());
        let status = match self.icon_mode {
            IconMode::Ascii => "Generating commit message...",
            _ => "Generating commit message…",
        };
        let width = usize::from(area.width);
        let cancel = match width {
            9.. => "[Cancel]",
            4.. => "[x]",
            _ => "x",
        };
        let prefix = if width <= cancel.len() {
            String::new()
        } else if width >= display_width(status) + cancel.len() + 5 {
            format!(" {icon} {status}  ")
        } else if width >= 23 {
            format!(" {icon} Generating  ")
        } else if width >= cancel.len() + 3 {
            format!(" {icon} ")
        } else {
            icon.to_owned()
        };
        let x = area.x + display_width(&prefix) as u16;
        let y = area.y + area.height / 2;
        self.layout.commit_cancel = Some(Rect::new(x, y, cancel.len() as u16, 1));
        let line = Line::from(vec![
            Span::raw(prefix),
            Span::styled(cancel, self.palette.composer_accent_style()),
        ]);
        frame.render_widget(
            Paragraph::new("").style(self.palette.composer_style()),
            area,
        );
        frame.render_widget(
            Paragraph::new(line).style(self.palette.composer_style()),
            Rect::new(area.x, y, area.width, 1),
        );
    }

    fn render_composer_prompt(&mut self, frame: &mut Frame<'_>, prompt_area: Rect) {
        if prompt_area.width == 0 || prompt_area.height == 0 {
            return;
        }
        let prompt_height = prompt_area.height;
        let prompt_row_count = usize::from(prompt_height);

        let prompt_style = if self.composer.prompt.is_empty() {
            self.palette.composer_hint_style()
        } else if self.focus_pane == FocusPane::Composer
            && self.composer.focus == ComposerFocus::Prompt
        {
            self.palette.composer_style()
        } else {
            Style::default()
                .fg(self.palette.muted)
                .bg(self.palette.composer_bg)
        };
        let prompt_text_width = prompt_area.width;
        let prompt_width =
            usize::from(prompt_text_width).saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH);
        self.composer.observe_composer_prompt_width(prompt_width);
        let raw_cursor = self.composer_render_cursor();
        let prompt_render = self.composer_prompt_render_data(prompt_width);
        let display_cursor = prompt_render
            .display_model
            .display_cursor_for_raw(&self.composer.prompt, raw_cursor);
        let selection_ranges = self
            .composer
            .expanded_selection_range()
            .map(|(start, end)| {
                prompt_render
                    .display_model
                    .display_ranges_for_raw_range(start, end)
            })
            .unwrap_or_default();
        let prompt_styles = ComposerPromptStyles::new(prompt_style, self.palette);
        let newline_selection_style = self.palette.selection_style();
        let prompt_viewport = composer_prompt_viewport_from_visual_rows(
            &prompt_render.display_model.text,
            &prompt_render.visual_rows,
            display_cursor,
            prompt_row_count,
            true,
        );
        let show_caret = self.terminal_focused
            && self.focus_pane == FocusPane::Composer
            && self.composer.focus == ComposerFocus::Prompt
            && self.composer.popover.is_none()
            && composer_caret_visible(self.composer.caret_epoch, Instant::now());
        for row_index in 0..usize::from(prompt_height) {
            if row_index < prompt_viewport.marker_row || row_index > prompt_viewport.end_row {
                continue;
            }

            let mut spans = if row_index == prompt_viewport.marker_row {
                vec![
                    Span::styled(" ", Style::default().bg(self.palette.composer_bg)),
                    Span::styled("> ", self.palette.composer_accent_style()),
                ]
            } else {
                vec![Span::styled(
                    "   ",
                    Style::default().bg(self.palette.composer_bg),
                )]
            };
            if row_index == prompt_viewport.cursor_row && self.composer.prompt.is_empty() {
                spans.push(Span::styled(" ", self.palette.composer_style()));
            }
            let row_range = prompt_viewport.row_ranges.get(row_index).copied().flatten();
            if let Some((start, end)) = row_range
                && start < end
            {
                spans.extend(composer_prompt_spans(
                    &prompt_render.display_model.text,
                    start,
                    end,
                    prompt_styles,
                    ComposerPromptSpanRanges {
                        selection: &selection_ranges,
                        marker: &prompt_render.display_model.marker_ranges,
                        mention: &prompt_render.mention_ranges,
                        syntax: &prompt_render.syntax_ranges,
                    },
                ));
            } else if let Some(prompt_text) = prompt_viewport.rows.get(row_index) {
                spans.push(Span::styled(prompt_text.clone(), prompt_style));
            }
            if let Some((start, end)) = row_range
                && prompt_render
                    .display_model
                    .text
                    .as_bytes()
                    .get(end)
                    .is_some_and(|byte| *byte == b'\n')
                && selection_ranges
                    .iter()
                    .any(|(selection_start, selection_end)| {
                        *selection_start <= end && end < *selection_end
                    })
                && prompt_display_width(&prompt_render.display_model.text[start..end])
                    < prompt_width
            {
                spans.push(Span::styled(" ", newline_selection_style));
            }
            frame.render_widget(
                Paragraph::new(Line::from(spans))
                    .style(Style::default().bg(self.palette.composer_bg)),
                Rect {
                    x: prompt_area.x,
                    y: prompt_area.y.saturating_add(row_index as u16),
                    width: prompt_text_width,
                    height: 1,
                },
            );
        }
        if show_caret && prompt_viewport.cursor_row < prompt_row_count {
            let x = prompt_area
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add(prompt_viewport.cursor_col as u16)
                .min(
                    prompt_area
                        .x
                        .saturating_add(prompt_text_width.saturating_sub(1)),
                );
            let y = prompt_area
                .y
                .saturating_add(prompt_viewport.cursor_row as u16);
            self.set_cursor_target(Some(Position::new(x, y)));
        }
    }

    fn composer_prompt_render_data(&mut self, prompt_width: usize) -> ComposerPromptRenderData {
        let workflow_ids = self
            .workflows
            .iter()
            .map(|workflow| workflow.id.clone())
            .collect::<Vec<_>>();
        let skill_names = self.discovered_skill_names().to_vec();
        if let Some(cache) = self.composer.prompt_render_cache.as_ref()
            && cache.matches(
                &self.composer.prompt,
                &self.composer.collapsed_pastes,
                prompt_width,
                &workflow_ids,
                &skill_names,
            )
        {
            return cache.data.clone();
        }

        let display_model = composer_prompt_display_model(&self.composer);
        let visual_rows =
            prompt_visual_rows_for_viewport(&display_model.text, prompt_width, Some(COMPOSER_HINT));
        let mention_ranges = prompt_file_mention_ranges(&display_model.text);
        let syntax_ranges = composer_prompt_syntax_ranges(
            &display_model.text,
            &self.workflows,
            &skill_names,
            self.chat_modes_enabled(),
        );
        let data = ComposerPromptRenderData {
            display_model,
            visual_rows,
            mention_ranges,
            syntax_ranges,
        };
        #[cfg(test)]
        {
            self.composer.prompt_render_cache_generation = self
                .composer
                .prompt_render_cache_generation
                .saturating_add(1);
        }
        self.composer.prompt_render_cache = Some(ComposerPromptRenderCache {
            key: ComposerPromptRenderCacheKey {
                prompt: self.composer.prompt.clone(),
                collapsed_pastes: self.composer.collapsed_pastes.clone(),
                prompt_width,
                workflow_ids,
                skill_names,
            },
            data: data.clone(),
        });
        data
    }

    fn composer_render_cursor(&self) -> usize {
        if self.focus_pane == FocusPane::Composer && self.composer.focus == ComposerFocus::Prompt {
            clamp_to_char_boundary(&self.composer.prompt, self.composer.cursor)
        } else {
            self.composer.prompt.len()
        }
    }

    fn composer_header_line(&mut self, area: Rect, y: u16) -> Line<'static> {
        if self.focused_chat().is_some() {
            return self.composer_interactive_chat_header_line(area, y);
        }
        // The Dashboard remains in Workflow mode until Enter transfers the
        // draft. A complete provider shortcut already identifies its mode.
        if self.composer.mode == ComposerMode::Workflow
            && let Some(DraftCommand::Known(SlashCommandMetadata {
                kind: SlashCommandKind::InteractiveSelector { harness, preset },
                ..
            })) =
                slash_command_line(&self.composer.prompt).and_then(|line| self.draft_command(line))
        {
            let preview = self.permission_preview(harness, preset);
            let mut line = Line::from(format!(" {} / {}", harness.label(), preset.label()));
            let width = usize::from(area.width);
            if line.width() + 3 + display_width(&preview.label) <= width {
                let style = if preview.warning {
                    Style::default().fg(self.palette.warning)
                } else {
                    self.palette.muted_style()
                };
                line.push_span(Span::styled(format!(" / {}", preview.label), style));
                if let Some(detail) = preview.detail
                    && line.width() + 3 + display_width(&detail) <= width
                {
                    line.push_span(Span::styled(format!(" · {detail}"), style));
                }
                self.record_header_permissions(preview.displayed);
            }
            return line;
        }
        let mut spans = Vec::new();
        let mut x = area.x;
        push_raw(&mut spans, &mut x, " ");
        self.push_composer_control(
            &mut spans,
            &mut x,
            y,
            ComposerChip::Mode,
            self.composer.mode.label().to_owned(),
        );
        push_raw(&mut spans, &mut x, ": ");
        let mut shown = InteractivePreset::Default;
        match self.composer.mode {
            ComposerMode::Workflow => {
                let remaining = usize::from(area.x.saturating_add(area.width).saturating_sub(x));
                let label = truncate_display_width(&self.composer.workflow_id, remaining);
                if !label.is_empty() {
                    self.push_composer_control(&mut spans, &mut x, y, ComposerChip::Target, label);
                }
            }
            ComposerMode::Interactive => {
                let (destination, mode) = self.draft_permission_target();
                let provider = self.composer.interactive_harness;
                shown = mode;
                let target_config = self
                    .effective_composer_target_config(provider, self.composer.interactive_preset);
                let unspecified = match provider {
                    InteractiveHarness::Muse | InteractiveHarness::Claude => "Automatic",
                    InteractiveHarness::Antigravity => "Auto",
                    InteractiveHarness::OpenCode => "Default",
                    InteractiveHarness::Copilot => "Select model",
                    InteractiveHarness::Codex => "",
                };
                self.push_composer_control(
                    &mut spans,
                    &mut x,
                    y,
                    ComposerChip::Target,
                    provider.label().to_owned(),
                );
                self.push_composer_header_separator(&mut spans, &mut x);
                self.push_composer_control(
                    &mut spans,
                    &mut x,
                    y,
                    ComposerChip::Model,
                    model_label(target_config.model.as_deref().unwrap_or(unspecified)),
                );
                if self.chat_effort_available() {
                    self.push_composer_header_separator(&mut spans, &mut x);
                    self.push_composer_control(
                        &mut spans,
                        &mut x,
                        y,
                        ComposerChip::Effort,
                        target_config
                            .effort
                            .as_deref()
                            .filter(|effort| {
                                !is_default_acp_effort(provider.harness_kind(), effort)
                            })
                            .unwrap_or(if provider == InteractiveHarness::Copilot {
                                "Default"
                            } else {
                                unspecified
                            })
                            .to_owned(),
                    );
                }
                if provider == InteractiveHarness::Codex {
                    self.push_composer_header_separator(&mut spans, &mut x);
                    self.push_composer_control(
                        &mut spans,
                        &mut x,
                        y,
                        ComposerChip::Speed,
                        target_config
                            .codex_service_tier
                            .unwrap_or_else(|| self.composer_role_speed())
                            .display_label()
                            .to_owned(),
                    );
                }
                let preview = self.draft_approval_preview(destination, mode);
                let mode_width = if mode == InteractivePreset::Default {
                    0
                } else {
                    mode.label().len() + 1
                };
                let required = usize::from(spans_width(&spans))
                    + 3
                    + display_width(&preview.label)
                    + mode_width;
                if required <= usize::from(area.width) {
                    self.push_composer_header_separator(&mut spans, &mut x);
                    if let Some(detail) = preview.detail
                        && required + display_width(&detail) + 3 <= usize::from(area.width)
                    {
                        spans.push(Span::styled(
                            format!("{detail} · "),
                            self.palette.muted_style(),
                        ));
                    }
                    let style = if preview.warning {
                        Style::default().fg(self.palette.warning)
                    } else {
                        self.palette.muted_style()
                    };
                    spans.push(Span::styled(preview.label, style));
                    self.record_header_permissions(preview.displayed);
                }
            }
        }
        let mode = (shown != InteractivePreset::Default)
            .then(|| shown.label())
            .filter(|label| label.len() <= usize::from(area.width));
        let right_width = mode.map_or(0, |label| label.len() as u16);
        let left_max_width = area
            .width
            .saturating_sub(right_width.saturating_add(u16::from(right_width > 0)));
        let mut spans = truncate_spans_to_width(spans, left_max_width);
        let left_width = spans_width(&spans);
        self.layout
            .composer_control_hits
            .retain(|hit| hit.y != y || hit.x_end < area.x.saturating_add(left_width));
        let gap = area.width.saturating_sub(left_width + right_width);
        if right_width > 0 && gap > 0 {
            spans.push(Span::raw(" ".repeat(gap.into())));
        }
        if let Some(label) = mode {
            spans.push(Span::styled(
                label,
                Style::default().fg(self.palette.renamed),
            ));
        }
        Line::from(spans)
    }

    fn record_header_permissions(&mut self, displayed: Option<permissions::Displayed>) {
        if displayed.is_some()
            && !self.tree.open
            && !self.obstructed_except_slash()
            && !self.notifications.details_open()
        {
            if self.composer.slash_completion.is_some() {
                self.layout.pending_header_permissions = displayed;
            } else {
                self.composer.displayed_permissions = displayed;
            }
        }
    }

    fn composer_interactive_chat_header_line(&mut self, area: Rect, y: u16) -> Line<'static> {
        if let Some((inner, control)) = self.tree_header(area, y) {
            let mut line = self.chat_header_contents(inner, y);
            let pad = usize::from(area.width).saturating_sub(line.width() + control.width());
            line.spans.push(Span::raw(" ".repeat(pad)));
            line.spans.push(control);
            return line;
        }
        self.chat_header_contents(area, y)
    }

    fn chat_header_contents(&mut self, area: Rect, y: u16) -> Line<'static> {
        if area.is_empty() {
            return Line::default();
        }
        let notice_spans = self
            .chat_composer
            .is_some()
            .then(|| self.composer_dialog_notice_spans())
            .flatten()
            .map(|spans| truncate_spans_to_width(spans, area.width))
            .filter(|spans| !spans.is_empty());
        let notice_width = notice_spans
            .as_ref()
            .map_or(0, |spans| usize::from(spans_width(spans)));
        let idle = self
            .focused_chat()
            .is_some_and(|chat| chat.ask.is_none() && !chat.status.is_running());
        let (provider, mode) = self.draft_permission_target();
        let preview = idle.then(|| self.draft_approval_preview(provider, mode));
        let (mut fields, right_fields, plan_ready, plan_hit, context) = {
            let chat = self
                .focused_chat()
                .expect("interactive chat header requires a chat");
            let harness = chat.harness;
            let target_config =
                self.effective_composer_target_config(harness, self.composer.interactive_preset);
            let unspecified = match harness {
                InteractiveHarness::Muse | InteractiveHarness::Claude => "Automatic",
                InteractiveHarness::Antigravity => "Auto",
                InteractiveHarness::OpenCode => "Default",
                InteractiveHarness::Copilot => "Select model",
                InteractiveHarness::Codex => "",
            };
            let model = model_label(target_config.model.as_deref().unwrap_or(unspecified));
            let effort = if !self.chat_effort_available() {
                String::new()
            } else {
                target_config
                    .effort
                    .as_deref()
                    .filter(|effort| !is_default_acp_effort(harness.harness_kind(), effort))
                    .unwrap_or(if harness == InteractiveHarness::Copilot {
                        "Default"
                    } else {
                        unspecified
                    })
                    .to_owned()
            };
            let speed = if harness == InteractiveHarness::Codex {
                target_config
                    .codex_service_tier
                    .unwrap_or_else(|| self.composer_role_speed())
                    .display_label()
                    .to_owned()
            } else {
                String::new()
            };
            let shown = if chat.status.is_running()
                && chat
                    .active_options
                    .as_ref()
                    .is_some_and(|options| options.preset == InteractivePreset::Review)
            {
                InteractivePreset::Review
            } else {
                self.composer.interactive_preset.persistent()
            };
            let shown = if idle { mode } else { shown };
            let mode = (shown != InteractivePreset::Default).then(|| shown.label().to_owned());
            let access = if let Some(preview) = &preview {
                let style = if preview.warning {
                    Style::default().fg(self.palette.warning)
                } else {
                    self.palette.muted_style()
                };
                Some((preview.label.as_str(), style))
            } else {
                self.interactive_chat_header_access(chat)
            };
            let palette = self.palette;
            let mut fields = Vec::new();
            let mut right_fields = Vec::new();
            let push_field = |target: &mut Vec<InteractiveHeaderField>,
                              kind: InteractiveHeaderFieldKind,
                              chip: Option<ComposerChip>,
                              label: String,
                              style: Style| {
                if !label.is_empty() {
                    target.push(InteractiveHeaderField {
                        kind,
                        chip,
                        label,
                        style,
                    });
                }
            };
            push_field(
                &mut fields,
                InteractiveHeaderFieldKind::Provider,
                Some(ComposerChip::Target),
                harness.label().to_owned(),
                Style::default(),
            );
            push_field(
                &mut fields,
                InteractiveHeaderFieldKind::Model,
                Some(ComposerChip::Model),
                model,
                Style::default(),
            );
            push_field(
                &mut fields,
                InteractiveHeaderFieldKind::Effort,
                Some(ComposerChip::Effort),
                effort,
                Style::default(),
            );
            if harness == InteractiveHarness::Codex {
                push_field(
                    &mut fields,
                    InteractiveHeaderFieldKind::Speed,
                    Some(ComposerChip::Speed),
                    speed,
                    Style::default(),
                );
            }
            if let Some(mode) = mode {
                push_field(
                    &mut right_fields,
                    InteractiveHeaderFieldKind::Mode,
                    None,
                    mode,
                    Style::default().fg(palette.renamed),
                );
            }
            if let Some((label, style)) = access {
                push_field(
                    &mut right_fields,
                    InteractiveHeaderFieldKind::Access,
                    None,
                    label.to_owned(),
                    style,
                );
            }
            let plan_ready = self.plan_ready();
            let plan_hit = plan_ready
                .then(|| {
                    self.active_pane_tab_id()
                        .zip(self.focused_chat())
                        .map(|(id, tab)| (id, tab.turn_generation))
                })
                .flatten();
            let context = chat.progress.context.map(|ctx| {
                let base = Style::default().fg(palette.accent);
                let span = Span::styled(ctx.label(), ctx.style(base, palette));
                let width = span.width().min(usize::from(u16::MAX)) as u16;
                (span, width)
            });
            (fields, right_fields, plan_ready, plan_hit, context)
        };

        let width = usize::from(area.width);
        let context_width = context.as_ref().map_or(0, |(_, width)| usize::from(*width));
        let right_width_for =
            |right_selected: &[bool], context_present: bool, gap: usize| -> usize {
                let right_fields_width =
                    interactive_header_selected_width(&right_fields, right_selected, false);
                let notice_group = notice_width;
                let context_group = if context_present { context_width } else { 0 };
                let groups = usize::from(notice_group > 0)
                    + usize::from(right_fields_width > 0)
                    + usize::from(context_group > 0);
                notice_group
                    .saturating_add(right_fields_width)
                    .saturating_add(context_group)
                    .saturating_add(gap.saturating_mul(groups.saturating_sub(1)))
            };
        let content_budget_for = |right_width: usize| -> usize {
            width
                .saturating_sub(right_width)
                .saturating_sub(usize::from(right_width > 0))
                .saturating_sub(1)
        };
        let fits = |left_fields: &[InteractiveHeaderField],
                    left_selected: &[bool],
                    action_selected: bool,
                    right_selected: &[bool],
                    context_present: bool,
                    gap: usize|
         -> bool {
            let right_width = right_width_for(right_selected, context_present, gap);
            if right_width > width {
                return false;
            }
            let left_content =
                interactive_header_selected_width(left_fields, left_selected, action_selected);
            left_content <= content_budget_for(right_width)
        };

        let all_left_selected = vec![true; fields.len()];
        let all_right_selected = vec![true; right_fields.len()];
        let preferred_left_width = 1usize.saturating_add(interactive_header_selected_width(
            &fields,
            &all_left_selected,
            plan_ready,
        ));
        let right_with_context =
            right_width_for(&all_right_selected, true, INTERACTIVE_HEADER_RIGHT_GAP_MIN);
        let context = context.filter(|_| {
            if right_with_context > width {
                return false;
            }
            preferred_left_width
                .saturating_add(right_with_context)
                .saturating_add(usize::from(right_with_context > 0))
                <= width
        });

        let mut selected = vec![false; fields.len()];
        let mut right_selected = vec![false; right_fields.len()];
        let mut action_selected = false;
        for kind in [
            InteractiveHeaderFieldKind::Access,
            InteractiveHeaderFieldKind::Mode,
        ] {
            if let Some(index) = right_fields.iter().position(|field| field.kind == kind) {
                right_selected[index] = true;
                if !fits(
                    &fields,
                    &selected,
                    action_selected,
                    &right_selected,
                    context.is_some(),
                    INTERACTIVE_HEADER_RIGHT_GAP_MIN,
                ) {
                    right_selected[index] = false;
                }
            }
        }
        if plan_ready {
            action_selected = true;
            if !fits(
                &fields,
                &selected,
                action_selected,
                &right_selected,
                context.is_some(),
                INTERACTIVE_HEADER_RIGHT_GAP_MIN,
            ) {
                action_selected = false;
            }
        }
        for kind in [
            InteractiveHeaderFieldKind::Provider,
            InteractiveHeaderFieldKind::Effort,
            InteractiveHeaderFieldKind::Speed,
        ] {
            if let Some(index) = fields.iter().position(|field| field.kind == kind) {
                selected[index] = true;
                if !fits(
                    &fields,
                    &selected,
                    action_selected,
                    &right_selected,
                    context.is_some(),
                    INTERACTIVE_HEADER_RIGHT_GAP_MIN,
                ) {
                    selected[index] = false;
                }
            }
        }
        if let Some(index) = fields
            .iter()
            .position(|field| field.kind == InteractiveHeaderFieldKind::Model)
        {
            selected[index] = true;
            if !fits(
                &fields,
                &selected,
                action_selected,
                &right_selected,
                context.is_some(),
                INTERACTIVE_HEADER_RIGHT_GAP_MIN,
            ) {
                selected[index] = false;
                let base = interactive_header_selected_width(&fields, &selected, action_selected);
                let delimiter_width = if selected.iter().any(|selected| *selected) {
                    display_width(INTERACTIVE_HEADER_FIELD_SEPARATOR)
                } else if action_selected {
                    display_width(INTERACTIVE_HEADER_ACTION_SEPARATOR)
                } else {
                    0
                };
                let right_width = right_width_for(
                    &right_selected,
                    context.is_some(),
                    INTERACTIVE_HEADER_RIGHT_GAP_MIN,
                );
                let available = content_budget_for(right_width)
                    .saturating_sub(base)
                    .saturating_sub(delimiter_width);
                if available > 0 {
                    let full = fields[index].label.clone();
                    let truncated = truncate_display_width(&full, available);
                    if !truncated.is_empty() {
                        fields[index].label = truncated;
                        selected[index] = true;
                        if !fits(
                            &fields,
                            &selected,
                            action_selected,
                            &right_selected,
                            context.is_some(),
                            INTERACTIVE_HEADER_RIGHT_GAP_MIN,
                        ) {
                            selected[index] = false;
                        }
                    }
                }
            }
        }

        let right_gap = if fits(
            &fields,
            &selected,
            action_selected,
            &right_selected,
            context.is_some(),
            INTERACTIVE_HEADER_RIGHT_GAP_PREFERRED,
        ) {
            INTERACTIVE_HEADER_RIGHT_GAP_PREFERRED
        } else {
            INTERACTIVE_HEADER_RIGHT_GAP_MIN
        };
        // Use spare room for the fallback explanation only after
        // protecting the ordinary header controls, context and notices.
        let mut detail = None;
        let mut right_width = right_width_for(&right_selected, context.is_some(), right_gap);
        if let Some(preview) = preview
            && right_fields
                .iter()
                .zip(&right_selected)
                .any(|(field, selected)| {
                    *selected && field.kind == InteractiveHeaderFieldKind::Access
                })
        {
            self.record_header_permissions(preview.displayed);
            if let Some(text) = preview.detail {
                let left = interactive_header_selected_width(&fields, &selected, action_selected);
                let extra = display_width(&text) + 3;
                let reply_width = if self.current_reply().is_some() {
                    display_width(tasks::copy_icon(self.icon_mode)) + " Copy".len() + 2
                } else {
                    0
                };
                if left + extra + right_width + 2 + reply_width <= width {
                    detail = Some(text);
                    right_width += extra;
                }
            }
        }
        let right_width = right_width.min(width).min(usize::from(u16::MAX)) as u16;

        let palette = self.palette;
        let mut right_spans = Vec::new();
        let mut right_x = area
            .x
            .saturating_add(area.width.saturating_sub(right_width));
        let mut first_right_group = true;
        let mut push_right_group_gap = |spans: &mut Vec<Span<'static>>, x: &mut u16| {
            if !first_right_group {
                spans.push(Span::raw(" ".repeat(right_gap)));
                *x = x.saturating_add(right_gap.min(usize::from(u16::MAX)) as u16);
            }
            first_right_group = false;
        };
        if let Some(notice) = notice_spans {
            push_right_group_gap(&mut right_spans, &mut right_x);
            let notice_x = right_x;
            let notice_width = notice_width.min(usize::from(u16::MAX)) as u16;
            right_spans.extend(notice);
            right_x = right_x.saturating_add(notice_width);
            self.layout.composer_dialog_notice_hit = Some(Rect {
                x: notice_x,
                y,
                width: notice_width,
                height: 1,
            });
        }
        if right_selected.iter().any(|selected| *selected) {
            push_right_group_gap(&mut right_spans, &mut right_x);
            if let Some(detail) = detail {
                right_x = right_x.saturating_add((display_width(&detail) + 3) as u16);
                right_spans.push(Span::styled(format!("{detail} · "), palette.muted_style()));
            }
            let mut first_field = true;
            for (field, is_selected) in right_fields.iter().zip(&right_selected) {
                if !is_selected {
                    continue;
                }
                if !first_field {
                    push_styled(
                        &mut right_spans,
                        &mut right_x,
                        INTERACTIVE_HEADER_FIELD_SEPARATOR,
                        palette.muted_style(),
                    );
                }
                first_field = false;
                let field_width = display_width(&field.label).min(usize::from(u16::MAX)) as u16;
                if idle && field.kind == InteractiveHeaderFieldKind::Access {
                    self.layout.composer_access = Some(Rect::new(right_x, y, field_width, 1));
                }
                right_spans.push(Span::styled(field.label.clone(), field.style));
                right_x = right_x.saturating_add(field_width);
            }
        }
        if let Some((span, _)) = context {
            push_right_group_gap(&mut right_spans, &mut right_x);
            right_spans.push(span);
        }

        let mut spans = Vec::new();
        let mut x = area.x;
        let left_available = usize::from(area.width)
            .saturating_sub(usize::from(right_width))
            .saturating_sub(usize::from(right_width > 0));
        if left_available > 0 {
            push_raw(&mut spans, &mut x, " ");
        }
        let any_field = selected.iter().any(|selected| *selected);
        if action_selected {
            let action_x = x;
            push_styled(
                &mut spans,
                &mut x,
                if any_field {
                    "Plan ready | "
                } else {
                    "Plan ready"
                },
                palette.composer_accent_style(),
            );
            let action_width = display_width(INTERACTIVE_HEADER_ACTION_LABEL) as u16;
            if let Some((id, generation)) = plan_hit
                && action_x.saturating_add(action_width) <= area.right()
            {
                self.layout.plan_ready_hit =
                    Some((id, generation, Rect::new(action_x, y, action_width, 1)));
            }
        }
        let mut first_field = true;
        for (field, is_selected) in fields.iter().zip(&selected) {
            if !is_selected {
                continue;
            }
            if !first_field {
                self.push_composer_header_separator(&mut spans, &mut x);
            }
            first_field = false;
            if let Some(chip) = field.chip {
                self.push_composer_control(&mut spans, &mut x, y, chip, field.label.clone());
            } else {
                spans.push(Span::styled(field.label.clone(), field.style));
                x = x.saturating_add(display_width(&field.label).min(usize::from(u16::MAX)) as u16);
            }
        }
        let left_width = spans_width(&spans);
        let mut gap = area
            .width
            .saturating_sub(left_width.saturating_add(right_width));
        if let Some(status) = self.focused_chat().and_then(|tab| {
            tab.live_status(
                self.icon_mode,
                tui_running_status_frame(),
                self.palette,
                gap.saturating_sub(2).into(),
            )
        }) {
            let width = status.width() as u16;
            let pad = (gap - width) / 2;
            spans.push(Span::raw(" ".repeat(pad.into())));
            spans.extend(status.spans);
            gap -= pad + width;
        } else if let Some((id, reply)) = self.current_reply() {
            let button = Span::styled(
                format!("{} Copy", tasks::copy_icon(self.icon_mode)),
                palette.composer_accent_style(),
            );
            let width = button.width() as u16;
            if gap >= width + 2 {
                let pad = (gap - width) / 2;
                self.layout.reply_hit = Some((
                    id,
                    reply.request,
                    Rect::new(area.x + left_width + pad, y, width, 1),
                ));
                spans.push(Span::raw(" ".repeat(pad.into())));
                spans.push(button);
                gap -= pad + width;
            }
        }
        if right_width > 0 && gap > 0 {
            spans.push(Span::raw(" ".repeat(gap.into())));
        }
        spans.extend(right_spans);
        Line::from(spans)
    }

    fn interactive_chat_active_turn(
        &self,
        chat: &CodexSessionTab,
    ) -> Option<&InteractiveSessionTurnRecord> {
        let generation = chat.active_turn_generation?;
        let index = chat.active_turn_index?;
        if !chat.status.is_running() || generation != chat.turn_generation {
            return None;
        }
        self.interactive_sessions
            .iter()
            .find(|record| record.id == chat.session_id)?
            .turns
            .iter()
            .find(|turn| {
                turn.index == index
                    && turn.turn_generation == Some(generation)
                    && !turn.status.is_terminal()
            })
    }

    fn interactive_chat_header_access(
        &self,
        chat: &CodexSessionTab,
    ) -> Option<(&'static str, Style)> {
        let palette = self.palette;
        let turn = self.interactive_chat_active_turn(chat);
        let policy = turn.and_then(|t| t.approval.as_ref()).map(|a| a.effective);
        if chat.ask.is_some()
            && !(chat.harness == InteractiveHarness::OpenCode
                && turn.is_some_and(|t| t.status.is_running())
                && policy.is_some_and(|p| p.is_full_access()))
        {
            return Some(("Read-Only", Style::default().fg(palette.skipped)));
        }
        Some((policy?.display_label(), palette.muted_style()))
    }

    fn composer_dialog_notice_spans(&self) -> Option<Vec<Span<'static>>> {
        let notice = self.modal_dialog_notice()?;
        let icon = format!("[{}]", warning_icon(self.icon_mode));
        let notice_visible = composer_caret_visible(self.composer.caret_epoch, Instant::now());
        let icon_text = if notice_visible {
            icon
        } else {
            " ".repeat(display_width(&icon))
        };
        let label_color = if notice_visible {
            self.palette.warning
        } else {
            self.palette.muted
        };
        Some(vec![
            Span::styled(
                icon_text,
                Style::default()
                    .fg(self.palette.warning)
                    .bg(self.palette.composer_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ", self.palette.composer_style()),
            Span::styled(
                notice.label(),
                Style::default()
                    .fg(label_color)
                    .bg(self.palette.composer_bg),
            ),
        ])
    }

    fn push_composer_header_separator(&self, spans: &mut Vec<Span<'static>>, x: &mut u16) {
        push_styled(spans, x, " / ", self.palette.muted_style());
    }

    fn composer_image_chips(&self, width: u16) -> String {
        let images = &self.composer.image_attachments;
        let text_files = &self.composer.text_files;
        let mut chips = images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                format!(
                    " [{} {}/{} {} {}x{} {}]",
                    image_icon(self.icon_mode),
                    index + 1,
                    images.len(),
                    image.name,
                    image.width,
                    image.height,
                    format_attachment_bytes(image.size_bytes),
                )
            })
            .collect::<String>();
        for file in text_files {
            chips.push_str(&format!(" [{}]", file.label()));
        }
        if display_width(&chips) <= usize::from(width) {
            return chips;
        }
        if let Some(newest) = images.last() {
            if !text_files.is_empty() {
                let compact = format!(
                    "{} · {} {}",
                    newest.name,
                    text_files.len(),
                    if text_files.len() == 1 {
                        "text file"
                    } else {
                        "text files"
                    }
                );
                if display_width(&compact) <= usize::from(width) {
                    return compact;
                }
            }
            return format!("{} {}", images.len(), newest.name);
        }
        if !text_files.is_empty() {
            return format!("{} text files · /attach", text_files.len());
        }
        String::new()
    }

    fn push_composer_control(
        &mut self,
        spans: &mut Vec<Span<'static>>,
        x: &mut u16,
        y: u16,
        chip: ComposerChip,
        label: String,
    ) {
        let width = display_width(&label).min(usize::from(u16::MAX)) as u16;
        let focus = self.focus_pane == FocusPane::Composer
            && self.composer.focus == composer_focus_for_chip(chip);
        let style = composer_chip_style(chip, focus, self.palette);
        spans.push(Span::styled(label, style));
        self.layout.composer_control_hits.push(ComposerControlHit {
            control: chip,
            x_start: *x,
            x_end: x.saturating_add(width).saturating_sub(1),
            y,
        });
        *x = x.saturating_add(width);
    }

    fn prepare_composer_workflow_preview(
        &mut self,
        workflow_id: &str,
        area_width: u16,
    ) -> std::result::Result<ComposerWorkflowPreviewData, String> {
        let graph = self
            .workflow_graph_for_id(workflow_id)
            .map_err(|error| format!("{error:#}"))?;
        let composer_layout =
            self.composer_workflow_graph_layout_for_preview(workflow_id, &graph, area_width);
        let content_width = composer_workflow_preview_content_width(&graph, &composer_layout);
        let width = usize::from(area_width);
        let max_scroll = content_width.saturating_sub(width);
        let mut scroll_x = self.composer.workflow_preview_scroll_x.min(max_scroll);
        // Follow keyboard focus across resizes and threshold changes, but let
        // the user scroll away until the next Tab or Shift+Tab.
        if !self.composer.workflow_preview_manual_scroll
            && self.composer.popover.is_none()
            && let Some((columns, _)) = self.focused_workflow_title(&composer_layout)
        {
            let first = columns.end.saturating_sub(width).min(columns.start);
            scroll_x = scroll_x.clamp(first, columns.start).min(max_scroll);
        }
        let mut reveal = self.composer.workflow_preview_reveal_step.clone();
        if reveal.as_ref().is_some_and(|(reveal_workflow, _)| {
            reveal_workflow != workflow_id
                || self
                    .composer
                    .workflow_preview_reveal_scroll
                    .is_some_and(|scroll| scroll != self.composer.workflow_preview_scroll_x)
        }) {
            self.composer.workflow_preview_reveal_step = None;
            self.composer.workflow_preview_reveal_scroll = None;
            reveal = None;
        }
        if let Some((_, step_id)) = reveal {
            let node = graph
                .steps()
                .iter()
                .position(|step| step.id == step_id)
                .and_then(|step_index| {
                    composer_layout
                        .layout
                        .nodes
                        .iter()
                        .find(|node| node.step_index == step_index)
                });
            if let Some(node) = node {
                scroll_x = reveal_composer_workflow_columns(
                    scroll_x,
                    node.x,
                    node.x.saturating_add(node.width),
                    width,
                    max_scroll,
                );
                self.composer.workflow_preview_reveal_scroll = Some(scroll_x);
            } else {
                self.composer.workflow_preview_reveal_step = None;
                self.composer.workflow_preview_reveal_scroll = None;
            }
        }
        self.composer.workflow_preview_scroll_x = scroll_x;
        let scroll_y = composer_workflow_preview_scroll_y(&composer_layout.layout);
        Ok(ComposerWorkflowPreviewData {
            workflow_id: workflow_id.to_owned(),
            graph,
            composer_layout,
            scroll_x,
            scroll_y,
        })
    }

    fn render_prepared_composer_workflow_preview(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        prepared: &ComposerWorkflowPreviewData,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let preview = ComposerWorkflowPreviewRender {
            workflow_id: &prepared.workflow_id,
            area,
            scroll_x: prepared.scroll_x,
            scroll_y: prepared.scroll_y,
        };
        self.push_composer_workflow_mermaid_hits(
            &preview,
            &prepared.graph,
            &prepared.composer_layout,
        );
        frame.render_widget(
            Paragraph::new(prepared.composer_layout.layout.lines.clone())
                .scroll((0, prepared.scroll_x.min(u16::MAX as usize) as u16)),
            area,
        );
        self.render_composer_workflow_collapse_icons(frame, &preview, &prepared.composer_layout);
        self.render_composer_workflow_profile_icons(frame, &preview, &prepared.composer_layout);
        self.render_composer_workflow_final_automation_icon(
            frame,
            &preview,
            &prepared.graph,
            &prepared.composer_layout,
        );
        if let Some((columns, y)) = self.focused_workflow_title(&prepared.composer_layout)
            && let Some(row) = y.checked_sub(preview.scroll_y)
            && let Some(area) = preview.visible_row(columns, row)
        {
            frame.buffer_mut().set_style(
                area,
                Style::default()
                    .fg(self.palette.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            );
        }
    }

    fn focused_workflow_title(
        &self,
        layout: &ComposerWorkflowGraphLayout,
    ) -> Option<(Range<usize>, usize)> {
        if self.focus_pane != FocusPane::Composer {
            return None;
        }
        let step = self.composer.focus.workflow_step()?;
        let index = layout.nodes.iter().position(|node| node.step_id == step)?;
        let node = &layout.nodes[index];
        let position = layout.layout.nodes.iter().find(|n| n.step_index == index)?;
        let row_offset = if node.difficulty.is_some() {
            node.difficulty_row
        } else {
            1
        };
        let label = if row_offset == 2 {
            node.detail.as_str()
        } else {
            node.title.as_str()
        };
        let x = workflow_graph_node_label_x(position, display_width(label));
        let range = node.difficulty.as_ref().unwrap_or(&node.name);
        Some((x + range.start..x + range.end, position.y + row_offset))
    }

    pub(super) fn composer_workflow_graph_layout_for_preview(
        &self,
        workflow_id: &str,
        graph: &WorkflowGraph,
        area_width: u16,
    ) -> ComposerWorkflowGraphLayout {
        let resolver = self.composer_workflow_layout_resolver(workflow_id, graph);
        let available_width = usize::from(area_width);
        let step_count = graph.steps().len();
        let mut fallback = None;
        let mut uniform = None;
        for density in ComposerWorkflowLabelDensity::FIT_ORDER {
            let densities = vec![density; step_count];
            let layout = resolver.layout(graph, &densities);
            if composer_workflow_preview_content_width(graph, &layout) <= available_width {
                uniform = Some((density, densities, layout));
                break;
            }
            fallback = Some(layout);
        }
        let Some((density, densities, layout)) = uniform else {
            return fallback.unwrap_or_else(|| {
                let densities = vec![ComposerWorkflowLabelDensity::Minimal; step_count];
                resolver.layout(graph, &densities)
            });
        };
        let Some(next_density) = density.next_richer() else {
            return layout;
        };
        let (densities, layout, upgraded_all) = Self::upgrade_composer_workflow_steps(
            &resolver,
            graph,
            densities,
            layout,
            next_density,
            available_width,
        );
        if upgraded_all && next_density == ComposerWorkflowLabelDensity::Tight {
            return Self::upgrade_composer_workflow_steps(
                &resolver,
                graph,
                densities,
                layout,
                ComposerWorkflowLabelDensity::Full,
                available_width,
            )
            .1;
        }
        layout
    }

    fn upgrade_composer_workflow_steps(
        resolver: &ComposerWorkflowLayoutResolver,
        graph: &WorkflowGraph,
        mut densities: Vec<ComposerWorkflowLabelDensity>,
        mut layout: ComposerWorkflowGraphLayout,
        next_density: ComposerWorkflowLabelDensity,
        available_width: usize,
    ) -> (
        Vec<ComposerWorkflowLabelDensity>,
        ComposerWorkflowGraphLayout,
        bool,
    ) {
        for &step_index in resolver.eligible_step_indices() {
            if densities.get(step_index).copied() == Some(next_density) {
                continue;
            }
            let mut candidate_densities = densities.clone();
            let Some(density) = candidate_densities.get_mut(step_index) else {
                continue;
            };
            *density = next_density;
            let candidate = resolver.layout(graph, &candidate_densities);
            if composer_workflow_preview_content_width(graph, &candidate) <= available_width {
                densities = candidate_densities;
                layout = candidate;
            } else {
                return (densities, layout, false);
            }
        }
        (densities, layout, true)
    }

    fn push_composer_workflow_mermaid_hits(
        &mut self,
        preview: &ComposerWorkflowPreviewRender<'_>,
        graph: &WorkflowGraph,
        composer_layout: &ComposerWorkflowGraphLayout,
    ) {
        for node_layout in &composer_layout.layout.nodes {
            let Some(node) = composer_layout.nodes.get(node_layout.step_index) else {
                continue;
            };
            let Some(node_y) = node_layout.y.checked_sub(preview.scroll_y) else {
                continue;
            };
            let title_y = node_y.saturating_add(1);
            let title_x = workflow_graph_node_label_x(node_layout, display_width(&node.title));
            if node.collapsible {
                let columns = node_layout.x.saturating_add(1)
                    ..node_layout.x.saturating_add(1).saturating_add(3).min(
                        node_layout
                            .x
                            .saturating_add(node_layout.width)
                            .saturating_sub(1),
                    );
                if let Some(area) = preview.visible_row(columns, node_y) {
                    self.layout
                        .composer_workflow_collapse_hits
                        .push(ComposerWorkflowCollapseHit {
                            workflow_id: preview.workflow_id.to_owned(),
                            step_id: node.step_id.clone(),
                            area,
                        });
                }
            }
            if let Some(range) = &node.difficulty {
                let (difficulty_x, difficulty_y) = if node.difficulty_row == 2 {
                    (
                        workflow_graph_node_label_x(node_layout, display_width(&node.detail)),
                        node_y.saturating_add(2),
                    )
                } else {
                    (title_x, title_y)
                };
                self.push_visible_workflow_field_hit(
                    preview,
                    &node.step_id,
                    ComposerWorkflowField::Difficulty,
                    difficulty_x + range.start..difficulty_x + range.end,
                    difficulty_y,
                );
            }
            if node.disabled {
                continue;
            }
            if let Some(area) =
                preview.visible_row(title_x + node.name.start..title_x + node.name.end, title_y)
            {
                self.layout
                    .composer_workflow_title_hits
                    .push(ComposerWorkflowTitleHit {
                        workflow_id: preview.workflow_id.to_owned(),
                        step_id: node.step_id.clone(),
                        area,
                    });
            }
            if node.profile_control {
                let manual =
                    self.composer_workflow_step_is_manual(preview.workflow_id, &node.step_id);
                let action = if manual {
                    ComposerWorkflowProfileAction::RestoreProfiles
                } else {
                    ComposerWorkflowProfileAction::OpenProfiles
                };
                let icon_width =
                    display_width(composer_workflow_profile_glyph(manual, self.icon_mode));
                if icon_width > 0 {
                    let glyph_x = node_layout
                        .x
                        .saturating_add(node_layout.width)
                        .saturating_sub(icon_width)
                        .saturating_sub(2);
                    let columns = glyph_x.saturating_sub(1)
                        ..glyph_x.saturating_add(icon_width).saturating_add(1);
                    if let Some(area) = preview.visible_row(columns, title_y) {
                        self.layout.composer_workflow_profile_hits.push(
                            ComposerWorkflowProfileHit {
                                workflow_id: preview.workflow_id.to_owned(),
                                step_id: node.step_id.clone(),
                                action,
                                area,
                            },
                        );
                    }
                }
            }

            let detail_x = workflow_graph_node_label_x(node_layout, display_width(&node.detail));
            let detail_y = node_y.saturating_add(2);
            for segment in &node.detail_segments {
                let field = match segment.field {
                    ComposerWorkflowDetailField::Harness => ComposerWorkflowField::Harness,
                    ComposerWorkflowDetailField::Model => ComposerWorkflowField::Model,
                    ComposerWorkflowDetailField::Effort => ComposerWorkflowField::Effort,
                };
                self.push_visible_workflow_field_hit(
                    preview,
                    &node.step_id,
                    field,
                    detail_x + segment.start..detail_x + segment.end,
                    detail_y,
                );
            }
        }
        self.push_composer_workflow_connector_automation_hits(preview, composer_layout);
        self.push_composer_workflow_final_automation_hit(preview, graph, composer_layout);
    }

    fn push_composer_workflow_connector_automation_hits(
        &mut self,
        preview: &ComposerWorkflowPreviewRender<'_>,
        composer_layout: &ComposerWorkflowGraphLayout,
    ) {
        let mut used_candidates = BTreeSet::new();
        for edge in &composer_layout.layout.edges {
            let Some(source_node) = composer_layout.nodes.get(edge.from) else {
                continue;
            };
            if source_node.disabled || source_node.connector_label.is_empty() {
                continue;
            }
            let candidates = composer_workflow_connector_label_candidates(
                &composer_layout.layout.lines,
                &composer_layout.layout.nodes,
                &source_node.connector_label,
            );
            let Some(candidate) = candidates
                .iter()
                .filter(|candidate| {
                    !used_candidates.contains(&(
                        candidate.y,
                        candidate.x_start,
                        candidate.x_end_exclusive,
                    ))
                })
                .min_by_key(|candidate| {
                    composer_workflow_connector_label_distance(
                        candidate,
                        edge,
                        &composer_layout.layout.nodes,
                    )
                })
            else {
                continue;
            };
            used_candidates.insert((candidate.y, candidate.x_start, candidate.x_end_exclusive));
            let Some(row_index) = candidate.y.checked_sub(preview.scroll_y) else {
                continue;
            };
            self.push_visible_workflow_field_hit(
                preview,
                &source_node.step_id,
                ComposerWorkflowField::Automation,
                candidate.x_start..candidate.x_end_exclusive,
                row_index,
            );
        }
    }

    fn push_composer_workflow_final_automation_hit(
        &mut self,
        preview: &ComposerWorkflowPreviewRender<'_>,
        graph: &WorkflowGraph,
        composer_layout: &ComposerWorkflowGraphLayout,
    ) {
        let Some(icon) = composer_workflow_final_automation_icon(graph, composer_layout) else {
            return;
        };
        if composer_layout
            .nodes
            .iter()
            .any(|node| node.step_id == icon.step_id && node.disabled)
        {
            return;
        }
        let Some(row_index) = icon.y.checked_sub(preview.scroll_y) else {
            return;
        };
        self.push_visible_workflow_field_hit(
            preview,
            &icon.step_id,
            ComposerWorkflowField::Automation,
            icon.x..icon.x + icon.width,
            row_index,
        );
    }

    fn render_composer_workflow_collapse_icons(
        &self,
        frame: &mut Frame<'_>,
        preview: &ComposerWorkflowPreviewRender<'_>,
        composer_layout: &ComposerWorkflowGraphLayout,
    ) {
        for node_layout in &composer_layout.layout.nodes {
            let Some(node) = composer_layout.nodes.get(node_layout.step_index) else {
                continue;
            };
            if !node.collapsible {
                continue;
            }
            let Some(row) = node_layout.y.checked_sub(preview.scroll_y) else {
                continue;
            };
            let columns = node_layout.x.saturating_add(1)
                ..node_layout.x.saturating_add(1).saturating_add(3).min(
                    node_layout
                        .x
                        .saturating_add(node_layout.width)
                        .saturating_sub(1),
                );
            let Some(area) = preview.visible_row(columns.clone(), row) else {
                continue;
            };
            let label = composer_workflow_collapse_label(node.collapsed, self.icon_mode);
            let visible_start = columns.start.max(preview.scroll_x);
            let offset = visible_start.saturating_sub(columns.start);
            let text = display_width_range(
                label,
                offset,
                offset.saturating_add(usize::from(area.width)),
            );
            for (index, ch) in text.chars().enumerate() {
                let x = area.x.saturating_add(index as u16);
                if x < area.right() {
                    frame.buffer_mut()[(x, area.y)].set_symbol(&ch.to_string());
                }
            }
        }
    }

    fn render_composer_workflow_profile_icons(
        &self,
        frame: &mut Frame<'_>,
        preview: &ComposerWorkflowPreviewRender<'_>,
        composer_layout: &ComposerWorkflowGraphLayout,
    ) {
        for node_layout in &composer_layout.layout.nodes {
            let Some(node) = composer_layout.nodes.get(node_layout.step_index) else {
                continue;
            };
            if !node.profile_control || node.disabled {
                continue;
            }
            let Some(row) = node_layout
                .y
                .saturating_add(1)
                .checked_sub(preview.scroll_y)
            else {
                continue;
            };
            let manual = self.composer_workflow_step_is_manual(preview.workflow_id, &node.step_id);
            let glyph = composer_workflow_profile_glyph(manual, self.icon_mode);
            let icon_width = display_width(glyph);
            if icon_width == 0 {
                continue;
            }
            let glyph_x = node_layout
                .x
                .saturating_add(node_layout.width)
                .saturating_sub(icon_width)
                .saturating_sub(2);
            let columns = glyph_x..glyph_x.saturating_add(icon_width);
            let Some(area) = preview.visible_row(columns.clone(), row) else {
                continue;
            };
            let visible_start = columns.start.max(preview.scroll_x);
            let offset = visible_start.saturating_sub(columns.start);
            let text = display_width_range(
                glyph,
                offset,
                offset.saturating_add(usize::from(area.width)),
            );
            if text.is_empty() {
                continue;
            }
            let mut style = Style::default().fg(if manual {
                self.palette.renamed
            } else {
                self.palette.accent
            });
            if self.focus_pane == FocusPane::Composer
                && self.composer.focus.workflow_step() == Some(node.step_id.as_str())
            {
                style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            }
            frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
        }
    }

    fn render_composer_workflow_final_automation_icon(
        &self,
        frame: &mut Frame<'_>,
        preview: &ComposerWorkflowPreviewRender<'_>,
        graph: &WorkflowGraph,
        composer_layout: &ComposerWorkflowGraphLayout,
    ) {
        let Some(icon) = composer_workflow_final_automation_icon(graph, composer_layout) else {
            return;
        };
        let Some(row_index) = icon.y.checked_sub(preview.scroll_y) else {
            return;
        };
        if row_index >= usize::from(preview.area.height) {
            return;
        }

        let icon_end = icon.x.saturating_add(icon.width);
        let visible_start = icon.x.max(preview.scroll_x);
        let visible_end = icon_end.min(
            preview
                .scroll_x
                .saturating_add(usize::from(preview.area.width)),
        );
        if visible_start >= visible_end {
            return;
        }

        let icon_text = if visible_start == icon.x && visible_end == icon_end {
            icon.label.clone()
        } else {
            display_width_range(
                &icon.label,
                visible_start.saturating_sub(icon.x),
                visible_end.saturating_sub(icon.x),
            )
        };
        if icon_text.is_empty() {
            return;
        }
        let icon_area = Rect {
            x: preview
                .area
                .x
                .saturating_add(visible_start.saturating_sub(preview.scroll_x) as u16),
            y: preview.area.y.saturating_add(row_index as u16),
            width: visible_end.saturating_sub(visible_start) as u16,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(Span::styled(icon_text, self.palette.text_style())),
            icon_area,
        );
    }

    fn push_visible_workflow_field_hit(
        &mut self,
        preview: &ComposerWorkflowPreviewRender<'_>,
        step_id: &str,
        field: ComposerWorkflowField,
        columns: Range<usize>,
        row_index: usize,
    ) {
        if let Some(area) = preview.visible_row(columns, row_index) {
            self.layout
                .composer_workflow_field_hits
                .push(ComposerWorkflowFieldHit {
                    workflow_id: preview.workflow_id.to_owned(),
                    step_id: step_id.to_owned(),
                    field,
                    area,
                });
        }
    }

    pub(super) fn render_composer_popover(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(popover) = self.composer.popover.clone() else {
            return;
        };
        match &popover {
            ComposerPopover::Mode { selected } => {
                let entries = composer_mode_entries();
                self.render_composer_list_popover(
                    frame,
                    area,
                    ComposerChip::Mode,
                    ListPopoverRender {
                        title: "Mode",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerModeEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::Target { selected } => {
                let entries = self.composer_target_entries();
                self.render_composer_list_popover(
                    frame,
                    area,
                    ComposerChip::Target,
                    ListPopoverRender {
                        title: "Target",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerTargetEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::Effort {
                value,
                selected_entry,
            } => {
                let entries = self.composer_effort_entries_for_query(value);
                self.render_composer_editor_popover(
                    frame,
                    area,
                    ComposerChip::Effort,
                    EditorPopoverRender {
                        title: "Effort",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::ComposerEffortEntry,
                        model_picker: None,
                        hint: None,
                    },
                );
            }
            ComposerPopover::ChatApproval { selected } => {
                let labels = self
                    .chat_approval_entries()
                    .into_iter()
                    .map(|(label, _)| label.to_owned())
                    .collect::<Vec<_>>();
                self.render_composer_list_popover(
                    frame,
                    area,
                    ComposerChip::Model,
                    ListPopoverRender {
                        title: "Approval",
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerWorkflowApprovalEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::Speed { selected } => {
                let entries = self.composer_speed_entries();
                let labels = entries
                    .iter()
                    .map(|(label, _, _)| label.clone())
                    .collect::<Vec<_>>();
                self.render_composer_list_popover(
                    frame,
                    area,
                    ComposerChip::Speed,
                    ListPopoverRender {
                        title: "Speed",
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerSpeedEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::Model {
                value,
                selected_preset,
                ..
            } => {
                let entries = self.composer_model_entries_for_query(value);
                self.render_composer_editor_popover(
                    frame,
                    area,
                    ComposerChip::Model,
                    EditorPopoverRender {
                        title: "Model",
                        value,
                        selected_entry: *selected_preset,
                        entries: &entries,
                        hit_kind: PopoverHitKind::ComposerModelPreset,
                        model_picker: Some(ModelPickerKind::ComposerModel),
                        hint: None,
                    },
                );
            }
            ComposerPopover::WorkflowHarness { step_id, selected } => {
                let entries = settings_harness_entries()
                    .iter()
                    .map(|harness| harness.display_name().to_owned())
                    .collect::<Vec<_>>();
                let hint = self.workflow_picker_manual_hint(step_id, "provider");
                self.render_composer_workflow_list_popover(
                    frame,
                    area,
                    step_id,
                    ComposerWorkflowField::Harness,
                    ListPopoverRender {
                        title: "Harness",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerWorkflowHarnessEntry,
                        hint: hint.as_deref(),
                    },
                );
            }
            ComposerPopover::WorkflowModel {
                step_id,
                value,
                selected_entry,
            } => {
                let entries = self
                    .composer_workflow_step(step_id)
                    .map(|step| {
                        self.workflow_model_entries_for_query(
                            &self.composer.workflow_id,
                            &step,
                            value,
                        )
                    })
                    .unwrap_or_default();
                let hint = self.workflow_picker_manual_hint(step_id, "model");
                self.render_composer_workflow_editor_popover(
                    frame,
                    area,
                    step_id,
                    ComposerWorkflowField::Model,
                    EditorPopoverRender {
                        title: "Model",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::ComposerWorkflowModelEntry,
                        model_picker: Some(ModelPickerKind::ComposerWorkflowModel),
                        hint: hint.as_deref(),
                    },
                );
            }
            ComposerPopover::WorkflowEffort {
                step_id,
                value,
                selected_entry,
            } => {
                let entries = self
                    .composer_workflow_step(step_id)
                    .map(|step| {
                        self.workflow_effort_entries_for_step(&self.composer.workflow_id, &step)
                    })
                    .unwrap_or_default();
                let hint = self.workflow_picker_manual_hint(step_id, "effort");
                self.render_composer_workflow_editor_popover(
                    frame,
                    area,
                    step_id,
                    ComposerWorkflowField::Effort,
                    EditorPopoverRender {
                        title: "Effort",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::ComposerWorkflowEffortEntry,
                        model_picker: None,
                        hint: hint.as_deref(),
                    },
                );
            }
            ComposerPopover::WorkflowSpeed { step_id, selected } => {
                let entries = self
                    .composer_workflow_step(step_id)
                    .map(|step| self.workflow_speed_entries(&self.composer.workflow_id, &step))
                    .unwrap_or_default();
                let labels = entries
                    .iter()
                    .map(|(label, _, _)| label.clone())
                    .collect::<Vec<_>>();
                self.render_composer_workflow_title_list_popover(
                    frame,
                    area,
                    step_id,
                    ListPopoverRender {
                        title: "Speed",
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerWorkflowSpeedEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::WorkflowApproval { step_id, selected } => {
                let entries = self
                    .workflow_approval_entries(step_id)
                    .iter()
                    .map(|policy| policy.display_label().to_owned())
                    .collect::<Vec<_>>();
                self.render_composer_workflow_title_list_popover(
                    frame,
                    area,
                    step_id,
                    ListPopoverRender {
                        title: "Approval",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerWorkflowApprovalEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::WorkflowTitleMenu { step_id, selected } => {
                let entries = self.composer_workflow_title_menu_entries_for_step_id(step_id);
                if entries.is_empty() {
                    self.composer.popover = None;
                    return;
                }
                let selected = (*selected).min(entries.len() - 1);
                self.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
                    step_id: step_id.clone(),
                    selected,
                });
                self.render_composer_workflow_title_menu_popover(
                    frame, area, step_id, &entries, selected,
                );
            }
            ComposerPopover::WorkflowSkill { step_id, selected } => {
                let entries = self
                    .workflow_skill_entries(step_id)
                    .into_iter()
                    .map(|entry| entry.label)
                    .collect::<Vec<_>>();
                self.render_composer_workflow_title_list_popover(
                    frame,
                    area,
                    step_id,
                    ListPopoverRender {
                        title: "Skill",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ComposerWorkflowSkillEntry,
                        hint: None,
                    },
                );
            }
            ComposerPopover::Difficulty(picker) => self.render_difficulty(frame, area, picker),
            ComposerPopover::WorkflowProfiles {
                step_id, scroll, ..
            } => {
                self.render_composer_workflow_profiles_dialog(frame, area, step_id, *scroll);
            }
            ComposerPopover::WorkflowCommand { step_id, value, .. }
            | ComposerPopover::WorkflowAddCommand { step_id, value } => {
                self.render_composer_workflow_command_popover(frame, area, step_id, value);
            }
        }
    }

    pub(super) fn render_composer_slash_commands(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(completion) = self.composer.slash_completion else {
            return;
        };
        let matches = self.composer_slash_command_matches();
        let height = (matches.len() as u16).saturating_add(2).clamp(3, 8);
        let width = area.width.saturating_sub(4).clamp(36, 120);
        let popup = self.composer_slash_rect(width, height, area);
        // The menu usually sits above the chat header, but can overlap it
        // when clamped to a short terminal.
        if let Some(displayed) = self.layout.pending_header_permissions.take()
            && self
                .layout
                .composer_access
                .or(self.layout.composer)
                .is_some_and(|area| !popup.intersects(area))
        {
            self.composer.displayed_permissions = Some(displayed);
        }
        frame.render_widget(Clear, popup);
        let items = if matches.is_empty() {
            vec![ListItem::new("No slash commands")]
        } else {
            matches
                .iter()
                .map(|command| {
                    let mut spans = vec![
                        Span::raw(command.name.clone()),
                        Span::styled(
                            format!("  {}", command.description),
                            self.palette.muted_style(),
                        ),
                    ];
                    if let Some(hint) =
                        slash_command_row_hint(command, &self.composer.prompt_history)
                    {
                        spans.push(Span::styled(
                            format!("  {hint}"),
                            self.palette.muted_style().add_modifier(Modifier::ITALIC),
                        ));
                    }
                    ListItem::new(Line::from(truncate_spans_to_width(
                        spans,
                        popup.width.saturating_sub(4),
                    )))
                })
                .collect::<Vec<_>>()
        };
        let mut state = ListState::default();
        if !matches.is_empty() {
            state.select(Some(completion.selected.min(matches.len() - 1)));
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block("Commands", self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
        self.push_popover_row_hits_from(
            popup,
            state.offset()..matches.len(),
            0,
            PopoverHitKind::ComposerSlashCommand,
        );
    }

    pub(super) fn render_composer_file_mentions(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(completion) = self.composer.file_completion.clone() else {
            return;
        };
        let height = (completion.matches.len() as u16)
            .saturating_add(2)
            .clamp(3, 8);
        let width = area.width.saturating_sub(4).clamp(36, 72);
        let popup = self.composer_slash_rect(width, height, area);
        frame.render_widget(Clear, popup);
        let items = if completion.matches.is_empty() {
            vec![ListItem::new("No matching files")]
        } else {
            completion
                .matches
                .iter()
                .map(|candidate| {
                    let prefix = if candidate.changed { "* " } else { "  " };
                    ListItem::new(Line::from(vec![
                        Span::styled(prefix, self.palette.muted_style()),
                        Span::raw(candidate.path.clone()),
                    ]))
                })
                .collect::<Vec<_>>()
        };
        let mut state = ListState::default();
        if !completion.matches.is_empty() {
            state.select(Some(
                completion
                    .selected
                    .min(completion.matches.len().saturating_sub(1)),
            ));
            self.push_popover_row_hits(
                popup,
                completion.matches.len(),
                PopoverHitKind::ComposerFileMention,
            );
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block("Files", self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
    }

    fn composer_slash_rect(&self, width: u16, height: u16, area: Rect) -> Rect {
        let fallback = self.layout.composer.unwrap_or(area);
        let width = width.min(area.width.max(1));
        let height = height.min(area.height.max(1));
        let max_x = area.x.saturating_add(area.width.saturating_sub(width));
        let x = fallback.x.clamp(area.x, max_x);
        let y = fallback.y.saturating_sub(height).max(area.y);
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn render_composer_list_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        chip: ComposerChip,
        render: ListPopoverRender<'_>,
    ) {
        let height = (render.entries.len() as u16).saturating_add(2).clamp(4, 12);
        let width =
            self.composer_popover_width(chip, render.entries.iter().map(String::as_str), 18, 52);
        let popup = self.composer_dropdown_rect(chip, width, height, area);
        frame.render_widget(Clear, popup);
        let items = render
            .entries
            .iter()
            .map(|entry| ListItem::new(entry.clone()))
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !render.entries.is_empty() {
            state.select(Some(render.selected.min(render.entries.len() - 1)));
            self.push_popover_row_hits(popup, render.entries.len(), render.hit_kind);
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block(render.title, self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
    }

    fn render_composer_editor_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        chip: ComposerChip,
        render: EditorPopoverRender<'_>,
    ) {
        self.render_editor_popover(frame, render, |app, labels, height| {
            let width = app.composer_popover_width(chip, labels.iter().copied(), 32, 76);
            app.composer_dropdown_rect(chip, width, height, area)
        });
    }

    fn render_composer_workflow_list_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        step_id: &str,
        field: ComposerWorkflowField,
        render: ListPopoverRender<'_>,
    ) {
        let base_height = (render.entries.len() as u16).saturating_add(2).clamp(4, 10);
        let mut width_labels = render
            .entries
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        if let Some(hint) = render.hint {
            width_labels.push(hint);
        }
        let width = self.composer_workflow_popover_width(
            step_id,
            field,
            width_labels.into_iter(),
            24,
            if render.hint.is_some() { 64 } else { 52 },
        );
        let mut hint_lines = Vec::new();
        let popup = if let Some(hint) = render.hint {
            let provisional =
                self.composer_workflow_dropdown_rect(step_id, field, width, base_height, area);
            let inner_width = usize::from(inner_panel_rect(provisional).width).max(1);
            hint_lines = wrap_display_columns(hint, inner_width);
            if hint_lines.is_empty() {
                hint_lines.push(String::new());
            }
            let hint_rows = hint_lines.len().min(usize::from(u16::MAX)) as u16;
            let height = (render.entries.len() as u16)
                .saturating_add(hint_rows)
                .saturating_add(2)
                .clamp(4, 12);
            self.composer_workflow_dropdown_rect(step_id, field, width, height, area)
        } else {
            self.composer_workflow_dropdown_rect(step_id, field, width, base_height, area)
        };
        frame.render_widget(Clear, popup);
        let items = render
            .entries
            .iter()
            .map(|entry| ListItem::new(entry.clone()))
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !render.entries.is_empty() {
            state.select(Some(render.selected.min(render.entries.len() - 1)));
        }
        if hint_lines.is_empty() {
            if !render.entries.is_empty() {
                self.push_popover_row_hits(popup, render.entries.len(), render.hit_kind);
            }
            frame.render_stateful_widget(
                List::new(items)
                    .block(panel_block(render.title, self.palette))
                    .highlight_style(self.palette.selection_style())
                    .highlight_symbol("> "),
                popup,
                &mut state,
            );
        } else {
            frame.render_widget(panel_block(render.title, self.palette), popup);
            let inner = inner_panel_rect(popup);
            let hint_rows = hint_lines.len().min(usize::from(u16::MAX)) as u16;
            let entry_height = inner.height.saturating_sub(hint_rows);
            let entry_area = Rect {
                x: inner.x,
                y: inner.y,
                width: inner.width,
                height: entry_height,
            };
            if !render.entries.is_empty() {
                self.push_popover_row_hits_in(
                    entry_area,
                    0..render.entries.len(),
                    0,
                    render.hit_kind,
                );
            }
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_style(self.palette.selection_style())
                    .highlight_symbol("> "),
                entry_area,
                &mut state,
            );
            for (index, line) in hint_lines.into_iter().enumerate() {
                let y = inner
                    .y
                    .saturating_add(entry_height)
                    .saturating_add(index as u16);
                if y >= inner.y.saturating_add(inner.height) {
                    break;
                }
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        line,
                        self.palette.muted_style().add_modifier(Modifier::ITALIC),
                    )),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
            }
        }
    }

    fn render_composer_workflow_editor_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        step_id: &str,
        field: ComposerWorkflowField,
        render: EditorPopoverRender<'_>,
    ) {
        self.render_editor_popover(frame, render, |app, labels, height| {
            let width =
                app.composer_workflow_popover_width(step_id, field, labels.iter().copied(), 32, 76);
            app.composer_workflow_dropdown_rect(step_id, field, width, height, area)
        });
    }

    fn render_composer_workflow_title_menu_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        step_id: &str,
        entries: &[ComposerWorkflowTitleMenuEntry],
        selected: usize,
    ) {
        if entries.is_empty() {
            return;
        }
        let height = (entries.len() as u16).saturating_add(2).clamp(3, 14);
        let width = self.composer_workflow_title_popover_width(
            step_id,
            entries.iter().map(|entry| entry.label.as_str()),
            28,
            78,
        );
        let popup = self.composer_workflow_title_dropdown_rect(step_id, width, height, area);
        frame.render_widget(Clear, popup);
        let inner = inner_panel_rect(popup);
        let selected = selected.min(entries.len() - 1);
        let visible_start = composer_workflow_title_menu_visible_start(
            entries.len(),
            selected,
            usize::from(inner.height),
        );
        let visible_end = visible_start
            .saturating_add(usize::from(inner.height))
            .min(entries.len());
        let visible_entries = &entries[visible_start..visible_end];
        let lines = composer_workflow_title_menu_lines(
            visible_entries,
            visible_start,
            selected,
            usize::from(inner.width),
            self.icon_mode,
            self.palette,
        );
        self.push_composer_workflow_title_menu_row_hits(
            popup,
            visible_start,
            visible_entries.len(),
        );
        self.push_composer_workflow_title_menu_trailing_hits(popup, visible_start, visible_entries);
        frame.render_widget(
            Paragraph::new(lines)
                .block(panel_block("Step", self.palette))
                .wrap(Wrap { trim: false }),
            popup,
        );
    }

    fn push_composer_workflow_title_menu_row_hits(
        &mut self,
        popup: Rect,
        visible_start: usize,
        visible_len: usize,
    ) {
        let inner = inner_panel_rect(popup);
        for row in 0..visible_len {
            let y = inner.y.saturating_add(row as u16);
            if y >= inner.y.saturating_add(inner.height) {
                break;
            }
            self.layout.popover_hits.push(PopoverHit {
                area: Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
                kind: PopoverHitKind::ComposerWorkflowTitleMenuEntry(visible_start + row),
            });
        }
    }

    fn push_composer_workflow_title_menu_trailing_hits(
        &mut self,
        popup: Rect,
        visible_start: usize,
        visible_entries: &[ComposerWorkflowTitleMenuEntry],
    ) {
        let inner = inner_panel_rect(popup);
        for (row, entry) in visible_entries.iter().enumerate() {
            if entry.trailing_action.is_none() {
                continue;
            }
            let y = inner.y.saturating_add(row as u16);
            if y >= inner.y.saturating_add(inner.height) {
                break;
            }
            let icon_width = display_width(composer_workflow_title_menu_delete_icon(self.icon_mode))
                .max(1)
                .min(usize::from(inner.width)) as u16;
            let right_padding = composer_workflow_title_menu_trailing_action_right_padding(
                usize::from(inner.width),
                usize::from(icon_width),
            ) as u16;
            self.layout.popover_hits.push(PopoverHit {
                area: Rect {
                    x: inner.x.saturating_add(
                        inner
                            .width
                            .saturating_sub(icon_width)
                            .saturating_sub(right_padding),
                    ),
                    y,
                    width: icon_width,
                    height: 1,
                },
                kind: PopoverHitKind::ComposerWorkflowTitleMenuTrailingAction(visible_start + row),
            });
        }
    }

    fn render_composer_workflow_title_list_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        step_id: &str,
        render: ListPopoverRender<'_>,
    ) {
        let height = (render.entries.len() as u16).saturating_add(2).clamp(4, 10);
        let width = self.composer_workflow_title_popover_width(
            step_id,
            render.entries.iter().map(String::as_str),
            24,
            52,
        );
        let popup = self.composer_workflow_title_dropdown_rect(step_id, width, height, area);
        frame.render_widget(Clear, popup);
        let items = render
            .entries
            .iter()
            .map(|entry| ListItem::new(entry.clone()))
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !render.entries.is_empty() {
            state.select(Some(render.selected.min(render.entries.len() - 1)));
            self.push_popover_row_hits(popup, render.entries.len(), render.hit_kind);
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block(render.title, self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
    }

    fn render_composer_workflow_command_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        step_id: &str,
        value: &str,
    ) {
        let width =
            self.composer_workflow_title_popover_width(step_id, std::iter::once(value), 36, 90);
        let popup = self.composer_workflow_title_dropdown_rect(step_id, width, 4, area);
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                value.to_owned(),
                self.palette.text_style(),
            )))
            .block(panel_block("Command", self.palette))
            .wrap(Wrap { trim: false }),
            popup,
        );
    }

    pub(super) fn composer_dropdown_rect(
        &self,
        chip: ComposerChip,
        width: u16,
        height: u16,
        area: Rect,
    ) -> Rect {
        if area.width == 0 || area.height == 0 {
            return Rect {
                x: area.x,
                y: area.y,
                width: 0,
                height: 0,
            };
        }
        let fallback = self.layout.composer.unwrap_or(area);
        let hit = self
            .layout
            .composer_control_hits
            .iter()
            .find(|hit| hit.control == chip);
        let anchor_x = hit.map_or(fallback.x, |hit| hit.x_start);
        let anchor_y = hit.map_or(fallback.y, |hit| hit.y);
        let width = width.min(area.width.max(1));
        let height = height.min(area.height.max(1));
        let max_x = area.x.saturating_add(area.width.saturating_sub(width));
        let x = anchor_x.clamp(area.x, max_x);
        let y = anchor_y.saturating_sub(height).max(area.y);
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub(super) fn composer_workflow_dropdown_rect(
        &self,
        step_id: &str,
        field: ComposerWorkflowField,
        width: u16,
        height: u16,
        area: Rect,
    ) -> Rect {
        let Some(anchor) = self
            .layout
            .composer_workflow_field_hits
            .iter()
            .find(|hit| hit.step_id == step_id && hit.field == field)
            .map(|hit| hit.area.intersection(area))
            .filter(|anchor| !anchor.is_empty())
        else {
            return self.composer_workflow_title_dropdown_rect(step_id, width, height, area);
        };
        anchored_rect(anchor, width, height, area)
    }

    fn composer_workflow_title_dropdown_rect(
        &self,
        step_id: &str,
        width: u16,
        height: u16,
        area: Rect,
    ) -> Rect {
        let Some(anchor) = self
            .layout
            .composer_workflow_title_hits
            .iter()
            .find(|hit| hit.step_id == step_id)
            .map(|hit| hit.area.intersection(area))
            .filter(|anchor| !anchor.is_empty())
        else {
            return centered_rect(width.min(area.width), height.min(area.height), area);
        };
        anchored_rect(anchor, width, height, area)
    }

    fn composer_popover_width<'b>(
        &self,
        chip: ComposerChip,
        entries: impl Iterator<Item = &'b str>,
        min_width: u16,
        max_width: u16,
    ) -> u16 {
        let entry_width = entries
            .map(|entry| display_width(entry).min(usize::from(u16::MAX)) as u16)
            .max()
            .unwrap_or(0)
            .saturating_add(4);
        let chip_width = self
            .layout
            .composer_control_hits
            .iter()
            .find(|hit| hit.control == chip)
            .map_or(0, |hit| {
                hit.x_end.saturating_sub(hit.x_start).saturating_add(1)
            })
            .saturating_add(2);
        entry_width.max(chip_width).clamp(min_width, max_width)
    }

    fn composer_workflow_popover_width<'b>(
        &self,
        step_id: &str,
        field: ComposerWorkflowField,
        entries: impl Iterator<Item = &'b str>,
        min_width: u16,
        max_width: u16,
    ) -> u16 {
        let entry_width = entries
            .map(|entry| display_width(entry).min(usize::from(u16::MAX)) as u16)
            .max()
            .unwrap_or(0)
            .saturating_add(8);
        let anchor_width = self
            .layout
            .composer_workflow_field_hits
            .iter()
            .find(|hit| hit.step_id == step_id && hit.field == field)
            .map_or(0, |hit| hit.area.width)
            .saturating_add(2);
        entry_width.max(anchor_width).clamp(min_width, max_width)
    }

    fn composer_workflow_title_popover_width<'b>(
        &self,
        step_id: &str,
        entries: impl Iterator<Item = &'b str>,
        min_width: u16,
        max_width: u16,
    ) -> u16 {
        let entry_width = entries
            .map(|entry| display_width(entry).min(usize::from(u16::MAX)) as u16)
            .max()
            .unwrap_or(0)
            .saturating_add(8);
        let anchor_width = self
            .layout
            .composer_workflow_title_hits
            .iter()
            .find(|hit| hit.step_id == step_id)
            .map_or(0, |hit| hit.area.width)
            .saturating_add(2);
        entry_width.max(anchor_width).clamp(min_width, max_width)
    }

    pub(in crate::tui) fn composer_workflow_step(&self, step_id: &str) -> Option<Step> {
        self.workflow_graph_for_id(&self.composer.workflow_id)
            .ok()
            .and_then(|graph| graph.step(step_id).cloned())
    }

    pub(super) fn composer_workflow_title_menu_entries_for_step_id(
        &self,
        step_id: &str,
    ) -> Vec<ComposerWorkflowTitleMenuEntry> {
        let Some(step) = self.composer_workflow_step(step_id) else {
            return Vec::new();
        };
        self.composer_workflow_title_menu_entries(&self.composer.workflow_id, &step)
    }

    fn composer_workflow_field_is_visible(
        &self,
        workflow_id: &str,
        step_id: &str,
        field: ComposerWorkflowField,
    ) -> bool {
        self.layout.composer_workflow_field_hits.iter().any(|hit| {
            hit.workflow_id == workflow_id
                && hit.step_id == step_id
                && hit.field == field
                && hit.area.width > 0
                && hit.area.height > 0
        })
    }

    fn composer_workflow_title_menu_entries(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<ComposerWorkflowTitleMenuEntry> {
        if self
            .workflow_preview_profiles(workflow_id)
            .disabled(workflow_id, &step.id)
        {
            return Vec::new();
        }
        let override_config = self.workflow_node_override(workflow_id, &step.id);
        let mut entries = Vec::new();

        let profiles = self.workflow_preview_profiles(workflow_id);
        let candidates = if composer_workflow_step_has_profile(step) {
            profiles.candidates(step)
        } else {
            Vec::new()
        };
        if difficulty_step(workflow_id, &step.id) {
            let auto = !profiles.is_manual_step(step);
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: "View profiles".to_owned(),
                action: ComposerWorkflowTitleMenuAction::ViewProfiles,
                trailing_action: None,
            });
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: if auto {
                    "Use manual settings"
                } else {
                    "Use profiles"
                }
                .to_owned(),
                action: if auto {
                    ComposerWorkflowTitleMenuAction::UseManualSettings
                } else {
                    ComposerWorkflowTitleMenuAction::UseProfiles
                },
                trailing_action: None,
            });
        }
        let mut approvals = candidates
            .iter()
            .map(|p| p.approval_policy.unwrap_or(ApprovalPolicy::Auto));
        if let Some(first) = approvals.next() {
            let [provider, model, effort] = workflow_profile_labels(step, &candidates, false);
            if !self.composer_workflow_field_is_visible(
                workflow_id,
                &step.id,
                ComposerWorkflowField::Harness,
            ) {
                entries.push(ComposerWorkflowTitleMenuEntry {
                    label: format!("Harness: {provider}"),
                    action: ComposerWorkflowTitleMenuAction::EditHarness,
                    trailing_action: None,
                });
            }
            if !self.composer_workflow_field_is_visible(
                workflow_id,
                &step.id,
                ComposerWorkflowField::Model,
            ) {
                entries.push(ComposerWorkflowTitleMenuEntry {
                    label: format!("Model: {model}"),
                    action: ComposerWorkflowTitleMenuAction::EditModel,
                    trailing_action: None,
                });
            }
            if !self.composer_workflow_field_is_visible(
                workflow_id,
                &step.id,
                ComposerWorkflowField::Effort,
            ) {
                entries.push(ComposerWorkflowTitleMenuEntry {
                    label: format!("Effort: {effort}"),
                    action: ComposerWorkflowTitleMenuAction::EditEffort,
                    trailing_action: None,
                });
            }
            let approval = approvals.all(|policy| policy == first).then_some(first);
            let label = approval.map_or("Multiple", ApprovalPolicy::display_label);
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: format!("Approval: {label}"),
                action: ComposerWorkflowTitleMenuAction::EditApproval(
                    approval.unwrap_or(ApprovalPolicy::Auto),
                ),
                trailing_action: None,
            });
            if workflow_id == "ask" && step.id == "ask" {
                for (label, grant) in [
                    ("OpenCode · Trust Full Access", true),
                    ("OpenCode · Revoke Full Access", false),
                ] {
                    entries.push(ComposerWorkflowTitleMenuEntry {
                        label: label.into(),
                        action: ComposerWorkflowTitleMenuAction::AskTrust(grant),
                        trailing_action: None,
                    });
                }
            }
        }

        if matches!(step.kind, StepKind::Harness) && step.id != "replan" {
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: format!(
                    "Skill: {}",
                    self.workflow_step_skill_label(workflow_id, step)
                ),
                action: ComposerWorkflowTitleMenuAction::EditSkill,
                trailing_action: None,
            });
            if override_config.is_some_and(|override_config| override_config.skill.is_some()) {
                entries.push(ComposerWorkflowTitleMenuEntry {
                    label: "Reset skill".to_owned(),
                    action: ComposerWorkflowTitleMenuAction::ResetSkill,
                    trailing_action: None,
                });
            }
        }

        if matches!(
            &step.kind,
            StepKind::Tool {
                tool: ToolSpec::RunTests { .. }
            }
        ) {
            let commands = self.effective_run_test_commands(workflow_id, step);
            for (index, command) in commands.iter().enumerate() {
                entries.push(ComposerWorkflowTitleMenuEntry {
                    label: format!(
                        "Command {}: {}",
                        index + 1,
                        run_test_command_display(command)
                    ),
                    action: ComposerWorkflowTitleMenuAction::EditCommand(index),
                    trailing_action: Some(ComposerWorkflowTitleMenuAction::RemoveCommand(index)),
                });
            }
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: "Add command".to_owned(),
                action: ComposerWorkflowTitleMenuAction::AddCommand,
                trailing_action: None,
            });
        }

        if matches!(
            &step.kind,
            StepKind::Tool {
                tool: ToolSpec::Git { .. }
            }
        ) {
            let delivery = self.effective_workflow_git_delivery(workflow_id);
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: format!(
                    "Commit to: {}",
                    workflow_git_delivery_branch_label(delivery.branch_mode)
                ),
                action: ComposerWorkflowTitleMenuAction::ToggleDeliveryBranching,
                trailing_action: None,
            });
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: format!("Push: {}", on_off_label(delivery.push)),
                action: ComposerWorkflowTitleMenuAction::ToggleDeliveryPush,
                trailing_action: None,
            });
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: format!("PR: {}", on_off_label(delivery.pull_request)),
                action: ComposerWorkflowTitleMenuAction::ToggleDeliveryPullRequest,
                trailing_action: None,
            });
        }

        let mut speeds = candidates
            .iter()
            .filter(|p| p.harness.real_kind() == HarnessKind::Codex)
            .map(|p| p.codex_service_tier.unwrap_or_default());
        if let Some(first) = speeds.next() {
            let speed = speeds.all(|tier| tier == first).then_some(first);
            let label = speed.map_or("Multiple", CodexServiceTier::display_label);
            entries.push(ComposerWorkflowTitleMenuEntry {
                label: format!("Speed: {label}"),
                action: ComposerWorkflowTitleMenuAction::EditSpeed(speed.unwrap_or_default()),
                trailing_action: None,
            });
        }

        entries
    }

    fn extend_composer_selection_vertical(&mut self, direction: isize) {
        let (anchor, focus) = self.composer.selection_extension_endpoints();
        let prompt_width = self
            .layout
            .composer_prompt
            .map(|area| usize::from(area.width).saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH))
            .unwrap_or(usize::MAX);
        self.composer.observe_composer_prompt_width(prompt_width);
        let prompt_render = self.composer_prompt_render_data(prompt_width);
        let current_column = {
            let display_cursor = prompt_render
                .display_model
                .display_cursor_for_raw(&self.composer.prompt, focus);
            cursor_visual_position(&prompt_render.visual_rows, display_cursor).1
        };
        let preferred = self
            .composer
            .vertical_selection_preferred_column(prompt_width, current_column);
        let new_focus = {
            let prompt = self.composer.prompt.as_str();
            let display_model = &prompt_render.display_model;
            let rows = &prompt_render.visual_rows;
            let display_cursor = display_model.display_cursor_for_raw(prompt, focus);
            let (row, _) = cursor_visual_position(rows, display_cursor);
            if direction < 0 {
                if row == 0 {
                    0
                } else {
                    let target_row = row - 1;
                    let display_target = composer_cursor_for_visual_row_column(
                        &display_model.text,
                        rows,
                        target_row,
                        preferred,
                    );
                    display_model.raw_cursor_for_vertical_display(display_target, true)
                }
            } else if row.saturating_add(1) >= rows.len() {
                prompt.len()
            } else {
                let target_row = row + 1;
                let display_target = composer_cursor_for_visual_row_column(
                    &display_model.text,
                    rows,
                    target_row,
                    preferred,
                );
                display_model.raw_cursor_for_vertical_display(display_target, false)
            }
        };
        self.composer
            .set_selection_focus_keep_anchor(anchor, new_focus);
    }

    pub(super) fn handle_composer_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if key.kind != KeyEventKind::Press {
            return Ok(false);
        }
        if self.dashboard_composer_busy() {
            if key.code == KeyCode::Esc {
                self.cancel_commit_generation();
            }
            return Ok(false);
        }
        if self.composer.popover.is_some() {
            self.handle_composer_popover_key(key);
            return Ok(false);
        }

        if matches!(
            self.composer.focus,
            ComposerFocus::ReplanDifficulty | ComposerFocus::RefactorDifficulty
        ) && key.modifiers.is_empty()
        {
            let step_id = match self.composer.focus {
                ComposerFocus::ReplanDifficulty => Some("replan"),
                ComposerFocus::RefactorDifficulty => Some("refactor"),
                _ => None,
            };
            if let Some(step_id) = step_id {
                match key.code {
                    KeyCode::Left | KeyCode::Right => {
                        let workflow_id = self.composer.workflow_id.clone();
                        self.set_workflow_step_expanded(
                            &workflow_id,
                            step_id,
                            key.code == KeyCode::Right,
                        );
                        return Ok(false);
                    }
                    _ => {}
                }
            }
        }

        if self.composer.focus == ComposerFocus::Prompt && key.modifiers == KeyModifiers::SHIFT {
            match key.code {
                KeyCode::Left => self.composer.extend_selection_left(),
                KeyCode::Right => self.composer.extend_selection_right(),
                KeyCode::Up => self.extend_composer_selection_vertical(-1),
                KeyCode::Down => self.extend_composer_selection_vertical(1),
                KeyCode::Home => self.composer.extend_selection_home(),
                KeyCode::End => self.composer.extend_selection_end(),
                _ => {}
            }
            if matches!(
                key.code,
                KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Home
                    | KeyCode::End
            ) {
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.composer.reset_caret_blink();
                return Ok(false);
            }
        }

        if self.composer.focus == ComposerFocus::Prompt
            && key.modifiers.is_empty()
            && self.prompt_has_selection()
            && matches!(key.code, KeyCode::Up | KeyCode::Down)
        {
            if key.code == KeyCode::Up {
                self.composer.collapse_selection_to_start();
            } else {
                self.composer.collapse_selection_to_end();
            }
            self.composer.reset_caret_blink();
            return Ok(false);
        }

        if self.composer.focus == ComposerFocus::Prompt && is_ctrl_char(key, 'a') {
            if self.composer.select_all() {
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
            }
            self.composer.reset_caret_blink();
            return Ok(false);
        }

        if self.composer.focus == ComposerFocus::Prompt && is_ctrl_char(key, 'c') {
            self.copy_selected_composer_text();
            return Ok(false);
        }

        if self.composer.focus == ComposerFocus::Prompt && composer_paste_shortcut(key) {
            self.paste_composer_clipboard(app_tx);
            return Ok(false);
        }

        if self.composer.focus == ComposerFocus::Prompt
            && self.composer.file_completion.is_some()
            && self.handle_file_completion_key(key)
        {
            return Ok(false);
        }

        if self.composer.focus == ComposerFocus::Prompt
            && self.composer.slash_completion.is_some()
            && let Some(should_quit) = self.handle_slash_completion_key(key, app_tx, log_tx)?
        {
            return Ok(should_quit);
        }

        // Alt+Enter always inserts a newline (see composer_newline_shortcut);
        // plain Enter remains submit/steer for every provider.
        let mut should_quit = false;
        match key.code {
            KeyCode::Esc => {
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.composer.clear_selection();
                self.focus_pane = FocusPane::Main;
            }
            KeyCode::Tab => {
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.composer.clear_selection();
                self.composer.focus =
                    next_composer_focus_for_mode(self.composer.focus, self.composer.mode);
                while self.chat_focus_locked()
                    || !self.composer_focus_available(self.composer.focus)
                    || (self.composer.focus == ComposerFocus::Speed
                        && self.composer.interactive_harness != InteractiveHarness::Codex)
                {
                    self.composer.focus =
                        next_composer_focus_for_mode(self.composer.focus, self.composer.mode);
                }
                self.composer.workflow_preview_manual_scroll = false;
                self.composer.workflow_preview_reveal_step = None;
                self.composer.reset_caret_blink();
            }
            KeyCode::BackTab => {
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.composer.clear_selection();
                self.composer.focus =
                    previous_composer_focus_for_mode(self.composer.focus, self.composer.mode);
                while self.chat_focus_locked()
                    || !self.composer_focus_available(self.composer.focus)
                    || (self.composer.focus == ComposerFocus::Speed
                        && self.composer.interactive_harness != InteractiveHarness::Codex)
                {
                    self.composer.focus =
                        previous_composer_focus_for_mode(self.composer.focus, self.composer.mode);
                }
                self.composer.workflow_preview_manual_scroll = false;
                self.composer.workflow_preview_reveal_step = None;
                self.composer.reset_caret_blink();
            }
            KeyCode::Enter => {
                if self.composer.focus == ComposerFocus::Prompt {
                    if composer_newline_shortcut(key) {
                        self.composer.insert_newline_at_cursor();
                        self.refresh_slash_completion(false);
                        self.refresh_file_completion_with_async_refresh(false, app_tx);
                        self.composer.reset_caret_blink();
                    } else {
                        self.record_before_submit();
                        if key.modifiers == KeyModifiers::CONTROL
                            && self.focused_chat().is_some()
                            && slash_command_line(&self.composer.prompt).is_none()
                        {
                            let prompt = self.composer.prompt.clone();
                            self.submit_interactive_launch(
                                None,
                                &prompt,
                                app_tx,
                                SubmissionIntent::Queue,
                            )?;
                        } else {
                            should_quit = self.submit_composer(app_tx, log_tx)?;
                        }
                    }
                } else {
                    self.open_composer_popover_for_focus();
                }
            }
            KeyCode::Backspace if self.composer.focus == ComposerFocus::Prompt => {
                if !self.composer.backspace_at_cursor() && self.composer.prompt.is_empty() {
                    self.composer.remove_last_image_attachment();
                }
                self.refresh_slash_completion(false);
                self.refresh_file_completion_with_async_refresh(true, app_tx);
                self.composer.reset_caret_blink();
            }
            KeyCode::Delete if self.composer.focus == ComposerFocus::Prompt => {
                if self.composer.remove_selection() {
                    self.refresh_slash_completion(false);
                    self.refresh_file_completion_with_async_refresh(true, app_tx);
                    self.composer.reset_caret_blink();
                }
            }
            KeyCode::Left if self.composer.focus == ComposerFocus::Prompt => {
                self.composer.move_cursor_left();
                self.refresh_file_completion_with_async_refresh(true, app_tx);
                self.composer.reset_caret_blink();
            }
            KeyCode::Right if self.composer.focus == ComposerFocus::Prompt => {
                self.composer.move_cursor_right();
                self.refresh_file_completion_with_async_refresh(true, app_tx);
                self.composer.reset_caret_blink();
            }
            KeyCode::Home if self.composer.focus == ComposerFocus::Prompt => {
                self.composer.move_cursor_home();
                self.refresh_file_completion_with_async_refresh(true, app_tx);
                self.composer.reset_caret_blink();
            }
            KeyCode::End if self.composer.focus == ComposerFocus::Prompt => {
                self.composer.move_cursor_end();
                self.refresh_file_completion_with_async_refresh(true, app_tx);
                self.composer.reset_caret_blink();
            }
            KeyCode::Up if self.composer.focus == ComposerFocus::Prompt => {
                if self.composer.recall_previous_prompt() {
                    self.composer.slash_completion = None;
                    self.composer.file_completion = None;
                    self.composer.reset_caret_blink();
                }
            }
            KeyCode::Down if self.composer.focus == ComposerFocus::Prompt => {
                if self.composer.recall_next_prompt() {
                    self.composer.slash_completion = None;
                    self.composer.file_completion = None;
                    self.composer.reset_caret_blink();
                }
            }
            KeyCode::Char(ch)
                if self.composer.focus == ComposerFocus::Prompt
                    && composer_text_char(key).is_some() =>
            {
                self.composer.insert_char_at_cursor(ch);
                self.refresh_slash_completion(false);
                self.refresh_file_completion_with_async_refresh(false, app_tx);
                self.composer.reset_caret_blink();
            }
            _ => {}
        }
        Ok(should_quit)
    }

    pub(super) fn copy_selected_composer_text(&mut self) {
        self.clear_error_message();
        if let Some(text) = self.composer.selected_text()
            && let Err(error) = set_clipboard_text(text)
        {
            self.error_message = Some(format!("copy failed: {error:#}"));
        }
    }

    pub(super) fn prompt_has_selection(&self) -> bool {
        self.composer.selection_range().is_some()
    }

    pub(super) fn handle_composer_paste(&mut self, text: &str) {
        if self.composer.popover.is_some() {
            self.handle_composer_popover_paste(text);
            return;
        }

        #[cfg(any(windows, test))]
        if text.is_empty() {
            self.handle_composer_empty_paste();
            return;
        }

        self.handle_composer_paste_text(text);
    }

    #[cfg(any(windows, test))]
    fn handle_composer_empty_paste(&mut self) {
        if self.dashboard_composer_busy()
            || self.focus_pane != FocusPane::Composer
            || self.composer.focus != ComposerFocus::Prompt
        {
            return;
        }
        self.clear_error_message();
        if let Err(error) = self.handle_composer_empty_clipboard_paste() {
            self.error_message = Some(format!("paste failed: {error:#}"));
        }
    }

    #[cfg(any(windows, test))]
    fn handle_composer_empty_clipboard_paste(&mut self) -> Result<()> {
        let content = read_clipboard_image_content()?;
        if !self.handle_composer_clipboard_image(content)? {
            self.error_message = Some(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE.to_owned());
            self.error_message_deadline =
                Some(Instant::now() + COMPOSER_CLIPBOARD_NO_IMAGE_FEEDBACK);
        }
        Ok(())
    }

    pub(super) fn clear_error_message(&mut self) {
        self.error_message = None;
        self.error_message_deadline = None;
    }

    pub(super) fn error_message_deadline(&self) -> Option<Instant> {
        self.error_message_deadline
            .filter(|_| self.error_message.as_deref() == Some(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE))
    }

    pub(super) fn service_error_message_timeout(&mut self, now: Instant) -> bool {
        let Some(deadline) = self.error_message_deadline else {
            return false;
        };
        if now < deadline {
            return false;
        }
        self.error_message_deadline = None;
        if self.error_message.as_deref() == Some(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE) {
            self.error_message = None;
            return true;
        }
        false
    }

    pub(super) fn handle_composer_paste_text(&mut self, text: &str) {
        if self.dashboard_composer_busy() {
            return;
        }
        if self.focus_pane != FocusPane::Composer {
            return;
        }
        if self.composer.focus != ComposerFocus::Prompt {
            return;
        }

        if !self.composer.paste_text(text) {
            return;
        }
        self.clear_error_message();
        self.refresh_slash_completion(false);
        self.refresh_file_completion(false);
        self.composer.reset_caret_blink();
    }

    pub(super) fn paste_composer_clipboard(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.dashboard_composer_busy() {
            return;
        }
        self.clear_error_message();
        if let Err(error) = self.handle_composer_clipboard_paste() {
            self.error_message = Some(format!("paste failed: {error:#}"));
        } else {
            self.request_file_mention_candidate_refresh_if_needed(app_tx);
        }
    }

    fn handle_composer_clipboard_paste(&mut self) -> Result<()> {
        match read_clipboard_content()? {
            Some(ClipboardContent::Text(text)) => {
                self.handle_composer_paste_text(&text);
            }
            content => {
                self.handle_composer_clipboard_image(content)?;
            }
        }
        Ok(())
    }

    fn handle_composer_clipboard_image(
        &mut self,
        content: Option<ClipboardContent>,
    ) -> Result<bool> {
        match content {
            Some(ClipboardContent::Image(image)) => {
                self.add_composer_clipboard_image(image)?;
                Ok(true)
            }
            Some(ClipboardContent::UnsupportedImage(message)) => {
                self.error_message_deadline = None;
                self.error_message = Some(message);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn add_composer_clipboard_image(&mut self, image: ClipboardImage) -> Result<()> {
        if !self.ensure_composer_image_attachment_slot() {
            return Ok(());
        }
        let png = encode_clipboard_image_as_png(image)?;
        self.add_composer_png_attachment(png)
    }

    pub(super) fn add_composer_png_attachment(
        &mut self,
        png: ComposerImageAttachment,
    ) -> Result<()> {
        if !self.dashboard_composer_busy()
            && let Err(message) = self.composer.attach_png(png)
        {
            self.error_message_deadline = None;
            self.error_message = Some(message);
        }
        Ok(())
    }

    fn ensure_composer_image_attachment_slot(&mut self) -> bool {
        if self.dashboard_composer_busy() {
            return false;
        }
        if self.composer.image_attachments.len() < COMPOSER_IMAGE_ATTACHMENT_LIMIT {
            return true;
        }
        self.error_message_deadline = None;
        self.error_message = Some(composer_image_attachment_limit_message());
        false
    }

    fn handle_slash_completion_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<Option<bool>> {
        let Some(mut completion) = self.composer.slash_completion else {
            return Ok(None);
        };
        let matches = self.composer_slash_command_matches();
        match key.code {
            KeyCode::Esc => {
                self.composer.slash_completion = None;
                return Ok(Some(false));
            }
            KeyCode::Down => {
                completion.selected = next_index(completion.selected, matches.len());
                self.composer.slash_completion = Some(completion);
                return Ok(Some(false));
            }
            KeyCode::Up => {
                completion.selected = previous_index(completion.selected, matches.len());
                self.composer.slash_completion = Some(completion);
                return Ok(Some(false));
            }
            KeyCode::Tab => {
                if let Some(command) =
                    matches.get(completion.selected.min(matches.len().saturating_sub(1)))
                {
                    self.complete_slash_command(command);
                }
                return Ok(Some(false));
            }
            KeyCode::Enter if !composer_newline_shortcut(key) => {
                if let Some(command) =
                    matches.get(completion.selected.min(matches.len().saturating_sub(1)))
                {
                    if self.mode_skill_completion().is_some() {
                        return Ok(Some(self.submit_slash_command(app_tx, log_tx)?));
                    }
                    if self.chat_modes_enabled() {
                        if self.apply_slash_selector_command(command) {
                            return Ok(Some(false));
                        }
                        if interactive_builtin(command) {
                            self.composer.set_prompt(command.name.clone());
                            self.composer.slash_completion = None;
                        } else if self.composer.prompt.trim() != command.name {
                            self.complete_slash_command(command);
                            return Ok(Some(false));
                        }
                        return Ok(Some(self.submit_slash_command(app_tx, log_tx)?));
                    }
                    let command_token_is_complete = self.composer_slash_command_token_is_complete();
                    if command_token_is_complete
                        && matches!(command.kind, SlashCommandKind::WorkflowSelector { .. })
                    {
                        self.record_before_submit();
                    }
                    if self.apply_slash_selector_command(command) {
                        return Ok(Some(false));
                    }
                    if !command_token_is_complete {
                        self.complete_slash_command(command);
                        return Ok(Some(false));
                    }
                }
                self.record_before_submit();
                return Ok(Some(self.submit_slash_command(app_tx, log_tx)?));
            }
            _ => {}
        }
        Ok(None)
    }

    pub(super) fn click_slash_command(&mut self, command: &SlashCommandMetadata) {
        if self.chat_modes_enabled() && command.name == "/clear" && interactive_builtin(command) {
            self.clear_chat_in_place();
        } else if !self.apply_slash_selector_command(command) {
            self.complete_slash_command(command);
        }
    }

    pub(super) fn complete_slash_command(&mut self, command: &SlashCommandMetadata) {
        let prompt = &self.composer.prompt;
        let suffix = self.mode_skill_completion().unwrap_or(prompt);
        let offset = prompt.len() - suffix.len();
        let mut completed = completed_slash_prompt(suffix, command);
        completed.prompt.insert_str(0, &prompt[..offset]);
        completed.cursor += offset;
        self.composer.set_prompt(completed.prompt);
        self.reset_file_mention_candidate_refresh_session();
        self.composer.cursor = completed.cursor;
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.reset_caret_blink();
    }

    fn handle_file_completion_key(&mut self, key: KeyEvent) -> bool {
        let Some(mut completion) = self.composer.file_completion.clone() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.composer.file_completion = None;
                true
            }
            KeyCode::Down => {
                completion.selected = next_index(completion.selected, completion.matches.len());
                self.composer.file_completion = Some(completion);
                true
            }
            KeyCode::Up => {
                completion.selected = previous_index(completion.selected, completion.matches.len());
                self.composer.file_completion = Some(completion);
                true
            }
            KeyCode::Tab => {
                self.accept_file_mention_completion(completion.selected);
                true
            }
            KeyCode::Enter if !composer_newline_shortcut(key) => {
                self.accept_file_mention_completion(completion.selected);
                true
            }
            _ => false,
        }
    }

    pub(super) fn accept_file_mention_completion(&mut self, selected: usize) {
        let Some(completion) = self.composer.file_completion.clone() else {
            return;
        };
        let cursor = clamp_to_char_boundary(&self.composer.prompt, self.composer.cursor);
        self.composer.cursor = cursor;
        let Some(token) = file_mention_token_at(&self.composer.prompt, cursor) else {
            self.composer.file_completion = None;
            return;
        };
        let Some(candidate) = completion
            .matches
            .get(selected.min(completion.matches.len().saturating_sub(1)))
        else {
            self.composer.file_completion = None;
            return;
        };
        let replacement = file_mention_text(&candidate.path);
        self.composer
            .replace_text_range(token.start, cursor, &replacement);
        let replacement_end = token.start + replacement.len();
        if let Some(next) = self.composer.prompt[replacement_end..].chars().next() {
            if next.is_whitespace() {
                self.composer.cursor = replacement_end + next.len_utf8();
            } else if file_mention_no_space_before(next) {
                self.composer.cursor = replacement_end;
            } else {
                self.composer.insert_text_at(replacement_end, " ");
                self.composer.cursor = replacement_end + ' '.len_utf8();
            }
        } else {
            self.composer.insert_text_at(replacement_end, " ");
            self.composer.cursor = replacement_end + ' '.len_utf8();
        }
        self.composer.file_completion = None;
        self.composer.reset_caret_blink();
    }

    pub(super) fn apply_slash_selector_command(&mut self, command: &SlashCommandMetadata) -> bool {
        if !self.chat_command_allowed(command) {
            return false;
        }
        match &command.kind {
            SlashCommandKind::WorkflowSelector { workflow_id } => {
                if !self.ensure_workspace_owner("update composer selection") {
                    return true;
                }
                self.composer.mode = ComposerMode::Workflow;
                self.composer.workflow_id = workflow_id.clone();
            }
            SlashCommandKind::ChatPicker(picker) => {
                self.open_chat_picker(*picker);
                return true;
            }
            SlashCommandKind::ChatMode(preset) => {
                self.select_chat_mode(*preset, true);
                return true;
            }
            SlashCommandKind::InteractiveSelector { harness, preset } => {
                if !self.ensure_workspace_owner("update composer selection") {
                    return true;
                }
                if *preset != InteractivePreset::Review {
                    self.record_history_entry(command.name.clone());
                }
                let end = self.composer.selector_end();
                self.reset_file_mention_candidate_refresh_session();
                if *preset == InteractivePreset::Review {
                    if self.focused_chat().is_none() {
                        self.open_chat_draft(*harness, *preset, end);
                        if self.focused_chat().is_none() {
                            return true;
                        }
                    } else {
                        self.composer.strip_selector(end);
                        self.composer.interactive_harness = *harness;
                        if let Some(id) = self.active_pane_tab_id()
                            && let Some(t) = self.codex_session_tab_mut_by_id(id)
                            && t.is_draft
                        {
                            t.harness = *harness
                        }
                    }
                    self.composer.slash_completion = None;
                    if self.composer.prompt.trim().is_empty() {
                        self.open_review()
                    } else {
                        self.composer.replace_text_range(0, 0, "/review ");
                        self.composer.cursor = self.composer.prompt.len();
                    }
                } else if self.focused_chat().is_none() {
                    self.open_chat_draft(*harness, *preset, end);
                } else {
                    self.composer.strip_selector(end);
                    self.composer.interactive_harness = *harness;
                    self.set_chat_preset(*preset);
                    self.composer.slash_completion = None;
                    self.composer.focus = ComposerFocus::Prompt;
                    self.focus_pane = FocusPane::Composer;
                    self.persist_composer_config();
                }
                return true;
            }
            SlashCommandKind::AuditCodebase
            | SlashCommandKind::Acp
            | SlashCommandKind::Exit
            | SlashCommandKind::ForEach
            | SlashCommandKind::ForEachTemplate { .. }
            | SlashCommandKind::Backlog
            | SlashCommandKind::SuggestFeatures
            | SlashCommandKind::Git
            | SlashCommandKind::Serial
            | SlashCommandKind::Terminal
            | SlashCommandKind::Skill { .. } => return false,
        }

        let rest = slash_command_line(&self.composer.prompt)
            .map(|line| split_slash_command_line(line).1.trim_start().to_owned())
            .unwrap_or_default();
        self.composer.set_prompt(rest);
        self.reset_file_mention_candidate_refresh_session();
        self.composer.focus = ComposerFocus::Prompt;
        self.composer.popover = None;
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.reset_caret_blink();
        self.persist_composer_config();
        true
    }

    pub(in crate::tui) fn refresh_slash_completion(&mut self, preserve_selection: bool) {
        if self.dashboard_composer_busy() {
            return;
        }
        if self.prompt_has_selection() {
            self.composer.slash_completion = None;
            return;
        }
        let selected = if preserve_selection {
            self.composer
                .slash_completion
                .map_or(0, |completion| completion.selected)
        } else {
            0
        };
        self.composer.slash_completion = self
            .mode_skill_completion()
            .or_else(|| slash_command_line(&self.composer.prompt))
            .filter(|line| line.find(char::is_whitespace).is_none())
            .map(|_| {
                let matches = self.composer_slash_command_matches();
                SlashCommandCompletion {
                    selected: selected.min(matches.len().saturating_sub(1)),
                }
            });
    }

    pub(in crate::tui) fn refresh_file_completion(&mut self, preserve_selection: bool) {
        if !self.composer_visible() || self.dashboard_composer_busy() {
            return;
        }
        if self.prompt_has_selection() {
            self.composer.file_completion = None;
            return;
        }
        let selected = if preserve_selection {
            self.composer
                .file_completion
                .as_ref()
                .map_or(0, |completion| completion.selected)
        } else {
            0
        };
        let index = self.repository_index_projection.snapshot();
        let candidates = match self.mention_worktree() {
            Some((cwd, _)) => index
                .chat_candidates
                .as_ref()
                .filter(|(path, _)| path == cwd)
                .map_or(&[][..], |(_, candidates)| candidates.as_slice()),
            None => &self.file_mention_candidates,
        };
        self.composer.file_completion = file_mention_completion_from_candidates(
            &self.composer.prompt,
            self.composer.cursor,
            selected,
            candidates,
        );
    }

    fn refresh_file_completion_with_async_refresh(
        &mut self,
        preserve_selection: bool,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.refresh_file_completion(preserve_selection);
        self.request_file_mention_candidate_refresh_if_needed(app_tx);
    }

    pub(super) fn request_file_mention_candidate_refresh_if_needed(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if self.dashboard_composer_busy() {
            return;
        }
        if self.prompt_has_selection() {
            self.reset_file_mention_candidate_refresh_session();
            return;
        }
        let Some(token) = file_mention_token_at(&self.composer.prompt, self.composer.cursor) else {
            self.reset_file_mention_candidate_refresh_session();
            return;
        };
        if self.file_mention_candidate_refresh_pending.is_some() {
            return;
        }
        let session = FileMentionCandidateRefreshSession {
            token_start: token.start,
        };
        let already_requested = self.file_mention_candidate_refresh_session == Some(session);
        self.file_mention_candidate_refresh_session = Some(session);
        // Each session start renders cached results and starts one path
        // query; later keystrokes reuse the loaded result until data is dirty.
        if !already_requested {
            self.invalidate_repository_mention_candidates(Some(app_tx));
            return;
        }
        if self.repository_index_projection.is_loading() {
            return;
        }
        if self.repository_index_projection.is_loaded()
            && !self.repository_index_dirty
            && self.mention_worktree().is_none_or(|(cwd, _)| {
                self.repository_index_projection
                    .snapshot()
                    .chat_candidates
                    .as_ref()
                    .is_some_and(|(path, _)| path == cwd)
            })
        {
            return;
        }
        self.invalidate_repository_mention_candidates(Some(app_tx));
    }

    pub(super) fn reset_file_mention_candidate_refresh_session(&mut self) {
        self.file_mention_candidate_refresh_session = None;
    }

    fn chat_modes_enabled(&self) -> bool {
        self.focused_chat().is_some()
    }

    fn replay_launch(&self) -> Option<&InteractiveLaunchOptions> {
        let id = self.focused_chat()?.session_id;
        self.interactive_sessions
            .iter()
            .find(|r| r.id == id)?
            .last_replay()
    }

    fn draft_command<'a>(&self, line: &'a str) -> Option<DraftCommand<'a>> {
        let (token, rest) = split_slash_command_line(line);
        if self.chat_modes_enabled() {
            if let Some(mode) = chat_mode_input(line, self.discovered_skill_names()) {
                return Some(DraftCommand::Inline(mode));
            }
            if token == "/compact" {
                return Some(DraftCommand::Session(SubmissionIntent::Compact));
            }
            if token == "/fresh" {
                let recovered_files = matches!(
                    self.composer.recovered_command,
                    Some(RecoveredCommand::FreshAttachments)
                );
                let intent = if rest.trim().is_empty() && !recovered_files {
                    SubmissionIntent::Replay
                } else {
                    SubmissionIntent::Replacement
                };
                return Some(DraftCommand::Session(intent));
            }
        }
        slash_command_by_name_with_skills(token, &self.workflows, self.discovered_skill_names())
            .map(DraftCommand::Known)
    }

    fn recovered_review_clarification(&self) -> bool {
        matches!(
            self.composer.recovered_command,
            Some(RecoveredCommand::ReviewClarification)
        ) && slash_command_line(&self.composer.prompt).is_none()
            && !self.running_review()
    }

    fn draft_permission_target(&self) -> (InteractiveHarness, InteractivePreset) {
        let provider = self.composer.interactive_harness;
        let mode = self.composer.interactive_preset.persistent();
        if self.review_picker.is_some() || self.recovered_review_clarification() {
            return (provider, InteractivePreset::Review);
        }
        match slash_command_line(&self.composer.prompt).and_then(|line| self.draft_command(line)) {
            Some(DraftCommand::Inline(input)) => (provider, input.preset),
            Some(DraftCommand::Known(command)) if self.chat_command_allowed(&command) => {
                match command.kind {
                    SlashCommandKind::InteractiveSelector { harness, preset } => (harness, preset),
                    _ => (provider, mode),
                }
            }
            Some(DraftCommand::Session(SubmissionIntent::Replay)) => {
                (provider, self.replay_launch().map_or(mode, |l| l.preset))
            }
            _ => (provider, mode),
        }
    }

    fn mode_skill_completion(&self) -> Option<&str> {
        if !self.chat_modes_enabled() {
            return None;
        }
        let mode = chat_mode_input(&self.composer.prompt, self.discovered_skill_names())?;
        mode.rest.starts_with('/').then_some(mode.rest)
    }

    pub(in crate::tui) fn composer_slash_command_matches(&self) -> Vec<SlashCommandMetadata> {
        if let Some(prefix) = self.mode_skill_completion() {
            let mut matches: Vec<_> = self
                .discovered_skill_names()
                .iter()
                .filter(|name| name.starts_with(&prefix[1..]))
                .map(|skill| SlashCommandMetadata {
                    name: format!("/{skill}"),
                    description: "Use skill in interactive mode".into(),
                    kind: SlashCommandKind::Skill {
                        skill: skill.clone(),
                    },
                })
                .collect();
            matches.sort_by_key(|command| command.name != prefix);
            return matches;
        }
        let mut matches = slash_command_matches_with_skills(
            &self.composer.prompt,
            &self.workflows,
            self.discovered_skill_names(),
        );
        if let Some(line) = slash_command_line(&self.composer.prompt)
            && let Some(session) = self.focused_chat().filter(|tab| tab.ask.is_none())
        {
            let (prefix, _) = split_slash_command_line(line);
            let commands = session
                .acp_settings
                .as_ref()
                .map(|settings| settings.available_commands())
                .unwrap_or_default();
            for (name, description, enabled) in [
                (
                    "/clear",
                    "Clear this tab and keep the chat on the Dashboard",
                    true,
                ),
                (
                    "/fork",
                    "Fork into a separate chat",
                    session.harness == InteractiveHarness::Muse
                        && !session.is_draft
                        && !session.status.is_running(),
                ),
                (
                    "/compact",
                    "Compact conversation context",
                    !session.is_draft
                        && (session.harness == InteractiveHarness::Codex
                            || commands.iter().any(|(name, _)| name == "compact")),
                ),
                (
                    "/fresh",
                    "Start a linked chat",
                    !session.is_draft && !session.status.is_running(),
                ),
            ] {
                if enabled && name.starts_with(prefix) {
                    matches.retain(|m| m.name != name);
                    matches.push(SlashCommandMetadata {
                        name: name.into(),
                        description: description.into(),
                        kind: SlashCommandKind::Acp,
                    });
                }
            }
            if session.harness.supports_text_files() {
                for (name, description) in [
                    ("/agent", "Select primary agent"),
                    ("/attach", "Attach workspace text"),
                    ("/fork", "Fork into a separate chat"),
                    ("/provider", "Run an advertised command"),
                ] {
                    if name.starts_with(prefix)
                        && (session.harness == InteractiveHarness::OpenCode
                            || matches!(name, "/attach" | "/provider"))
                    {
                        matches.push(SlashCommandMetadata {
                            name: name.into(),
                            description: description.into(),
                            kind: SlashCommandKind::Acp,
                        });
                    }
                }
            }
            for (name, description) in commands {
                if session.harness.supports_text_files() && "/provider".starts_with(prefix) {
                    matches.push(SlashCommandMetadata {
                        name: format!("/provider {name}"),
                        description: description.clone(),
                        kind: SlashCommandKind::Acp,
                    });
                }
                let name = format!("/{name}");
                if name.starts_with(prefix) && !matches.iter().any(|m| m.name == name) {
                    matches.push(SlashCommandMetadata {
                        name,
                        description,
                        kind: SlashCommandKind::Acp,
                    });
                }
            }
        }
        matches.retain(|command| self.chat_command_allowed(command));
        if self.focused_chat().is_some_and(|chat| {
            chat.ask.is_some()
                && chat.harness == InteractiveHarness::Claude
                && !chat.status.is_running()
        }) && slash_command_line(&self.composer.prompt)
            .is_some_and(|line| "/fresh".starts_with(line))
        {
            matches.push(SlashCommandMetadata {
                name: "/fresh".into(),
                description: "Ask a new question with saved read-only context".into(),
                kind: SlashCommandKind::Acp,
            });
        }
        if self.composer.interactive_harness.supports_text_files()
            && self.focused_ask().is_some()
            && let Some(line) = slash_command_line(&self.composer.prompt)
            && "/attach".starts_with(line)
        {
            matches.push(SlashCommandMetadata {
                name: "/attach".into(),
                description: "Attach workspace text".into(),
                kind: SlashCommandKind::Acp,
            });
        }
        if self.chat_modes_enabled()
            && let Some(line) = slash_command_line(&self.composer.prompt)
        {
            let (prefix, _) = split_slash_command_line(line);
            for (name, description, picker) in CHAT_PICKERS {
                if picker == ChatPicker::Approval && !self.chat_approval_available() {
                    continue;
                }
                if picker == ChatPicker::Effort && !self.chat_effort_available() {
                    continue;
                }
                if name.starts_with(prefix) {
                    matches.retain(|command| command.name != name);
                    matches.push(SlashCommandMetadata {
                        name: name.into(),
                        description: description.into(),
                        kind: SlashCommandKind::ChatPicker(picker),
                    });
                }
            }
            for preset in InteractivePreset::all() {
                if self.focused_ask().is_some() && preset == InteractivePreset::Review {
                    continue;
                }
                let name = format!("/{}", preset.id());
                if name.starts_with(prefix) {
                    matches.retain(|command| command.name != name);
                    matches.push(SlashCommandMetadata {
                        name,
                        description: if preset == InteractivePreset::Review {
                            "Start a fresh review".into()
                        } else {
                            format!("Switch to {} mode", preset.label())
                        },
                        kind: SlashCommandKind::ChatMode(preset),
                    });
                }
            }
            matches.sort_by_key(|command| {
                (
                    command.name != prefix,
                    !interactive_builtin(command),
                    prefix == "/cl" && command.name != "/clear",
                    prefix == "/e" && command.kind == SlashCommandKind::Exit,
                )
            });
        }
        matches
    }

    fn chat_command_allowed(&self, command: &SlashCommandMetadata) -> bool {
        let Some(chat) = self.focused_chat() else {
            return true;
        };
        if chat.ask.is_some() {
            return matches!(
                command.kind,
                SlashCommandKind::ChatMode(InteractivePreset::Plan | InteractivePreset::Default)
                    | SlashCommandKind::ChatPicker(ChatPicker::Effort | ChatPicker::Model)
            );
        }
        match command.kind {
            SlashCommandKind::InteractiveSelector { harness, .. } => {
                chat.is_draft || chat.harness == harness
            }
            SlashCommandKind::ChatPicker(_)
            | SlashCommandKind::ChatMode(_)
            | SlashCommandKind::Skill { .. }
            | SlashCommandKind::Exit
            | SlashCommandKind::Acp => true,
            _ => false,
        }
    }

    pub(super) fn slash_enter_submits_prompt(&self) -> bool {
        if self.mode_skill_completion().is_some() {
            return true;
        }
        let Some(completion) = self.composer.slash_completion else {
            return false;
        };
        let matches = self.composer_slash_command_matches();
        matches
            .get(completion.selected.min(matches.len().saturating_sub(1)))
            .is_some_and(|command| {
                !interactive_builtin(command) && self.composer.prompt.trim() == command.name
            })
    }

    fn composer_slash_command_token_is_complete(&self) -> bool {
        slash_command_token_is_complete_with_skills(
            &self.composer.prompt,
            &self.workflows,
            self.discovered_skill_names(),
        )
    }

    fn discovered_skill_names(&self) -> &[String] {
        // A recovered /fresh argument was literal even if it names a skill.
        // Suppress skill matching only while its restored selectors still match.
        if let Some(RecoveredCommand::LiteralSlash(preset, token)) =
            &self.composer.recovered_command
            && let Some(mode) = chat_mode_input(&self.composer.prompt, &[])
            && mode.preset == *preset
            && split_slash_command_line(mode.rest).0 == token
        {
            return &[];
        }
        if self.composer.interactive_harness == InteractiveHarness::Claude {
            let mode = chat_mode_input(&self.composer.prompt, &[])
                .map_or(self.composer.interactive_preset, |mode| mode.preset);
            if mode != InteractivePreset::Default || self.focused_ask().is_some() {
                return &[];
            }
            return &self.cached_claude_skills;
        }
        &self.cached_skill_names
    }

    fn chat_focus_locked(&self) -> bool {
        self.focused_chat()
            .is_some_and(|chat| match self.composer.focus {
                ComposerFocus::Mode => true,
                ComposerFocus::Target => !chat.is_draft,
                _ => false,
            })
    }

    pub(in crate::tui) fn composer_model_entries_for_query(&self, query: &str) -> Vec<PickerEntry> {
        filter_picker_entries_for_query(self.composer_model_entries(), query)
    }

    fn composer_effort_entries_for_query(&self, query: &str) -> Vec<PickerEntry> {
        filter_picker_entries_for_query(self.composer_effort_entries(), query)
    }

    fn model_popover(&self, open_effort_after_selection: bool) -> ComposerPopover {
        let value = self
            .composer_picker_config(
                self.composer.interactive_harness,
                self.composer.interactive_preset,
            )
            .model
            .unwrap_or_default();
        let entries = self.composer_model_entries_for_query(&value);
        let selected_preset = matching_picker_entry(&value, &entries);
        ComposerPopover::Model {
            value,
            selected_preset,
            open_effort_after_selection,
        }
    }

    pub(super) fn chat_approval_available(&self) -> bool {
        self.composer.interactive_preset == InteractivePreset::Default
            && self
                .focused_chat()
                .is_some_and(|tab| tab.ask.is_none() && (tab.is_draft || !tab.status.is_running()))
    }

    fn chat_effort_available(&self) -> bool {
        self.composer.interactive_harness != InteractiveHarness::Copilot
            || !self.composer_effort_entries().is_empty()
    }

    fn workflow_approval_entries(&self, _step_id: &str) -> &'static [ApprovalPolicy] {
        // Every provider shares the two canonical choices; resolution decides
        // whether Auto runs natively or through Forgra's local checks.
        settings_approval_entries()
    }

    pub(super) fn chat_approval_entries(&self) -> Vec<(&'static str, ChatApprovalAction)> {
        let mut entries = vec![("Use chat default", ChatApprovalAction::Select(None))];
        entries.extend(
            settings_approval_entries()
                .iter()
                .map(|p| (p.display_label(), ChatApprovalAction::Select(Some(*p)))),
        );
        if self.composer.interactive_harness == InteractiveHarness::OpenCode
            && self.chat_approval_available()
        {
            entries.push((
                "Forget Full Access for this agent",
                ChatApprovalAction::Forget,
            ));
        }
        entries
    }
    pub(super) fn choose_chat_approval(&mut self, index: usize) {
        if self.chat_approval_available()
            && self.ensure_workspace_owner("update chat approval")
            && let Some((_, action)) = self.chat_approval_entries().get(index)
        {
            self.composer.popover = None;
            match action {
                ChatApprovalAction::Forget => self.forget_chat_access(),
                ChatApprovalAction::Select(policy) => {
                    if self.composer.interactive_harness == InteractiveHarness::OpenCode {
                        self.composer.opencode_approval = None;
                    }
                    self.composer.chat_approval = *policy;
                    self.persist_composer_config();
                }
            }
        }
    }

    fn open_chat_picker(&mut self, picker: ChatPicker) {
        if (picker == ChatPicker::Approval && !self.chat_approval_available())
            || (picker == ChatPicker::Effort && !self.chat_effort_available())
        {
            return;
        }
        let end = self.composer.selector_end();
        self.composer.strip_selector(end);
        self.reset_file_mention_candidate_refresh_session();
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.focus = ComposerFocus::Prompt;
        self.focus_pane = FocusPane::Composer;
        self.composer.popover = match picker {
            ChatPicker::Approval => Some(ComposerPopover::ChatApproval {
                selected: {
                    let policy = self.composer.selected_chat_override();
                    self.chat_approval_entries()
                        .iter()
                        .position(|(_, action)| matches!(action, ChatApprovalAction::Select(p) if *p == policy))
                        .unwrap_or(0)
                },
            }),
            ChatPicker::Model => Some(self.model_popover(true)),
            ChatPicker::Effort => self.effort_popover(false),
        };
    }

    fn effort_popover(&self, after_model: bool) -> Option<ComposerPopover> {
        let entries = self.composer_effort_entries();
        let harness = self.composer.interactive_harness;
        if (after_model || harness == InteractiveHarness::Copilot)
            && entries.iter().all(|entry| entry.value.is_empty())
        {
            return None;
        }
        let config = self.composer_picker_config(harness, self.composer.interactive_preset);
        let value = effort_picker_value(harness.harness_kind(), config.effort.as_deref());
        let mut selected_entry = matching_picker_entry(&value, &entries);
        // The normal picker also includes custom saved efforts outside the catalog.
        if after_model
            && harness == InteractiveHarness::Codex
            && let Some(model) = self
                .composer_catalog()
                .harness(HarnessKind::Codex)
                .models
                .into_iter()
                .find(|model| Some(&model.value) == config.model.as_ref())
            && !model.efforts.is_empty()
        {
            let supported = |name: &str| {
                model
                    .efforts
                    .iter()
                    .find(|effort| effort.eq_ignore_ascii_case(name.trim()))
            };
            let preferred = supported(&value)
                .or_else(|| model.default_effort.as_deref().and_then(supported))
                .unwrap_or(&model.efforts[0]);
            selected_entry = matching_picker_entry(preferred, &entries);
        }
        Some(ComposerPopover::Effort {
            value,
            selected_entry,
        })
    }

    fn composer_focus_available(&self, focus: ComposerFocus) -> bool {
        let Some(step) = focus.workflow_step() else {
            return true;
        };
        self.composer.mode == ComposerMode::Workflow
            && self.composer.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            && self.focused_chat().is_none()
            && !self.workflow_step_hidden(&self.composer.workflow_id, step)
    }

    pub(super) fn reconcile_replan_focus(&mut self) {
        if self.composer.focus == ComposerFocus::ReplanDifficulty
            && self.workflow_step_hidden(&self.composer.workflow_id, "replan")
        {
            self.composer.focus = ComposerFocus::Implement;
        }
    }

    fn open_composer_workflow_title_menu_for_focused_step(&mut self, step_id: &str) {
        let workflow_id = self.composer.workflow_id.clone();
        let Some(step) = self.composer_workflow_step(step_id) else {
            return;
        };
        if self
            .composer_workflow_title_menu_entries(&workflow_id, &step)
            .is_empty()
        {
            return;
        }
        self.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
            step_id: step_id.to_owned(),
            selected: 0,
        });
    }

    fn open_composer_popover_for_focus(&mut self) {
        if self.chat_focus_locked() {
            if self.focused_ask().is_some() {
                self.status_message =
                    Some("Ask keeps its provider and read-only permissions".into());
            }
            return;
        }
        let focus = self.composer.focus;
        if let Some(step_id) = focus.workflow_step() {
            if self.composer_focus_available(focus) {
                if matches!(focus, ComposerFocus::Implement | ComposerFocus::Review) {
                    self.open_composer_workflow_title_menu_for_focused_step(step_id);
                } else {
                    self.open_difficulty(step_id);
                }
            }
            return;
        }
        self.composer.popover = match self.composer.focus {
            ComposerFocus::Mode => Some(ComposerPopover::Mode {
                selected: ComposerMode::all()
                    .position(|mode| mode == self.composer.mode)
                    .unwrap_or(0),
            }),
            ComposerFocus::Target => {
                let selected = match self.composer.mode {
                    ComposerMode::Workflow => self
                        .workflows
                        .iter()
                        .position(|workflow| workflow.id == self.composer.workflow_id)
                        .unwrap_or(0),
                    ComposerMode::Interactive => InteractiveHarness::all()
                        .position(|harness| harness == self.composer.interactive_harness)
                        .unwrap_or(0),
                };
                Some(ComposerPopover::Target { selected })
            }
            ComposerFocus::Model if self.composer.mode == ComposerMode::Interactive => {
                Some(self.model_popover(false))
            }
            ComposerFocus::Effort if self.composer.mode == ComposerMode::Interactive => {
                self.effort_popover(false)
            }
            ComposerFocus::Speed
                if self.composer.mode == ComposerMode::Interactive
                    && self.composer.interactive_harness == InteractiveHarness::Codex =>
            {
                let selected =
                    self.composer
                        .active_target_config()
                        .codex_service_tier
                        .unwrap_or_else(|| self.composer_role_speed()) as usize;
                Some(ComposerPopover::Speed { selected })
            }
            ComposerFocus::Prompt
            | ComposerFocus::Model
            | ComposerFocus::Effort
            | ComposerFocus::Speed
            | ComposerFocus::ReplanDifficulty
            | ComposerFocus::RefactorDifficulty
            | ComposerFocus::Implement
            | ComposerFocus::Review => None,
        };
    }

    fn open_composer_workflow_skill_editor(&mut self, workflow_id: &str, step: &Step) {
        if self
            .workflow_preview_profiles(workflow_id)
            .disabled(workflow_id, &step.id)
        {
            return;
        }
        let current = self
            .workflow_node_override(workflow_id, &step.id)
            .and_then(|override_config| override_config.skill.as_ref());
        let selected = match current {
            None => 0,
            Some(StepSkillOverride::None) => 1,
            Some(StepSkillOverride::Skill(skill)) => self
                .workflow_skill_entries(&step.id)
                .iter()
                .position(|entry| entry.choice == WorkflowSkillChoice::Skill(skill.clone()))
                .unwrap_or(0),
        };
        self.composer.popover = Some(ComposerPopover::WorkflowSkill {
            step_id: step.id.clone(),
            selected,
        });
    }

    fn activate_composer_workflow_title_menu_action(
        &mut self,
        workflow_id: &str,
        step: &Step,
        action: ComposerWorkflowTitleMenuAction,
    ) -> bool {
        match action {
            ComposerWorkflowTitleMenuAction::ViewProfiles => {
                self.open_composer_workflow_profiles_dialog(&step.id);
                true
            }
            ComposerWorkflowTitleMenuAction::UseManualSettings => {
                if crate::task_runner::automatic_roles(step, &self.workflow_options(workflow_id))
                    .is_some()
                {
                    self.commit_manual_profile(workflow_id, &step.id, |_| {})
                } else {
                    true
                }
            }
            ComposerWorkflowTitleMenuAction::UseProfiles => {
                if crate::task_runner::automatic_roles(step, &self.workflow_options(workflow_id))
                    .is_none()
                {
                    self.restore_composer_workflow_step_profiles(workflow_id, &step.id)
                } else {
                    true
                }
            }
            ComposerWorkflowTitleMenuAction::EditHarness => {
                self.open_composer_workflow_field(ComposerWorkflowFieldHit {
                    workflow_id: workflow_id.to_owned(),
                    step_id: step.id.clone(),
                    field: ComposerWorkflowField::Harness,
                    area: Rect::default(),
                });
                true
            }
            ComposerWorkflowTitleMenuAction::EditModel => {
                self.open_composer_workflow_field(ComposerWorkflowFieldHit {
                    workflow_id: workflow_id.to_owned(),
                    step_id: step.id.clone(),
                    field: ComposerWorkflowField::Model,
                    area: Rect::default(),
                });
                true
            }
            ComposerWorkflowTitleMenuAction::EditEffort => {
                self.open_composer_workflow_field(ComposerWorkflowFieldHit {
                    workflow_id: workflow_id.to_owned(),
                    step_id: step.id.clone(),
                    field: ComposerWorkflowField::Effort,
                    area: Rect::default(),
                });
                true
            }
            ComposerWorkflowTitleMenuAction::EditSpeed(speed) => {
                self.composer.popover = Some(ComposerPopover::WorkflowSpeed {
                    step_id: step.id.clone(),
                    selected: speed as usize,
                });
                true
            }
            ComposerWorkflowTitleMenuAction::AskTrust(grant) => {
                if !self.ensure_workspace_owner("manage OpenCode Ask trust") {
                    return false;
                }
                let target = Utf8Path::new(self.target_input.trim());
                match crate::opencode_trust::ask::Scope::load(target) {
                    Ok(scope) if grant => {
                        self.confirm_ask_trust(scope, opencode::AskAction::Manage)
                    }
                    Ok(scope) => match scope.set(false) {
                        Ok(()) => {
                            self.refresh_ask_trust();
                            self.status_message =
                                Some("Revoked OpenCode Ask and Continue Full Access".into())
                        }
                        Err(e) => self.error_message = Some(format!("{e:#}")),
                    },
                    Err(e) => self.error_message = Some(format!("{e:#}")),
                }
                true
            }
            ComposerWorkflowTitleMenuAction::EditApproval(approval) => {
                let selected = self
                    .workflow_approval_entries(&step.id)
                    .iter()
                    .position(|policy| *policy == approval)
                    .unwrap_or(0);
                self.composer.popover = Some(ComposerPopover::WorkflowApproval {
                    step_id: step.id.clone(),
                    selected,
                });
                true
            }
            ComposerWorkflowTitleMenuAction::EditSkill => {
                self.open_composer_workflow_skill_editor(workflow_id, step);
                true
            }
            ComposerWorkflowTitleMenuAction::ResetSkill => {
                self.update_workflow_node_override(workflow_id, &step.id, |override_config| {
                    override_config.skill = None;
                })
            }
            ComposerWorkflowTitleMenuAction::EditCommand(command_index) => {
                let commands = self.effective_run_test_commands(workflow_id, step);
                if let Some(command) = commands.get(command_index) {
                    self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                        step_id: step.id.clone(),
                        command_index,
                        value: command_line(command),
                    });
                }
                true
            }
            ComposerWorkflowTitleMenuAction::RemoveCommand(command_index) => {
                self.remove_run_test_command_for_step(workflow_id, &step.id, command_index)
            }
            ComposerWorkflowTitleMenuAction::AddCommand => {
                self.composer.popover = Some(ComposerPopover::WorkflowAddCommand {
                    step_id: step.id.clone(),
                    value: String::new(),
                });
                true
            }
            ComposerWorkflowTitleMenuAction::ToggleDeliveryBranching => self
                .update_workflow_git_delivery(workflow_id, |delivery| {
                    let next = match delivery.branch_mode {
                        TaskDeliveryBranchMode::CurrentBranch => TaskDeliveryBranchMode::TaskBranch,
                        TaskDeliveryBranchMode::TaskBranch => TaskDeliveryBranchMode::CurrentBranch,
                    };
                    delivery.set_branch_mode(next);
                }),
            ComposerWorkflowTitleMenuAction::ToggleDeliveryPush => self
                .update_workflow_git_delivery(workflow_id, |delivery| {
                    delivery.set_push(!delivery.push);
                }),
            ComposerWorkflowTitleMenuAction::ToggleDeliveryPullRequest => self
                .update_workflow_git_delivery(workflow_id, |delivery| {
                    delivery.set_pull_request(!delivery.pull_request);
                }),
        }
    }

    fn commit_manual_profile(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        update: impl FnOnce(&mut WorkflowNodeOverride),
    ) -> bool {
        let initial = difficulty_step(workflow_id, step_id)
            .then(|| self.composer_workflow_step(step_id))
            .flatten()
            .map(|step| {
                self.workflow_preview_profiles(workflow_id)
                    .launch_profile(&step)
            });
        self.update_workflow_node_override(workflow_id, step_id, |node| {
            if let Some(profile) = initial {
                node.role_selection = Some(crate::task_options::RoleSelection::Manual);
                node.harness = Some(profile.harness);
                // Only explicit efforts pin repairs. An explicit Antigravity
                // model would also reset inherited effort to the provider default.
                if profile.harness.real_kind() == HarnessKind::Codex {
                    node.model = profile.model;
                } else {
                    node.codex_service_tier = None;
                }
            }
            update(node);
        })
    }

    fn can_commit_workflow_field(&mut self, step_id: &str) -> bool {
        let workflow = &self.composer.workflow_id;
        !self
            .workflow_preview_profiles(workflow)
            .disabled(workflow, step_id)
            && self.ensure_workspace_owner("update workflow overrides")
    }

    fn commit_composer_workflow_harness_selection(
        &mut self,
        step_id: &str,
        selected: usize,
    ) -> bool {
        if !self.can_commit_workflow_field(step_id) {
            return false;
        }
        let entries = settings_harness_entries();
        if let Some(harness) = entries.get(selected).copied() {
            let workflow_id = self.composer.workflow_id.clone();
            if let Some(step) = self.composer_workflow_step(step_id) {
                let profiles = self.workflow_preview_profiles(&workflow_id);
                let profile = profiles.launch_profile(&step);
                let changed = profile.harness != harness;
                let preserve_muse_choices = harness.real_kind() == HarnessKind::Muse
                    && profiles.is_manual_step(&step)
                    && profile.harness.real_kind() == HarnessKind::Muse;
                let muse_defaults = (harness.real_kind() == HarnessKind::Muse
                    && !preserve_muse_choices)
                    .then(|| profiles.muse_selection_defaults());
                self.commit_manual_profile(&workflow_id, step_id, |override_config| {
                    if profile.harness == HarnessKind::OpenCode
                        && !override_config.follow_opencode_role
                        && (override_config.model.is_some() || override_config.effort.is_some())
                    {
                        override_config.remembered_opencode =
                            Some(crate::harness_config::OpenCodeSelection {
                                model: profile.model.unwrap_or_else(|| {
                                    crate::harness_config::DEFAULT_OPENCODE_MODEL.into()
                                }),
                                effort: profile.effort,
                            });
                    }
                    if harness == HarnessKind::OpenCode {
                        let saved = override_config.remembered_opencode.take();
                        override_config.select_opencode(saved);
                        return;
                    }
                    override_config.follow_opencode_role = false;
                    override_config.harness = Some(harness);
                    if let Some((model, effort)) = muse_defaults {
                        override_config.model = model;
                        override_config.effort = effort;
                    } else if preserve_muse_choices {
                        // Reselecting the active Muse provider keeps manual
                        // model and effort choices, including inheritance.
                    } else if changed {
                        override_config.model = None;
                        override_config.effort = None;
                    }
                    if harness.real_kind() != HarnessKind::Codex {
                        override_config.codex_service_tier = None;
                    }
                });
            }
        }
        true
    }

    fn commit_composer_workflow_model_value(&mut self, step_id: &str, model: &str) -> bool {
        if !self.can_commit_workflow_field(step_id) {
            return false;
        }
        let workflow_id = self.composer.workflow_id.clone();
        let Some(step) = self.composer_workflow_step(step_id) else {
            return false;
        };
        let profiles = self.workflow_preview_profiles(&workflow_id);
        let mut profile = profiles.picker_profile(&step);
        if matches!(
            profile.harness.real_kind(),
            HarnessKind::Muse | HarnessKind::Claude
        ) {
            let effective_model = normalized_optional_value(profile.model.as_deref());
            drop(profiles);
            let stored_model = self
                .workflow_node_override(&workflow_id, step_id)
                .and_then(|node| normalized_optional_value(node.model.as_deref()));
            let Some(selected_model) = normalized_optional_value(Some(model)) else {
                let clear_effort = stored_model.is_some();
                return self.commit_manual_profile(&workflow_id, step_id, |node| {
                    node.model = None;
                    if clear_effort {
                        node.effort = None;
                    }
                });
            };
            if stored_model.as_deref() == Some(selected_model.as_str()) {
                return self.commit_manual_profile(&workflow_id, step_id, |node| {
                    node.model = Some(selected_model);
                });
            }
            if effective_model.as_deref() == Some(selected_model.as_str()) {
                return self.commit_manual_profile(&workflow_id, step_id, |node| {
                    node.model = None;
                });
            }
            return self.commit_manual_profile(&workflow_id, step_id, |node| {
                node.model = Some(selected_model);
                node.effort = None;
            });
        }
        profile.select_model(&profiles.catalog, model);
        if profile.harness == HarnessKind::OpenCode {
            let selection = profile
                .model
                .map(|model| crate::harness_config::OpenCodeSelection {
                    model,
                    effort: profile.effort,
                });
            return self.commit_manual_profile(&workflow_id, step_id, |node| {
                node.select_opencode(selection)
            });
        }
        let inherited = profiles.role_speed(&step);
        let resolved_model = profile
            .model
            .clone()
            .or_else(|| profiles.inherited_model(&step));
        let downgrade = profiles.catalog.speed_downgrade(
            resolved_model.as_deref(),
            profile.codex_service_tier.unwrap_or_default(),
        );
        self.commit_manual_profile(&workflow_id, step_id, |override_config| {
            override_config.model = profile.model;
            if profile.harness.real_kind() == HarnessKind::Antigravity {
                override_config.effort = profile.effort;
            }
            if let Some(speed) = downgrade {
                override_config.codex_service_tier = (speed != inherited).then_some(speed);
            }
        })
    }

    fn commit_composer_workflow_effort_value(&mut self, step_id: &str, effort: &str) -> bool {
        if !self.can_commit_workflow_field(step_id) {
            return false;
        }
        let workflow_id = self.composer.workflow_id.clone();
        let profile = self
            .composer_workflow_step(step_id)
            .map(|step| self.effective_workflow_step_profile(&workflow_id, &step));
        let default_acp_effort = profile
            .as_ref()
            .is_some_and(|profile| is_default_acp_effort(profile.harness, effort));
        self.commit_manual_profile(&workflow_id, step_id, |override_config| {
            if let Some(profile) = profile
                .as_ref()
                .filter(|p| p.harness == HarnessKind::OpenCode)
            {
                override_config.select_opencode(Some(crate::harness_config::OpenCodeSelection {
                    model: profile
                        .model
                        .clone()
                        .unwrap_or_else(|| crate::harness_config::DEFAULT_OPENCODE_MODEL.into()),
                    effort: normalized_optional_value(Some(effort)).filter(|_| !default_acp_effort),
                }));
                return;
            }
            if override_config.model.is_some()
                && let Some(profile) =
                    profile.filter(|p| p.harness.real_kind() == HarnessKind::Antigravity)
            {
                override_config.model = profile.model;
            }
            override_config.effort = if default_acp_effort {
                None
            } else {
                normalized_optional_value(Some(effort))
            };
        })
    }

    fn commit_composer_workflow_approval_selection(
        &mut self,
        step_id: &str,
        selected: usize,
    ) -> bool {
        if !self.can_commit_workflow_field(step_id) {
            return false;
        }
        if let Some(policy) = self
            .workflow_approval_entries(step_id)
            .get(selected)
            .copied()
        {
            let workflow_id = self.composer.workflow_id.clone();
            self.update_workflow_node_override(&workflow_id, step_id, |override_config| {
                override_config.approval_policy = Some(policy);
            });
        }
        true
    }

    fn commit_composer_workflow_skill_selection(&mut self, step_id: &str, selected: usize) -> bool {
        if !self.can_commit_workflow_field(step_id) {
            return false;
        }
        let entries = self.workflow_skill_entries(step_id);
        if let Some(entry) = entries.get(selected).cloned() {
            let workflow_id = self.composer.workflow_id.clone();
            self.update_workflow_node_override(&workflow_id, step_id, |override_config| {
                override_config.skill = match entry.choice {
                    WorkflowSkillChoice::Default => None,
                    WorkflowSkillChoice::None => Some(StepSkillOverride::None),
                    WorkflowSkillChoice::Skill(skill) => Some(StepSkillOverride::Skill(skill)),
                };
            });
        }
        true
    }

    fn composer_workflow_model_entry_value(
        &self,
        step_id: &str,
        query: &str,
        selected_entry: usize,
    ) -> Option<String> {
        let step = self.composer_workflow_step(step_id)?;
        self.workflow_model_entries_for_query(&self.composer.workflow_id, &step, query)
            .get(selected_entry)
            .map(|entry| entry.value.clone())
    }

    fn composer_workflow_effort_entry_value(
        &self,
        step_id: &str,
        selected_entry: usize,
    ) -> Option<String> {
        let step = self.composer_workflow_step(step_id)?;
        self.workflow_effort_entries_for_step(&self.composer.workflow_id, &step)
            .get(selected_entry)
            .map(|entry| entry.value.clone())
    }

    fn restore_composer_workflow_title_menu(&mut self, step_id: String, selected: usize) {
        let entries = self.composer_workflow_title_menu_entries_for_step_id(&step_id);
        if entries.is_empty() {
            self.composer.popover = None;
            return;
        }
        self.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
            step_id,
            selected: selected.min(entries.len() - 1),
        });
    }

    pub(super) fn handle_composer_workflow_popover_mouse_commit(
        &mut self,
        hit_kind: PopoverHitKind,
    ) {
        match hit_kind {
            PopoverHitKind::ComposerWorkflowHarnessEntry(index) => {
                let Some(ComposerPopover::WorkflowHarness { step_id, .. }) =
                    self.composer.popover.clone()
                else {
                    return;
                };
                if self.commit_composer_workflow_harness_selection(&step_id, index) {
                    self.composer.popover = None;
                }
            }
            PopoverHitKind::ComposerWorkflowModelEntry(index) => {
                let Some(ComposerPopover::WorkflowModel { step_id, value, .. }) =
                    self.composer.popover.clone()
                else {
                    return;
                };
                let Some(model) = self.composer_workflow_model_entry_value(&step_id, &value, index)
                else {
                    self.composer.popover = Some(ComposerPopover::WorkflowModel {
                        step_id,
                        value,
                        selected_entry: None,
                    });
                    return;
                };
                if self.commit_composer_workflow_model_value(&step_id, &model) {
                    self.composer.popover = None;
                }
            }
            PopoverHitKind::ComposerWorkflowEffortEntry(index) => {
                let Some(ComposerPopover::WorkflowEffort { step_id, value, .. }) =
                    self.composer.popover.clone()
                else {
                    return;
                };
                let Some(effort) = self.composer_workflow_effort_entry_value(&step_id, index)
                else {
                    self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                        step_id,
                        value,
                        selected_entry: None,
                    });
                    return;
                };
                if self.commit_composer_workflow_effort_value(&step_id, &effort) {
                    self.composer.popover = None;
                }
            }
            PopoverHitKind::ComposerWorkflowSpeedEntry(index) => {
                let previous = self.composer.popover.clone();
                let Some(ComposerPopover::WorkflowSpeed { step_id, .. }) = previous.clone() else {
                    return;
                };
                let entries = self
                    .composer_workflow_step(&step_id)
                    .map(|step| self.workflow_speed_entries(&self.composer.workflow_id, &step))
                    .unwrap_or_default();
                if let Some((_, tier, true)) = entries.get(index)
                    && self.ensure_workspace_owner("update workflow overrides")
                {
                    let workflow_id = self.composer.workflow_id.clone();
                    self.update_workflow_node_override(&workflow_id, &step_id, |override_config| {
                        override_config.codex_service_tier = *tier;
                    });
                    self.composer.popover = Some(ComposerPopover::WorkflowSpeed {
                        step_id,
                        selected: index,
                    });
                } else {
                    self.composer.popover = previous;
                }
            }
            PopoverHitKind::ComposerWorkflowApprovalEntry(index) => {
                if matches!(
                    self.composer.popover,
                    Some(ComposerPopover::ChatApproval { .. })
                ) {
                    self.choose_chat_approval(index);
                    return;
                }
                let previous = self.composer.popover.clone();
                let Some(ComposerPopover::WorkflowApproval { step_id, .. }) = previous.clone()
                else {
                    return;
                };
                if self.commit_composer_workflow_approval_selection(&step_id, index) {
                    self.composer.popover = Some(ComposerPopover::WorkflowApproval {
                        step_id,
                        selected: index,
                    });
                } else {
                    self.composer.popover = previous;
                }
            }
            PopoverHitKind::ComposerWorkflowTitleMenuEntry(index) => {
                let Some(ComposerPopover::WorkflowTitleMenu { step_id, .. }) =
                    self.composer.popover.clone()
                else {
                    return;
                };
                let entries = self.composer_workflow_title_menu_entries_for_step_id(&step_id);
                let Some(entry) = entries.get(index).cloned() else {
                    self.restore_composer_workflow_title_menu(step_id, index);
                    return;
                };
                let workflow_id = self.composer.workflow_id.clone();
                let Some(step) = self.composer_workflow_step(&step_id) else {
                    return;
                };
                self.composer.popover = None;
                self.activate_composer_workflow_title_menu_action(
                    &workflow_id,
                    &step,
                    entry.action,
                );
                if self.composer.popover.is_none() {
                    self.restore_composer_workflow_title_menu(step_id, index);
                }
            }
            PopoverHitKind::ComposerWorkflowTitleMenuTrailingAction(index) => {
                let Some(ComposerPopover::WorkflowTitleMenu { step_id, .. }) =
                    self.composer.popover.clone()
                else {
                    return;
                };
                let entries = self.composer_workflow_title_menu_entries_for_step_id(&step_id);
                let action = entries
                    .get(index)
                    .and_then(|entry| entry.trailing_action.clone());
                if let Some(action) = action {
                    let workflow_id = self.composer.workflow_id.clone();
                    if let Some(step) = self.composer_workflow_step(&step_id) {
                        self.composer.popover = None;
                        self.activate_composer_workflow_title_menu_action(
                            &workflow_id,
                            &step,
                            action,
                        );
                        if self.composer.popover.is_none() {
                            self.restore_composer_workflow_title_menu(step_id, index);
                        }
                    }
                }
            }
            PopoverHitKind::ComposerWorkflowSkillEntry(index) => {
                let previous = self.composer.popover.clone();
                let Some(ComposerPopover::WorkflowSkill { step_id, .. }) = previous.clone() else {
                    return;
                };
                if self.commit_composer_workflow_skill_selection(&step_id, index) {
                    self.composer.popover = Some(ComposerPopover::WorkflowSkill {
                        step_id,
                        selected: index,
                    });
                } else {
                    self.composer.popover = previous;
                }
            }
            _ => {}
        }
    }

    fn restore_workflow_dialog_focus(&mut self, return_focus: ComposerFocus) {
        if self.composer_visible() {
            self.focus_pane = FocusPane::Composer;
        }
        self.composer.focus = return_focus;
        self.composer.reset_caret_blink();
    }

    pub(super) fn handle_composer_popover_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        let Some(popover) = self.composer.popover.take() else {
            return;
        };
        match popover {
            ComposerPopover::Difficulty(picker) => self.difficulty_key(picker, key),
            ComposerPopover::Mode { mut selected } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Down | KeyCode::Tab => {
                    selected = next_index(selected, COMPOSER_MODE_INFOS.len());
                    self.composer.popover = Some(ComposerPopover::Mode { selected });
                }
                KeyCode::Up | KeyCode::BackTab => {
                    selected = previous_index(selected, COMPOSER_MODE_INFOS.len());
                    self.composer.popover = Some(ComposerPopover::Mode { selected });
                }
                KeyCode::Enter => {
                    if !self.ensure_workspace_owner("update composer settings") {
                        self.composer.popover = Some(ComposerPopover::Mode { selected });
                        return;
                    }
                    if let Some(mode) = ComposerMode::all().nth(selected) {
                        if mode == ComposerMode::Interactive {
                            self.open_chat_draft(
                                self.composer.interactive_harness,
                                self.composer.interactive_preset,
                                0,
                            );
                        } else {
                            self.composer.mode = mode;
                            self.persist_composer_config();
                        }
                    }
                }
                _ => self.composer.popover = Some(ComposerPopover::Mode { selected }),
            },
            ComposerPopover::Target { mut selected } => {
                let len = self.composer_target_entries().len();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, len);
                        self.composer.popover = Some(ComposerPopover::Target { selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, len);
                        self.composer.popover = Some(ComposerPopover::Target { selected });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update composer settings") {
                            self.composer.popover = Some(ComposerPopover::Target { selected });
                            return;
                        }
                        match self.composer.mode {
                            ComposerMode::Workflow => {
                                if let Some(workflow) = self.workflows.get(selected) {
                                    self.composer.workflow_id = workflow.id.clone();
                                }
                            }
                            ComposerMode::Interactive => {
                                if let Some(harness) = InteractiveHarness::all().nth(selected) {
                                    self.reconcile_composer_speed();
                                    self.composer.interactive_harness = harness;
                                }
                            }
                        }
                        self.persist_composer_config();
                    }
                    _ => self.composer.popover = Some(ComposerPopover::Target { selected }),
                }
            }
            ComposerPopover::Model {
                mut value,
                mut selected_preset,
                open_effort_after_selection,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    value.pop();
                    selected_preset = None;
                    self.composer.popover = Some(ComposerPopover::Model {
                        value,
                        selected_preset,
                        open_effort_after_selection,
                    });
                }
                KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                    push_picker_typed_char(&mut value, &mut selected_preset, ch);
                    self.composer.popover = Some(ComposerPopover::Model {
                        value,
                        selected_preset,
                        open_effort_after_selection,
                    });
                }
                KeyCode::Down | KeyCode::Tab => {
                    let entries = self.composer_model_entries_for_query(&value);
                    selected_preset = next_optional_index(selected_preset, entries.len());
                    self.composer.popover = Some(ComposerPopover::Model {
                        value,
                        selected_preset,
                        open_effort_after_selection,
                    });
                }
                KeyCode::Up | KeyCode::BackTab => {
                    let entries = self.composer_model_entries_for_query(&value);
                    selected_preset = previous_optional_index(selected_preset, entries.len());
                    self.composer.popover = Some(ComposerPopover::Model {
                        value,
                        selected_preset,
                        open_effort_after_selection,
                    });
                }
                KeyCode::Enter => {
                    if !self.ensure_workspace_owner("update composer settings") {
                        self.composer.popover = Some(ComposerPopover::Model {
                            value,
                            selected_preset,
                            open_effort_after_selection,
                        });
                        return;
                    }
                    let entries = self.composer_model_entries_for_query(&value);
                    let model = selected_preset
                        .and_then(|index| entries.get(index).map(|entry| entry.value.clone()))
                        .unwrap_or(value);
                    let active_harness = self.composer.active_harness();
                    if active_harness == InteractiveHarness::Antigravity {
                        let current = self.composer_picker_config(
                            InteractiveHarness::Antigravity,
                            self.composer.interactive_preset,
                        );
                        let selected = self
                            .composer_antigravity_catalog()
                            .select_antigravity_model(
                                current.model.as_deref(),
                                current.effort.as_deref(),
                                &model,
                            );
                        if let Some(tab) = self.focused_acp_session_mut() {
                            tab.acp_edits.model.clone_from(&selected.0);
                            tab.acp_edits.effort.clone_from(&selected.1);
                        }
                        let target = self.composer.active_target_config_mut();
                        (target.model, target.effort) = selected;
                    } else if matches!(
                        active_harness,
                        InteractiveHarness::OpenCode
                            | InteractiveHarness::Copilot
                            | InteractiveHarness::Claude
                    ) {
                        let model = normalized_optional_value(Some(&model));
                        if active_harness == InteractiveHarness::OpenCode
                            && let Some(id) = &model
                        {
                            self.probe_opencode_model(id);
                        }
                        let changed_model = self
                            .composer
                            .active_target_config_mut()
                            .select_model_and_reset_effort(model.clone());
                        if let Some(tab) = self.focused_acp_session_mut() {
                            tab.acp_edits.model = model;
                            if changed_model {
                                tab.acp_edits.effort = None;
                            }
                        }
                    } else {
                        let next = normalized_optional_value(Some(&model));
                        let target = self.composer.active_target_config_mut();
                        if matches!(
                            active_harness,
                            InteractiveHarness::Muse | InteractiveHarness::Claude
                        ) && target.model != next
                        {
                            target.effort = None;
                        }
                        target.model = next;
                    }
                    self.reconcile_composer_speed();
                    self.persist_composer_config();
                    if open_effort_after_selection {
                        self.composer.popover = self.effort_popover(true);
                    }
                }
                _ => {
                    self.composer.popover = Some(ComposerPopover::Model {
                        value,
                        selected_preset,
                        open_effort_after_selection,
                    });
                }
            },
            ComposerPopover::Effort {
                mut value,
                mut selected_entry,
            } => {
                let entries = self.composer_effort_entries_for_query(&value);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Backspace => {
                        value.pop();
                        selected_entry = None;
                        self.composer.popover = Some(ComposerPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                        push_picker_typed_char(&mut value, &mut selected_entry, ch);
                        self.composer.popover = Some(ComposerPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        selected_entry = next_optional_index(selected_entry, entries.len());
                        self.composer.popover = Some(ComposerPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected_entry = previous_optional_index(selected_entry, entries.len());
                        self.composer.popover = Some(ComposerPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update composer settings") {
                            self.composer.popover = Some(ComposerPopover::Effort {
                                value,
                                selected_entry,
                            });
                            return;
                        }
                        let effort = selected_entry
                            .and_then(|index| entries.get(index).map(|entry| entry.value.clone()))
                            .unwrap_or(value);
                        let active_harness = self.composer.active_harness();
                        if active_harness == InteractiveHarness::Antigravity {
                            let catalog = self.composer_antigravity_catalog();
                            let target = self.composer.active_target_config_mut();
                            target.model = catalog
                                .antigravity_selection(
                                    target.model.as_deref(),
                                    target.effort.as_deref(),
                                )
                                .0;
                        }
                        let effort = if active_harness == InteractiveHarness::OpenCode {
                            normalized_optional_value(Some(&effort))
                                .or_else(|| Some("default".to_owned()))
                        } else {
                            normalized_optional_value(Some(&effort))
                        };
                        self.composer.active_target_config_mut().effort = effort.clone();
                        if active_harness.is_acp()
                            && let Some(tab) = self.focused_acp_session_mut()
                        {
                            tab.acp_edits.effort = effort;
                        }
                        self.save_composer_selection(true);
                    }
                    _ => {
                        self.composer.popover = Some(ComposerPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                }
            }
            ComposerPopover::ChatApproval { mut selected } => {
                let count = self.chat_approval_entries().len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => return self.choose_chat_approval(selected),
                    KeyCode::Down | KeyCode::Tab => selected = next_index(selected, count),
                    KeyCode::Up | KeyCode::BackTab => selected = previous_index(selected, count),
                    _ => {}
                }
                self.composer.popover = Some(ComposerPopover::ChatApproval { selected });
            }
            ComposerPopover::Speed { mut selected } => {
                let entries = self.composer_speed_entries();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.composer.popover = Some(ComposerPopover::Speed { selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.composer.popover = Some(ComposerPopover::Speed { selected });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update composer settings") {
                            self.composer.popover = Some(ComposerPopover::Speed { selected });
                            return;
                        }
                        if let Some((_, tier, true)) = entries.get(selected) {
                            self.composer.active_target_config_mut().codex_service_tier = *tier;
                            self.persist_composer_config();
                        } else {
                            self.composer.popover = Some(ComposerPopover::Speed { selected });
                        }
                    }
                    _ => self.composer.popover = Some(ComposerPopover::Speed { selected }),
                }
            }
            ComposerPopover::WorkflowHarness {
                step_id,
                mut selected,
            } => {
                let entries = settings_harness_entries();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowHarness { step_id, selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowHarness { step_id, selected });
                    }
                    KeyCode::Enter => {
                        if !self.commit_composer_workflow_harness_selection(&step_id, selected) {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowHarness { step_id, selected });
                        }
                    }
                    _ => {
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowHarness { step_id, selected });
                    }
                }
            }
            ComposerPopover::WorkflowModel {
                step_id,
                mut value,
                mut selected_entry,
            } => {
                let workflow_id = self.composer.workflow_id.clone();
                let entries = self
                    .composer_workflow_step(&step_id)
                    .map(|step| self.workflow_model_entries_for_query(&workflow_id, &step, &value))
                    .unwrap_or_default();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Backspace => {
                        value.pop();
                        selected_entry = None;
                        self.composer.popover = Some(ComposerPopover::WorkflowModel {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                        push_picker_typed_char(&mut value, &mut selected_entry, ch);
                        self.composer.popover = Some(ComposerPopover::WorkflowModel {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        selected_entry = next_optional_index(selected_entry, entries.len());
                        self.composer.popover = Some(ComposerPopover::WorkflowModel {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected_entry = previous_optional_index(selected_entry, entries.len());
                        self.composer.popover = Some(ComposerPopover::WorkflowModel {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update workflow overrides") {
                            self.composer.popover = Some(ComposerPopover::WorkflowModel {
                                step_id,
                                value,
                                selected_entry,
                            });
                            return;
                        }
                        let model = selected_entry
                            .and_then(|index| entries.get(index).map(|entry| entry.value.clone()))
                            .unwrap_or(value);
                        self.commit_composer_workflow_model_value(&step_id, &model);
                    }
                    _ => {
                        self.composer.popover = Some(ComposerPopover::WorkflowModel {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                }
            }
            ComposerPopover::WorkflowEffort {
                step_id,
                mut value,
                mut selected_entry,
            } => {
                let entries = self
                    .composer_workflow_step(&step_id)
                    .map(|step| {
                        self.workflow_effort_entries_for_step(&self.composer.workflow_id, &step)
                    })
                    .unwrap_or_default();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Backspace => {
                        value.pop();
                        selected_entry = None;
                        self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                        push_picker_typed_char(&mut value, &mut selected_entry, ch);
                        self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        selected_entry = next_optional_index(selected_entry, entries.len());
                        self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected_entry = previous_optional_index(selected_entry, entries.len());
                        self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update workflow overrides") {
                            self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                                step_id,
                                value,
                                selected_entry,
                            });
                            return;
                        }
                        let effort = selected_entry
                            .and_then(|index| entries.get(index).map(|entry| entry.value.clone()))
                            .unwrap_or(value);
                        self.commit_composer_workflow_effort_value(&step_id, &effort);
                    }
                    _ => {
                        self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                            step_id,
                            value,
                            selected_entry,
                        });
                    }
                }
            }
            ComposerPopover::WorkflowSpeed {
                step_id,
                mut selected,
            } => {
                let entries = self
                    .composer_workflow_step(&step_id)
                    .map(|step| self.workflow_speed_entries(&self.composer.workflow_id, &step))
                    .unwrap_or_default();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowSpeed { step_id, selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowSpeed { step_id, selected });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update workflow overrides") {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowSpeed { step_id, selected });
                            return;
                        }
                        if let Some((_, tier, true)) = entries.get(selected) {
                            let workflow_id = self.composer.workflow_id.clone();
                            self.update_workflow_node_override(
                                &workflow_id,
                                &step_id,
                                |override_config| {
                                    override_config.codex_service_tier = *tier;
                                },
                            );
                        } else {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowSpeed { step_id, selected });
                        }
                    }
                    _ => {
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowSpeed { step_id, selected });
                    }
                }
            }
            ComposerPopover::WorkflowApproval {
                step_id,
                mut selected,
            } => {
                let entries = self.workflow_approval_entries(&step_id);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowApproval { step_id, selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowApproval { step_id, selected });
                    }
                    KeyCode::Enter => {
                        if !self.commit_composer_workflow_approval_selection(&step_id, selected) {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowApproval { step_id, selected });
                        }
                    }
                    _ => {
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowApproval { step_id, selected });
                    }
                }
            }
            ComposerPopover::WorkflowTitleMenu {
                step_id,
                mut selected,
            } => {
                let entries = self.composer_workflow_title_menu_entries_for_step_id(&step_id);
                if entries.is_empty() {
                    return;
                }
                selected = selected.min(entries.len() - 1);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowTitleMenu { step_id, selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowTitleMenu { step_id, selected });
                    }
                    KeyCode::Enter => {
                        let workflow_id = self.composer.workflow_id.clone();
                        if let Some(step) = self.composer_workflow_step(&step_id)
                            && let Some(entry) = entries.get(selected).cloned()
                        {
                            let accepted = self.activate_composer_workflow_title_menu_action(
                                &workflow_id,
                                &step,
                                entry.action,
                            );
                            if !accepted && self.composer.popover.is_none() {
                                self.restore_composer_workflow_title_menu(step_id, selected);
                            }
                        }
                    }
                    KeyCode::Delete | KeyCode::Backspace => {
                        let workflow_id = self.composer.workflow_id.clone();
                        if let Some(step) = self.composer_workflow_step(&step_id)
                            && let Some(ComposerWorkflowTitleMenuAction::RemoveCommand(
                                command_index,
                            )) = entries
                                .get(selected)
                                .and_then(|entry| entry.trailing_action.clone())
                        {
                            let removed = self.remove_run_test_command_for_step(
                                &workflow_id,
                                &step.id,
                                command_index,
                            );
                            if !removed {
                                self.composer.popover =
                                    Some(ComposerPopover::WorkflowTitleMenu { step_id, selected });
                                return;
                            }
                            let next_entries =
                                self.composer_workflow_title_menu_entries_for_step_id(&step_id);
                            if !next_entries.is_empty() {
                                selected = selected.min(next_entries.len() - 1);
                                self.composer.popover =
                                    Some(ComposerPopover::WorkflowTitleMenu { step_id, selected });
                            }
                        } else {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowTitleMenu { step_id, selected });
                        }
                    }
                    _ => {
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowTitleMenu { step_id, selected });
                    }
                }
            }
            ComposerPopover::WorkflowSkill {
                step_id,
                mut selected,
            } => {
                let entries = self.workflow_skill_entries(&step_id);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowSkill { step_id, selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowSkill { step_id, selected });
                    }
                    KeyCode::Enter => {
                        if !self.commit_composer_workflow_skill_selection(&step_id, selected) {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowSkill { step_id, selected });
                        }
                    }
                    _ => {
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowSkill { step_id, selected });
                    }
                }
            }
            ComposerPopover::WorkflowProfiles {
                step_id,
                scroll,
                return_focus,
            } => {
                self.handle_composer_workflow_profiles_key(step_id, scroll, return_focus, key);
            }
            ComposerPopover::WorkflowCommand {
                step_id,
                command_index,
                mut value,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    value.pop();
                    self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                        step_id,
                        command_index,
                        value,
                    });
                }
                KeyCode::Char(ch)
                    if !ch.is_control()
                        && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) =>
                {
                    value.push(ch);
                    self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                        step_id,
                        command_index,
                        value,
                    });
                }
                KeyCode::Enter => match parse_command_line(&value) {
                    Ok(command) => {
                        if !self.ensure_workspace_owner("update run-test commands") {
                            self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                                step_id,
                                command_index,
                                value,
                            });
                            return;
                        }
                        let workflow_id = self.composer.workflow_id.clone();
                        self.set_run_test_command_for_step(
                            &workflow_id,
                            &step_id,
                            command_index,
                            command,
                        );
                    }
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                            step_id,
                            command_index,
                            value,
                        });
                    }
                },
                _ => {
                    self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                        step_id,
                        command_index,
                        value,
                    });
                }
            },
            ComposerPopover::WorkflowAddCommand { step_id, mut value } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    value.pop();
                    self.composer.popover =
                        Some(ComposerPopover::WorkflowAddCommand { step_id, value });
                }
                KeyCode::Char(ch)
                    if !ch.is_control()
                        && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) =>
                {
                    value.push(ch);
                    self.composer.popover =
                        Some(ComposerPopover::WorkflowAddCommand { step_id, value });
                }
                KeyCode::Enter => match parse_command_line(&value) {
                    Ok(command) => {
                        if !self.ensure_workspace_owner("update run-test commands") {
                            self.composer.popover =
                                Some(ComposerPopover::WorkflowAddCommand { step_id, value });
                            return;
                        }
                        let workflow_id = self.composer.workflow_id.clone();
                        self.add_run_test_command_for_step(&workflow_id, &step_id, command);
                    }
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        self.composer.popover =
                            Some(ComposerPopover::WorkflowAddCommand { step_id, value });
                    }
                },
                _ => {
                    self.composer.popover =
                        Some(ComposerPopover::WorkflowAddCommand { step_id, value });
                }
            },
        }
    }

    fn handle_composer_popover_paste(&mut self, text: &str) {
        let text = normalize_single_line_paste(text);
        let Some(popover) = self.composer.popover.take() else {
            return;
        };
        match popover {
            ComposerPopover::Model {
                mut value,
                mut selected_preset,
                open_effort_after_selection,
            } => {
                push_picker_pasted_text(&mut value, &mut selected_preset, &text);
                self.composer.popover = Some(ComposerPopover::Model {
                    value,
                    selected_preset,
                    open_effort_after_selection,
                });
            }
            ComposerPopover::Effort {
                mut value,
                mut selected_entry,
            } => {
                push_picker_pasted_text(&mut value, &mut selected_entry, &text);
                self.composer.popover = Some(ComposerPopover::Effort {
                    value,
                    selected_entry,
                });
            }
            ComposerPopover::WorkflowModel {
                step_id,
                mut value,
                mut selected_entry,
            } => {
                push_picker_pasted_text(&mut value, &mut selected_entry, &text);
                self.composer.popover = Some(ComposerPopover::WorkflowModel {
                    step_id,
                    value,
                    selected_entry,
                });
            }
            ComposerPopover::WorkflowEffort {
                step_id,
                mut value,
                mut selected_entry,
            } => {
                push_picker_pasted_text(&mut value, &mut selected_entry, &text);
                self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                    step_id,
                    value,
                    selected_entry,
                });
            }
            ComposerPopover::WorkflowCommand {
                step_id,
                command_index,
                mut value,
            } => {
                value.push_str(&text);
                self.composer.popover = Some(ComposerPopover::WorkflowCommand {
                    step_id,
                    command_index,
                    value,
                });
            }
            ComposerPopover::WorkflowAddCommand { step_id, mut value } => {
                value.push_str(&text);
                self.composer.popover =
                    Some(ComposerPopover::WorkflowAddCommand { step_id, value });
            }
            other => {
                self.composer.popover = Some(other);
            }
        }
    }

    pub(super) fn handle_composer_mouse_down(&mut self, column: u16, row: u16) {
        if let Some(hit) = self
            .layout
            .composer_workflow_collapse_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
        {
            self.toggle_workflow_step_expanded(&hit.workflow_id, &hit.step_id);
            return;
        }
        self.composer.workflow_preview_reveal_step = None;
        let previous_focus = self.composer.focus;
        self.composer.reset_selection_preferred_column();
        if point_in_area(self.layout.composer_toggle, column, row) {
            self.set_shared_composer_expanded(!self.shared_composer_expanded);
            return;
        }
        if !self.composer_visible() && !point_in_area(self.layout.commit_cancel, column, row) {
            return;
        }
        if self.dashboard_composer_busy() {
            if point_in_area(self.layout.commit_cancel, column, row) {
                self.cancel_commit_generation();
            } else {
                self.focus_pane = FocusPane::Composer;
            }
            return;
        }
        self.focus_pane = FocusPane::Composer;
        self.composer.popover = None;
        if let Some(hit) = self
            .layout
            .composer_workflow_profile_hits
            .iter()
            .find(|hit| {
                hit.workflow_id == self.composer.workflow_id && point_in_rect(column, row, hit.area)
            })
            .cloned()
        {
            self.composer.slash_completion = None;
            self.composer.file_completion = None;
            self.composer.clear_selection();
            match hit.action {
                ComposerWorkflowProfileAction::OpenProfiles => {
                    self.open_composer_workflow_profiles_dialog_with_focus(
                        &hit.step_id,
                        previous_focus,
                    );
                }
                ComposerWorkflowProfileAction::RestoreProfiles => {
                    self.restore_composer_workflow_step_profiles(&hit.workflow_id, &hit.step_id);
                }
            }
            self.composer.reset_caret_blink();
            return;
        }
        if let Some(hit) = self
            .layout
            .composer_control_hits
            .iter()
            .find(|hit| hit.y == row && column >= hit.x_start && column <= hit.x_end)
            .cloned()
        {
            self.composer.slash_completion = None;
            self.composer.file_completion = None;
            self.composer.clear_selection();
            self.composer.focus = composer_focus_for_chip(hit.control);
            self.open_composer_popover_for_focus();
        } else if let Some(hit) = self
            .layout
            .composer_workflow_field_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
        {
            self.composer.slash_completion = None;
            self.composer.file_completion = None;
            self.composer.clear_selection();
            if hit.field != ComposerWorkflowField::Difficulty {
                self.composer.focus = ComposerFocus::Prompt;
            }
            self.open_composer_workflow_field(hit);
        } else if let Some(hit) = self
            .layout
            .composer_workflow_title_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
        {
            self.composer.slash_completion = None;
            self.composer.file_completion = None;
            self.composer.clear_selection();
            self.composer.focus = ComposerFocus::Prompt;
            self.open_composer_workflow_title_menu(hit);
        } else {
            self.composer.focus = ComposerFocus::Prompt;
            if let Some(position) = self.composer_prompt_mouse_position(column, row) {
                let target = position
                    .selection_target
                    .unwrap_or((position.raw_cursor, position.raw_cursor));
                let double_click = self.record_click(ClickTarget::ComposerPrompt {
                    start: target.0,
                    end: target.1,
                });
                if double_click {
                    if target.0 < target.1 {
                        self.composer.select_range(target.0, target.1);
                        self.composer.slash_completion = None;
                        self.composer.file_completion = None;
                    } else {
                        self.composer.cursor = position.raw_cursor;
                        self.composer.clear_selection();
                    }
                } else {
                    self.composer.cursor = position.raw_cursor;
                    self.composer.begin_selection_drag(position.raw_cursor);
                    self.refresh_slash_completion(true);
                    self.refresh_file_completion(true);
                }
            } else {
                self.composer.clear_selection();
                self.refresh_slash_completion(true);
                self.refresh_file_completion(true);
            }
        }
        self.composer.reset_caret_blink();
    }

    pub(super) fn handle_composer_mouse_drag(&mut self, column: u16, row: u16) -> bool {
        if !self
            .composer
            .selection
            .as_ref()
            .is_some_and(|selection| selection.dragging)
        {
            return false;
        }
        self.composer.reset_selection_preferred_column();
        let Some(raw_cursor) = self.composer_prompt_drag_raw_cursor(column, row) else {
            return false;
        };
        self.composer.update_selection_focus(raw_cursor);
        if self.composer.selection_range().is_some() {
            self.composer.slash_completion = None;
            self.composer.file_completion = None;
        }
        self.composer.reset_caret_blink();
        true
    }

    pub(super) fn finish_composer_selection_drag(&mut self) {
        self.composer.finish_selection_drag();
    }

    fn composer_prompt_mouse_position(
        &mut self,
        column: u16,
        row: u16,
    ) -> Option<ComposerPromptMousePosition> {
        let prompt_area = self.layout.composer_prompt?;
        if !point_in_rect(column, row, prompt_area) {
            return None;
        }
        let prompt_width =
            usize::from(prompt_area.width).saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH);
        let raw_cursor = self.composer_render_cursor();
        let prompt_render = self.composer_prompt_render_data(prompt_width);
        let display_cursor = prompt_render
            .display_model
            .display_cursor_for_raw(&self.composer.prompt, raw_cursor);
        let viewport = composer_prompt_viewport_from_visual_rows(
            &prompt_render.display_model.text,
            &prompt_render.visual_rows,
            display_cursor,
            usize::from(prompt_area.height),
            true,
        );
        let viewport_row = usize::from(row.saturating_sub(prompt_area.y));
        let prompt_x = prompt_area
            .x
            .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
        let column = usize::from(column.saturating_sub(prompt_x));
        let display_cursor = composer_cursor_for_click(
            &prompt_render.display_model.text,
            &viewport,
            viewport_row,
            column,
        );
        let raw_cursor = prompt_render
            .display_model
            .raw_cursor_for_display(display_cursor);
        let selection_target = composer_display_index_for_click_char(
            &prompt_render.display_model.text,
            &viewport,
            viewport_row,
            column,
        )
        .and_then(|display_index| {
            composer_prompt_selection_target_for_display_index(
                &prompt_render.display_model,
                display_index,
            )
        });
        Some(ComposerPromptMousePosition {
            raw_cursor,
            selection_target,
        })
    }

    fn composer_prompt_drag_raw_cursor(&mut self, column: u16, row: u16) -> Option<usize> {
        let prompt_area = self.layout.composer_prompt?;
        let prompt_width =
            usize::from(prompt_area.width).saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH);
        let raw_focus = self
            .composer
            .selection
            .as_ref()
            .map_or(self.composer.cursor, |selection| selection.focus);
        let prompt_render = self.composer_prompt_render_data(prompt_width);
        let display_focus = prompt_render
            .display_model
            .display_cursor_for_raw(&self.composer.prompt, raw_focus);
        let prompt_x = prompt_area
            .x
            .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
        let column = usize::from(column.saturating_sub(prompt_x));

        let display_cursor =
            if row >= prompt_area.y && row < prompt_area.y.saturating_add(prompt_area.height) {
                let viewport = composer_prompt_viewport_from_visual_rows(
                    &prompt_render.display_model.text,
                    &prompt_render.visual_rows,
                    display_focus,
                    usize::from(prompt_area.height),
                    true,
                );
                composer_cursor_for_click(
                    &prompt_render.display_model.text,
                    &viewport,
                    usize::from(row.saturating_sub(prompt_area.y)),
                    column,
                )
            } else {
                let (current_row, _) =
                    cursor_visual_position(&prompt_render.visual_rows, display_focus);
                let target_row = if row < prompt_area.y {
                    current_row.saturating_sub(1)
                } else {
                    current_row
                        .saturating_add(1)
                        .min(prompt_render.visual_rows.len().saturating_sub(1))
                };
                composer_cursor_for_visual_row_column(
                    &prompt_render.display_model.text,
                    &prompt_render.visual_rows,
                    target_row,
                    column,
                )
            };

        Some(
            prompt_render
                .display_model
                .raw_cursor_for_display(display_cursor),
        )
    }

    fn open_composer_workflow_title_menu(&mut self, hit: ComposerWorkflowTitleHit) {
        let Some(step) = self.composer_workflow_step(&hit.step_id) else {
            return;
        };
        if self
            .workflow_preview_profiles(&hit.workflow_id)
            .disabled(&hit.workflow_id, &step.id)
        {
            return;
        }
        if self
            .composer_workflow_title_menu_entries(&hit.workflow_id, &step)
            .is_empty()
        {
            return;
        }
        self.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
            step_id: hit.step_id,
            selected: 0,
        });
    }

    fn open_composer_workflow_field(&mut self, hit: ComposerWorkflowFieldHit) {
        if hit.workflow_id != self.composer.workflow_id {
            return;
        }
        let Some(step) = self
            .workflow_graph_for_id(&hit.workflow_id)
            .ok()
            .and_then(|graph| graph.step(&hit.step_id).cloned())
        else {
            return;
        };
        if hit.field != ComposerWorkflowField::Difficulty
            && self
                .workflow_preview_profiles(&hit.workflow_id)
                .disabled(&hit.workflow_id, &step.id)
        {
            return;
        }
        match hit.field {
            ComposerWorkflowField::Difficulty => self.open_difficulty(&hit.step_id),
            ComposerWorkflowField::Automation => {
                self.toggle_workflow_automation(&hit.workflow_id, &step);
            }
            ComposerWorkflowField::Harness => {
                let profile = self.effective_workflow_step_profile(&hit.workflow_id, &step);
                let selected = settings_harness_entries()
                    .iter()
                    .position(|harness| *harness == profile.harness)
                    .unwrap_or(0);
                self.composer.popover = Some(ComposerPopover::WorkflowHarness {
                    step_id: hit.step_id,
                    selected,
                });
            }
            ComposerWorkflowField::Model => {
                let value = self
                    .workflow_preview_profiles(&hit.workflow_id)
                    .picker_profile(&step)
                    .model
                    .unwrap_or_default();
                let entries =
                    self.workflow_model_entries_for_query(&hit.workflow_id, &step, &value);
                let selected_entry = matching_picker_entry(&value, &entries);
                self.composer.popover = Some(ComposerPopover::WorkflowModel {
                    step_id: hit.step_id,
                    value,
                    selected_entry,
                });
            }
            ComposerWorkflowField::Effort => {
                let profile = self
                    .workflow_preview_profiles(&hit.workflow_id)
                    .picker_profile(&step);
                let value = effort_picker_value(profile.harness, profile.effort.as_deref());
                let entries = self.workflow_effort_entries_for_step(&hit.workflow_id, &step);
                let selected_entry = matching_picker_entry(&value, &entries);
                self.composer.popover = Some(ComposerPopover::WorkflowEffort {
                    step_id: hit.step_id,
                    value,
                    selected_entry,
                });
            }
        }
    }

    fn submit_composer(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if self.focused_ask().is_some() {
            if !self.ensure_workspace_owner("send an Ask follow-up") {
                return Ok(false);
            }
            if slash_command_line(&self.composer.prompt).is_some() {
                return self.submit_slash_command(app_tx, log_tx);
            }
            self.submit_interactive_composer(app_tx)?;
            return Ok(false);
        }
        if slash_command_line(&self.composer.prompt).is_some() {
            return self.submit_slash_command(app_tx, log_tx);
        }
        if self.focused_codex_session_embeds_composer() {
            self.composer.mode = ComposerMode::Interactive;
            if let Some(MainTabKind::CodexSession(s)) = self.active_pane_tab().map(|t| &t.kind) {
                self.composer.interactive_harness = s.harness;
            }
            self.submit_interactive_composer(app_tx)?;
            return Ok(false);
        }
        match self.composer.mode {
            ComposerMode::Workflow => {
                self.submit_workflow_composer(app_tx, log_tx)?;
                Ok(false)
            }
            ComposerMode::Interactive => {
                self.submit_interactive_composer(app_tx)?;
                Ok(false)
            }
        }
    }

    pub(super) fn set_chat_preset(&mut self, preset: InteractivePreset) {
        if self.composer.interactive_preset != preset
            && let Some(id) = self.active_pane_tab_id()
            && let Some(tab) = self.codex_session_tab_mut_by_id(id)
        {
            tab.proposal = None;
        }
        self.composer.interactive_preset = preset;
        if self.focused_ask().is_none()
            && let Some((_, dashboard)) = &mut self.chat_composer
        {
            dashboard.interactive_preset = preset;
        }
    }

    fn select_chat_mode(&mut self, preset: InteractivePreset, standalone: bool) -> bool {
        if !self.ensure_workspace_owner("update composer selection") {
            return false;
        }
        if preset == InteractivePreset::Review {
            self.open_review();
            return true;
        }
        self.set_chat_preset(preset);
        self.composer.focus = ComposerFocus::Prompt;
        self.focus_pane = FocusPane::Composer;
        self.composer.slash_completion = None;
        self.persist_composer_config();
        if standalone {
            self.record_history_entry(format!("/{}", preset.id()));
            self.composer.clear_prompt();
            self.reset_file_mention_candidate_refresh_session();
            self.composer.file_completion = None;
            self.error_message = None;
        }
        true
    }

    pub(in crate::tui) fn submit_slash_command(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if self.focused_ask().is_some() {
            let harness = self.composer.interactive_harness;
            match slash_command_line(&self.composer.prompt).map(split_slash_command_line) {
                Some(("/attach", query)) if harness.supports_text_files() => {
                    let query = query.trim().to_owned();
                    self.pick_attachment(&query, app_tx);
                    return Ok(false);
                }
                Some(("/fresh", prompt)) if harness == InteractiveHarness::Claude => {
                    if prompt.trim().is_empty() {
                        self.error_message =
                            Some("Use /fresh <question> in a Claude Code Ask chat.".into());
                        return Ok(false);
                    }
                }
                Some(("/plan" | "/default" | "/model" | "/effort", _)) => {}
                _ => {
                    self.error_message = Some("Command unavailable in read-only Ask chats".into());
                    return Ok(false);
                }
            }
        }
        if let Some(line) = slash_command_line(&self.composer.prompt) {
            let line = line.to_owned();
            let draft = self.draft_command(&line);
            if let Some(DraftCommand::Inline(mode)) = draft {
                let standalone = mode.rest.is_empty();
                if mode.preset == InteractivePreset::Review && !standalone {
                    if !self.ensure_workspace_owner("start review") {
                        return Ok(false);
                    }
                    self.submit_interactive_launch(
                        mode.skill.map(str::to_owned),
                        mode.prompt,
                        app_tx,
                        SubmissionIntent::Review(ReviewTarget::Custom),
                    )?;
                } else if self.select_chat_mode(mode.preset, standalone) && !standalone {
                    self.submit_interactive_launch(
                        mode.skill.map(str::to_owned),
                        mode.prompt,
                        app_tx,
                        SubmissionIntent::Queue,
                    )?;
                }
                return Ok(false);
            }
            let (token, rest) = split_slash_command_line(&line);
            if self.composer.interactive_harness == InteractiveHarness::Muse
                && self.composer.mode == ComposerMode::Interactive
                && token == "/fork"
            {
                self.fork_chat(app_tx)?;
                return Ok(false);
            }
            if matches!(
                self.composer.interactive_harness,
                InteractiveHarness::OpenCode | InteractiveHarness::Claude
            ) && self.composer.mode == ComposerMode::Interactive
            {
                match token {
                    "/agent"
                        if self.composer.interactive_harness == InteractiveHarness::OpenCode
                            && self.focused_ask().is_none() =>
                    {
                        self.pick_agent();
                        return Ok(false);
                    }
                    "/attach" => {
                        self.pick_attachment(rest.trim(), app_tx);
                        return Ok(false);
                    }
                    "/provider" if self.focused_ask().is_none() => {
                        self.submit_provider_command(rest, app_tx)?;
                        return Ok(false);
                    }
                    "/fork"
                        if self.composer.interactive_harness == InteractiveHarness::OpenCode =>
                    {
                        self.fork_chat(app_tx)?;
                        return Ok(false);
                    }
                    _ => {}
                }
            }
            if self.chat_modes_enabled()
                && let Some((_, _, picker)) =
                    CHAT_PICKERS.into_iter().find(|(name, ..)| *name == token)
            {
                self.open_chat_picker(picker);
                return Ok(false);
            }
            if self.focused_chat().is_some() && token == "/clear" {
                if rest.trim().is_empty() {
                    let background = self.focused_chat().is_some_and(|chat| {
                        chat.harness == InteractiveHarness::Muse
                            && chat.active_turn_generation.is_none()
                            && crate::tui::codex_session::muse_background_active(chat)
                    });
                    if background {
                        let tab_id = self.active_pane_tab_id().unwrap_or_default();
                        let (title, work) = self.focused_chat().map_or_else(
                            || ("Muse".to_owned(), "background work".to_owned()),
                            |chat| {
                                (
                                    chat.title.clone(),
                                    crate::tui::codex_session::muse_background_work_description(
                                        chat,
                                    ),
                                )
                            },
                        );
                        self.confirmation = Some((
                            format!(
                                "Clear and replace Muse chat '{title}'? Detaching Muse cancels {work} and its managed commands; the session resumes later."
                            ),
                            ConfirmAction::ClearMuseChat { tab_id },
                        ));
                    } else {
                        let tab_id = self.active_pane_tab_id().unwrap_or_default();
                        if let Some(worker) = self.take_muse_worker_for_replacement(tab_id) {
                            self.shutdown_muse_worker(worker);
                        }
                        self.clear_chat_in_place();
                    }
                } else {
                    self.error_message = Some("Use /clear without arguments.".into());
                }
                return Ok(false);
            }
            let command = match draft {
                Some(DraftCommand::Session(intent)) => {
                    self.submit_interactive_launch(None, rest.trim(), app_tx, intent)?;
                    return Ok(false);
                }
                Some(DraftCommand::Known(command)) => Some(command),
                _ => None,
            };
            if let Some(session) = self.focused_acp_session() {
                let acp_harness = session.harness;
                if command.is_none()
                    && let Some(command_name) = token.strip_prefix('/')
                    && session.acp_settings.as_ref().is_some_and(|s| {
                        s.available_commands()
                            .iter()
                            .any(|(name, _)| name == command_name)
                    })
                {
                    self.composer.mode = ComposerMode::Interactive;
                    self.composer.interactive_harness = acp_harness;
                    if matches!(
                        acp_harness,
                        InteractiveHarness::OpenCode | InteractiveHarness::Claude
                    ) {
                        self.submit_provider_command(&line, app_tx)?;
                    } else {
                        self.submit_interactive_composer(app_tx)?;
                    }
                    return Ok(false);
                }
            }
            if self.focused_chat().is_some()
                && !matches!(token, "/quit" | "/exit")
                && !command
                    .as_ref()
                    .is_some_and(|c| self.chat_command_allowed(c))
            {
                self.error_message = Some(format!("{token} is unavailable in this chat"));
                return Ok(false);
            }
            if !self.composer.image_attachments.is_empty()
                && slash_command_rejects_image_attachments(token)
            {
                self.error_message = Some(format!("{token} does not accept image attachments"));
                return Ok(false);
            }
            if let Some(command) = command {
                if self.apply_slash_selector_command(&command) {
                    return Ok(false);
                }
                if let SlashCommandKind::Skill { skill } = command.kind {
                    self.submit_interactive_skill_command(skill, rest.trim_start(), app_tx)?;
                    return Ok(false);
                }
            }
            if matches!(token, "/exit" | "/quit") {
                if self.focused_chat().is_some() {
                    self.record_composer_prompt_history();
                }
                self.composer.clear_prompt();
                self.reset_file_mention_candidate_refresh_session();
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.composer.reset_caret_blink();
                return Ok(self.request_quit());
            }
            if token == "/audit-codebase" {
                if let Err(error) = self.submit_audit_codebase_command(rest.trim_start(), app_tx) {
                    self.error_message = Some(format!("{error:#}"));
                }
                return Ok(false);
            }
            if token == "/for-each" {
                if let Err(error) = self.submit_for_each_command(rest.trim_start(), app_tx) {
                    self.error_message = Some(format!("{error:#}"));
                }
                return Ok(false);
            }
            if token == "/backlog" {
                if let Err(error) = self.submit_backlog_slash_command(rest, app_tx) {
                    self.error_message = Some(format!("{error:#}"));
                }
                return Ok(false);
            }
            if token == "/suggest-features" {
                if let Err(error) = self.submit_suggest_features_command(rest.trim_start(), app_tx)
                {
                    self.error_message = Some(format!("{error:#}"));
                }
                return Ok(false);
            }
            if token == "/git" {
                if !self.ensure_workspace_owner("queue git commands") {
                    return Ok(false);
                }
                let args = match parse_git_args(rest.trim_start()) {
                    Ok(args) => args,
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        return Ok(false);
                    }
                };
                let parsed = parse_git_queue_command(args);
                let git_base = self.git_base_dir().to_path_buf();
                match enqueue_priority_git_command_with_stage_all(
                    &git_base,
                    parsed.args,
                    parsed.queue_commit,
                    parsed.stage_all,
                ) {
                    Ok(item_id) => {
                        self.status_message = Some(format!("queued git item {item_id}"));
                        self.refresh_queue();
                        self.start_queue_worker_if_needed(app_tx);
                    }
                    Err(error) => self.error_message = Some(format!("{error:#}")),
                }
                self.composer.clear_prompt();
                self.reset_file_mention_candidate_refresh_session();
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.composer.reset_caret_blink();
                return Ok(false);
            }
            if token == "/serial" {
                self.submit_serial_workflow_slash_command(rest.trim_start(), app_tx, log_tx)?;
                return Ok(false);
            }
        }
        let spec = match slash_command_spec(&self.composer.prompt) {
            Ok(Some(spec)) => spec,
            Ok(None) => return Ok(false),
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return Ok(false);
            }
        };
        if let Err(error) = self.open_process_tab(spec, app_tx) {
            self.error_message = Some(format!("terminal launch failed: {error:#}"));
            return Ok(false);
        }
        self.composer.clear_prompt();
        self.reset_file_mention_candidate_refresh_session();
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.reset_caret_blink();
        Ok(false)
    }

    fn submit_workflow_composer(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        let (depends_on, prompt) = parse_leading_dependencies(&self.composer.prompt);
        let Some(task) = self.composer_submission_prompt(&prompt)? else {
            self.error_message = Some("task is required".to_owned());
            return Ok(());
        };
        let workflow_id = self.composer.workflow_id.clone();
        let options = self
            .workflow_composer_run_options()
            .with_depends_on(depends_on);
        let input = WorkflowInput {
            user_prompt: task,
            target: Utf8PathBuf::from(self.target_input.trim()),
            input: None,
            image_attachments: Vec::new(),
        };
        let registry = built_in_registry()?;
        let graph = registry.require(&workflow_id)?.graph(&input)?;
        if !self.validate_workflow_image_capability_preflight(&input.target, &graph, &options) {
            return Ok(());
        }
        self.launch_start_run(workflow_id, input, None, options, app_tx, log_tx);
        Ok(())
    }

    fn submit_serial_workflow_slash_command(
        &mut self,
        prompt: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        let (depends_on, prompt) = parse_leading_dependencies(prompt);
        let Some(task) = self.composer_submission_prompt(&prompt)? else {
            self.error_message = Some("task is required".to_owned());
            return Ok(());
        };
        let workflow_id = self.composer.workflow_id.clone();
        let options = self
            .workflow_options(&workflow_id)
            .with_serial(true)
            .with_depends_on(depends_on);
        let input = WorkflowInput {
            user_prompt: task,
            target: Utf8PathBuf::from(self.target_input.trim()),
            input: None,
            image_attachments: Vec::new(),
        };
        let registry = built_in_registry()?;
        let graph = registry.require(&workflow_id)?.graph(&input)?;
        if !self.validate_workflow_image_capability_preflight(&input.target, &graph, &options) {
            return Ok(());
        }
        self.launch_start_run(workflow_id, input, None, options, app_tx, log_tx);
        Ok(())
    }

    pub(super) fn submit_for_each_command(
        &mut self,
        raw_args: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if self.composer.mode != ComposerMode::Workflow {
            self.error_message = Some("/for-each is only available in workflow mode".to_owned());
            return Ok(());
        }

        let (depends_on, args) = parse_leading_dependencies(raw_args);
        let command = parse_for_each_command(&args)?;
        let batch_id = Uuid::new_v4();
        let workflow_id = self.composer.workflow_id.clone();
        let target = Utf8PathBuf::from(self.target_input.trim());
        let options = self
            .workflow_composer_run_options()
            .with_depends_on(depends_on);

        if workflow_id == "ask"
            && let Some(scope) = self.ask_launch_consent(&target, &options)?
        {
            self.confirm_ask_trust(scope, opencode::AskAction::ForEach(raw_args.to_owned()));
            return Ok(());
        }
        match command.source {
            ForEachCommandSource::Literal(items) => {
                let batch = ForEachResolvedBatch {
                    batch_id,
                    workflow_id,
                    target,
                    options,
                    source: ForEachSource::Literal,
                    items,
                    prompt_template: command.prompt_template,
                    serial: command.serial,
                    max_items: command.max_items,
                };
                self.resolve_for_each_batch_or_confirm(batch, Some(app_tx))?;
            }
            ForEachCommandSource::Prompt(source_prompt) => {
                self.launch_for_each_extractor(
                    ForEachExtractorRequest {
                        batch_id,
                        workflow_id,
                        target,
                        options,
                        source_prompt,
                        prompt_template: command.prompt_template,
                        serial: command.serial,
                        max_items: command.max_items,
                    },
                    app_tx,
                )?;
            }
        }

        self.clear_submitted_composer_prompt();
        Ok(())
    }

    pub(super) fn submit_audit_codebase_command(
        &mut self,
        args: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if self.composer.mode != ComposerMode::Workflow {
            self.error_message =
                Some("/audit-codebase is only available in workflow mode".to_owned());
            return Ok(());
        }

        let command = parse_audit_codebase_command(args)?;
        let selected_workflow_id = self.composer.workflow_id.clone();
        let selected_workflow_options = self
            .workflow_composer_run_options()
            .with_depends_on(command.depends_on.clone());
        let request = AuditCodebaseExtractorRequest {
            target: Utf8PathBuf::from(self.target_input.trim()),
            options: self
                .workflow_options("ask")
                .with_depends_on(command.depends_on),
            focus: command.focus,
            deep: command.deep,
            max_modules: command.max_modules,
            yes: command.yes,
            findings_action: command.findings_action,
            min_severity: command.min_severity,
            selected_workflow_id,
            selected_workflow_options,
        };

        if let Some(scope) = self.ask_launch_consent(&request.target, &request.options)? {
            self.confirm_ask_trust(scope, opencode::AskAction::Audit(args.to_owned()));
            return Ok(());
        }
        self.launch_audit_codebase_modules(request, app_tx)?;
        self.clear_submitted_composer_prompt();
        Ok(())
    }

    fn submit_backlog_slash_command(
        &mut self,
        args: &str,
        _app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let (depends_on, prompt) = parse_leading_dependencies(args);
        let prompt = if prompt.trim().is_empty() && !self.composer.image_attachments.is_empty() {
            PromptCatalog::load_from_owner(&self.state_dir)?.render(
                "tui.image_only_fallback",
                None,
                &crate::prompt_catalog::PromptValues::new(),
            )?
        } else {
            prompt
        };
        if prompt.trim().is_empty() && self.composer.image_attachments.is_empty() {
            self.composer.clear_prompt();
            self.reset_file_mention_candidate_refresh_session();
            self.composer.slash_completion = None;
            self.composer.file_completion = None;
            self.reveal_side_panel(SidePanel::Backlog);
            return Ok(());
        }
        if self.composer.mode != ComposerMode::Workflow {
            self.error_message = Some("/backlog add is only available in workflow mode".to_owned());
            return Ok(());
        }
        if !self.ensure_workspace_owner("add backlog items") {
            return Ok(());
        }

        let workflow_id = self.composer.workflow_id.clone();
        let item = add_backlog_item(
            &self.state_dir,
            prompt,
            workflow_id,
            depends_on,
            &self.composer.image_attachments,
        )?;
        self.refresh_backlog();
        if let Some(index) = self
            .backlog_items
            .iter()
            .position(|existing| existing.id == item.id)
        {
            self.backlog_selected_line = index;
            self.backlog_scroll = index;
        }
        self.clear_submitted_composer_prompt();
        self.reveal_side_panel(SidePanel::Backlog);
        self.status_message = Some("added backlog item".to_owned());
        Ok(())
    }

    fn submit_suggest_features_command(
        &mut self,
        focus_prompt: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if self.composer.mode != ComposerMode::Workflow {
            self.error_message =
                Some("/suggest-features is only available in workflow mode".to_owned());
            return Ok(());
        }

        self.launch_feature_suggestions(focus_prompt.trim().to_owned(), app_tx)?;
        self.clear_submitted_composer_prompt();
        Ok(())
    }

    fn launch_for_each_extractor(
        &mut self,
        request: ForEachExtractorRequest,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("launch /for-each item extractors") {
            bail!("passive TUI cannot launch /for-each item extractors");
        }
        let workflow_id = FOR_EACH_EXTRACTOR_WORKFLOW_ID.to_owned();
        let input = WorkflowInput {
            user_prompt: request.source_prompt.clone(),
            target: request.target.clone(),
            input: Some(serde_json::json!({
                "for_each": {
                    "batch_id": request.batch_id.to_string(),
                    "workflow_id": request.workflow_id.clone(),
                    "source": "from_prompt",
                    "serial": request.serial,
                    "max_items": request.max_items,
                    "prompt_template": request.prompt_template.clone(),
                }
            })),
            image_attachments: Vec::new(),
        };
        let options =
            TaskOptions::default().with_depends_on(request.options.depends_on().iter().copied());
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
            self.status_message = Some(format!("/for-each item extractor {task_id} blocked"));
            return Ok(());
        }
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), input.clone(), 1, options);
        self.pending_for_each_extractors.insert(task_id, request);
        if let Err(error) = self.enqueue_prepared_task(
            outcome,
            workflow_id,
            Some(input.user_prompt),
            None,
            false,
            true,
            &manifest,
            app_tx,
        ) {
            self.pending_for_each_extractors.remove(&task_id);
            return Err(error);
        }
        self.status_message = Some(format!("/for-each item extractor queued as {task_id}"));
        Ok(())
    }

    fn launch_feature_suggestions(
        &mut self,
        focus_prompt: String,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("launch /suggest-features tasks") {
            bail!("passive TUI cannot launch /suggest-features tasks");
        }
        let workflow_id = SUGGEST_FEATURES_WORKFLOW_ID.to_owned();
        let selected_workflow_id = self.composer.workflow_id.clone();
        let input = WorkflowInput {
            user_prompt: focus_prompt.clone(),
            target: Utf8PathBuf::from(self.target_input.trim()),
            input: Some(serde_json::json!({
                "suggest_features": {
                    "selected_workflow_id": selected_workflow_id,
                    "focus_prompt": focus_prompt,
                }
            })),
            image_attachments: Vec::new(),
        };
        let options = TaskOptions::default();
        let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                &workflow_id,
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )?;
        let task_id = outcome.task_id;
        ArtifactStore::find_from(&self.state_dir, task_id)?
            .set_favorite(true)
            .with_context(|| format!("favoriting /suggest-features task {task_id}"))?;
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            self.status_message = Some(format!("/suggest-features task {task_id} blocked"));
            return Ok(());
        }
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), input.clone(), 1, options);
        self.pending_feature_suggestions.insert(task_id);
        if let Err(error) = self.enqueue_prepared_task(
            outcome,
            workflow_id,
            Some(input.user_prompt),
            None,
            false,
            true,
            &manifest,
            app_tx,
        ) {
            self.pending_feature_suggestions.remove(&task_id);
            return Err(error);
        }
        self.status_message = Some(format!("/suggest-features queued as {task_id}"));
        Ok(())
    }

    fn launch_audit_codebase_modules(
        &mut self,
        request: AuditCodebaseExtractorRequest,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("launch /audit-codebase extractors") {
            bail!("passive TUI cannot launch /audit-codebase extractors");
        }
        let workflow_id = AUDIT_CODEBASE_MODULES_WORKFLOW_ID.to_owned();
        let mut audit_input = serde_json::json!({
            "focus": &request.focus,
            "deep": request.deep,
            "max_modules": request.max_modules,
            "findings_action": request.findings_action.as_str(),
            "selected_workflow_id": &request.selected_workflow_id,
        });
        add_audit_min_severity(&mut audit_input, request.min_severity);
        let input = WorkflowInput {
            user_prompt: request.focus.clone(),
            target: request.target.clone(),
            input: Some(serde_json::json!({
                "audit_codebase": audit_input
            })),
            image_attachments: Vec::new(),
        };
        let options =
            TaskOptions::default().with_depends_on(request.options.depends_on().iter().copied());
        let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                &workflow_id,
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )?;
        let task_id = outcome.task_id;
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let mut metadata = store.read_metadata()?;
        metadata.title = AUDIT_CODEBASE_MODULES_TITLE.to_owned();
        metadata.touch();
        store.replace_metadata(&metadata)?;
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            self.status_message = Some(format!("/audit-codebase extractor {task_id} blocked"));
            return Ok(());
        }
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), input.clone(), 1, options)
                .with_audit_codebase_request(request);
        self.enqueue_prepared_task(
            outcome,
            workflow_id,
            Some(input.user_prompt),
            None,
            false,
            true,
            &manifest,
            app_tx,
        )?;
        self.status_message = Some(format!("/audit-codebase extractor queued as {task_id}"));
        Ok(())
    }

    pub(super) fn handle_for_each_terminal_run(
        &mut self,
        task_id: Uuid,
        status: TaskStatus,
    ) -> Result<()> {
        if let Some(request) = self.pending_for_each_extractors.remove(&task_id) {
            if status == TaskStatus::Completed {
                self.resolve_for_each_extractor(request, task_id)?;
            } else {
                self.status_message = Some(format!(
                    "/for-each item extractor {task_id} ended as {status:?}"
                ));
            }
            return Ok(());
        }

        Ok(())
    }

    pub(super) fn handle_feature_suggestions_terminal_run(
        &mut self,
        task_id: Uuid,
        status: TaskStatus,
    ) -> Result<bool> {
        if !self.pending_feature_suggestions.remove(&task_id) {
            return Ok(false);
        }
        if status == TaskStatus::Completed {
            self.resolve_feature_suggestions(task_id)?;
        } else {
            self.status_message = Some(format!(
                "/suggest-features task {task_id} ended as {status:?}"
            ));
        }
        Ok(true)
    }

    pub(super) fn handle_audit_codebase_modules_terminal_run(
        &mut self,
        task_id: Uuid,
        status: TaskStatus,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<bool> {
        let Some(request) = self.pending_audit_codebase_extractors.remove(&task_id) else {
            return Ok(false);
        };
        if status == TaskStatus::Completed {
            self.resolve_audit_codebase_modules(request, task_id, app_tx)?;
        } else {
            self.status_message = Some(format!(
                "/audit-codebase extractor {task_id} ended as {status:?}"
            ));
        }
        Ok(true)
    }

    pub(super) fn handle_audit_codebase_summary_terminal_run(
        &mut self,
        task_id: Uuid,
        status: TaskStatus,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<bool> {
        if status != TaskStatus::Completed {
            return Ok(false);
        }
        let Some(run) = self.recent_task(task_id) else {
            return Ok(false);
        };
        if !is_audit_codebase_summary_metadata(&run.metadata) {
            return Ok(false);
        }
        let metadata = &run.metadata;
        let output = self
            .terminal_output(task_id, AUDIT_CODEBASE_SUMMARY_STEP_ID)
            .with_context(|| {
                format!("reading /audit-codebase summary artifact for task {task_id}")
            })?;
        let findings_action = audit_findings_action_from_summary_metadata(metadata)?;
        let dialog = audit_findings_dialog_from_summary(task_id, metadata, output)?;
        let finding_count = dialog.findings.len();
        self.audit_findings_dialogs.push_back(dialog);
        self.modal_dialog_reveal_override = true;
        let (success_count, failure_count) =
            self.apply_audit_findings_action(task_id, finding_count, findings_action, app_tx)?;
        self.status_message = Some(audit_findings_status_message(
            findings_action,
            success_count,
            failure_count,
        ));
        Ok(true)
    }

    fn apply_audit_findings_action(
        &mut self,
        summary_task_id: Uuid,
        _finding_count: usize,
        findings_action: AuditFindingsAction,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<(usize, usize)> {
        let action = match findings_action {
            AuditFindingsAction::Dialog => return Ok((0, 0)),
            AuditFindingsAction::Backlog => AuditFindingAction::Backlog,
            AuditFindingsAction::QueueNow => AuditFindingAction::Enqueue,
        };
        let finding_indices = self
            .audit_findings_dialogs
            .iter()
            .find(|dialog| dialog.summary_task_id == summary_task_id)
            .map(|dialog| {
                dialog
                    .findings
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| {
                        audit_codebase_finding_meets_min_severity(
                            &item.finding,
                            dialog.min_severity,
                        )
                        .then_some(index)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let Some(app_tx) = app_tx else {
            return Ok((0, finding_indices.len()));
        };

        let mut success_count = 0_usize;
        let mut failure_count = 0_usize;
        let mut first_error = None;
        for finding_index in finding_indices {
            let result = match findings_action {
                AuditFindingsAction::Backlog => {
                    self.run_audit_finding_action(summary_task_id, finding_index, action, app_tx)
                }
                AuditFindingsAction::QueueNow => self.run_audit_finding_action_detached(
                    summary_task_id,
                    finding_index,
                    action,
                    app_tx,
                ),
                AuditFindingsAction::Dialog => Ok(()),
            };
            match result {
                Ok(()) => success_count = success_count.saturating_add(1),
                Err(error) => {
                    failure_count = failure_count.saturating_add(1);
                    if first_error.is_none() {
                        first_error = Some(format!("{error:#}"));
                    }
                }
            }
        }
        if let Some(error) = first_error {
            self.error_message = Some(format!(
                "automatic audit finding action failed for {failure_count} finding(s); first error: {error}"
            ));
        }
        self.visible_non_question_modal =
            Some(VisibleNonQuestionModal::AuditFindings { summary_task_id });
        Ok((success_count, failure_count))
    }

    fn terminal_output(&self, task_id: Uuid, step: &str) -> Result<serde_json::Value> {
        if self.runtime_tx.is_none() {
            return ArtifactStore::find_from(&self.state_dir, task_id)?.read_artifact(step);
        }
        self.task_dashboard_projection
            .snapshot()
            .terminal_outputs
            .get(&task_id)
            .context("Missing terminal artifact")?
            .clone()
            .map_err(anyhow::Error::msg)
    }

    fn resolve_feature_suggestions(&mut self, task_id: Uuid) -> Result<()> {
        let output: FeatureSuggestionsResult =
            serde_json::from_value(self.terminal_output(task_id, SUGGEST_FEATURES_STEP_ID)?)
                .with_context(|| {
                    format!("reading /suggest-features artifact for task {task_id}")
                })?;
        let dialog = feature_suggestions_dialog(task_id, output)?;
        if dialog.features.is_empty() {
            self.status_message = Some("no feature suggestions were produced".to_owned());
            return Ok(());
        }
        self.feature_suggestions_dialogs.push_back(dialog);
        self.modal_dialog_reveal_override = true;
        self.status_message = Some("feature suggestions ready".to_owned());
        Ok(())
    }

    fn resolve_audit_codebase_modules(
        &mut self,
        request: AuditCodebaseExtractorRequest,
        task_id: Uuid,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<()> {
        let output: AuditCodebaseModulesResult =
            serde_json::from_value(self.terminal_output(task_id, AUDIT_CODEBASE_MODULES_STEP_ID)?)
                .with_context(|| format!("reading /audit-codebase artifact for task {task_id}"))?;
        let modules = normalize_audit_codebase_modules(output.modules, request.max_modules)?;
        let categories = audit_codebase_categories(request.deep);
        let batch = AuditCodebaseBatch {
            extractor_task_id: task_id,
            request,
            modules,
            categories,
        };
        let generated_count = audit_codebase_generated_task_count(&batch);
        if generated_count > AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD && !batch.request.yes {
            self.confirmation = Some((
                audit_codebase_confirmation_message(&batch, generated_count),
                ConfirmAction::RunAuditCodebaseFanout {
                    batch: Box::new(batch),
                },
            ));
            self.status_message = Some("/audit-codebase waiting for confirmation".to_owned());
            return Ok(());
        }
        self.start_audit_codebase_batch(batch, app_tx)
    }

    pub(super) fn start_audit_codebase_batch(
        &mut self,
        batch: AuditCodebaseBatch,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("run /audit-codebase fanout") {
            bail!("passive TUI cannot run /audit-codebase fanout");
        }
        if batch.modules.is_empty() {
            bail!("/audit-codebase module list cannot be empty");
        }
        if batch.categories.is_empty() {
            bail!("/audit-codebase category list cannot be empty");
        }
        match self.ask_launch_consent(&batch.request.target, &batch.request.options) {
            Ok(None) => {}
            Ok(Some(scope)) => {
                self.confirm_ask_trust(scope, opencode::AskAction::AuditBatch(Box::new(batch)));
                return Ok(());
            }
            Err(error) => {
                self.restore_ask_batch(opencode::AskAction::AuditBatch(Box::new(batch)));
                return Err(error);
            }
        }

        let mut child_task_refs = Vec::new();
        let mut prompt_refinement_task_refs = Vec::new();
        let mut queued = 0_usize;

        let inventory_title = "Module Discover".to_owned();
        let inventory_input = WorkflowInput {
            user_prompt: audit_codebase_inventory_prompt(&batch),
            target: batch.request.target.clone(),
            input: Some(audit_codebase_child_metadata(
                &batch,
                "inventory",
                None,
                None,
            )),
            image_attachments: Vec::new(),
        };
        let inventory_options = batch.request.options.clone().with_serial(false);
        let inventory_outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                "ask",
                inventory_input.clone(),
                1,
                inventory_options.clone(),
                Some(&self.state_dir),
            )?;
        child_task_refs.push(AuditCodebaseTaskRef {
            task_id: inventory_outcome.task_id,
            title: inventory_title,
            task_dir: inventory_outcome.task_dir.clone(),
            kind: AuditCodebaseTaskKind::Inventory,
        });
        if inventory_outcome.status != TaskStatus::Blocked {
            let manifest = TuiLaunchManifest::start_workflow(
                "ask".to_owned(),
                inventory_input.clone(),
                1,
                inventory_options,
            );
            self.enqueue_prepared_task_pending(
                inventory_outcome,
                "ask".to_owned(),
                Some(inventory_input.user_prompt),
                None,
                false,
                true,
                &manifest,
            )?;
            queued = queued.saturating_add(1);
        }

        for module in &batch.modules {
            for category in &batch.categories {
                let prompt_refinement = if batch.request.deep {
                    let title = format!("Prompt Refinement - {} - {}", module.name, category.title);
                    let input = WorkflowInput {
                        user_prompt: audit_codebase_prompt_refinement_prompt(
                            &batch, module, category,
                        ),
                        target: batch.request.target.clone(),
                        input: Some(audit_codebase_child_metadata(
                            &batch,
                            "prompt_refinement",
                            Some(module),
                            Some(category),
                        )),
                        image_attachments: Vec::new(),
                    };
                    let options = TaskOptions::default()
                        .with_depends_on(batch.request.options.depends_on().iter().copied())
                        .with_serial(false);
                    let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
                        .prepare_start_with_storage_base(
                            AUDIT_CODEBASE_PROMPT_WORKFLOW_ID,
                            input.clone(),
                            1,
                            options.clone(),
                            Some(&self.state_dir),
                        )?;
                    let artifact_path = audit_codebase_prompt_artifact_path(&outcome.task_dir);
                    prompt_refinement_task_refs.push(AuditCodebaseTaskRef {
                        task_id: outcome.task_id,
                        title: title.clone(),
                        task_dir: outcome.task_dir.clone(),
                        kind: AuditCodebaseTaskKind::PromptRefinement,
                    });
                    if outcome.status != TaskStatus::Blocked {
                        let manifest = TuiLaunchManifest::start_workflow(
                            AUDIT_CODEBASE_PROMPT_WORKFLOW_ID.to_owned(),
                            input.clone(),
                            1,
                            options,
                        );
                        self.enqueue_prepared_task_pending(
                            outcome,
                            AUDIT_CODEBASE_PROMPT_WORKFLOW_ID.to_owned(),
                            Some(input.user_prompt),
                            None,
                            false,
                            true,
                            &manifest,
                        )?;
                        queued = queued.saturating_add(1);
                    }
                    Some((
                        prompt_refinement_task_refs.last().unwrap().task_id,
                        artifact_path,
                    ))
                } else {
                    None
                };

                let title = format!("{} - {}", module.name, category.title);
                let prompt = audit_codebase_audit_prompt(
                    &batch,
                    module,
                    category,
                    prompt_refinement.as_ref().map(|(_, path)| path.as_path()),
                );
                let input = WorkflowInput {
                    user_prompt: prompt,
                    target: batch.request.target.clone(),
                    input: Some(audit_codebase_audit_metadata(
                        &batch,
                        module,
                        category,
                        prompt_refinement
                            .as_ref()
                            .map(|(task_id, path)| (*task_id, path.as_path())),
                    )),
                    image_attachments: Vec::new(),
                };
                let depends_on = if let Some((prompt_refinement_task_id, _)) = prompt_refinement {
                    dedup_task_ids(
                        batch
                            .request
                            .options
                            .depends_on()
                            .iter()
                            .copied()
                            .chain([prompt_refinement_task_id]),
                    )
                } else {
                    batch.request.options.depends_on().to_vec()
                };
                let options = batch
                    .request
                    .options
                    .clone()
                    .with_depends_on(depends_on)
                    .with_serial(false);
                let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
                    .prepare_start_with_storage_base(
                        "ask",
                        input.clone(),
                        1,
                        options.clone(),
                        Some(&self.state_dir),
                    )?;
                child_task_refs.push(AuditCodebaseTaskRef {
                    task_id: outcome.task_id,
                    title: title.clone(),
                    task_dir: outcome.task_dir.clone(),
                    kind: AuditCodebaseTaskKind::Audit,
                });
                if outcome.status == TaskStatus::Blocked {
                    continue;
                }
                let manifest =
                    TuiLaunchManifest::start_workflow("ask".to_owned(), input.clone(), 1, options);
                self.enqueue_prepared_task_pending(
                    outcome,
                    "ask".to_owned(),
                    Some(input.user_prompt),
                    None,
                    false,
                    true,
                    &manifest,
                )?;
                queued = queued.saturating_add(1);
            }
        }

        self.enqueue_audit_codebase_summary(
            &batch,
            &child_task_refs,
            &prompt_refinement_task_refs,
        )?;

        self.refresh_tasks();
        if let Some(app_tx) = app_tx {
            self.try_start_queued_tasks(app_tx);
        }
        self.status_message = Some(format!(
            "queued {queued} /audit-codebase task(s) plus dependent summary"
        ));
        Ok(())
    }

    fn enqueue_audit_codebase_summary(
        &mut self,
        batch: &AuditCodebaseBatch,
        child_task_refs: &[AuditCodebaseTaskRef],
        prompt_refinement_task_refs: &[AuditCodebaseTaskRef],
    ) -> Result<Uuid> {
        let child_ids = child_task_refs
            .iter()
            .map(|task_ref| task_ref.task_id)
            .collect::<Vec<_>>();
        let prompt_refinement_ids = prompt_refinement_task_refs
            .iter()
            .map(|task_ref| task_ref.task_id)
            .collect::<Vec<_>>();
        let inventory_task_ids = child_task_refs
            .iter()
            .filter(|task_ref| task_ref.kind == AuditCodebaseTaskKind::Inventory)
            .map(|task_ref| task_ref.task_id)
            .collect::<Vec<_>>();
        let audit_task_ids = child_task_refs
            .iter()
            .filter(|task_ref| task_ref.kind == AuditCodebaseTaskKind::Audit)
            .map(|task_ref| task_ref.task_id)
            .collect::<Vec<_>>();
        let prompt = audit_codebase_summary_prompt(batch, child_task_refs);
        let mut audit_metadata = serde_json::json!({
            "extractor_task_id": batch.extractor_task_id.to_string(),
            "kind": "summary",
            "module_count": batch.modules.len(),
            "category_count": batch.categories.len(),
            "child_task_ids": child_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            "inventory_task_ids": inventory_task_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            "audit_task_ids": audit_task_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            "prompt_refinement_task_ids": prompt_refinement_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            "findings_action": batch.request.findings_action.as_str(),
            "selected_workflow_id": &batch.request.selected_workflow_id,
            "selected_task_options": &batch.request.selected_workflow_options,
        });
        add_audit_min_severity(&mut audit_metadata, batch.request.min_severity);
        let depends_on = dedup_task_ids(
            batch
                .request
                .options
                .depends_on()
                .iter()
                .copied()
                .chain(child_ids.iter().copied()),
        );
        let input = WorkflowInput {
            user_prompt: prompt.clone(),
            target: batch.request.target.clone(),
            input: Some(serde_json::json!({
                "audit_codebase": audit_metadata,
                "modules": batch.modules.iter().map(|module| module.name.clone()).collect::<Vec<_>>(),
                "categories": batch.categories.iter().map(|category| category.title.to_owned()).collect::<Vec<_>>()
            })),
            image_attachments: Vec::new(),
        };
        let options = batch
            .request
            .options
            .clone()
            .with_depends_on(depends_on)
            .with_serial(false);
        let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID,
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )?;
        let task_id = outcome.task_id;
        ArtifactStore::find_from(&self.state_dir, task_id)?
            .set_favorite(true)
            .with_context(|| format!("favoriting /audit-codebase summary task {task_id}"))?;
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            return Ok(task_id);
        }
        let manifest = TuiLaunchManifest::start_workflow(
            AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID.to_owned(),
            input,
            1,
            options,
        );
        self.enqueue_prepared_task_pending(
            outcome,
            AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID.to_owned(),
            Some(prompt),
            None,
            false,
            true,
            &manifest,
        )?;
        Ok(task_id)
    }

    fn resolve_for_each_extractor(
        &mut self,
        request: ForEachExtractorRequest,
        task_id: Uuid,
    ) -> Result<()> {
        let output: ForEachItemsResult =
            serde_json::from_value(self.terminal_output(task_id, FOR_EACH_EXTRACTOR_STEP_ID)?)
                .with_context(|| {
                    format!("reading /for-each extractor artifact for task {task_id}")
                })?;
        let items = normalize_for_each_items(output.items)?;
        let batch = ForEachResolvedBatch {
            batch_id: request.batch_id,
            workflow_id: request.workflow_id,
            target: request.target,
            options: request.options,
            source: ForEachSource::Prompt {
                prompt: request.source_prompt,
            },
            items,
            prompt_template: request.prompt_template,
            serial: request.serial,
            max_items: request.max_items,
        };
        self.resolve_for_each_batch_or_confirm(batch, None)
    }

    fn resolve_for_each_batch_or_confirm(
        &mut self,
        batch: ForEachResolvedBatch,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<()> {
        if batch.items.len() > batch.max_items {
            self.confirmation = Some((
                format!(
                    "/for-each resolved {} items, above the warning threshold of {}. Enqueue all item tasks?",
                    batch.items.len(),
                    batch.max_items
                ),
                ConfirmAction::RunForEachBatch {
                    batch: Box::new(batch),
                },
            ));
            return Ok(());
        }
        self.start_for_each_batch(batch, app_tx)
    }

    pub(super) fn start_for_each_batch(
        &mut self,
        batch: ForEachResolvedBatch,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("run /for-each batches") {
            bail!("passive TUI cannot run /for-each batches");
        }
        if batch.items.is_empty() {
            bail!("/for-each item list cannot be empty");
        }
        // Extraction or the item-count confirmation may have delayed submission.
        if batch.workflow_id == "ask" {
            match self.ask_launch_consent(&batch.target, &batch.options) {
                Ok(None) => {}
                Ok(Some(scope)) => {
                    self.confirm_ask_trust(scope, opencode::AskAction::Batch(Box::new(batch)));
                    return Ok(());
                }
                Err(error) => {
                    self.restore_ask_batch(opencode::AskAction::Batch(Box::new(batch)));
                    return Err(error);
                }
            }
        }

        let item_count = batch.items.len();
        for index in 0..item_count {
            self.enqueue_for_each_item_run(&batch, index)?;
        }
        if let Some(app_tx) = app_tx {
            self.try_start_queued_tasks(app_tx);
        }
        self.status_message = Some(format!("queued {item_count} /for-each item task(s)"));
        Ok(())
    }

    fn enqueue_for_each_item_run(
        &mut self,
        batch: &ForEachResolvedBatch,
        index: usize,
    ) -> Result<Uuid> {
        let item = batch
            .items
            .get(index)
            .ok_or_else(|| anyhow!("/for-each item index {index} is out of range"))?;
        let allowed = ["item", "item_number", "item_count", "source_prompt"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        let item_number = index + 1;
        let item_count = batch.items.len();
        let values = crate::prompt_catalog::PromptValues::new()
            .with("item", item)
            .with("item_number", item_number.to_string())
            .with("item_count", item_count.to_string())
            .with("source_prompt", batch.prompt_template.clone());
        let rendered_source = crate::prompt_catalog::render_template(
            &batch.prompt_template,
            &allowed,
            &values,
            &BTreeMap::new(),
        )?;
        let catalog = crate::prompt_catalog::PromptCatalog::load_from_owner(&self.state_dir)?;
        let user_prompt = catalog.render(
            "tui.for_each.item",
            None,
            &crate::prompt_catalog::PromptValues::new()
                .with("source_prompt", rendered_source)
                .with("item", item)
                .with("item_number", item_number.to_string())
                .with("item_count", item_count.to_string()),
        )?;
        let input = WorkflowInput {
            user_prompt: user_prompt.clone(),
            target: batch.target.clone(),
            input: Some(for_each_item_metadata(batch, index, item)),
            image_attachments: Vec::new(),
        };
        let options = batch.options.clone().with_serial(batch.serial);
        let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                &batch.workflow_id,
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )?;
        let task_id = outcome.task_id;
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            return Ok(task_id);
        }
        let manifest =
            TuiLaunchManifest::start_workflow(batch.workflow_id.clone(), input, 1, options);
        self.enqueue_prepared_task_pending(
            outcome,
            batch.workflow_id.clone(),
            Some(user_prompt),
            None,
            false,
            true,
            &manifest,
        )?;
        Ok(task_id)
    }

    pub(super) fn clear_submitted_composer_prompt(&mut self) {
        self.composer.clear_submitted_prompt_and_attachments();
        self.reset_file_mention_candidate_refresh_session();
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        if self.composer_visible() {
            self.focus_pane = FocusPane::Composer;
            self.composer.focus = ComposerFocus::Prompt;
            self.composer.reset_caret_blink();
        }
    }

    fn submit_session_command(
        &mut self,
        rest: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        intent: SubmissionIntent,
        consent: LaunchConfirmation<'_>,
        config: &crate::harness_config::ForgraConfig,
    ) -> Result<()> {
        let Some(session) = self.focused_chat() else {
            return Ok(());
        };
        if session.transcript_only {
            self.error_message = Some("This conversation is read-only".into());
            return Ok(());
        }
        if session.awaiting_validation() {
            self.error_message = Some(
                session
                    .history_error
                    .clone()
                    .unwrap_or_else(|| "Waiting for transcript validation".into()),
            );
            return Ok(());
        }
        let harness = session.harness;
        let confirmation = consent.chat;
        let replay = intent == SubmissionIntent::Replay;
        let saved = replay.then(|| self.replay_launch().cloned()).flatten();
        let preset = saved
            .as_ref()
            .map_or(self.composer.interactive_preset.persistent(), |l| l.preset);
        if consent.review.is_some() && preset != InteractivePreset::Review {
            self.error_message = Some("Replay changed. Retry submission.".into());
            return Ok(());
        }
        let linked = (session.session_id, session.cwd.clone());
        let compact = intent == SubmissionIntent::Compact;
        let attached =
            !self.composer.image_attachments.is_empty() || !self.composer.text_files.is_empty();
        if compact && (attached || !rest.trim().is_empty()) {
            self.error_message = Some("Use /compact without arguments or attachments.".into());
            return Ok(());
        }
        if intent == SubmissionIntent::Replay && attached {
            self.error_message = Some("Use /fresh <prompt> to send new attachments.".into());
            return Ok(());
        }
        if intent == SubmissionIntent::Replacement && !attached && rest.trim().is_empty() {
            self.error_message = Some("Restore the attachment or enter a fresh prompt.".into());
            return Ok(());
        }
        let fresh_background = if (intent == SubmissionIntent::Replacement
            || (intent == SubmissionIntent::Replay && saved.is_some()))
            && harness == InteractiveHarness::OpenCode
            && session.ask.is_none()
            && session.opencode_background.has_active()
        {
            self.active_pane_tab()
                .map(|tab| tab.id)
                .map(|tab_id| (tab_id, session.opencode_background.summary()))
        } else {
            None
        };
        if let Some((tab_id, summary)) = fresh_background {
            self.pending_opencode_fresh = Some((tab_id, rest.trim().to_owned(), intent.clone()));
            self.confirmation = Some((
                format!("Stop OpenCode background work ({summary}) and start a fresh session?"),
                ConfirmAction::FreshChatWithBackground { tab_id },
            ));
            return Ok(());
        }
        let muse_detach = harness == InteractiveHarness::Muse
            && session.active_turn_generation.is_none()
            && crate::tui::codex_session::muse_background_active(session);
        let session_ask = session.ask;
        let session_acp_settings = session.acp_settings.clone();
        if session.is_draft || (!compact && session.status.is_running() && !muse_detach) {
            self.error_message =
                Some("Use /clear without arguments or /fresh in an idle conversation".into());
            return Ok(());
        }
        if harness == InteractiveHarness::Muse
            && !compact
            && matches!(
                intent,
                SubmissionIntent::Replacement | SubmissionIntent::Replay
            )
        {
            let tab_id = self.active_pane_tab_id().unwrap_or_default();
            if muse_detach {
                let title = session.title.clone();
                let work = crate::tui::codex_session::muse_background_work_description(session);
                self.confirmation = Some((
                    format!(
                        "Start a fresh Muse conversation? Detaching Muse from '{title}' cancels {work} and its managed commands; the old session resumes later."
                    ),
                    ConfirmAction::FreshMuseChat {
                        tab_id,
                        prompt: rest.trim().to_owned(),
                        replay,
                    },
                ));
                return Ok(());
            }
            if let Some(worker) = self.take_muse_worker_for_replacement(tab_id) {
                self.error_message = None;
                crate::tui::codex_session::spawn_muse_fresh_after_shutdown(
                    worker,
                    tab_id,
                    rest.trim().to_owned(),
                    replay,
                    app_tx.clone(),
                );
                return Ok(());
            }
        }
        if compact
            && harness != InteractiveHarness::Codex
            && !session_acp_settings
                .as_ref()
                .is_some_and(|s| s.available_commands().iter().any(|(n, _)| n == "compact"))
        {
            self.error_message = Some("This session does not support /compact.".into());
            return Ok(());
        }
        let mut options = InteractiveLaunchOptions {
            skill_source: None,
            permissions: None,
            opencode_approval: self.composer.opencode_approval,
            agent_selection: (harness == InteractiveHarness::OpenCode)
                .then(|| self.composer.active_target_config().agent_selection),
            provider_command: false,
            text_files: vec![],
            review: None,
            compact,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: if compact {
                "/compact".into()
            } else {
                rest.trim().to_owned()
            },
            skill: None,
            preset,
            harness_options: self.interactive_harness_options_for_project(
                &self.composer,
                harness,
                preset,
                self.focused_ask_role(),
                config,
            ),
            image_attachments: vec![],
        };
        if !compact && harness.is_acp() {
            let effective = self.effective_composer_target_config(harness, preset);
            options.harness_options.model = effective.model;
            options.harness_options.effort = effective.effort;
        }
        if let Some(key) = session_ask {
            // A fresh Ask stays attached to the answer. Never send it through
            // the standalone chat path, which can be writable.
            anyhow::ensure!(
                harness == InteractiveHarness::Claude
                    && intent == SubmissionIntent::Replacement
                    && !rest.trim().is_empty(),
                "Use /fresh <question> in a Claude Code Ask chat."
            );
            let tab = self.active_pane_tab_id().context("Missing Ask tab")?;
            if !self.validate_composer_image_input(
                harness.harness_kind(),
                options.harness_options.model.as_deref(),
            ) || !self.prepare_attachments(harness, &mut options)?
            {
                return Ok(());
            }
            self.error_message = None;
            match self.submit_ask_turn(key, tab, options, true, app_tx) {
                Ok(()) => self.clear_submitted_composer_prompt(),
                Err(error) => {
                    self.error_message = Some(format!("Cannot start fresh Ask: {error:#}"))
                }
            }
            return Ok(());
        }
        let check_trust =
            harness == InteractiveHarness::OpenCode && preset == InteractivePreset::Default;
        if compact {
            if !self.prepare_permissions(harness, &mut options) {
                return Ok(());
            }
            if check_trust
                && !self.check_opencode_chat(&mut options, rest, intent, confirmation, &[])
            {
                return Ok(());
            }
            self.error_message = None;
            if self.submit_focused_codex_session_turn(options, app_tx)
                && self.error_message.is_none()
            {
                self.composer.clear_submitted_prompt_and_attachments();
                self.composer.slash_completion = None;
            }
            return Ok(());
        }
        let mut recovery = self
            .composer
            .snapshot_input(self.correction_count(linked.0));
        if replay {
            let Some(saved) = saved else {
                self.error_message =
                    Some("Exact replay unavailable. Use /fresh <prompt> or /clear.".into());
                return Ok(());
            };
            // Older launches stored the advertised shortcut verbatim.
            let legacy_command = harness == InteractiveHarness::OpenCode
                && saved
                    .prompt
                    .split_whitespace()
                    .next()
                    .and_then(|token| token.strip_prefix('/'))
                    .is_some_and(|name| {
                        name == "provider"
                            || session_acp_settings.as_ref().is_some_and(|settings| {
                                settings.available_commands().iter().any(|(n, _)| n == name)
                            })
                    });
            if saved.provider_command || legacy_command {
                self.error_message = Some("Re-enter the provider command explicitly.".into());
                return Ok(());
            }
            if saved.text_files.is_empty()
                && saved.prompt.trim().is_empty()
                && saved.skill.is_none()
                && saved.image_attachments.is_empty()
            {
                self.error_message = Some("Empty replay. Use /fresh <prompt>.".into());
                return Ok(());
            }
            options.display_prompt = Some(
                saved
                    .display_prompt
                    .clone()
                    .unwrap_or_else(|| saved.prompt.clone()),
            );
            if saved.preset == InteractivePreset::Review {
                options.review = Some(saved.review.clone().unwrap_or(ReviewTarget::Custom));
                self.resolve_review_target_config(harness, &mut options, config);
            }
            options.prompt = saved.prompt.clone();
            recovery.text_files = match opencode::recover(&saved.text_files, &self.state_dir) {
                Ok(files) => files,
                Err(error) => {
                    self.error_message = Some(format!("Replay attachment unavailable. {error}"));
                    return Ok(());
                }
            };
            options.text_files.clone_from(&saved.text_files);
            options.skill = saved.skill.clone();
            options.skill_source = saved.skill_source.clone();
            options.image_attachments = saved.image_attachments.clone();
            if !options.image_attachments.is_empty()
                && !self.validate_chat_images(
                    harness.harness_kind(),
                    options.harness_options.model.as_deref(),
                )
            {
                return Ok(());
            }
            if harness == InteractiveHarness::Codex
                && options.skill.is_some()
                && super::codex_session::codex_session_turn_input(&linked.1, &options).is_err()
            {
                self.error_message =
                    Some("Replay skill unavailable. Use /fresh <prompt> or /clear.".into());
                return Ok(());
            }
            if options.image_attachments.len() > COMPOSER_IMAGE_ATTACHMENT_LIMIT {
                self.error_message =
                    Some("Replay attachment unavailable. Use /fresh <prompt>.".into());
                return Ok(());
            }
            let mut images = Vec::new();
            for image in &options.image_attachments {
                let Ok(png_bytes) = checked_chat_attachment(&self.state_dir, image)
                    .and_then(|path| Ok(fs::read(path)?))
                else {
                    self.error_message =
                        Some("Replay attachment unavailable. Use /fresh <prompt>.".into());
                    return Ok(());
                };
                images.push(ComposerImageAttachment {
                    name: image.name.clone(),
                    width: image.width,
                    height: image.height,
                    size_bytes: image.size_bytes,
                    png_bytes,
                });
            }
            recovery.images = images;
            if options.review.is_some()
                && !self.prepare_review(
                    harness,
                    &mut options,
                    &intent,
                    consent.review,
                    &recovery.images,
                )
            {
                return Ok(());
            }
        } else {
            // Ordinary /fresh arguments are literal. Only a recovered replay
            // carries a skill, and only while its visible selector still matches.
            let (selector, prompt) = split_slash_command_line(rest);
            if let Some(RecoveredCommand::FreshSkill(skill)) = &self.composer.recovered_command
                && selector.strip_prefix('/') == Some(skill.as_str())
            {
                options.skill = Some(skill.clone());
                options.prompt = prompt.trim_start().to_owned();
            }
            if !self.validate_composer_image_input(
                harness.harness_kind(),
                options.harness_options.model.as_deref(),
            ) {
                return Ok(());
            }
        }
        if options.review.is_none() && !self.prepare_permissions(harness, &mut options) {
            return Ok(());
        }
        if confirmation.is_some() && (!check_trust || options.review.is_some()) {
            self.error_message = Some("Replay changed. Retry submission.".into());
            return Ok(());
        }
        if check_trust
            && options.review.is_none()
            && !self.check_opencode_chat(
                &mut options,
                rest,
                intent,
                confirmation,
                if replay { &recovery.images } else { &[] },
            )
        {
            return Ok(());
        }
        if !replay && !self.prepare_attachments(harness, &mut options)? {
            return Ok(());
        }
        self.error_message = None;
        options
            .display_prompt
            .get_or_insert_with(|| options.prompt.clone());
        let previous_id = linked.0;
        let startup = LinkedStartup::new(previous_id, recovery, replay, &options);
        self.open_native_chat(harness, options, app_tx, Some((linked.1, startup)));
        if self.error_message.is_none()
            && let Some(previous) = self.chat_drafts.get_mut(&previous_id)
        {
            previous.clear_submitted_prompt_and_attachments();
            previous.slash_completion = None;
        }
        Ok(())
    }

    fn submit_provider_command(
        &mut self,
        command: &str,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let command = command.trim().trim_start_matches('/');
        let name = command.split_whitespace().next().unwrap_or_default();
        if !self
            .focused_acp_session()
            .and_then(|s| s.acp_settings.as_ref())
            .is_some_and(|s| s.available_commands().iter().any(|(n, _)| n == name))
        {
            self.error_message = Some(format!(
                "Provider command '{name}' unavailable in this session"
            ));
            return Ok(());
        }
        self.submit_interactive_launch(
            None,
            &format!("/provider {command}"),
            tx,
            SubmissionIntent::ProviderCommand,
        )
    }

    fn submit_interactive_composer(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let prompt = self.composer.prompt.clone();
        self.submit_interactive_launch(None, &prompt, app_tx, SubmissionIntent::Automatic)
    }

    fn submit_interactive_skill_command(
        &mut self,
        skill: String,
        prompt: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if self.composer.mode != ComposerMode::Interactive {
            self.error_message =
                Some("skill slash commands are available only in interactive mode".to_owned());
            return Ok(());
        }
        self.submit_interactive_launch(Some(skill), prompt, app_tx, SubmissionIntent::Queue)
    }

    fn prepare_permissions(
        &mut self,
        harness: InteractiveHarness,
        options: &mut InteractiveLaunchOptions,
    ) -> bool {
        if self.focused_ask().is_none()
            && let Err(error) = self.chat_launch_cwd().and_then(|cwd| {
                options.capture_permissions(&cwd, harness, &self.composer)?;
                self.reconcile_permissions(&cwd, options, None)
            })
        {
            self.error_message = Some(format!("Cannot prepare chat permissions. {error:#}"));
            return false;
        }
        true
    }

    fn launch_confirmation_key(
        &self,
        options: &InteractiveLaunchOptions,
        replay_images: &[ComposerImageAttachment],
    ) -> String {
        let images = replay_images
            .iter()
            .map(|image| crate::trust_store::sha256_hex(&image.png_bytes))
            .collect::<Vec<_>>();
        self.chat_confirmation_key(&(options, images))
    }

    fn prepare_review(
        &mut self,
        harness: InteractiveHarness,
        options: &mut InteractiveLaunchOptions,
        intent: &SubmissionIntent,
        consent: Option<&opencode::ReviewTrust>,
        replay_images: &[ComposerImageAttachment],
    ) -> bool {
        if !self.prepare_permissions(harness, options) {
            return false;
        }
        let scope = options
            .permissions
            .as_deref()
            .and_then(permissions::Snapshot::pending_review);
        if let Some(consent) = consent {
            let result = self.chat_launch_cwd().and_then(|cwd| {
                anyhow::ensure!(
                    scope.as_ref() == Some(&consent.scope)
                        && self.launch_confirmation_key(options, replay_images) == consent.key
                        && self.ensure_workspace_owner("trust Review Full Access"),
                    "Review draft, permissions or repository changed. Retry submission."
                );
                let chat = self
                    .focused_chat()
                    .filter(|tab| !tab.transcript_only && !tab.awaiting_validation())
                    .context("Review chat is unavailable. Retry submission.")?;
                chat_tree::check_launch(&self.state_dir, chat.session_id, &cwd)?;
                consent.scope.grant(&cwd)?;
                self.permission_previews.invalidate();
                options
                    .permissions
                    .as_deref_mut()
                    .context("Missing Review permissions")?
                    .confirm_review(&cwd)
            });
            if let Err(error) = result {
                self.error_message = Some(format!("{error:#}"));
                return false;
            }
        } else if let Some(scope) = scope {
            self.opencode_view = Some(opencode::View::review(
                scope,
                options.skill.clone(),
                &options.prompt,
                intent.clone(),
                self.launch_confirmation_key(options, replay_images),
            ));
            return false;
        }
        true
    }

    fn resolve_review_target_config(
        &self,
        harness: InteractiveHarness,
        options: &mut InteractiveLaunchOptions,
        config: &crate::harness_config::ForgraConfig,
    ) {
        options.preset = InteractivePreset::Review;
        let target = if harness.is_acp() && self.focused_acp_settings().is_some() {
            self.effective_composer_target_config(harness, InteractivePreset::Review)
        } else {
            self.composer_launch_target_config(harness, InteractivePreset::Review, config)
        };
        options.harness_options.model = target.model;
        options.harness_options.effort = target.effort;
    }

    fn preflight_opencode_chat(
        &mut self,
        cwd: &Utf8Path,
        options: &mut InteractiveLaunchOptions,
        confirmation: Option<opencode::Confirmation<'_>>,
        pending: impl FnOnce(&Self, &InteractiveLaunchOptions) -> (opencode::TrustAction, String),
    ) -> Result<bool> {
        let snapshot = options
            .permissions
            .as_deref()
            .context("Missing OpenCode permissions")?;
        if confirmation.is_none() && !snapshot.needs_chat_confirmation() {
            return Ok(true);
        }
        let scope = opencode::ChatScope::load(
            cwd,
            interactive_preset_role(InteractivePreset::Default),
            options.harness_options.opencode_agent.as_deref(),
        )?;
        anyhow::ensure!(
            options.opencode_launch_id() == Some(scope.launch_id().as_str()),
            "OpenCode repository, profile or agent changed. Retry submission."
        );
        let (action, key) = pending(self, options);
        if let Some(decision) = confirmation {
            let policy = self.apply_chat_decision(&scope, &key, decision)?;
            if policy.is_some() {
                options.opencode_approval = policy;
            }
            let snapshot = options
                .permissions
                .as_deref_mut()
                .context("Missing OpenCode permissions")?;
            snapshot.confirm_chat(policy);
            snapshot.apply(&mut options.harness_options);
        } else {
            if self.opencode_view.is_none() {
                self.opencode_view = Some(opencode::View::trust(
                    scope,
                    action,
                    key,
                    options.harness_options.approval_policy,
                ));
            }
            return Ok(false);
        }
        Ok(true)
    }

    fn check_opencode_chat(
        &mut self,
        options: &mut InteractiveLaunchOptions,
        prompt: &str,
        intent: SubmissionIntent,
        confirmation: Option<opencode::Confirmation<'_>>,
        replay_images: &[ComposerImageAttachment],
    ) -> bool {
        let linked = matches!(
            intent,
            SubmissionIntent::Replay | SubmissionIntent::Replacement
        );
        let result = self.chat_launch_cwd().and_then(|cwd| {
            self.preflight_opencode_chat(&cwd, options, confirmation, |app, options| {
                (
                    opencode::TrustAction::Chat {
                        skill: options.skill.clone(),
                        prompt: prompt.into(),
                        intent,
                    },
                    app.launch_confirmation_key(options, replay_images),
                )
            })
        });
        match result {
            Ok(ready) => {
                if ready && !linked {
                    self.composer.opencode_approval = options.opencode_approval;
                }
                ready
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                false
            }
        }
    }

    pub(super) fn submit_interactive_launch(
        &mut self,
        skill: Option<String>,
        raw_prompt: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        intent: SubmissionIntent,
    ) -> Result<()> {
        self.submit_scoped_launch(
            skill,
            raw_prompt,
            app_tx,
            intent,
            LaunchConfirmation::default(),
        )
    }

    pub(super) fn submit_scoped_launch(
        &mut self,
        skill: Option<String>,
        raw_prompt: &str,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        intent: SubmissionIntent,
        consent: LaunchConfirmation<'_>,
    ) -> Result<()> {
        let confirmation = consent.chat;
        let chat = self.focused_chat();
        let intent = if matches!(
            intent,
            SubmissionIntent::Automatic | SubmissionIntent::Queue
        ) && self.recovered_review_clarification()
        {
            SubmissionIntent::Review(ReviewTarget::Custom)
        } else {
            intent
        };
        let clear_for_review = matches!(intent, SubmissionIntent::Review(_))
            && chat.is_some_and(|t| !t.is_draft && t.ask.is_none());
        if !clear_for_review
            && intent != SubmissionIntent::Compact
            && chat.is_some_and(|t| t.pending_first_send.is_some())
        {
            self.status_message = Some("Still sending".into());
            return Ok(());
        }
        let config = match self
            .chat_launch_cwd()
            .and_then(|cwd| self.chat_launch_config(&cwd))
        {
            Ok(settings) => settings,
            Err(error) => {
                self.error_message = Some(error.to_string());
                return Ok(());
            }
        };
        if matches!(
            intent,
            SubmissionIntent::Replay | SubmissionIntent::Replacement | SubmissionIntent::Compact
        ) {
            return self.submit_session_command(raw_prompt, app_tx, intent, consent, &config);
        }
        let selected_harness = self.composer.interactive_harness;
        let preset = self.composer.interactive_preset.persistent();
        if self.composer.ask_implementation.is_some()
            && !matches!(
                self.composer.implementation_target,
                Some((provider, _)) if provider == selected_harness
            )
        {
            self.error_message = Some("Switch back to the Ask provider to send this draft".into());
            return Ok(());
        }
        let original_prompt = raw_prompt;
        let raw_prompt = match &self.composer.ask_implementation {
            Some((display, full))
                if chat.is_some_and(|t| t.is_draft)
                    && preset == InteractivePreset::Default
                    && intent == SubmissionIntent::Automatic
                    && self.composer.prompt == *display
                    && raw_prompt == display =>
            {
                full.as_str()
            }
            _ => raw_prompt,
        };
        let prompt = self
            .composer_submission_prompt(raw_prompt)?
            .unwrap_or_default();
        if prompt.trim().is_empty()
            && skill.is_none()
            && self.composer.image_attachments.is_empty()
            && self.composer.text_files.is_empty()
        {
            return Ok(());
        }
        let harness_options = self.interactive_harness_options_for_project(
            &self.composer,
            selected_harness,
            preset,
            self.focused_ask_role(),
            &config,
        );
        if selected_harness == InteractiveHarness::OpenCode
            && let Some(key) = self.focused_ask()
        {
            match key.full_access_scope(&self.state_dir).and_then(|scope| {
                if let Some(scope) = scope
                    && !scope.trusted(true)?
                {
                    return Ok(Some(scope));
                }
                Ok(None)
            }) {
                Ok(Some(scope)) => {
                    self.confirm_ask_trust(
                        scope,
                        opencode::AskAction::Continue(key, skill, raw_prompt.into(), intent),
                    );
                    return Ok(());
                }
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                    return Ok(());
                }
                Ok(None) => {}
            }
        }
        let active_review = self
            .focused_chat()
            .and_then(|t| t.active_options.as_ref())
            .filter(|o| {
                selected_harness != InteractiveHarness::Claude
                    && o.preset == InteractivePreset::Review
                    && intent == SubmissionIntent::Automatic
                    && !prompt.trim_start().starts_with('/')
            });
        let mut options = InteractiveLaunchOptions {
            skill_source: None,
            permissions: None,
            opencode_approval: self.composer.opencode_approval,
            agent_selection: (selected_harness == InteractiveHarness::OpenCode)
                .then(|| self.composer.active_target_config().agent_selection),
            provider_command: intent == SubmissionIntent::ProviderCommand,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: Some(self.composer.prompt.clone()),
            submitted: None,
            prompt,
            skill,
            preset,
            harness_options,
            image_attachments: Vec::new(),
        };
        if let SubmissionIntent::Review(target) = &intent {
            self.resolve_review_target_config(selected_harness, &mut options, &config);
            if *target != ReviewTarget::Custom {
                options.display_prompt = Some(target.description());
            }
            options.review = Some(target.clone());
            if !self.prepare_review(selected_harness, &mut options, &intent, consent.review, &[]) {
                return Ok(());
            }
        } else if let Some(active) = active_review {
            options.preset = active.preset;
            options.harness_options = active.harness_options.clone();
            options.permissions.clone_from(&active.permissions);
        } else if !self.prepare_permissions(selected_harness, &mut options) {
            return Ok(());
        }
        let image_model = options.harness_options.model.clone();
        let active_images = intent == SubmissionIntent::Automatic
            && !self.composer.image_attachments.is_empty()
            && self.can_steer_images(&options);
        if !active_images
            && !self.validate_composer_image_input(
                selected_harness.harness_kind(),
                image_model.as_deref(),
            )
        {
            return Ok(());
        }
        if confirmation.is_some()
            && (options.preset != InteractivePreset::Default || options.review.is_some())
        {
            self.error_message = Some("OpenCode turn changed. Retry submission.".into());
            return Ok(());
        }
        if selected_harness == InteractiveHarness::OpenCode
            && options.preset == InteractivePreset::Default
            && options.review.is_none()
            && self.focused_ask().is_none()
            && !self.check_opencode_chat(
                &mut options,
                original_prompt,
                intent.clone(),
                confirmation,
                &[],
            )
        {
            return Ok(());
        }
        if !self.prepare_attachments(selected_harness, &mut options)? {
            return Ok(());
        }
        self.error_message = None;
        if clear_for_review
            && self
                .focused_chat()
                .is_some_and(|c| self.in_chat_tree(c.session_id))
        {
            let input = self.composer.snapshot_input(0);
            let approval = self.composer.chat_approval;
            let tx = app_tx.clone();
            self.clear_chat_then(move |app| {
                app.composer.restore_input(input);
                app.composer.chat_approval = approval;
                app.composer.opencode_approval = options.opencode_approval;
                app.open_native_chat(selected_harness, options, &tx, None);
            });
            return Ok(());
        }
        if clear_for_review {
            // Move only this submission to the new draft for history and first-send recovery.
            let prompt = std::mem::take(&mut self.composer.prompt);
            let command = self.composer.recovered_command.take();
            let pastes = std::mem::take(&mut self.composer.collapsed_pastes);
            let images = std::mem::take(&mut self.composer.image_attachments);
            let files = std::mem::take(&mut self.composer.text_files);
            let reply_approval = self.composer.chat_approval;
            self.clear_chat_in_place();
            self.composer.chat_approval = reply_approval;
            self.composer.opencode_approval = options.opencode_approval;
            self.composer.text_files = files;
            self.composer.set_prompt(prompt);
            self.composer.recovered_command = command;
            self.composer.collapsed_pastes = pastes;
            self.composer.image_attachments = images;
        }
        let steering = match intent {
            SubmissionIntent::Replay
            | SubmissionIntent::Replacement
            | SubmissionIntent::Compact
            | SubmissionIntent::ProviderCommand
            | SubmissionIntent::Queue
            | SubmissionIntent::Review(_) => false,
            SubmissionIntent::Automatic => match self.try_steering(options.clone()) {
                Ok(sent) => sent,
                Err(error) => {
                    self.error_message = Some(format!("Cannot save correction: {error:#}"));
                    return Ok(());
                }
            },
        };
        if !steering && options.preset == InteractivePreset::Review && options.review.is_none() {
            self.error_message =
                Some("Review ended. Use Ctrl+Enter for a separate message.".into());
            return Ok(());
        }
        let options_review = options.review.is_some();
        if !steering && !self.submit_focused_codex_session_turn(options.clone(), app_tx) {
            self.open_native_chat(selected_harness, options, app_tx, None);
            if self.tree.open {
                // The replacement worker clears input only after durable publication.
                return Ok(());
            }
        }
        if self.error_message.is_some() {
            return Ok(());
        }
        if options_review {
            self.composer.interactive_preset = InteractivePreset::Default;
        }
        if self.focused_chat().is_none_or(|tab| {
            tab.pending_first_send.is_none() && (steering || tab.queued_turns.is_empty())
        }) {
            self.record_composer_prompt_history();
        }
        self.composer.clear_submitted_prompt_and_attachments();
        self.reset_file_mention_candidate_refresh_session();
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.reset_caret_blink();
        Ok(())
    }

    fn composer_submission_prompt(&self, prompt: &str) -> Result<Option<String>> {
        if prompt.trim().is_empty() {
            if self.composer.image_attachments.is_empty() {
                Ok(None)
            } else {
                Ok(Some(
                    PromptCatalog::load_from_owner(&self.state_dir)?.render(
                        "tui.image_only_fallback",
                        None,
                        &crate::prompt_catalog::PromptValues::new(),
                    )?,
                ))
            }
        } else {
            Ok(Some(prompt.to_owned()))
        }
    }

    pub(super) fn persist_composer_images_for_workflow_submission(
        &self,
    ) -> Result<Vec<HarnessImageAttachment>> {
        self.persist_composer_images_to(
            forgra_root(&self.state_dir)
                .join("tmp")
                .join("composer-attachments")
                .join(Uuid::new_v4().to_string()),
        )
    }

    fn prepare_attachments(
        &mut self,
        selected_harness: InteractiveHarness,
        options: &mut InteractiveLaunchOptions,
    ) -> Result<bool> {
        if matches!(
            selected_harness,
            InteractiveHarness::OpenCode | InteractiveHarness::Claude
        ) {
            options.text_files.clone_from(&self.composer.text_files);
            opencode::persist(&mut options.text_files, &self.state_dir, self.focused_ask())?;
        } else if !self.composer.text_files.is_empty() {
            self.error_message = Some(
                "Select OpenCode or Claude Code, or remove the text attachments before sending."
                    .into(),
            );
            return Ok(false);
        }
        options.image_attachments = self.persist_composer_images_for_interactive_submission()?;
        Ok(true)
    }

    fn persist_composer_images_for_interactive_submission(
        &self,
    ) -> Result<Vec<HarnessImageAttachment>> {
        if let Some(key) = self.focused_ask() {
            key.store(&self.state_dir)?;
            return self.persist_composer_images_to(
                key.dir(&self.state_dir)
                    .join("attachments")
                    .join(Uuid::new_v4().to_string()),
            );
        }
        self.persist_composer_images_to(
            interactive_transcript_dir(&self.state_dir)
                .join("attachments")
                .join(Uuid::new_v4().to_string()),
        )
    }

    fn persist_composer_images_to(&self, dir: Utf8PathBuf) -> Result<Vec<HarnessImageAttachment>> {
        self.persist_composer_images_list_to(
            &self.composer.image_attachments,
            dir,
            self.focused_ask().is_some(),
        )
    }

    fn persist_composer_images_list_to(
        &self,
        attachments: &[ComposerImageAttachment],
        dir: Utf8PathBuf,
        ask: bool,
    ) -> Result<Vec<HarnessImageAttachment>> {
        if attachments.is_empty() {
            return Ok(Vec::new());
        }
        fs::create_dir_all(&dir).with_context(|| format!("creating attachment directory {dir}"))?;
        attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| {
                let file_name = if ask {
                    let digest = crate::trust_store::sha256_hex(&attachment.png_bytes);
                    format!("image-{:02}-sha256-{digest}.png", index + 1)
                } else {
                    format!("image-{:02}.png", index + 1)
                };
                let path = dir.join(file_name);
                crate::artifacts::write_atomic_bytes(path.as_std_path(), &attachment.png_bytes)
                    .with_context(|| format!("writing image attachment {path}"))?;
                Ok(HarnessImageAttachment {
                    name: attachment.name.clone(),
                    path,
                    mime_type: "image/png".to_owned(),
                    width: attachment.width,
                    height: attachment.height,
                    size_bytes: attachment.size_bytes,
                })
            })
            .collect()
    }

    pub(super) fn persist_plan_image_attachments(
        &self,
        attachments: &[ComposerImageAttachment],
    ) -> Result<Vec<HarnessImageAttachment>> {
        self.persist_composer_images_list_to(
            attachments,
            interactive_transcript_dir(&self.state_dir)
                .join("attachments")
                .join(Uuid::new_v4().to_string()),
            false,
        )
    }

    pub(super) fn build_plan_implementation_options(
        &mut self,
        plan: PlanImplementation<'_>,
        cwd: &Utf8Path,
        composer: &mut ComposerState,
        display: &str,
        raw_prompt: &str,
    ) -> Result<Option<InteractiveLaunchOptions>> {
        crate::runtime_config::check_launch_harness_settings(&self.state_dir)?;
        let config = match self.chat_launch_config(cwd) {
            Ok(settings) => settings,
            Err(error) => {
                self.error_message = Some(error.to_string());
                return Ok(None);
            }
        };
        let harness = composer.interactive_harness;
        let preset = composer.interactive_preset.persistent();
        let prompt = raw_prompt.to_owned();
        if prompt.trim().is_empty()
            && composer.image_attachments.is_empty()
            && composer.text_files.is_empty()
        {
            return Ok(None);
        }
        let harness_options =
            self.interactive_harness_options_for_project(composer, harness, preset, None, &config);
        let writable =
            harness == InteractiveHarness::OpenCode && preset == InteractivePreset::Default;
        anyhow::ensure!(
            plan.confirmation.is_none() || writable,
            "OpenCode plan settings changed. Retry implementation."
        );
        if !composer.image_attachments.is_empty()
            && let Err(error) = self
                .composer_catalog()
                .validate_image_input(harness.harness_kind(), harness_options.model.as_deref())
        {
            self.error_message = Some(image_input_message(error));
            return Ok(None);
        }
        let mut options = InteractiveLaunchOptions {
            skill_source: None,
            permissions: None,
            opencode_approval: composer.opencode_approval,
            agent_selection: (harness == InteractiveHarness::OpenCode)
                .then(|| composer.active_target_config().agent_selection),
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: Some(display.to_owned()),
            submitted: None,
            prompt,
            skill: None,
            preset,
            harness_options,
            image_attachments: Vec::new(),
        };
        let checked = options
            .capture_permissions(cwd, harness, composer)
            .and_then(|_| self.reconcile_permissions(cwd, &options, Some((plan.origin, composer))));
        if plan.foreground {
            checked?;
        } else {
            checked.context("Background implementation stopped")?;
        }
        if writable {
            let ready = self.preflight_opencode_chat(
                cwd,
                &mut options,
                plan.confirmation,
                |app, options| {
                    let source = app
                        .codex_session_tab_ref_by_id(plan.origin.tab_id)
                        .map(|tab| {
                            (
                                tab.ask,
                                &tab.acp_edits,
                                tab.proposal.as_ref().map(|p| &p.text),
                            )
                        });
                    (
                        opencode::TrustAction::Plan(plan.origin, plan.choice, plan.foreground),
                        opencode::draft_key(composer, &(options, source)),
                    )
                },
            )?;
            if !ready {
                return Ok(None);
            }
            composer.opencode_approval = options.opencode_approval;
        }
        if matches!(
            harness,
            InteractiveHarness::OpenCode | InteractiveHarness::Claude
        ) {
            options.text_files.clone_from(&composer.text_files);
            crate::tui::opencode::persist(&mut options.text_files, &self.state_dir, None)?;
        } else if !composer.text_files.is_empty() {
            self.error_message = Some(
                "Select OpenCode or Claude Code, or remove the text attachments before sending."
                    .into(),
            );
            return Ok(None);
        }
        options.image_attachments =
            self.persist_plan_image_attachments(&composer.image_attachments)?;
        if harness == InteractiveHarness::Muse
            && !self.preflight_muse_plan(plan, cwd, composer, &options)?
        {
            return Ok(None);
        }
        self.error_message = None;
        Ok(Some(options))
    }

    fn validate_composer_image_input(&mut self, harness: HarnessKind, model: Option<&str>) -> bool {
        self.composer.image_attachments.is_empty() || self.validate_chat_images(harness, model)
    }

    fn validate_chat_images(&mut self, harness: HarnessKind, model: Option<&str>) -> bool {
        if harness.is_acp()
            && self
                .focused_acp_settings()
                .filter(|s| harness.real_kind() != HarnessKind::Copilot || !s.changes_model(model))
                .and_then(|session| session.images)
                == Some(false)
        {
            self.error_message = Some(format!(
                "This {} session does not accept images",
                harness.real_kind().display_name()
            ));
            return false;
        }
        if let Err(error) = self.composer_catalog().validate_image_input(harness, model) {
            self.error_message = Some(image_input_message(error));
            return false;
        }
        true
    }

    fn validate_workflow_image_capability_preflight(
        &mut self,
        target: &Utf8Path,
        graph: &WorkflowGraph,
        options: &TaskOptions,
    ) -> bool {
        if !self.composer.image_attachments.is_empty()
            && let Err(error) =
                crate::task_runner::validate_workflow_image_input(target, graph, options)
        {
            self.error_message = Some(image_input_message(error));
            return false;
        }
        true
    }

    fn workflow_composer_run_options(&self) -> TaskOptions {
        self.workflow_options(&self.composer.workflow_id)
    }

    fn composer_target_entries(&self) -> Vec<String> {
        match self.composer.mode {
            ComposerMode::Workflow => self
                .workflows
                .iter()
                .map(|workflow| workflow.id.clone())
                .collect(),
            ComposerMode::Interactive => InteractiveHarness::all()
                .map(|harness| harness.label().to_owned())
                .collect(),
        }
    }

    fn composer_antigravity_catalog(&self) -> crate::harness_catalog::HarnessCatalogEntry {
        self.composer_acp_catalog(InteractiveHarness::Antigravity).0
    }

    fn composer_acp_catalog(
        &self,
        harness: InteractiveHarness,
    ) -> (crate::harness_catalog::HarnessCatalogEntry, &'static str) {
        let discovered = self.composer_catalog().harness(harness.harness_kind());
        if let Some(tab) = self
            .focused_acp_session()
            .filter(|tab| tab.harness == harness)
            && let Some(session) = &tab.acp_settings
            && let Some(catalog) = session.model_catalog(&discovered)
        {
            let source = if tab.acp_settings_live {
                "fresh"
            } else {
                "cached"
            };
            return (catalog, source);
        }
        (
            discovered,
            self.catalog_model_source(self.composer_catalog(), harness.harness_kind()),
        )
    }

    pub(super) fn model_source(&self, h: HarnessKind) -> &'static str {
        self.catalog_model_source(&self.model_catalog, h)
    }

    fn catalog_model_source(&self, catalog: &HarnessCatalog, h: HarnessKind) -> &'static str {
        if h == HarnessKind::Muse && catalog.harness(h).models.is_empty() {
            "no discovered"
        } else if std::ptr::eq(catalog, &self.model_catalog) && self.fresh_catalogs.contains(&h) {
            "fresh"
        } else if catalog.harness(h) == HarnessCatalog::with_static_fallbacks().harness(h) {
            "built-in"
        } else {
            "cached"
        }
    }

    pub(super) fn with_model_status(
        &self,
        catalog: &HarnessCatalog,
        harness: HarnessKind,
        role: Option<HarnessRole>,
        entries: Vec<PickerEntry>,
    ) -> Vec<PickerEntry> {
        let h = harness.real_kind();
        let mut displayed = catalog.harness(h);
        if displayed.models.is_empty() && h == HarnessKind::Codex {
            displayed.models = catalog.selectable_models_for_harness(h, role);
        }
        self.label_model_entries(
            h,
            entries,
            self.catalog_model_source(catalog, h),
            &displayed,
        )
    }

    fn label_model_entries(
        &self,
        h: HarnessKind,
        mut entries: Vec<PickerEntry>,
        source: &str,
        catalog: &crate::harness_catalog::HarnessCatalogEntry,
    ) -> Vec<PickerEntry> {
        use crate::doctor::Readiness;
        let warning = match self
            .doctor_report
            .as_ref()
            .and_then(|report| report.harnesses.iter().find(|c| c.name == h.harness_id()))
        {
            Some(capability) => match capability.readiness() {
                Readiness::Ready => "",
                Readiness::Unknown => ", unknown",
                Readiness::Unavailable => ", unavailable",
                Readiness::Attention if capability.auth.contains("trust") => ", trust",
                Readiness::Attention if capability.auth.contains("codex login") => ", codex login",
                Readiness::Attention => ", sign-in",
            },
            None => "",
        };
        for entry in &mut entries {
            let source = if entry.value.is_empty()
                || catalog.models.iter().any(|m| m.value == entry.value)
            {
                source
            } else {
                "saved"
            };
            // Resolve typed short-label collisions before adding the status prefix,
            // while the preset label can still be compared with the literal input.
            if let Some(ComposerPopover::Model {
                value,
                selected_preset: None,
                ..
            }) = &self.composer.popover
                && !entry.value.is_empty()
                && *value == entry.label
            {
                entry.label.clone_from(&entry.value);
            }
            let source = if h == HarnessKind::OpenCode && !entry.value.is_empty() {
                if source == "saved" {
                    "Unverified"
                } else if catalog.discovered_effort_models.contains(&entry.value)
                    && catalog
                        .models
                        .iter()
                        .any(|m| m.value == entry.value && m.efforts.is_empty())
                {
                    "Default only"
                } else if !catalog.discovered_effort_models.contains(&entry.value)
                    && (self.model_catalog_pending || self.model_probes.contains(&entry.value))
                {
                    "Loading"
                } else if self
                    .model_catalog_warning
                    .as_ref()
                    .is_some_and(|w| w.contains("OpenCode"))
                {
                    "Discovery failed"
                } else {
                    source
                }
            } else {
                source
            };
            let label = if source == "fresh" {
                warning.trim_start_matches(", ").to_owned()
            } else {
                format!("{source}{warning}")
            };
            if !label.is_empty() {
                entry.label = format!("({label}) {}", entry.label);
            }
        }
        entries
    }

    pub(super) fn composer_model_entries(&self) -> Vec<PickerEntry> {
        let harness = self.composer.active_harness();
        let target_config = self.composer.active_target_config();
        let effective_model = self
            .effective_composer_target_config(harness, self.composer.interactive_preset)
            .model;
        let automatic_model = (target_config.model.is_none()
            || effective_model != target_config.model)
            .then_some(effective_model)
            .flatten();
        if harness.is_acp() {
            let (catalog, source) = self.composer_acp_catalog(harness);
            let saved = self.composer_launch_target_config(
                harness,
                self.composer.interactive_preset,
                self.composer_profiles(),
            );
            let in_session = self.focused_acp_settings().is_some();
            let presets = target_config
                .model_presets
                .iter()
                .cloned()
                .chain(
                    saved
                        .model
                        .filter(|model| !in_session || Some(model) == automatic_model.as_ref()),
                )
                .filter_map(|preset| match harness {
                    InteractiveHarness::Antigravity if in_session => None,
                    InteractiveHarness::Antigravity => {
                        catalog.antigravity_selection(Some(&preset), None).0
                    }
                    _ => Some(preset),
                })
                .chain(automatic_model);
            let entries =
                picker_entries_for_models(harness.harness_kind(), catalog.models.clone(), presets);
            return self.label_model_entries(harness.harness_kind(), entries, source, &catalog);
        }
        let saved_model = target_config
            .model
            .filter(|_| self.focused_chat().is_some());
        let entries = model_picker_entries(
            self.composer_catalog(),
            harness.harness_kind(),
            Some(interactive_preset_role(self.composer.interactive_preset)),
            target_config
                .model_presets
                .into_iter()
                .chain(saved_model)
                .chain(automatic_model),
        );
        self.with_model_status(
            self.composer_catalog(),
            harness.harness_kind(),
            Some(interactive_preset_role(self.composer.interactive_preset)),
            entries,
        )
    }

    fn composer_profile_cache(&self) -> Option<&CachedWorkflowTargetSettings> {
        let root = self
            .workflow_target_git_root
            .as_deref()
            .filter(|root| *root != self.state_dir)?;
        self.workflow_target_settings_cache
            .as_ref()
            .filter(|cached| cached.root == root)
    }

    fn composer_catalog(&self) -> &HarnessCatalog {
        self.composer_profile_cache()
            .map_or(&self.model_catalog, |cached| &cached.catalog)
    }

    fn composer_profiles(&self) -> &crate::harness_config::ForgraConfig {
        self.composer_profile_cache()
            .map_or(&self.forgra_config, |cached| &cached.config)
    }

    pub(super) fn effective_composer_target_config(
        &self,
        harness: InteractiveHarness,
        preset: InteractivePreset,
    ) -> ComposerTargetConfig {
        self.effective_composer_target_config_with(
            &self.composer,
            harness,
            preset,
            self.focused_ask().is_some(),
            self.focused_acp_session(),
        )
    }

    pub(super) fn effective_composer_target_config_with(
        &self,
        composer: &ComposerState,
        harness: InteractiveHarness,
        preset: InteractivePreset,
        ask: bool,
        acp_tab: Option<&CodexSessionTab>,
    ) -> ComposerTargetConfig {
        if ask {
            return composer.active_target_config();
        }
        if harness.is_acp() && acp_tab.is_some_and(|tab| tab.acp_settings.is_some()) {
            return self.composer_picker_config_for(composer, harness, preset, acp_tab);
        }
        let mut config = self.composer_launch_target_config_for(
            composer,
            harness,
            preset,
            self.composer_profiles(),
        );
        if harness == InteractiveHarness::Antigravity {
            self.composer_catalog()
                .preview_antigravity_selection(&mut config.model, &mut config.effort);
        }
        config
    }

    fn composer_picker_config(
        &self,
        harness: InteractiveHarness,
        preset: InteractivePreset,
    ) -> ComposerTargetConfig {
        if self.focused_ask().is_some()
            || (harness == InteractiveHarness::Antigravity && self.focused_acp_session().is_none())
        {
            return self.composer.active_target_config();
        }
        self.composer_picker_config_for(&self.composer, harness, preset, self.focused_acp_session())
    }

    fn composer_picker_config_for(
        &self,
        composer: &ComposerState,
        harness: InteractiveHarness,
        preset: InteractivePreset,
        acp_tab: Option<&CodexSessionTab>,
    ) -> ComposerTargetConfig {
        if !harness.is_acp() || acp_tab.is_none_or(|tab| tab.resolve_acp_defaults) {
            return self.composer_launch_target_config_for(
                composer,
                harness,
                preset,
                self.composer_profiles(),
            );
        }
        let mut config = composer.targets.get(&harness).cloned().unwrap_or_default();
        if let Some(tab) = acp_tab
            && let Some(session) = &tab.acp_settings
        {
            let (model, effort) = session.current_model_selection();
            config.model = tab.acp_edits.model.clone().or(model);
            config.effort = tab.acp_edits.effort.clone();
            if config.effort.is_none() && !session.changes_model(tab.acp_edits.model.as_deref()) {
                config.effort = effort;
            }
        }
        if harness == InteractiveHarness::Antigravity {
            (config.model, config.effort) = self
                .composer_antigravity_catalog()
                .antigravity_selection(config.model.as_deref(), config.effort.as_deref());
        }
        config
    }

    pub(super) fn composer_launch_target_config(
        &self,
        harness: InteractiveHarness,
        preset: InteractivePreset,
        profiles: &crate::harness_config::ForgraConfig,
    ) -> ComposerTargetConfig {
        self.composer_launch_target_config_for(&self.composer, harness, preset, profiles)
    }

    fn composer_launch_target_config_for(
        &self,
        composer: &ComposerState,
        harness: InteractiveHarness,
        preset: InteractivePreset,
        profiles: &crate::harness_config::ForgraConfig,
    ) -> ComposerTargetConfig {
        let mut config = composer.targets.get(&harness).cloned().unwrap_or_default();
        let harness_kind = harness.harness_kind();
        let role = interactive_preset_role(preset);
        if harness_kind != HarnessKind::Codex {
            config.codex_service_tier = None;
        }
        if harness_kind == HarnessKind::OpenCode
            && config.agent_selection == AgentSelection::Inherit
            && let Some(profile) = crate::harness_config::profile_for_role(profiles, role)
        {
            config.agent_selection = profile
                .opencode_agent
                .clone()
                .map(AgentSelection::Explicit)
                .unwrap_or_default();
        }
        let profile = crate::harness_config::HarnessProfile {
            opencode_agent: None,
            harness: harness_kind,
            model: config.model.clone(),
            effort: config.effort.clone(),
            codex_service_tier: config.codex_service_tier,
            codex_sandbox: None,
            approval_policy: None,
        };
        let resolved = crate::harness_config::effective_profile_from_base_with_preset(
            self.composer_catalog(),
            Some(role),
            profile,
            profiles.model_preset,
        );
        config.model = resolved.model;
        config.effort = resolved.effort;
        config
    }

    pub(super) fn interactive_harness_options_for_launch(
        &self,
        cwd: &Utf8Path,
        harness: InteractiveHarness,
        preset: InteractivePreset,
    ) -> Result<HarnessOptions> {
        let config = self.chat_launch_config(cwd)?;
        let ask = self.focused_ask_role();
        let mut options = self.interactive_harness_options_for_project(
            &self.composer,
            harness,
            preset,
            ask,
            &config,
        );
        if ask.is_none() {
            permissions::Snapshot::load(cwd, harness, preset, &self.composer)?.apply(&mut options);
        }
        Ok(options)
    }

    fn interactive_harness_options_for_project(
        &self,
        composer: &ComposerState,
        harness: InteractiveHarness,
        preset: InteractivePreset,
        ask: Option<HarnessRole>,
        project: &crate::harness_config::ForgraConfig,
    ) -> HarnessOptions {
        if let Some(role) = ask {
            let mut options = composer.active_target_config().harness_options();
            if harness == InteractiveHarness::Codex && options.codex_service_tier.is_none() {
                options.codex_service_tier = Some(self.composer_role_speed_for(role));
            }
            restrict_ask(&mut options);
            return options;
        }
        let mut options = self
            .composer_launch_target_config_for(composer, harness, preset, project)
            .harness_options();
        let profile = profile_for_role_or_default(project, interactive_preset_role(preset));
        if harness == InteractiveHarness::Codex && options.codex_service_tier.is_none() {
            options.codex_service_tier = profile.codex_service_tier;
        }
        options
    }

    fn chat_launch_config(&self, cwd: &Utf8Path) -> Result<crate::harness_config::ForgraConfig> {
        let root = crate::git::GitRepo::discover(cwd)?
            .map_or_else(|| self.state_dir.clone(), |repo| repo.root);
        crate::runtime_config::load_repo_launch_config(&root, &self.state_dir)
    }

    fn composer_effort_entries(&self) -> Vec<PickerEntry> {
        let harness = self.composer.active_harness();
        let target_config =
            self.effective_composer_target_config(harness, self.composer.interactive_preset);
        if harness.is_acp() {
            let (catalog, _) = self.composer_acp_catalog(harness);
            let efforts = target_config
                .model
                .as_deref()
                .and_then(|model| catalog.model_efforts(harness.harness_kind(), model))
                .unwrap_or_default();
            return picker_entries_for_efforts(
                harness.harness_kind(),
                efforts,
                target_config.effort.as_deref(),
            );
        }
        effort_picker_entries(
            self.composer_catalog(),
            harness.harness_kind(),
            target_config.model.as_deref(),
            target_config.effort.as_deref(),
        )
    }

    fn reconcile_composer_speed(&mut self) {
        if self.composer.active_harness() == InteractiveHarness::Codex {
            let inherited = self.composer_role_speed();
            let active = self.effective_composer_target_config(
                InteractiveHarness::Codex,
                self.composer.interactive_preset,
            );
            if let Some(speed) = self.composer_catalog().speed_downgrade(
                active.model.as_deref(),
                active.codex_service_tier.unwrap_or(inherited),
            ) {
                self.composer.active_target_config_mut().codex_service_tier =
                    (speed != inherited).then_some(speed);
            }
        }
    }

    fn composer_speed_entries(&self) -> Vec<(String, Option<CodexServiceTierOverride>, bool)> {
        if self.composer.interactive_harness != InteractiveHarness::Codex {
            return Vec::new();
        }
        let target = self.effective_composer_target_config(
            InteractiveHarness::Codex,
            self.composer.interactive_preset,
        );
        Self::speed_entries(
            self.composer_catalog(),
            target.model.as_deref(),
            Some(self.composer_role_speed()),
        )
    }

    fn focused_ask_role(&self) -> Option<HarnessRole> {
        self.focused_chat()
            .and_then(|tab| tab.ask.map(|_| tab.ask_role))
    }

    pub(super) fn composer_role_speed(&self) -> CodexServiceTier {
        let role = self
            .focused_ask_role()
            .unwrap_or_else(|| interactive_preset_role(self.composer.interactive_preset));
        self.composer_role_speed_for(role)
    }

    pub(super) fn composer_role_speed_for(&self, role: HarnessRole) -> CodexServiceTier {
        if role == HarnessRole::Explain {
            return self
                .effective_role_profile(role)
                .codex_service_tier
                .unwrap_or_default();
        }
        profile_for_role_or_default(&self.forgra_config, role)
            .codex_service_tier
            .unwrap_or_default()
    }

    pub(super) fn speed_entries(
        catalog: &HarnessCatalog,
        model: Option<&str>,
        inherited: Option<CodexServiceTier>,
    ) -> Vec<(String, Option<CodexServiceTier>, bool)> {
        CodexServiceTier::ALL
            .into_iter()
            .map(|speed| {
                let enabled =
                    catalog.speed_capability(model, speed) != CodexFastCapability::Unsupported;
                let mut label = speed.display_label().to_owned();
                if Some(speed) == inherited {
                    label.push_str(" (role default)");
                }
                if !enabled {
                    label.push_str(" (unsupported by model)");
                }
                (label, (Some(speed) != inherited).then_some(speed), enabled)
            })
            .collect()
    }

    fn workflow_speed_entries(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<(String, Option<CodexServiceTierOverride>, bool)> {
        let profiles = self.workflow_preview_profiles(workflow_id);
        if profiles.disabled(workflow_id, &step.id) {
            return Vec::new();
        }
        let mut candidates = profiles.candidates(step);
        let automatic = candidates.len() > 1;
        candidates.retain(|p| p.harness.real_kind() == HarnessKind::Codex);
        let Some(profile) = candidates.first() else {
            return Vec::new();
        };
        if automatic {
            return CodexServiceTier::ALL
                .into_iter()
                .map(|speed| {
                    let enabled = candidates.iter().any(|p| {
                        profiles.catalog.speed_capability(p.model.as_deref(), speed)
                            != CodexFastCapability::Unsupported
                    });
                    let mut label = speed.display_label().to_owned();
                    if !enabled {
                        label.push_str(" (unsupported by model)");
                    }
                    (label, Some(speed), enabled)
                })
                .collect();
        }
        Self::speed_entries(
            &profiles.catalog,
            profile.model.as_deref(),
            Some(profiles.role_speed(step)),
        )
    }

    pub(super) fn persist_composer_config(&mut self) {
        self.save_composer_selection(false);
    }

    pub(super) fn persist_chat_selection(&mut self, id: Uuid, ask: bool, picked_effort: bool) {
        let composer = if self.chat_composer.as_ref().is_some_and(|c| c.0 == id) {
            &self.composer
        } else if let Some(draft) = self.chat_drafts.get(&id) {
            draft
        } else {
            return;
        };
        if ask {
            let mut settings = composer.active_target_config().harness_options();
            restrict_ask(&mut settings);
            let preset = composer.interactive_preset.persistent();
            self.update_interactive_session(id, |r| {
                let mut selections = settings.clone();
                // Ask settings include the inherited workflow effort. Only a
                // deliberate picker selection carries over to implementation.
                if !picked_effort {
                    selections.effort = r
                        .composer_settings
                        .as_ref()
                        .and_then(|(_, previous)| previous.effort.clone())
                        .filter(|effort| Some(effort) == settings.effort.as_ref());
                }
                r.composer_settings = Some((preset, selections));
                if let Some(ask) = &mut r.ask {
                    ask.settings = settings;
                }
            });
        } else {
            let selections = (composer.interactive_preset, composer.chat_selections());
            let opencode = composer.opencode_approval;
            let selection = composer.active_target_config().agent_selection;
            self.update_interactive_session(id, |record| {
                if record.harness == InteractiveHarness::OpenCode {
                    record.opencode_approval = opencode;
                    record.agent_selection = Some(selection);
                }
                record.composer_settings = Some(selections);
            });
        }
    }

    fn save_composer_selection(&mut self, picked_effort: bool) {
        if !self.ensure_workspace_owner("update composer settings") {
            return;
        }
        if let Some((id, _)) = &self.chat_composer {
            let id = *id;
            if let Some(tab) = self.active_pane_tab_id()
                && let Some(chat) = self.codex_session_tab_mut_by_id(tab)
                && chat.awaiting_validation()
            {
                *chat.pending_settings.get_or_insert(false) |= picked_effort;
                return;
            }
            let ask = self.focused_ask().is_some();
            self.persist_chat_selection(id, ask, picked_effort);
            if ask {
                return;
            }
        }
        let config = if let Some((_, dashboard)) = &mut self.chat_composer {
            dashboard.interactive_harness = self.composer.interactive_harness;
            let harness = self.composer.interactive_harness;
            if let Some(target) = self.composer.targets.get(&harness) {
                let mut saved = target.clone();
                saved.agent_selection = AgentSelection::Inherit;
                // Resolved Plan defaults belong only to the implementation chat.
                if let Some((provider, pinned)) = &mut self.composer.implementation_target
                    && *provider == harness
                {
                    let previous = dashboard.targets.get(&harness).cloned().unwrap_or_default();
                    if saved.model == pinned.model {
                        saved.model = previous.model.clone();
                    }
                    if saved.effort == pinned.effort {
                        saved.effort = previous.effort.clone();
                    }
                    if saved.codex_service_tier == pinned.codex_service_tier {
                        saved.codex_service_tier = previous.codex_service_tier;
                    }
                    pinned.clone_from(target);
                    if saved != previous {
                        dashboard.targets.insert(harness, saved);
                    }
                } else {
                    dashboard.targets.insert(harness, saved);
                }
            } else {
                dashboard.targets.remove(&harness);
            }
            let config = dashboard.config();
            if let Some(id) = self.active_pane_tab_id()
                && let Some(tab) = self.codex_session_tab_mut_by_id(id)
                && tab.is_draft
            {
                tab.harness = harness;
                tab.title = format!("{} draft", harness.label());
            }
            config
        } else {
            self.composer.config()
        };
        match save_tui_composer_config(&self.state_dir, &config) {
            Ok(()) => self.config_warning = None,
            Err(error) => self.config_warning = Some(format!("TUI config save failed: {error:#}")),
        }
    }

    fn record_before_submit(&mut self) {
        if let Some(line) = slash_command_line(&self.composer.prompt) {
            let (token, _) = split_slash_command_line(line);
            if slash_command_by_name_with_skills(
                token,
                &self.workflows,
                self.discovered_skill_names(),
            )
            .is_some_and(|command| {
                matches!(command.kind, SlashCommandKind::InteractiveSelector { .. })
                    && self.chat_command_allowed(&command)
            }) {
                // Selection records the actual completion, which can differ from the token.
                return;
            }
        }
        if self.focused_chat().is_none() {
            self.record_composer_prompt_history();
        }
    }

    pub(super) fn record_composer_prompt_history(&mut self) {
        self.record_history_entry(self.composer.prompt.clone());
    }

    fn record_history_entry(&mut self, entry: String) {
        if self.composer.record_prompt_history(entry) {
            if self.focused_ask().is_none()
                && let Some((_, dashboard)) = &mut self.chat_composer
            {
                dashboard
                    .prompt_history
                    .clone_from(&self.composer.prompt_history);
            }
            self.persist_tui_state();
        }
    }

    pub(super) fn scroll_composer_workflow_preview(&mut self, delta: isize) {
        if self.dashboard_composer_busy() {
            return;
        }
        const STEP: usize = 8;
        self.composer.workflow_preview_manual_scroll = true;
        self.composer.workflow_preview_reveal_step = None;
        if delta > 0 {
            self.composer.workflow_preview_scroll_x = self
                .composer
                .workflow_preview_scroll_x
                .saturating_add(STEP.saturating_mul(delta as usize));
        } else if delta < 0 {
            self.composer.workflow_preview_scroll_x = self
                .composer
                .workflow_preview_scroll_x
                .saturating_sub(STEP.saturating_mul(delta.unsigned_abs()));
        }
    }
}

pub(super) fn composer_chip_style(
    chip: ComposerChip,
    focused: bool,
    palette: ThemePalette,
) -> Style {
    let color = match chip {
        ComposerChip::Mode => palette.accent,
        ComposerChip::Target => palette.renamed,
        ComposerChip::Model => palette.warning,
        ComposerChip::Effort => palette.success,
        ComposerChip::Speed => palette.accent,
    };
    let style = Style::default().fg(color);
    if focused {
        style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        style
    }
}

fn warning_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Nerd => "",
        IconMode::Unicode | IconMode::Ascii => "!",
    }
}

fn image_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "img",
        IconMode::Unicode => "▣",
        IconMode::Nerd => "",
    }
}

fn format_attachment_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    if bytes >= MB {
        format!("{:.1}MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1}KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes}B")
    }
}

fn encode_clipboard_image_as_png(image: ClipboardImage) -> Result<ComposerImageAttachment> {
    let width = u32::try_from(image.width).context("clipboard image width is too large")?;
    let height = u32::try_from(image.height).context("clipboard image height is too large")?;
    let expected_len = image
        .width
        .checked_mul(image.height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| anyhow!("clipboard image dimensions are too large"))?;
    if image.bytes.len() != expected_len {
        bail!(
            "clipboard image byte length {} does not match {}x{} RGBA data",
            image.bytes.len(),
            image.width,
            image.height
        );
    }
    let buffer =
        image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(width, height, image.bytes)
            .ok_or_else(|| anyhow!("clipboard image data could not be decoded as RGBA"))?;
    let mut cursor = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .context("encoding clipboard image as PNG")?;
    let png_bytes = cursor.into_inner();
    Ok(ComposerImageAttachment {
        name: "image.png".to_owned(),
        width,
        height,
        size_bytes: png_bytes.len() as u64,
        png_bytes,
    })
}

pub(super) fn composer_focus_for_chip(chip: ComposerChip) -> ComposerFocus {
    match chip {
        ComposerChip::Mode => ComposerFocus::Mode,
        ComposerChip::Target => ComposerFocus::Target,
        ComposerChip::Model => ComposerFocus::Model,
        ComposerChip::Effort => ComposerFocus::Effort,
        ComposerChip::Speed => ComposerFocus::Speed,
    }
}

pub(super) fn composer_height_for_mode(mode: ComposerMode) -> u16 {
    match mode {
        ComposerMode::Workflow => COMPOSER_WORKFLOW_HEIGHT,
        ComposerMode::Interactive => COMPOSER_HEIGHT,
    }
}

pub(super) fn dynamic_composer_height_for_area(
    composer: &ComposerState,
    mode: ComposerMode,
    area_width: u16,
    area_height: u16,
    content_reserve_rows: u16,
    tiny_terminal_reserve_rows: u16,
) -> u16 {
    if area_height == 0 {
        return 0;
    }
    let attachment_rows =
        u16::from(!composer.image_attachments.is_empty() || !composer.text_files.is_empty());
    let minimum_height = composer_height_for_mode(mode) + attachment_rows;
    let desired_height = composer_fixed_rows_for_mode(mode)
        .saturating_add(attachment_rows)
        .saturating_add(desired_composer_prompt_rows(composer, area_width));
    if area_height >= minimum_height.saturating_add(content_reserve_rows) {
        return desired_height
            .min(area_height.saturating_sub(content_reserve_rows))
            .max(minimum_height);
    }
    minimum_height.min(area_height.saturating_sub(tiny_terminal_reserve_rows))
}

fn composer_fixed_rows_for_mode(mode: ComposerMode) -> u16 {
    match mode {
        ComposerMode::Workflow => COMPOSER_HEADER_ROWS + COMPOSER_WORKFLOW_PREVIEW_ROWS,
        ComposerMode::Interactive => COMPOSER_HEADER_ROWS,
    }
}

fn desired_composer_prompt_rows(composer: &ComposerState, area_width: u16) -> u16 {
    let prompt_width = usize::from(area_width).saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH);
    let display_model = composer_prompt_display_model(composer);
    let row_count = prompt_visual_rows_for_viewport(&display_model.text, prompt_width, None)
        .len()
        .max(COMPOSER_PROMPT_ROW_COUNT);
    row_count.min(usize::from(u16::MAX)) as u16
}

pub(super) fn next_composer_focus_for_mode(
    focus: ComposerFocus,
    mode: ComposerMode,
) -> ComposerFocus {
    cycle_composer_focus(focus, composer_focus_order(mode), true)
}

pub(super) fn previous_composer_focus_for_mode(
    focus: ComposerFocus,
    mode: ComposerMode,
) -> ComposerFocus {
    cycle_composer_focus(focus, composer_focus_order(mode), false)
}

fn composer_focus_order(mode: ComposerMode) -> &'static [ComposerFocus] {
    match mode {
        ComposerMode::Workflow => WORKFLOW_COMPOSER_FOCUS_ORDER,
        ComposerMode::Interactive => INTERACTIVE_COMPOSER_FOCUS_ORDER,
    }
}

fn cycle_composer_focus(
    focus: ComposerFocus,
    order: &'static [ComposerFocus],
    forward: bool,
) -> ComposerFocus {
    let fallback = if forward { order.first() } else { order.last() };
    let Some(index) = order.iter().position(|candidate| *candidate == focus) else {
        return *fallback.expect("composer focus order is non-empty");
    };
    let next = if forward {
        (index + 1) % order.len()
    } else {
        (index + order.len() - 1) % order.len()
    };
    order[next]
}

fn composer_mode_entries() -> Vec<String> {
    ComposerMode::all()
        .map(|mode| mode.label().to_owned())
        .collect()
}

fn image_input_message(mut error: anyhow::Error) -> String {
    if let Some(input) = error.downcast_mut::<crate::harness_catalog::UnsupportedImageInput>() {
        input.model = model_label(&input.model);
    }
    format!("{error:#}")
}

fn normalize_audit_codebase_modules(
    modules: Vec<AuditCodebaseModule>,
    max_modules: usize,
) -> Result<Vec<AuditCodebaseModuleReview>> {
    if modules.is_empty() {
        bail!("/audit-codebase returned no modules");
    }
    let mut normalized = Vec::new();
    let mut seen_names = BTreeSet::new();
    for module in modules {
        let name = module.name.trim().to_owned();
        let description = module.description.trim().to_owned();
        let rationale = module.rationale.trim().to_owned();
        let paths = module
            .paths
            .into_iter()
            .map(|path| path.trim().trim_matches('/').trim_matches('\\').to_owned())
            .filter(|path| !path.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if name.is_empty() || description.is_empty() || rationale.is_empty() || paths.is_empty() {
            bail!("/audit-codebase returned a module with blank fields");
        }
        let key = name.to_lowercase();
        if !seen_names.insert(key) {
            continue;
        }
        normalized.push(AuditCodebaseModuleReview {
            name,
            description,
            paths,
            rationale,
            module_index: normalized.len() + 1,
        });
        if normalized.len() >= max_modules {
            break;
        }
    }
    if normalized.is_empty() {
        bail!("/audit-codebase returned no usable modules");
    }
    Ok(normalized)
}

fn is_audit_codebase_summary_metadata(metadata: &TaskMetadata) -> bool {
    metadata.workflow_id == AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID
        && metadata
            .input
            .as_ref()
            .and_then(|input| input.input.as_ref())
            .and_then(|input| input.get("audit_codebase"))
            .and_then(|audit| audit.get("kind"))
            .and_then(serde_json::Value::as_str)
            == Some("summary")
}

fn audit_findings_action_from_summary_metadata(
    metadata: &TaskMetadata,
) -> Result<AuditFindingsAction> {
    metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
        .and_then(|input| input.get("audit_codebase"))
        .and_then(|audit| audit.get("findings_action"))
        .and_then(serde_json::Value::as_str)
        .map(AuditFindingsAction::parse)
        .transpose()
        .map(|action| action.unwrap_or_default())
}

fn audit_min_severity_from_summary_metadata(
    metadata: &TaskMetadata,
) -> Result<Option<AuditSeverity>> {
    metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
        .and_then(|input| input.get("audit_codebase"))
        .and_then(|audit| audit.get("min_severity"))
        .and_then(serde_json::Value::as_str)
        .map(AuditSeverity::parse)
        .transpose()
}

fn audit_findings_status_message(
    findings_action: AuditFindingsAction,
    success_count: usize,
    failure_count: usize,
) -> String {
    match findings_action {
        AuditFindingsAction::Dialog => "audit findings ready".to_owned(),
        AuditFindingsAction::Backlog => format_audit_findings_action_status(
            "created",
            success_count,
            "backlog item",
            failure_count,
        ),
        AuditFindingsAction::QueueNow => {
            format_audit_findings_action_status("queued", success_count, "fix task", failure_count)
        }
    }
}

fn format_audit_findings_action_status(
    verb: &str,
    success_count: usize,
    noun: &str,
    failure_count: usize,
) -> String {
    let noun = pluralize(noun, success_count);
    if failure_count == 0 {
        format!("audit findings ready; {verb} {success_count} {noun}")
    } else {
        format!("audit findings ready; {verb} {success_count} {noun}, {failure_count} failed")
    }
}

fn pluralize(noun: &str, count: usize) -> String {
    if count == 1 {
        noun.to_owned()
    } else {
        format!("{noun}s")
    }
}

fn audit_findings_dialog_from_summary(
    summary_task_id: Uuid,
    metadata: &TaskMetadata,
    output: serde_json::Value,
) -> Result<AuditFindingsDialog> {
    let output: AuditCodebaseSummaryResult = serde_json::from_value(output)
        .with_context(|| "reading V2 /audit-codebase summary artifact")?;
    let audit = metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
        .and_then(|input| input.get("audit_codebase"))
        .ok_or_else(|| anyhow!("/audit-codebase summary metadata is missing audit_codebase"))?;
    let workflow_id = audit
        .get("selected_workflow_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_COMPOSER_WORKFLOW)
        .to_owned();
    let options = audit
        .get("selected_task_options")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .with_context(|| "reading captured /audit-codebase workflow options")?
        .unwrap_or_default();
    let min_severity = audit_min_severity_from_summary_metadata(metadata)?;
    let findings = output
        .findings
        .into_iter()
        .map(|finding| AuditFindingDialogItem {
            finding,
            created: None,
        })
        .collect::<Vec<_>>();

    Ok(AuditFindingsDialog {
        summary_task_id,
        target: metadata.target.clone(),
        workflow_id,
        options,
        summary: output.summary,
        empty_message: Some("No actionable audit findings were reported.".to_owned()),
        min_severity,
        findings,
        gaps: output.gaps,
        filter: AuditCardFilter::Actionable,
        selected: 0,
        selected_action: AuditFindingAction::Backlog,
        scroll: 0,
    })
}

pub(in crate::tui) fn audit_codebase_finding_meets_min_severity(
    finding: &AuditCodebaseFinding,
    min_severity: Option<AuditSeverity>,
) -> bool {
    match min_severity {
        None => true,
        Some(min_severity) => AuditSeverity::from_label(finding.severity.as_str())
            .is_some_and(|severity| severity >= min_severity),
    }
}

pub(super) fn audit_codebase_categories(deep: bool) -> Vec<AuditCategory> {
    let mut categories = vec![
        AuditCategory {
            slug: "correctness",
            title: "correctness/defect detection",
            prompt_focus: "Find likely correctness bugs, missed edge cases, broken invariants, data-loss risks, and behavior regressions.",
        },
        AuditCategory {
            slug: "security",
            title: "security bugs/trust boundaries",
            prompt_focus: "Inspect trust boundaries, input validation, credential handling, command execution, filesystem access, and permission assumptions.",
        },
        AuditCategory {
            slug: "architecture",
            title: "architecture/maintainability",
            prompt_focus: "Evaluate module boundaries, ownership, coupling, duplication, abstractions, naming, and long-term change risk.",
        },
        AuditCategory {
            slug: "tests",
            title: "tests/verification gaps",
            prompt_focus: "Identify missing tests, brittle coverage, fake/live behavior gaps, fixtures that hide regressions, and checks that should be added.",
        },
        AuditCategory {
            slug: "reliability",
            title: "reliability/performance/operability",
            prompt_focus: "Review concurrency, cancellation, retries, persistence, resource use, performance hotspots, observability, and operational failure modes.",
        },
    ];
    if deep {
        categories.extend([
            AuditCategory {
                slug: "api_ux",
                title: "API/UX/workflow ergonomics",
                prompt_focus: "Review user and developer workflows, CLI/TUI affordances, error messages, defaults, discoverability, and friction.",
            },
            AuditCategory {
                slug: "docs",
                title: "documentation/onboarding/supportability",
                prompt_focus: "Review docs, onboarding paths, examples, support diagnostics, troubleshooting guidance, and maintenance handoffs.",
            },
        ]);
    }
    categories
}

pub(super) fn audit_codebase_generated_task_count(batch: &AuditCodebaseBatch) -> usize {
    let audit_pairs = batch.modules.len() * batch.categories.len();
    let prompt_refiners = if batch.request.deep { audit_pairs } else { 0 };
    1 + prompt_refiners + audit_pairs + 1
}

fn dedup_task_ids(task_ids: impl IntoIterator<Item = Uuid>) -> Vec<Uuid> {
    let mut seen = BTreeSet::new();
    let mut deduped = Vec::new();
    for task_id in task_ids {
        if seen.insert(task_id) {
            deduped.push(task_id);
        }
    }
    deduped
}

pub(super) fn audit_codebase_confirmation_message(
    batch: &AuditCodebaseBatch,
    count: usize,
) -> String {
    if batch.request.deep {
        format!(
            "/audit-codebase will enqueue {count} task(s): inventory plus {} prompt-refinement task(s), {} module(s) x {} audit categories, plus summary. Continue?",
            batch.modules.len() * batch.categories.len(),
            batch.modules.len(),
            batch.categories.len()
        )
    } else {
        format!(
            "/audit-codebase will enqueue {count} task(s): inventory plus {} module(s) x {} audit categories plus summary. Continue?",
            batch.modules.len(),
            batch.categories.len()
        )
    }
}

fn audit_codebase_child_metadata(
    batch: &AuditCodebaseBatch,
    kind: &str,
    module: Option<&AuditCodebaseModuleReview>,
    category: Option<&AuditCategory>,
) -> serde_json::Value {
    let mut value = serde_json::json!({
        "audit_codebase": {
            "extractor_task_id": batch.extractor_task_id.to_string(),
            "kind": kind,
            "focus": &batch.request.focus,
            "deep": batch.request.deep,
            "max_modules": batch.request.max_modules,
            "module_count": batch.modules.len(),
            "category_count": batch.categories.len(),
        }
    });
    if let Some(object) = value
        .get_mut("audit_codebase")
        .and_then(serde_json::Value::as_object_mut)
    {
        if let Some(module) = module {
            object.insert("module".to_owned(), serde_json::json!(module.name));
            object.insert(
                "module_index".to_owned(),
                serde_json::json!(module.module_index),
            );
            object.insert("paths".to_owned(), serde_json::json!(&module.paths));
        }
        if let Some(category) = category {
            object.insert("category".to_owned(), serde_json::json!(category.slug));
            object.insert(
                "category_title".to_owned(),
                serde_json::json!(category.title),
            );
        }
    }
    value
}

fn add_audit_min_severity(value: &mut serde_json::Value, min_severity: Option<AuditSeverity>) {
    if let Some(min_severity) = min_severity
        && let Some(object) = value.as_object_mut()
    {
        object.insert(
            "min_severity".to_owned(),
            serde_json::json!(min_severity.as_str()),
        );
    }
}

fn audit_codebase_audit_metadata(
    batch: &AuditCodebaseBatch,
    module: &AuditCodebaseModuleReview,
    category: &AuditCategory,
    prompt_refinement: Option<(Uuid, &Utf8Path)>,
) -> serde_json::Value {
    let mut value = audit_codebase_child_metadata(batch, "audit", Some(module), Some(category));
    if let Some((task_id, artifact_path)) = prompt_refinement
        && let Some(object) = value
            .get_mut("audit_codebase")
            .and_then(serde_json::Value::as_object_mut)
    {
        object.insert(
            "prompt_refinement_task_id".to_owned(),
            serde_json::json!(task_id.to_string()),
        );
        object.insert(
            "prompt_refinement_artifact".to_owned(),
            serde_json::json!(artifact_path.as_str()),
        );
    }
    value
}

fn audit_codebase_prompt_artifact_path(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir
        .join("01-audit-codebase-prompt")
        .join("output.json")
}

fn audit_codebase_inventory_prompt(batch: &AuditCodebaseBatch) -> String {
    let focus = if batch.request.focus.trim().is_empty() {
        "No specific focus was provided.".to_owned()
    } else {
        format!("Focus: {}", batch.request.focus.trim())
    };
    let modules = audit_codebase_module_lines(&batch.modules);
    let categories = audit_codebase_category_lines(&batch.categories);
    format!(
        r#"Prepare a Markdown inventory for a parallel Forgra codebase audit.

{focus}

Extractor task ID: {extractor}

Modules:
{modules}

Audit categories:
{categories}

Write a concise inventory that explains the subsystem boundaries, important paths, likely cross-module dependencies, and how auditors should interpret duplicate or conflicting findings. Do not edit files."#,
        extractor = batch.extractor_task_id
    )
}

fn audit_codebase_prompt_refinement_prompt(
    batch: &AuditCodebaseBatch,
    module: &AuditCodebaseModuleReview,
    category: &AuditCategory,
) -> String {
    let focus = if batch.request.focus.trim().is_empty() {
        "No specific overall audit focus was provided.".to_owned()
    } else {
        format!("Overall audit focus: {}", batch.request.focus.trim())
    };
    let paths = module
        .paths
        .iter()
        .map(|path| format!("- {path}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        r#"Refine the audit search prompt for one Forgra codebase audit task.

{focus}

Module: {module_name}
Description: {description}
Rationale: {rationale}

Relevant paths:
{paths}

Audit category: {category_title}
Category focus: {category_focus}

Inspect the relevant repository code, docs, tests, manifests, and configuration for this module/category pair. Produce a codebase-specific prompt that the paired audit task can use to find concrete issues in this exact repository. Do not edit files."#,
        module_name = module.name,
        description = module.description,
        rationale = module.rationale,
        category_title = category.title,
        category_focus = category.prompt_focus
    )
}

fn audit_codebase_audit_prompt(
    batch: &AuditCodebaseBatch,
    module: &AuditCodebaseModuleReview,
    category: &AuditCategory,
    prompt_refinement_artifact: Option<&Utf8Path>,
) -> String {
    let focus = if batch.request.focus.trim().is_empty() {
        "No specific focus was provided.".to_owned()
    } else {
        format!("Overall audit focus: {}", batch.request.focus.trim())
    };
    let paths = module
        .paths
        .iter()
        .map(|path| format!("- {path}"))
        .collect::<Vec<_>>()
        .join("\n");
    let refinement_section = prompt_refinement_artifact
        .map(|artifact| {
            format!(
                r#"Prompt refinement:
- Read the paired refiner JSON artifact at `{artifact}`.
- Extract `improved_prompt` and use it as the primary search prompt for this audit.
- The paired refiner is a required dependency; do not fall back to a generic audit if the artifact is missing or invalid.

"#
            )
        })
        .unwrap_or_default();
    format!(
        r#"Run a read-only code audit for one subsystem and one audit category.

{focus}

Module: {module_name}
Description: {description}
Rationale: {rationale}

Relevant paths:
{paths}

Audit category: {category_title}
Category focus: {category_focus}

{refinement_section}
Inspect the relevant code, docs, tests, and configuration before answering. Return Markdown with prioritized findings, file/line references where possible, confidence, impact, and concrete follow-up recommendations. Separate high-confidence issues from speculative gaps. Do not change files."#,
        module_name = module.name,
        description = module.description,
        rationale = module.rationale,
        category_title = category.title,
        category_focus = category.prompt_focus,
        refinement_section = refinement_section
    )
}

fn audit_codebase_summary_prompt(
    batch: &AuditCodebaseBatch,
    child_task_refs: &[AuditCodebaseTaskRef],
) -> String {
    let modules = audit_codebase_module_lines(&batch.modules);
    let categories = audit_codebase_category_lines(&batch.categories);
    let children = child_task_refs
        .iter()
        .map(|task_ref| {
            format!(
                "- {} | {} | expected artifact: {}",
                task_ref.task_id,
                task_ref.title,
                task_ref.task_dir.join("01-ask").join("output.md")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let severity_filter = batch
        .request
        .min_severity
        .map(|min_severity| {
            format!(
                r#"
Minimum severity: {level}
Return all supported findings so the user can inspect them. The {level} threshold is runtime-owned and applies only to batch Backlog/Queue eligibility; do not filter the result. Rank severities as low < medium < high < critical < blocker. Treat aliases as equivalent for ranking: info/note = low, warning/warn = medium, error = high, blocking = blocker. Prefer canonical severity labels: low, medium, high, critical, blocker.
"#,
                level = min_severity.as_str()
            )
        })
        .unwrap_or_default();
    format!(
        r#"Synthesize the completed Forgra codebase audit.

Focus: {focus}
Extractor task ID: {extractor}

Modules:
{modules}

Audit categories:
{categories}

Child task outputs:
{children}
{severity_filter}

Resolve and read the latest `output.md` from each child task's recorded execution. Synthesize duplicate themes, high-confidence fixes, low-confidence gaps, and recommended follow-up work.

Return structured JSON, not Markdown. Each actionable finding must include:
- title
- severity
- confidence
- affected_module
- category
- evidence
- location
- impact
- recommendation
- fix_prompt

Make each `fix_prompt` a standalone implementation prompt for the selected workflow. It should include the observed evidence, exact files or areas to inspect, the intended fix, and validation checks. Call out missing child outputs in `summary` and only create findings for actionable codebase work."#,
        focus = if batch.request.focus.trim().is_empty() {
            "No specific focus was provided."
        } else {
            batch.request.focus.trim()
        },
        extractor = batch.extractor_task_id,
        severity_filter = severity_filter
    )
}

fn audit_codebase_module_lines(modules: &[AuditCodebaseModuleReview]) -> String {
    modules
        .iter()
        .map(|module| {
            format!(
                "- {}. {}: {} Paths: {} Rationale: {}",
                module.module_index,
                module.name,
                module.description,
                module.paths.join(", "),
                module.rationale
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn audit_codebase_category_lines(categories: &[AuditCategory]) -> String {
    categories
        .iter()
        .map(|category| format!("- {}: {}", category.title, category.prompt_focus))
        .collect::<Vec<_>>()
        .join("\n")
}

fn for_each_item_metadata(
    batch: &ForEachResolvedBatch,
    index: usize,
    item: &str,
) -> serde_json::Value {
    let mut metadata = serde_json::json!({
        "for_each": {
            "batch_id": batch.batch_id.to_string(),
            "item_index": index,
            "item_number": index + 1,
            "item_count": batch.items.len(),
            "item": item,
            "source": batch.source.label(),
            "serial": batch.serial,
            "max_items": batch.max_items,
            "prompt_template": &batch.prompt_template,
        }
    });
    if let ForEachSource::Prompt { prompt } = &batch.source
        && let Some(object) = metadata
            .get_mut("for_each")
            .and_then(serde_json::Value::as_object_mut)
    {
        object.insert("source_prompt".to_owned(), serde_json::json!(prompt));
    }
    metadata
}

fn feature_suggestions_dialog(
    task_id: Uuid,
    output: FeatureSuggestionsResult,
) -> Result<FeatureSuggestionsDialog> {
    let features = output
        .features
        .into_iter()
        .map(|feature| FeatureSuggestion {
            title: feature.title.trim().to_owned(),
            rationale: feature.rationale.trim().to_owned(),
            score: feature.score,
            evidence: feature.evidence,
        })
        .collect::<Vec<_>>();
    if features
        .iter()
        .any(|feature| feature.title.is_empty() || feature.rationale.is_empty())
    {
        bail!("/suggest-features returned an invalid feature with a blank title or reason");
    }
    Ok(FeatureSuggestionsDialog {
        task_id,
        features: features
            .into_iter()
            .take(10)
            .map(|suggestion| FeatureSuggestionDialogItem {
                suggestion,
                added: false,
            })
            .collect(),
        filter: FeatureSuggestionFilter::All,
        selected: 0,
        scroll: 0,
        list_scroll: 0,
        detail_scroll: 0,
        detail_selected: None,
        reveal_selection: false,
        last_inner_width: 0,
        last_inner_height: 0,
    })
}

#[allow(dead_code)]
pub(super) fn try_load_discovered_skill_names(base: &Utf8Path) -> Result<Vec<String>> {
    crate::tui::projections::record_projection_load();
    SkillRegistry::discover(base).map(|registry| registry.names().map(str::to_owned).collect())
}

pub(super) fn try_load_discovered_skill_names_with_git_root(
    base: &Utf8Path,
    git_root: Option<&Utf8Path>,
) -> Result<Vec<String>> {
    crate::tui::projections::record_projection_load();
    SkillRegistry::discover_with_git_root(base, git_root)
        .map(|registry| registry.names().map(str::to_owned).collect())
}

pub(super) fn interactive_launch_prompt(options: &InteractiveLaunchOptions) -> String {
    options.prompt.trim().to_owned()
}

pub(super) fn catalog_interactive_launch_options(
    target: &Utf8Path,
    options: InteractiveLaunchOptions,
) -> Result<(InteractiveLaunchOptions, Box<PromptSnapshot>)> {
    let catalog = PromptCatalog::load_for_target(target)?;
    let snapshot = Box::new(catalog.snapshot_for_interactive());
    catalog_interactive_launch_options_from_snapshot(target, options, snapshot)
}

pub(super) fn catalog_interactive_launch_options_from_snapshot(
    target: &Utf8Path,
    mut options: InteractiveLaunchOptions,
    snapshot: Box<PromptSnapshot>,
) -> Result<(InteractiveLaunchOptions, Box<PromptSnapshot>)> {
    if options.compact || options.provider_command {
        return Ok((options, snapshot));
    }
    let catalog = PromptCatalog::load_for_target(target)?;
    let id = match options.preset {
        InteractivePreset::Plan => Some("tui.interactive.plan"),
        InteractivePreset::Review => Some("tui.interactive.review"),
        InteractivePreset::Default => None,
    };
    if let Some(id) = id {
        options.prompt = catalog.render(
            id,
            Some(&snapshot),
            &crate::prompt_catalog::PromptValues::new().with("user_prompt", options.prompt.trim()),
        )?;
    }
    Ok((options, snapshot))
}

pub(super) fn interactive_preset_role(preset: InteractivePreset) -> HarnessRole {
    match preset {
        InteractivePreset::Plan => HarnessRole::WorkflowPlan,
        InteractivePreset::Review => HarnessRole::ReviewHigh,
        InteractivePreset::Default => HarnessRole::ImplementMedium,
    }
}

fn interactive_header_selected_width(
    fields: &[InteractiveHeaderField],
    selected: &[bool],
    action: bool,
) -> usize {
    let any_field = selected.iter().any(|selected| *selected);
    let mut selected_fields = fields
        .iter()
        .zip(selected)
        .filter_map(|(field, selected)| selected.then_some(field));
    let mut width: usize = 0;
    if action {
        width = width.saturating_add(display_width(INTERACTIVE_HEADER_ACTION_LABEL));
        if any_field {
            width = width.saturating_add(display_width(INTERACTIVE_HEADER_ACTION_SEPARATOR));
        }
    }
    if let Some(first) = selected_fields.next() {
        width = width.saturating_add(display_width(&first.label));
        for field in selected_fields {
            width = width
                .saturating_add(display_width(INTERACTIVE_HEADER_FIELD_SEPARATOR))
                .saturating_add(display_width(&field.label));
        }
    }
    width
}

fn push_raw(spans: &mut Vec<Span<'static>>, x: &mut u16, text: &'static str) {
    spans.push(Span::raw(text));
    *x = x.saturating_add(display_width(text).min(usize::from(u16::MAX)) as u16);
}

fn push_styled(spans: &mut Vec<Span<'static>>, x: &mut u16, text: &'static str, style: Style) {
    spans.push(Span::styled(text, style));
    *x = x.saturating_add(display_width(text).min(usize::from(u16::MAX)) as u16);
}

fn display_width_range(text: &str, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }

    let mut value = String::new();
    let mut x = 0usize;
    for ch in text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        let ch_start = x;
        let ch_end = x.saturating_add(width);
        if ch_start >= end {
            break;
        }
        if ch_start < end && ch_end > start {
            value.push(ch);
        }
        x = ch_end;
    }
    value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ComposerWorkflowConnectorLabelCandidate {
    x_start: usize,
    x_end_exclusive: usize,
    y: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerWorkflowFinalAutomationIcon {
    pub(super) step_id: String,
    pub(super) label: String,
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) width: usize,
}

pub(super) fn difficulty_step(workflow: &str, step: &str) -> bool {
    workflow == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && matches!(step, "implement" | "review")
}

fn composer_workflow_preview_content_width(
    graph: &WorkflowGraph,
    composer_layout: &ComposerWorkflowGraphLayout,
) -> usize {
    let mut width = composer_layout.layout.width;
    if let Some(icon) = composer_workflow_final_automation_icon(graph, composer_layout) {
        width = width.max(icon.x.saturating_add(icon.width));
    }
    width
}

pub(super) fn composer_workflow_final_automation_icon(
    graph: &WorkflowGraph,
    composer_layout: &ComposerWorkflowGraphLayout,
) -> Option<ComposerWorkflowFinalAutomationIcon> {
    // Ask has a single answer step but no delivery final_step in its frozen graph.
    let final_step = match graph.steps() {
        [step] if step.id == "ask" => step.id.as_str(),
        _ => graph.final_step_id()?,
    };
    let final_index = graph
        .steps()
        .iter()
        .position(|step| step.id == final_step)?;
    if composer_layout
        .layout
        .edges
        .iter()
        .any(|edge| edge.from == final_index)
    {
        return None;
    }

    let node_layout = composer_layout
        .layout
        .nodes
        .iter()
        .find(|node| node.step_index == final_index)?;
    let node = composer_layout.nodes.get(final_index)?;
    if node.step_id != final_step {
        return None;
    }
    let label = node.connector_label.clone();
    Some(ComposerWorkflowFinalAutomationIcon {
        step_id: node.step_id.clone(),
        width: display_width(&label).max(1),
        label,
        x: node_layout.x.saturating_add(node_layout.width),
        y: node_layout.y.saturating_add(1),
    })
}

fn composer_workflow_connector_label_candidates(
    lines: &[Line<'static>],
    node_layouts: &[WorkflowGraphNodeLayout],
    label: &str,
) -> Vec<ComposerWorkflowConnectorLabelCandidate> {
    if label.is_empty() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    let mut seen = BTreeSet::new();
    for (y, line) in lines.iter().enumerate() {
        let text = composer_workflow_line_text(line);
        for (byte_index, _) in text.match_indices(label) {
            let x_start = display_width(&text[..byte_index]);
            let width = composer_workflow_connector_label_hit_width(label);
            let x_end_exclusive = x_start.saturating_add(width);
            if composer_workflow_label_overlaps_node(x_start, x_end_exclusive, y, node_layouts) {
                continue;
            }
            if seen.insert((y, x_start, x_end_exclusive)) {
                candidates.push(ComposerWorkflowConnectorLabelCandidate {
                    x_start,
                    x_end_exclusive,
                    y,
                });
            }
        }
    }
    candidates
}

fn composer_workflow_connector_label_hit_width(label: &str) -> usize {
    match label {
        "✋" | "⚡" => 1,
        _ => display_width(label).max(1),
    }
}

fn composer_workflow_line_text(line: &Line<'static>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
}

fn composer_workflow_label_overlaps_node(
    x_start: usize,
    x_end_exclusive: usize,
    y: usize,
    node_layouts: &[WorkflowGraphNodeLayout],
) -> bool {
    node_layouts.iter().any(|node| {
        let node_x_end = node.x.saturating_add(node.width);
        let node_y_end = node.y.saturating_add(node.height);
        y >= node.y && y < node_y_end && x_start < node_x_end && x_end_exclusive > node.x
    })
}

fn composer_workflow_connector_label_distance(
    candidate: &ComposerWorkflowConnectorLabelCandidate,
    edge: &WorkflowGraphEdge,
    node_layouts: &[WorkflowGraphNodeLayout],
) -> usize {
    let Some(from) = node_layouts
        .iter()
        .find(|node| node.step_index == edge.from)
    else {
        return usize::MAX;
    };
    let Some(to) = node_layouts.iter().find(|node| node.step_index == edge.to) else {
        return usize::MAX;
    };
    let candidate_x = candidate
        .x_start
        .saturating_add(candidate.x_end_exclusive.saturating_sub(candidate.x_start) / 2);
    let candidate_y = candidate.y;
    let from_center_x = from.x.saturating_add(from.width / 2);
    let from_center_y = from.y.saturating_add(from.height / 2);
    let to_center_x = to.x.saturating_add(to.width / 2);
    let to_center_y = to.y.saturating_add(to.height / 2);
    let mid_x = from_center_x.saturating_add(to_center_x) / 2;
    let mid_y = from_center_y.saturating_add(to_center_y) / 2;
    let min_x = from.x.min(to.x).saturating_sub(1);
    let max_x = from
        .x
        .saturating_add(from.width)
        .max(to.x.saturating_add(to.width))
        .saturating_add(1);
    let min_y = from.y.min(to.y).saturating_sub(1);
    let max_y = from
        .y
        .saturating_add(from.height)
        .max(to.y.saturating_add(to.height))
        .saturating_add(1);
    let outside_distance = axis_distance(candidate_x, min_x, max_x).saturating_add(axis_distance(
        candidate_y,
        min_y,
        max_y,
    ));
    candidate_x
        .abs_diff(mid_x)
        .saturating_add(candidate_y.abs_diff(mid_y).saturating_mul(4))
        .saturating_add(outside_distance.saturating_mul(100))
}

fn axis_distance(value: usize, min: usize, max: usize) -> usize {
    if value < min {
        min - value
    } else {
        value.saturating_sub(max)
    }
}

fn composer_workflow_preview_scroll_y(layout: &WorkflowGraphLayout) -> usize {
    layout.nodes.iter().map(|node| node.y).min().unwrap_or(0)
}

fn reveal_composer_workflow_columns(
    scroll: usize,
    start: usize,
    end: usize,
    viewport: usize,
    max_scroll: usize,
) -> usize {
    if viewport == 0 || start >= end {
        return scroll.min(max_scroll);
    }
    let scroll = scroll.min(max_scroll);
    if end.saturating_sub(start) <= viewport {
        let first = end.saturating_sub(viewport);
        return scroll.clamp(first, start).min(max_scroll);
    }
    if scroll.saturating_add(viewport) <= start {
        start.min(max_scroll)
    } else if scroll >= end {
        end.saturating_sub(viewport).min(max_scroll)
    } else {
        scroll
    }
}

fn composer_workflow_collapse_label(collapsed: bool, icon_mode: IconMode) -> &'static str {
    match (collapsed, icon_mode) {
        (true, IconMode::Ascii) => " > ",
        (false, IconMode::Ascii) => " v ",
        (true, IconMode::Unicode | IconMode::Nerd) => " ▸ ",
        (false, IconMode::Unicode | IconMode::Nerd) => " ▾ ",
    }
}

fn composer_workflow_title_menu_lines(
    entries: &[ComposerWorkflowTitleMenuEntry],
    visible_start: usize,
    selected: usize,
    width: usize,
    icon_mode: IconMode,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            composer_workflow_title_menu_line(
                entry,
                visible_start + index == selected,
                width,
                icon_mode,
                palette,
            )
        })
        .collect()
}

fn composer_workflow_title_menu_visible_start(
    entry_count: usize,
    selected: usize,
    viewport_height: usize,
) -> usize {
    if entry_count == 0 || viewport_height == 0 {
        return 0;
    }
    selected
        .min(entry_count - 1)
        .saturating_add(1)
        .saturating_sub(viewport_height)
}

fn workflow_git_delivery_branch_label(branch_mode: TaskDeliveryBranchMode) -> &'static str {
    match branch_mode {
        TaskDeliveryBranchMode::CurrentBranch => "current branch",
        TaskDeliveryBranchMode::TaskBranch => "task branch",
    }
}

fn on_off_label(enabled: bool) -> &'static str {
    if enabled { "on" } else { "off" }
}

fn composer_workflow_title_menu_line(
    entry: &ComposerWorkflowTitleMenuEntry,
    selected: bool,
    width: usize,
    icon_mode: IconMode,
    palette: ThemePalette,
) -> Line<'static> {
    let row_style = if selected {
        palette.selection_style()
    } else {
        palette.text_style()
    };
    let prefix = if selected { "> " } else { "  " };
    let prefix_width = display_width(prefix).min(width);
    let icon = entry
        .trailing_action
        .as_ref()
        .map(|_| composer_workflow_title_menu_delete_icon(icon_mode));
    let icon_width = icon.map_or(0, |icon| display_width(icon).max(1));
    let right_padding =
        composer_workflow_title_menu_trailing_action_right_padding(width, icon_width);
    let reserved_icon_gap = if icon.is_some() && width > prefix_width + icon_width + right_padding {
        1
    } else {
        0
    };
    let label_width = width
        .saturating_sub(prefix_width)
        .saturating_sub(reserved_icon_gap)
        .saturating_sub(icon_width)
        .saturating_sub(right_padding);
    let label = truncate_display_width(&entry.label, label_width);
    let label_width = display_width(&label);
    let gap_width = width
        .saturating_sub(prefix_width)
        .saturating_sub(label_width)
        .saturating_sub(icon_width)
        .saturating_sub(right_padding);

    let mut spans = vec![
        Span::styled(prefix.to_owned(), row_style),
        Span::styled(label, row_style),
        Span::styled(" ".repeat(gap_width), row_style),
    ];
    if let Some(icon) = icon {
        spans.push(Span::styled(
            icon.to_owned(),
            composer_workflow_title_menu_delete_style(selected, palette),
        ));
    }
    if right_padding > 0 {
        spans.push(Span::styled(" ".repeat(right_padding), row_style));
    }
    Line::from(spans)
}

fn composer_workflow_title_menu_trailing_action_right_padding(
    width: usize,
    icon_width: usize,
) -> usize {
    if icon_width > 0 && width > icon_width {
        1
    } else {
        0
    }
}

fn composer_workflow_title_menu_delete_style(selected: bool, palette: ThemePalette) -> Style {
    let style = Style::default().fg(palette.error);
    if selected {
        style.bg(palette.selection_bg).add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

pub(super) fn composer_workflow_title_menu_delete_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "x",
        IconMode::Unicode => "🗑",
        IconMode::Nerd => "",
    }
}

fn push_picker_typed_char(value: &mut String, selected_entry: &mut Option<usize>, ch: char) {
    if selected_entry.is_some() {
        value.clear();
    }
    value.push(ch);
    *selected_entry = None;
}

fn push_picker_pasted_text(value: &mut String, selected_entry: &mut Option<usize>, text: &str) {
    if text.is_empty() {
        return;
    }
    if selected_entry.is_some() {
        value.clear();
    }
    value.push_str(text);
    *selected_entry = None;
}
