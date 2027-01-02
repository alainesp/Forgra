use super::*;
use std::collections::BTreeSet;

const FOR_EACH_DEFAULT_MAX_ITEMS: usize = 50;
pub(in crate::tui) const FOR_EACH_ITEM_PLACEHOLDER: &str = "{{item}}";
const AUDIT_CODEBASE_DEFAULT_MAX_MODULES: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChatPicker {
    Approval,
    Model,
    Effort,
}

pub(super) const CHAT_PICKERS: [(&str, &str, ChatPicker); 3] = [
    (
        "/approval",
        "Choose approval policy for subsequent turns",
        ChatPicker::Approval,
    ),
    ("/model", "Select model and effort", ChatPicker::Model),
    ("/effort", "Select reasoning effort", ChatPicker::Effort),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum SlashCommandKind {
    Acp,
    ChatPicker(ChatPicker),
    ChatMode(InteractivePreset),
    WorkflowSelector {
        workflow_id: String,
    },
    InteractiveSelector {
        harness: InteractiveHarness,
        preset: InteractivePreset,
    },
    Exit,
    ForEach,
    ForEachTemplate {
        template: ForEachTemplateKind,
    },
    AuditCodebase,
    Backlog,
    SuggestFeatures,
    PreviewUiChanges,
    Git,
    Serial,
    Terminal,
    Skill {
        skill: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ForEachTemplateKind {
    Items,
    FromPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct SlashCommandMetadata {
    pub(in crate::tui) name: String,
    pub(in crate::tui) description: String,
    pub(in crate::tui) kind: SlashCommandKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct StaticSlashCommandMetadata {
    pub(in crate::tui) name: &'static str,
    pub(in crate::tui) description: &'static str,
    pub(in crate::tui) kind: SlashCommandKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SlashCommandCompletion {
    pub(in crate::tui) selected: usize,
}

pub(in crate::tui) const SLASH_COMMANDS: &[StaticSlashCommandMetadata] = &[
    StaticSlashCommandMetadata {
        name: "/audit-codebase",
        description: "Fan out a parallel subsystem audit",
        kind: SlashCommandKind::AuditCodebase,
    },
    StaticSlashCommandMetadata {
        name: "/backlog",
        description: "Open or add to the workflow backlog",
        kind: SlashCommandKind::Backlog,
    },
    StaticSlashCommandMetadata {
        name: "/exit",
        description: "Exit Forgra",
        kind: SlashCommandKind::Exit,
    },
    StaticSlashCommandMetadata {
        name: "/for-each",
        description: "Fan out the selected workflow over item prompts",
        kind: SlashCommandKind::ForEach,
    },
    StaticSlashCommandMetadata {
        name: "/git",
        description: "Run git in this workspace",
        kind: SlashCommandKind::Git,
    },
    StaticSlashCommandMetadata {
        name: "/quit",
        description: "Quit Forgra",
        kind: SlashCommandKind::Exit,
    },
    StaticSlashCommandMetadata {
        name: "/serial",
        description: "Run selected workflow alone",
        kind: SlashCommandKind::Serial,
    },
    StaticSlashCommandMetadata {
        name: "/suggest-features",
        description: "Suggest ranked feature backlog items",
        kind: SlashCommandKind::SuggestFeatures,
    },
    StaticSlashCommandMetadata {
        name: "/preview-ui-changes",
        description: "Preview visual UI changes from code changes",
        kind: SlashCommandKind::PreviewUiChanges,
    },
    StaticSlashCommandMetadata {
        name: "/terminal",
        description: "Open a terminal process",
        kind: SlashCommandKind::Terminal,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct AuditCodebaseCommand {
    pub(in crate::tui) depends_on: Vec<Uuid>,
    pub(in crate::tui) deep: bool,
    pub(in crate::tui) max_modules: usize,
    pub(in crate::tui) yes: bool,
    pub(in crate::tui) findings_action: AuditFindingsAction,
    pub(in crate::tui) min_severity: Option<AuditSeverity>,
    pub(in crate::tui) focus: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(in crate::tui) enum AuditFindingsAction {
    #[default]
    Dialog,
    Backlog,
    QueueNow,
}

impl AuditFindingsAction {
    pub(in crate::tui) fn parse(value: &str) -> Result<Self> {
        match value {
            "dialog" => Ok(Self::Dialog),
            "backlog" => Ok(Self::Backlog),
            "queue-now" => Ok(Self::QueueNow),
            _ => bail!(
                "unknown --findings-action value '{value}' (expected dialog, backlog, or queue-now)"
            ),
        }
    }

    pub(in crate::tui) fn as_str(self) -> &'static str {
        match self {
            Self::Dialog => "dialog",
            Self::Backlog => "backlog",
            Self::QueueNow => "queue-now",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::tui) enum AuditSeverity {
    Low,
    Medium,
    High,
    Critical,
    Blocker,
}

impl AuditSeverity {
    pub(in crate::tui) fn parse(value: &str) -> Result<Self> {
        Self::from_label(value).ok_or_else(|| {
            anyhow!(
                "unknown --min-severity value '{value}' (expected low, medium, high, critical, or blocker)"
            )
        })
    }

    pub(in crate::tui) fn from_label(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "info" | "note" | "low" => Some(Self::Low),
            "warning" | "warn" | "medium" => Some(Self::Medium),
            "error" | "high" => Some(Self::High),
            "critical" => Some(Self::Critical),
            "blocking" | "blocker" => Some(Self::Blocker),
            _ => None,
        }
    }

    pub(in crate::tui) fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
            Self::Blocker => "blocker",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum ForEachCommandSource {
    Literal(Vec<String>),
    Prompt(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ForEachCommand {
    pub(in crate::tui) source: ForEachCommandSource,
    pub(in crate::tui) prompt_template: String,
    pub(in crate::tui) serial: bool,
    pub(in crate::tui) max_items: usize,
}

pub(super) struct ChatModeInput<'a> {
    pub preset: InteractivePreset,
    pub rest: &'a str,
    pub skill: Option<&'a str>,
    pub prompt: &'a str,
}

pub(super) fn chat_mode_input<'a>(input: &'a str, skills: &[String]) -> Option<ChatModeInput<'a>> {
    let (token, rest) = split_slash_command_line(slash_command_line(input)?);
    let preset = InteractivePreset::from_id(token.strip_prefix('/')?)?;
    let rest = rest.trim_start();
    let (next, args) = split_slash_command_line(rest);
    let skill = next
        .strip_prefix('/')
        .filter(|name| skills.iter().any(|s| s == name));
    Some(ChatModeInput {
        preset,
        rest,
        skill,
        prompt: if skill.is_some() {
            args.trim_start()
        } else {
            rest
        },
    })
}

pub(in crate::tui) fn slash_command_line(prompt: &str) -> Option<&str> {
    let line = prompt.trim_start();
    line.starts_with('/').then_some(line)
}

#[cfg(test)]
pub(in crate::tui) fn slash_command_matches(
    prompt: &str,
    workflows: &[WorkflowSummary],
) -> Vec<SlashCommandMetadata> {
    slash_command_matches_with_skills(prompt, workflows, &[])
}

pub(in crate::tui) fn slash_command_matches_with_skills(
    prompt: &str,
    workflows: &[WorkflowSummary],
    skills: &[String],
) -> Vec<SlashCommandMetadata> {
    let Some(line) = slash_command_line(prompt) else {
        return Vec::new();
    };
    let (token, _) = split_slash_command_line(line);
    slash_command_entries_with_skills(workflows, skills)
        .into_iter()
        .filter(|command| command.name.starts_with(token))
        .collect()
}

pub(in crate::tui) fn slash_command_token_is_complete_with_skills(
    prompt: &str,
    workflows: &[WorkflowSummary],
    skills: &[String],
) -> bool {
    let Some(line) = slash_command_line(prompt) else {
        return false;
    };
    let (token, _) = split_slash_command_line(line);
    slash_command_by_name_with_skills(token, workflows, skills).is_some()
}

pub(in crate::tui) fn slash_command_row_hint(
    command: &SlashCommandMetadata,
    prompt_history: &[String],
) -> Option<String> {
    prompt_history
        .iter()
        .rev()
        .find_map(|prompt| slash_command_history_hint(command, prompt))
        .or_else(|| slash_command_generic_hint(command).map(str::to_owned))
}

fn slash_command_generic_hint(command: &SlashCommandMetadata) -> Option<&'static str> {
    match &command.kind {
        SlashCommandKind::AuditCodebase => Some(
            "--depends-on <task> --deep --max-modules <n> --min-severity <level> --yes [focus]",
        ),
        SlashCommandKind::Backlog => Some("[--depends-on <task>] [item text]"),
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::Items,
        }
        | SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::FromPrompt,
        } => Some("[--serial] [--max-items <n>] --do Do {{item}} [leading --depends-on <task>]"),
        SlashCommandKind::Git => Some("[--queue-commit] <git args>; commit [--stage-all]"),
        SlashCommandKind::Serial => Some("[--depends-on <task>] <task>"),
        SlashCommandKind::SuggestFeatures => Some("[focus]"),
        SlashCommandKind::PreviewUiChanges => Some("[custom focus instructions]"),
        SlashCommandKind::Terminal => Some("[command]"),
        SlashCommandKind::WorkflowSelector { .. }
        | SlashCommandKind::InteractiveSelector { .. }
        | SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::Acp
        | SlashCommandKind::Exit
        | SlashCommandKind::ForEach
        | SlashCommandKind::Skill { .. } => None,
    }
}

fn slash_command_history_hint(command: &SlashCommandMetadata, prompt: &str) -> Option<String> {
    let line = slash_command_line(prompt)?;
    let (token, rest) = split_slash_command_line(line);
    let expected_template = match &command.kind {
        SlashCommandKind::ForEachTemplate { template } => Some(*template),
        _ => None,
    };
    if expected_template.is_some() {
        if token != "/for-each" {
            return None;
        }
    } else if token != command.name {
        return None;
    }

    let extracted = extract_slash_history_options(&command.kind, rest).ok()??;
    if let Some(template) = expected_template
        && extracted.for_each_template != Some(template)
    {
        return None;
    }
    Some(format!("last: {}", extracted.options))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SlashHistoryOptions {
    options: String,
    for_each_template: Option<ForEachTemplateKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlashHistoryScanMode {
    LeadingFlags,
    UntilFreeText,
    Anywhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlashHistoryFlagValue {
    None,
    Word,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SlashHistoryWord {
    start: usize,
    end: usize,
}

fn extract_slash_history_options(
    kind: &SlashCommandKind,
    input: &str,
) -> Result<Option<SlashHistoryOptions>> {
    if matches!(
        kind,
        SlashCommandKind::ForEachTemplate { .. } | SlashCommandKind::ForEach
    ) {
        return Ok(extract_for_each_history_options(input));
    }
    let mut cursor = 0;
    let mut parts = Vec::new();
    let scan_mode = slash_history_scan_mode(kind);

    while let Some(word) = next_slash_history_word(input, cursor)? {
        let raw = &input[word.start..word.end];
        if !slash_history_is_flag(raw) {
            if scan_mode == SlashHistoryScanMode::Anywhere {
                cursor = word.end;
                continue;
            }
            break;
        }

        let base_flag = slash_history_flag_base(raw);
        parts.push(raw.to_owned());
        cursor = word.end;
        if !raw.contains('=')
            && let Some(value_kind) = slash_history_flag_value(kind, base_flag)
        {
            let value = match value_kind {
                SlashHistoryFlagValue::None => None,
                SlashHistoryFlagValue::Word => {
                    let Some(value) = next_slash_history_word(input, cursor)? else {
                        return Ok(None);
                    };
                    let raw_value = &input[value.start..value.end];
                    if slash_history_is_flag(raw_value) {
                        return Ok(None);
                    }
                    Some((raw_value.to_owned(), value.end))
                }
            };
            if let Some((value, next_cursor)) = value {
                parts.push(value);
                cursor = next_cursor;
            }
        }
    }

    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(SlashHistoryOptions {
        options: parts.join(" "),
        for_each_template: None,
    }))
}

fn slash_history_scan_mode(kind: &SlashCommandKind) -> SlashHistoryScanMode {
    match kind {
        SlashCommandKind::Git => SlashHistoryScanMode::Anywhere,
        SlashCommandKind::AuditCodebase => SlashHistoryScanMode::UntilFreeText,
        SlashCommandKind::WorkflowSelector { .. }
        | SlashCommandKind::InteractiveSelector { .. }
        | SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::Acp
        | SlashCommandKind::Exit
        | SlashCommandKind::ForEach
        | SlashCommandKind::ForEachTemplate { .. }
        | SlashCommandKind::Backlog
        | SlashCommandKind::SuggestFeatures
        | SlashCommandKind::PreviewUiChanges
        | SlashCommandKind::Serial
        | SlashCommandKind::Terminal
        | SlashCommandKind::Skill { .. } => SlashHistoryScanMode::LeadingFlags,
    }
}

fn slash_history_flag_value(kind: &SlashCommandKind, flag: &str) -> Option<SlashHistoryFlagValue> {
    match kind {
        SlashCommandKind::AuditCodebase => match flag {
            "--depends-on" | "--max-modules" | "--findings-action" | "--min-severity" => {
                Some(SlashHistoryFlagValue::Word)
            }
            "--deep" | "--yes" => Some(SlashHistoryFlagValue::None),
            _ => None,
        },
        SlashCommandKind::Backlog
        | SlashCommandKind::Serial
        | SlashCommandKind::WorkflowSelector { .. } => match flag {
            "--depends-on" => Some(SlashHistoryFlagValue::Word),
            _ => None,
        },
        SlashCommandKind::Git => match flag {
            "--queue-commit" | "--stage-all" => Some(SlashHistoryFlagValue::None),
            "-m" | "--message" | "-F" | "--file" | "-c" | "--author" | "--date" => {
                Some(SlashHistoryFlagValue::Word)
            }
            _ => None,
        },
        SlashCommandKind::ForEach
        | SlashCommandKind::ForEachTemplate { .. }
        | SlashCommandKind::InteractiveSelector { .. }
        | SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::Acp
        | SlashCommandKind::Exit
        | SlashCommandKind::SuggestFeatures
        | SlashCommandKind::PreviewUiChanges
        | SlashCommandKind::Terminal
        | SlashCommandKind::Skill { .. } => None,
    }
}

fn slash_history_flag_base(raw: &str) -> &str {
    raw.split_once('=').map_or(raw, |(flag, _)| flag)
}

fn slash_history_is_flag(raw: &str) -> bool {
    raw.starts_with('-') && !matches!(raw, "-" | "--")
}

fn next_slash_history_word(input: &str, start: usize) -> Result<Option<SlashHistoryWord>> {
    let mut cursor = skip_composer_syntax_whitespace(input, start);
    if cursor >= input.len() {
        return Ok(None);
    }

    let word_start = cursor;
    let mut quote = None;
    while cursor < input.len() {
        let ch = input[cursor..]
            .chars()
            .next()
            .expect("cursor is within history input");
        if let Some(quote_char) = quote {
            cursor += ch.len_utf8();
            if ch == quote_char {
                quote = None;
            } else if quote_char == '"'
                && ch == '\\'
                && let Some(escaped) = input[cursor..].chars().next()
            {
                cursor += escaped.len_utf8();
            }
            continue;
        }

        if ch.is_whitespace() {
            break;
        }
        cursor += ch.len_utf8();
        match ch {
            '\'' | '"' => quote = Some(ch),
            '\\' => {
                if let Some(escaped) = input[cursor..].chars().next() {
                    cursor += escaped.len_utf8();
                }
            }
            _ => {}
        }
    }

    if let Some(quote_char) = quote {
        bail!("slash history has missing closing {quote_char} quote");
    }
    Ok(Some(SlashHistoryWord {
        start: word_start,
        end: cursor,
    }))
}

/// Hints only entries that pass the same token validation as submission, so a
/// failed typo never replaces the last working `/for-each` hint.
fn extract_for_each_history_options(input: &str) -> Option<SlashHistoryOptions> {
    let tokens = scan_for_each_tokens(input, 0, true);
    let command = parse_for_each_tokens(input, &tokens).ok()?;
    let template = match command.source {
        ForEachCommandSource::Literal(_) => ForEachTemplateKind::Items,
        ForEachCommandSource::Prompt(_) => ForEachTemplateKind::FromPrompt,
    };

    let mut parts = Vec::new();
    for token in tokens {
        match token {
            ForEachToken::LeadingDependsOn {
                value: Some(value), ..
            } => {
                parts.push("--depends-on".to_owned());
                parts.push(value.span.slice(input).to_owned());
            }
            ForEachToken::Items {
                value: ForEachItemsValue::BracketList { span, .. },
                ..
            } => {
                parts.push("--items".to_owned());
                parts.push(collapse_whitespace(span.slice(input)));
            }
            ForEachToken::PromptFlag { kind, value, .. } => {
                parts.push(kind.flag().to_owned());
                let raw_span = match value {
                    ForEachPromptValue::Quoted { raw_span, .. } => Some(raw_span),
                    ForEachPromptValue::Unquoted { span } => span,
                    ForEachPromptValue::VerbatimAfterTerminator { span, .. } => {
                        parts.push("--".to_owned());
                        span
                    }
                };
                parts.extend(raw_span.map(|span| collapse_whitespace(span.slice(input))));
            }
            ForEachToken::Serial { .. } => parts.push("--serial".to_owned()),
            ForEachToken::MaxItems {
                value: Some(value), ..
            } => {
                parts.push("--max-items".to_owned());
                parts.push(value.span.slice(input).to_owned());
            }
            // Validation above rejects every remaining shape.
            ForEachToken::LeadingDependsOn { value: None, .. }
            | ForEachToken::Items { .. }
            | ForEachToken::MaxItems { value: None, .. }
            | ForEachToken::FlagPrefix { .. }
            | ForEachToken::Other { .. } => return None,
        }
    }
    Some(SlashHistoryOptions {
        options: parts.join(" "),
        for_each_template: Some(template),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct CompletedSlashPrompt {
    pub(in crate::tui) prompt: String,
    pub(in crate::tui) cursor: usize,
}

pub(in crate::tui) fn completed_slash_prompt(
    prompt: &str,
    command: &SlashCommandMetadata,
) -> CompletedSlashPrompt {
    let leading_len = prompt.len().saturating_sub(prompt.trim_start().len());
    match &command.kind {
        SlashCommandKind::ForEach
        | SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::Items,
        } => {
            let insertion = "/for-each --items []\n--do Do {{item}}";
            let prompt = format!("{}{}", &prompt[..leading_len], insertion);
            return CompletedSlashPrompt {
                prompt,
                cursor: leading_len + "/for-each --items [".len(),
            };
        }
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::FromPrompt,
        } => {
            let insertion = "/for-each --from-prompt \n--do Do {{item}}";
            let prompt = format!("{}{}", &prompt[..leading_len], insertion);
            return CompletedSlashPrompt {
                prompt,
                cursor: leading_len + "/for-each --from-prompt ".len(),
            };
        }
        _ => {}
    }
    let prompt = format!("{}{} ", &prompt[..leading_len], command.name);
    CompletedSlashPrompt {
        cursor: prompt.len(),
        prompt,
    }
}

pub(in crate::tui) fn slash_command_spec(prompt: &str) -> Result<Option<ProcessCommandSpec>> {
    let Some(line) = slash_command_line(prompt) else {
        return Ok(None);
    };
    let (token, rest) = split_slash_command_line(line);
    let Some(command) = static_slash_command_by_name(token) else {
        bail!("unknown slash command '{token}'");
    };
    let rest = rest.trim_start();
    let spec = match &command.kind {
        SlashCommandKind::Acp => bail!("ACP commands run in the active session"),
        SlashCommandKind::WorkflowSelector { .. }
        | SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::InteractiveSelector { .. } => {
            bail!("selector slash commands are handled by the composer")
        }
        SlashCommandKind::AuditCodebase => bail!("audit-codebase is handled by the composer"),
        SlashCommandKind::Backlog => bail!("backlog is handled by the composer"),
        SlashCommandKind::Exit => bail!("exit is handled by the composer"),
        SlashCommandKind::ForEach => bail!("for-each is handled by the composer"),
        SlashCommandKind::ForEachTemplate { .. } => bail!("for-each is handled by the composer"),
        SlashCommandKind::Skill { .. } => bail!("skill slash commands are handled by the composer"),
        SlashCommandKind::Serial => bail!("serial is handled by the composer"),
        SlashCommandKind::SuggestFeatures => {
            bail!("suggest-features is handled by the composer")
        }
        SlashCommandKind::PreviewUiChanges => {
            bail!("preview-ui-changes is handled by the composer")
        }
        SlashCommandKind::Git => git_command_spec(parse_git_args(rest)?),
        SlashCommandKind::Terminal => {
            terminal_command_spec((!rest.trim().is_empty()).then_some(rest))
        }
    };
    Ok(Some(spec))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ForEachSpan {
    pub(super) start: usize,
    pub(super) end: usize,
}

impl ForEachSpan {
    pub(super) fn slice<'a>(&self, input: &'a str) -> &'a str {
        &input[self.start..self.end]
    }

    pub(super) fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ForEachSeenFlags {
    pub(super) items: bool,
    pub(super) from_prompt: bool,
    pub(super) do_template: bool,
    pub(super) serial: bool,
    pub(super) max_items: bool,
}

impl ForEachSeenFlags {
    pub(super) fn has_source(&self) -> bool {
        self.items || self.from_prompt
    }

    pub(super) fn is_valid_remaining_flag(&self, token: &str) -> bool {
        match token {
            "--do" => !self.do_template,
            "--items" | "--from-prompt" => !self.has_source(),
            "--serial" => !self.serial,
            "--max-items" => !self.max_items,
            _ => false,
        }
    }

    pub(super) fn is_remaining_flag_prefix(&self, token: &str, leading_depends: bool) -> bool {
        if token.len() <= 2 || !token.starts_with("--") {
            return false;
        }
        const REMAINING_FLAGS: [&str; 5] = [
            "--do",
            "--items",
            "--from-prompt",
            "--serial",
            "--max-items",
        ];
        REMAINING_FLAGS
            .into_iter()
            .filter(|flag| self.is_valid_remaining_flag(flag))
            .chain(leading_depends.then_some("--depends-on"))
            .any(|flag| flag.starts_with(token))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ForEachWordValue {
    pub(super) span: ForEachSpan,
    pub(super) quoted: Option<char>,
    pub(super) closed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForEachPromptFlagKind {
    FromPrompt,
    Do,
}

impl ForEachPromptFlagKind {
    fn flag(self) -> &'static str {
        match self {
            Self::FromPrompt => "--from-prompt",
            Self::Do => "--do",
        }
    }

    fn missing_value_message(self) -> &'static str {
        match self {
            Self::FromPrompt => "--from-prompt requires a prompt",
            Self::Do => "--do requires a prompt template",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForEachQuotedStatus {
    Closed,
    Unclosed(char),
    TrailingCharsAfterClose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForEachPromptValue {
    Quoted {
        quote: char,
        raw_span: ForEachSpan,
        status: ForEachQuotedStatus,
    },
    Unquoted {
        span: Option<ForEachSpan>,
    },
    VerbatimAfterTerminator {
        terminator_span: ForEachSpan,
        span: Option<ForEachSpan>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForEachItemsValue {
    Missing,
    NotBracket,
    BracketList {
        span: ForEachSpan,
        closed: bool,
        trailing_non_whitespace: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForEachToken {
    LeadingDependsOn {
        flag_span: ForEachSpan,
        value: Option<ForEachWordValue>,
    },
    Items {
        flag_span: ForEachSpan,
        value: ForEachItemsValue,
    },
    PromptFlag {
        kind: ForEachPromptFlagKind,
        flag_span: ForEachSpan,
        value: ForEachPromptValue,
    },
    Serial {
        flag_span: ForEachSpan,
    },
    MaxItems {
        flag_span: ForEachSpan,
        value: Option<ForEachWordValue>,
    },
    FlagPrefix {
        span: ForEachSpan,
    },
    Other {
        span: ForEachSpan,
    },
}

pub(super) fn scan_for_each_tokens(
    input: &str,
    start: usize,
    allow_leading_depends_on: bool,
) -> Vec<ForEachToken> {
    let mut tokens = Vec::new();
    let mut cursor = clamp_to_char_boundary(input, start);
    let mut seen = ForEachSeenFlags::default();
    let mut leading_depends = allow_leading_depends_on;

    while cursor < input.len() {
        cursor = skip_composer_syntax_whitespace(input, cursor);
        if cursor >= input.len() {
            break;
        }
        let token_start = cursor;
        let token_end = next_for_each_token_end(input, cursor);
        let raw = &input[token_start..token_end];
        let flag_span = ForEachSpan {
            start: token_start,
            end: token_end,
        };
        cursor = token_end;

        if leading_depends && raw == "--depends-on" {
            let (value, next_cursor) = scan_for_each_word_value(input, cursor);
            tokens.push(ForEachToken::LeadingDependsOn { flag_span, value });
            cursor = next_cursor;
            continue;
        }

        match raw {
            "--items" => {
                leading_depends = false;
                seen.items = true;
                let (value, next_cursor) = scan_for_each_items_value(input, cursor);
                tokens.push(ForEachToken::Items { flag_span, value });
                cursor = next_cursor;
            }
            "--from-prompt" | "--do" => {
                leading_depends = false;
                let kind = if raw == "--from-prompt" {
                    seen.from_prompt = true;
                    ForEachPromptFlagKind::FromPrompt
                } else {
                    seen.do_template = true;
                    ForEachPromptFlagKind::Do
                };
                let (value, next_cursor) = scan_for_each_prompt_value(input, cursor, &seen);
                tokens.push(ForEachToken::PromptFlag {
                    kind,
                    flag_span,
                    value,
                });
                cursor = next_cursor;
            }
            "--serial" => {
                leading_depends = false;
                seen.serial = true;
                tokens.push(ForEachToken::Serial { flag_span });
            }
            "--max-items" => {
                leading_depends = false;
                seen.max_items = true;
                let (value, next_cursor) = scan_for_each_word_value(input, cursor);
                tokens.push(ForEachToken::MaxItems { flag_span, value });
                cursor = next_cursor;
            }
            _ => {
                let is_prefix = seen.is_remaining_flag_prefix(raw, leading_depends);
                leading_depends = false;
                if is_prefix {
                    tokens.push(ForEachToken::FlagPrefix { span: flag_span });
                } else {
                    tokens.push(ForEachToken::Other { span: flag_span });
                }
            }
        }
    }
    tokens
}

fn next_for_each_token_end(input: &str, start: usize) -> usize {
    input[start..]
        .find(char::is_whitespace)
        .map_or(input.len(), |offset| start + offset)
}

fn is_for_each_known_flag(raw: &str) -> bool {
    matches!(
        raw,
        "--items" | "--from-prompt" | "--do" | "--serial" | "--max-items" | "--depends-on"
    )
}

fn scan_for_each_word_value(input: &str, start: usize) -> (Option<ForEachWordValue>, usize) {
    let cursor = skip_composer_syntax_whitespace(input, start);
    if cursor >= input.len() {
        return (None, cursor);
    }
    let first = input[cursor..].chars().next().expect("cursor within input");
    if matches!(first, '\'' | '"') {
        let (pos, closed) = scan_for_each_quoted_end(input, cursor, first);
        let value_end = if closed && is_followed_by_non_whitespace(input, pos) {
            next_for_each_token_end(input, pos)
        } else {
            pos
        };
        return (
            Some(ForEachWordValue {
                span: ForEachSpan {
                    start: cursor,
                    end: value_end,
                },
                quoted: Some(first),
                closed,
            }),
            value_end,
        );
    }
    let token_end = next_for_each_token_end(input, cursor);
    let raw = &input[cursor..token_end];
    if is_for_each_known_flag(raw) || raw == "--" {
        return (None, cursor);
    }
    (
        Some(ForEachWordValue {
            span: ForEachSpan {
                start: cursor,
                end: token_end,
            },
            quoted: None,
            closed: true,
        }),
        token_end,
    )
}

fn scan_for_each_items_value(input: &str, start: usize) -> (ForEachItemsValue, usize) {
    let cursor = skip_composer_syntax_whitespace(input, start);
    if cursor >= input.len() {
        return (ForEachItemsValue::Missing, cursor);
    }
    let token_end = next_for_each_token_end(input, cursor);
    let raw = &input[cursor..token_end];
    if !raw.starts_with('[') {
        if is_for_each_known_flag(raw) || raw == "--" {
            return (ForEachItemsValue::Missing, cursor);
        }
        return (ForEachItemsValue::NotBracket, cursor);
    }

    let list_start = cursor;
    let mut pos = cursor + '['.len_utf8();
    let mut escaped = false;
    let mut closed = false;
    let mut list_end = input.len();
    while pos < input.len() {
        let ch = input[pos..].chars().next().expect("cursor within input");
        pos += ch.len_utf8();
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ']' => {
                closed = true;
                list_end = pos;
                break;
            }
            _ => {}
        }
    }
    let span = ForEachSpan {
        start: list_start,
        end: list_end,
    };
    let trailing_non_whitespace = closed && is_followed_by_non_whitespace(input, list_end);
    (
        ForEachItemsValue::BracketList {
            span,
            closed,
            trailing_non_whitespace,
        },
        list_end,
    )
}

/// Returns the byte after the closing `quote` (or the input end) and whether it
/// closed. A backslash always skips the next character, matching
/// `unescape_for_each_quoted`.
fn scan_for_each_quoted_end(input: &str, start: usize, quote: char) -> (usize, bool) {
    let content_start = start + quote.len_utf8();
    let mut escaped = false;
    for (offset, ch) in input[content_start..].char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return (content_start + offset + ch.len_utf8(), true);
        }
    }
    (input.len(), false)
}

fn is_followed_by_non_whitespace(input: &str, position: usize) -> bool {
    input[position..]
        .chars()
        .next()
        .is_some_and(|ch| !ch.is_whitespace())
}

fn is_for_each_terminator_at(input: &str, cursor: usize) -> bool {
    input[cursor..].starts_with("--")
        && input[cursor + 2..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
}

fn trim_for_each_span(input: &str, start: usize, end: usize) -> Option<ForEachSpan> {
    let mut start = start.min(input.len());
    let mut end = end.min(input.len());
    while start < end {
        let ch = input[start..].chars().next().expect("start within input");
        if !ch.is_whitespace() {
            break;
        }
        start += ch.len_utf8();
    }
    while end > start {
        let ch = input[..end].chars().next_back().expect("end within input");
        if !ch.is_whitespace() {
            break;
        }
        end -= ch.len_utf8();
    }
    (start < end).then_some(ForEachSpan { start, end })
}

fn scan_for_each_prompt_value(
    input: &str,
    start: usize,
    seen: &ForEachSeenFlags,
) -> (ForEachPromptValue, usize) {
    let cursor = skip_composer_syntax_whitespace(input, start);
    if cursor >= input.len() {
        return (ForEachPromptValue::Unquoted { span: None }, input.len());
    }
    if is_for_each_terminator_at(input, cursor) {
        let terminator_span = ForEachSpan {
            start: cursor,
            end: cursor + 2,
        };
        let span = trim_for_each_span(input, cursor + 2, input.len());
        return (
            ForEachPromptValue::VerbatimAfterTerminator {
                terminator_span,
                span,
            },
            input.len(),
        );
    }
    let first = input[cursor..].chars().next().expect("cursor within input");
    if matches!(first, '\'' | '"') {
        let (end, closed) = scan_for_each_quoted_end(input, cursor, first);
        let status = if !closed {
            ForEachQuotedStatus::Unclosed(first)
        } else if is_followed_by_non_whitespace(input, end) {
            ForEachQuotedStatus::TrailingCharsAfterClose
        } else {
            ForEachQuotedStatus::Closed
        };
        let value = ForEachPromptValue::Quoted {
            quote: first,
            raw_span: ForEachSpan { start: cursor, end },
            status,
        };
        return (value, end);
    }
    let (span, next_cursor) = scan_for_each_unquoted_prompt_value(input, cursor, seen);
    (ForEachPromptValue::Unquoted { span }, next_cursor)
}

fn scan_for_each_unquoted_prompt_value(
    input: &str,
    value_start: usize,
    seen: &ForEachSeenFlags,
) -> (Option<ForEachSpan>, usize) {
    let mut cursor = value_start;
    let mut at_word_start = true;
    let mut line_start_spaces: Option<usize> = Some(0);
    let mut failed_fence_min_len: Option<usize> = None;
    let mut paragraph_end: Option<usize> = None;
    let mut failed_inline_lens = BTreeSet::new();

    while cursor < input.len() {
        let ch = input[cursor..].chars().next().expect("cursor within input");
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
            match ch {
                '\n' => line_start_spaces = Some(0),
                ' ' => {
                    if let Some(count) = line_start_spaces {
                        line_start_spaces = Some(count + 1);
                    }
                }
                _ => line_start_spaces = None,
            }
            at_word_start = true;
            continue;
        }

        if at_word_start {
            let token_end = next_for_each_token_end(input, cursor);
            if seen.is_valid_remaining_flag(&input[cursor..token_end]) {
                break;
            }
            at_word_start = false;
        }

        if ch == '`' {
            let run_start = cursor;
            let mut run_end = cursor;
            while run_end < input.len() && input.as_bytes()[run_end] == b'`' {
                run_end += 1;
            }
            let k = run_end - run_start;
            let mut jump_to = None;

            if k >= 3
                && line_start_spaces.is_some_and(|count| count <= 3)
                && !for_each_line_remainder_has_backtick(input, run_end)
                && failed_fence_min_len.is_none_or(|failed| k < failed)
            {
                if let Some(closing_end) = find_for_each_closing_fence(input, run_end, k) {
                    jump_to = Some(closing_end);
                } else {
                    failed_fence_min_len = Some(k);
                }
            }

            if jump_to.is_none() {
                let end = match paragraph_end {
                    Some(end) if cursor <= end => end,
                    _ => {
                        failed_inline_lens.clear();
                        let end = for_each_paragraph_end(input, cursor);
                        paragraph_end = Some(end);
                        end
                    }
                };
                if !failed_inline_lens.contains(&k) {
                    if let Some(closing_end) =
                        find_for_each_exact_backtick_run(input, run_end, end, k)
                    {
                        jump_to = Some(closing_end);
                    } else {
                        failed_inline_lens.insert(k);
                    }
                }
            }

            cursor = jump_to.unwrap_or(run_end);
            line_start_spaces = None;
            at_word_start = false;
            continue;
        }

        cursor += ch.len_utf8();
        line_start_spaces = None;
    }

    let span = trim_for_each_span(input, value_start, cursor);
    (span, cursor)
}

fn for_each_line_remainder_has_backtick(input: &str, from: usize) -> bool {
    let line_end = input[from..]
        .find('\n')
        .map_or(input.len(), |offset| from + offset);
    input[from..line_end].contains('`')
}

fn find_for_each_closing_fence(input: &str, from: usize, min_ticks: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let first_newline = input[from..].find('\n')?;
    let mut line_start = from + first_newline + 1;
    while line_start < bytes.len() {
        let mut pos = line_start;
        let mut spaces = 0;
        while spaces < 4 && pos < bytes.len() && bytes[pos] == b' ' {
            spaces += 1;
            pos += 1;
        }
        if spaces <= 3 {
            let ticks_start = pos;
            while pos < bytes.len() && bytes[pos] == b'`' {
                pos += 1;
            }
            if pos - ticks_start >= min_ticks {
                let mut check = pos;
                let mut valid = true;
                while check < bytes.len() {
                    match bytes[check] {
                        b'\n' => break,
                        b' ' | b'\t' | b'\r' => check += 1,
                        _ => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid {
                    return Some(pos);
                }
            }
        }
        let offset = input[line_start..].find('\n')?;
        line_start += offset + 1;
    }
    None
}

fn find_for_each_exact_backtick_run(
    input: &str,
    from: usize,
    limit: usize,
    run_len: usize,
) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut pos = from;
    let limit = limit.min(bytes.len());
    while pos < limit {
        if bytes[pos] == b'`' {
            let start = pos;
            while pos < limit && bytes[pos] == b'`' {
                pos += 1;
            }
            if pos - start == run_len {
                return Some(pos);
            }
        } else {
            let offset = input[pos..limit].find('`')?;
            pos += offset;
        }
    }
    None
}

fn for_each_paragraph_end(input: &str, from: usize) -> usize {
    let bytes = input.as_bytes();
    let mut index = from.min(bytes.len());
    while index < bytes.len() {
        if let Some(mut pos) = for_each_skip_newline(bytes, index) {
            while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
                pos += 1;
            }
            if for_each_skip_newline(bytes, pos).is_some() {
                return index;
            }
        }
        index += 1;
    }
    input.len()
}

fn for_each_skip_newline(bytes: &[u8], position: usize) -> Option<usize> {
    if position >= bytes.len() {
        return None;
    }
    if bytes[position] == b'\r' {
        (position + 1 < bytes.len() && bytes[position + 1] == b'\n').then_some(position + 2)
    } else if bytes[position] == b'\n' {
        Some(position + 1)
    } else {
        None
    }
}

fn unescape_for_each_quoted(raw: &str, quote: char) -> String {
    let content = raw
        .strip_prefix(quote)
        .and_then(|value| value.strip_suffix(quote))
        .unwrap_or(raw);
    let mut result = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next) if next == quote || next == '\\' => result.push(next),
                Some(next) => {
                    result.push('\\');
                    result.push(next);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(ch);
        }
    }
    result
}

fn extract_for_each_prompt_value(
    input: &str,
    kind: ForEachPromptFlagKind,
    value: ForEachPromptValue,
) -> Result<String> {
    let flag = kind.flag();
    let text = match value {
        ForEachPromptValue::Quoted {
            quote,
            raw_span,
            status,
        } => {
            match status {
                ForEachQuotedStatus::Closed => {}
                ForEachQuotedStatus::Unclosed(missing) => {
                    bail!("/for-each parse failed: missing closing {missing} quote");
                }
                ForEachQuotedStatus::TrailingCharsAfterClose => {
                    bail!("{flag} quoted value must be followed by whitespace");
                }
            }
            unescape_for_each_quoted(raw_span.slice(input), quote)
        }
        ForEachPromptValue::Unquoted { span } => {
            let Some(span) = span else {
                bail!("{}", kind.missing_value_message());
            };
            span.slice(input).to_owned()
        }
        ForEachPromptValue::VerbatimAfterTerminator { span, .. } => {
            let Some(span) = span else {
                bail!("{flag} cannot be blank");
            };
            span.slice(input).to_owned()
        }
    };
    let text = text.trim();
    if text.is_empty() {
        bail!("{flag} cannot be blank");
    }
    Ok(text.to_owned())
}

fn extract_for_each_word_value(input: &str, flag: &str, value: ForEachWordValue) -> Result<String> {
    let raw = value.span.slice(input);
    let decoded = match value.quoted {
        Some(quote) => {
            if !value.closed {
                bail!("/for-each parse failed: missing closing {quote} quote");
            }
            unescape_for_each_quoted(raw, quote)
        }
        None => raw.to_owned(),
    };
    if decoded.trim().is_empty() {
        bail!("{flag} cannot be blank");
    }
    Ok(decoded)
}

fn collapse_whitespace(text: &str) -> String {
    let mut result = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = !result.is_empty();
        } else {
            if pending_space {
                result.push(' ');
                pending_space = false;
            }
            result.push(ch);
        }
    }
    result
}

pub(in crate::tui) fn parse_for_each_command(args: &str) -> Result<ForEachCommand> {
    parse_for_each_tokens(args, &scan_for_each_tokens(args, 0, false))
}

/// Validates scanned `/for-each` tokens. Submission scans after leading
/// dependencies were stripped; history hints scan them in place, so leading
/// `--depends-on` values must name task UUIDs here.
fn parse_for_each_tokens(args: &str, tokens: &[ForEachToken]) -> Result<ForEachCommand> {
    let mut literal_items: Option<Vec<String>> = None;
    let mut from_prompt: Option<String> = None;
    let mut prompt_template: Option<String> = None;
    let mut serial = false;
    let mut max_items: Option<usize> = None;

    for &token in tokens {
        match token {
            ForEachToken::LeadingDependsOn { value, .. } => {
                let value = value.ok_or_else(|| anyhow!("--depends-on requires a task id"))?;
                let raw = extract_for_each_word_value(args, "--depends-on", value)?;
                raw.parse::<Uuid>()
                    .with_context(|| format!("--depends-on requires a task id, got '{raw}'"))?;
            }
            ForEachToken::Items { value, .. } => {
                reject_duplicate_flag(&literal_items, "--items")?;
                let raw = match value {
                    ForEachItemsValue::Missing => {
                        bail!("--items requires a bracket list");
                    }
                    ForEachItemsValue::NotBracket => {
                        bail!("--items value must begin with '['");
                    }
                    ForEachItemsValue::BracketList {
                        span,
                        closed,
                        trailing_non_whitespace,
                    } => {
                        if !closed {
                            bail!("--items is missing a closing ']'");
                        }
                        if trailing_non_whitespace {
                            bail!("--items bracket list must be followed by whitespace");
                        }
                        span.slice(args)
                    }
                };
                literal_items = Some(parse_for_each_items(raw)?);
            }
            ForEachToken::PromptFlag {
                kind: kind @ ForEachPromptFlagKind::FromPrompt,
                value,
                ..
            } => {
                reject_duplicate_flag(&from_prompt, kind.flag())?;
                from_prompt = Some(extract_for_each_prompt_value(args, kind, value)?);
            }
            ForEachToken::PromptFlag {
                kind: kind @ ForEachPromptFlagKind::Do,
                value,
                ..
            } => {
                reject_duplicate_flag(&prompt_template, kind.flag())?;
                let template = extract_for_each_prompt_value(args, kind, value)?;
                if !template.contains(FOR_EACH_ITEM_PLACEHOLDER) {
                    bail!("--do must include {FOR_EACH_ITEM_PLACEHOLDER}");
                }
                prompt_template = Some(template);
            }
            ForEachToken::Serial { .. } => {
                if serial {
                    bail!("--serial was provided more than once");
                }
                serial = true;
            }
            ForEachToken::MaxItems { value, .. } => {
                reject_duplicate_flag(&max_items, "--max-items")?;
                let value =
                    value.ok_or_else(|| anyhow!("--max-items requires a positive integer"))?;
                let raw = extract_for_each_word_value(args, "--max-items", value)?;
                let parsed = raw
                    .parse::<usize>()
                    .with_context(|| "--max-items requires a positive integer")?;
                if parsed == 0 {
                    bail!("--max-items must be greater than zero");
                }
                max_items = Some(parsed);
            }
            ForEachToken::FlagPrefix { span } | ForEachToken::Other { span } => {
                let raw = span.slice(args);
                if raw.starts_with("--") {
                    bail!("unknown /for-each flag '{raw}'");
                }
                bail!("unexpected /for-each argument '{raw}'");
            }
        }
    }

    let source = match (literal_items, from_prompt) {
        (Some(_), Some(_)) => bail!("use either --items or --from-prompt, not both"),
        (Some(items), None) => ForEachCommandSource::Literal(items),
        (None, Some(prompt)) => ForEachCommandSource::Prompt(prompt),
        (None, None) => bail!("either --items or --from-prompt is required"),
    };
    let prompt_template = prompt_template.ok_or_else(|| anyhow!("--do is required"))?;

    Ok(ForEachCommand {
        source,
        prompt_template,
        serial,
        max_items: max_items.unwrap_or(FOR_EACH_DEFAULT_MAX_ITEMS),
    })
}

pub(in crate::tui) fn parse_audit_codebase_command(args: &str) -> Result<AuditCodebaseCommand> {
    let mut parser = ForEachArgParser::new(args);
    let mut depends_on = Vec::new();
    let mut deep = false;
    let mut max_modules = AUDIT_CODEBASE_DEFAULT_MAX_MODULES;
    let mut yes = false;
    let mut findings_action = None;
    let mut min_severity = None;

    loop {
        let before = parser.position;
        let Some(flag) = parser.next_word()? else {
            break;
        };
        match flag.as_str() {
            "--depends-on" => {
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--depends-on requires a task id"))?;
                let task_id = value
                    .parse::<Uuid>()
                    .with_context(|| format!("invalid --depends-on task id '{value}'"))?;
                depends_on.push(task_id);
            }
            "--deep" => {
                if deep {
                    bail!("--deep was provided more than once");
                }
                deep = true;
            }
            "--max-modules" => {
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--max-modules requires a positive integer"))?;
                max_modules = value
                    .parse::<usize>()
                    .with_context(|| "--max-modules requires a positive integer")?;
                if max_modules == 0 {
                    bail!("--max-modules must be greater than zero");
                }
            }
            "--yes" => {
                if yes {
                    bail!("--yes was provided more than once");
                }
                yes = true;
            }
            "--findings-action" => {
                reject_duplicate_flag(&findings_action, "--findings-action")?;
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--findings-action requires a value"))?;
                if value.starts_with("--") {
                    bail!("--findings-action requires a value");
                }
                findings_action = Some(AuditFindingsAction::parse(&value)?);
            }
            "--min-severity" => {
                reject_duplicate_flag(&min_severity, "--min-severity")?;
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--min-severity requires a value"))?;
                if value.starts_with("--") {
                    bail!("--min-severity requires a value");
                }
                min_severity = Some(AuditSeverity::parse(&value)?);
            }
            _ if flag.starts_with("--") => bail!("unknown /audit-codebase flag '{flag}'"),
            _ => {
                parser.position = before;
                break;
            }
        }
    }

    Ok(AuditCodebaseCommand {
        depends_on,
        deep,
        max_modules,
        yes,
        findings_action: findings_action.unwrap_or_default(),
        min_severity,
        focus: parser.input[parser.position..].trim_start().to_owned(),
    })
}

pub(in crate::tui) fn parse_leading_dependencies(input: &str) -> (Vec<Uuid>, String) {
    let mut parser = ForEachArgParser::new(input);
    let mut depends_on = Vec::new();
    loop {
        parser.skip_whitespace();
        let before = parser.position;
        let Some(after_flag) = input[before..].strip_prefix("--depends-on") else {
            break;
        };
        if !after_flag.chars().next().is_some_and(char::is_whitespace) {
            break;
        }
        match parser.next_word() {
            Ok(Some(flag)) if flag == "--depends-on" => {}
            _ => {
                parser.position = before;
                break;
            }
        }
        let value = match parser.next_word() {
            Ok(Some(value)) => value,
            _ => {
                parser.position = before;
                break;
            }
        };
        let Ok(task_id) = value.parse::<Uuid>() else {
            parser.position = before;
            break;
        };
        depends_on.push(task_id);
    }
    (
        depends_on,
        parser.input[parser.position..].trim_start().to_owned(),
    )
}

struct ForEachArgParser<'a> {
    input: &'a str,
    position: usize,
}

impl<'a> ForEachArgParser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, position: 0 }
    }

    fn next_word(&mut self) -> Result<Option<String>> {
        self.skip_whitespace();
        if self.position >= self.input.len() {
            return Ok(None);
        }

        let mut word = String::new();
        let mut quote = None;
        let mut started = false;
        while let Some(ch) = self.peek_char() {
            if let Some(quote_char) = quote {
                self.advance_char(ch);
                if ch == quote_char {
                    quote = None;
                } else if quote_char == '"' && ch == '\\' {
                    if let Some(escaped) = self.peek_char() {
                        self.advance_char(escaped);
                        word.push(escaped);
                    } else {
                        word.push(ch);
                    }
                } else {
                    word.push(ch);
                }
                started = true;
                continue;
            }

            if ch.is_whitespace() {
                break;
            }
            self.advance_char(ch);
            match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    started = true;
                }
                '\\' => {
                    if let Some(escaped) = self.peek_char() {
                        self.advance_char(escaped);
                        word.push(escaped);
                    } else {
                        word.push(ch);
                    }
                    started = true;
                }
                _ => {
                    word.push(ch);
                    started = true;
                }
            }
        }

        if let Some(quote_char) = quote {
            bail!("/for-each parse failed: missing closing {quote_char} quote");
        }
        Ok(started.then_some(word))
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek_char() {
            if !ch.is_whitespace() {
                break;
            }
            self.advance_char(ch);
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.input[self.position..].chars().next()
    }

    fn advance_char(&mut self, ch: char) {
        self.position += ch.len_utf8();
    }
}

fn parse_for_each_items(raw: &str) -> Result<Vec<String>> {
    let content = raw
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .ok_or_else(|| anyhow!("--items requires a bracket list"))?;
    if content.is_empty() {
        return normalize_for_each_items(Vec::new());
    }

    let mut items = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in content.chars() {
        if escaped {
            match ch {
                ',' | ']' | '\\' => current.push(ch),
                _ => {
                    current.push('\\');
                    current.push(ch);
                }
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ',' => {
                items.push(current.trim().to_owned());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if escaped {
        current.push('\\');
    }
    items.push(current.trim().to_owned());

    normalize_for_each_items(items)
}

fn reject_duplicate_flag<T>(value: &Option<T>, flag: &str) -> Result<()> {
    if value.is_some() {
        bail!("{flag} was provided more than once");
    }
    Ok(())
}

pub(in crate::tui) fn normalize_for_each_items(items: Vec<String>) -> Result<Vec<String>> {
    let items = items
        .into_iter()
        .map(|item| item.trim().to_owned())
        .collect::<Vec<_>>();
    if items.is_empty() {
        bail!("/for-each item list cannot be empty");
    }
    if items.iter().any(|item| item.is_empty()) {
        bail!("/for-each items cannot be blank");
    }
    Ok(items)
}

pub(in crate::tui) fn slash_command_by_name_with_skills(
    name: &str,
    workflows: &[WorkflowSummary],
    skills: &[String],
) -> Option<SlashCommandMetadata> {
    slash_command_entries_with_skills(workflows, skills)
        .into_iter()
        .find(|command| command.name == name)
}

pub(in crate::tui) fn slash_command_entries_with_skills(
    workflows: &[WorkflowSummary],
    skills: &[String],
) -> Vec<SlashCommandMetadata> {
    let mut commands = Vec::new();
    for workflow in workflows {
        let name = format!("/{}", workflow.id);
        if static_slash_command_by_name(&name).is_some() {
            continue;
        }
        commands.push(SlashCommandMetadata {
            name,
            description: workflow.description.clone(),
            kind: SlashCommandKind::WorkflowSelector {
                workflow_id: workflow.id.clone(),
            },
        });
    }
    commands.extend(interactive_slash_commands());
    commands.extend(static_slash_command_entries());
    for skill in skills {
        let name = format!("/{skill}");
        if commands.iter().any(|command| command.name == name) {
            continue;
        }
        commands.push(SlashCommandMetadata {
            name,
            description: "Use skill in interactive mode".to_owned(),
            kind: SlashCommandKind::Skill {
                skill: skill.clone(),
            },
        });
    }
    commands
}

fn interactive_slash_commands() -> Vec<SlashCommandMetadata> {
    let mut commands = Vec::new();
    for harness in InteractiveHarness::all() {
        for slash_id in interactive_harness_slash_ids(harness) {
            commands.push(SlashCommandMetadata {
                name: format!("/{slash_id}"),
                description: format!("Use {} interactive", harness.label()),
                kind: SlashCommandKind::InteractiveSelector {
                    harness,
                    preset: InteractivePreset::Default,
                },
            });
            for preset in [InteractivePreset::Plan, InteractivePreset::Review] {
                commands.push(SlashCommandMetadata {
                    name: format!("/{slash_id}-{}", preset.id()),
                    description: if preset == InteractivePreset::Review {
                        format!("Start a fresh {} review", harness.label())
                    } else {
                        format!(
                            "Use {} interactive in {} mode",
                            harness.label(),
                            preset.id()
                        )
                    },
                    kind: SlashCommandKind::InteractiveSelector { harness, preset },
                });
            }
        }
    }
    commands
}

fn interactive_harness_slash_ids(harness: InteractiveHarness) -> Vec<&'static str> {
    match harness {
        InteractiveHarness::Antigravity => vec![harness.id(), "agy"],
        InteractiveHarness::OpenCode => vec![harness.id()],
        _ => vec![harness.id()],
    }
}

fn static_slash_command_entries() -> Vec<SlashCommandMetadata> {
    let mut commands = Vec::new();
    for command in SLASH_COMMANDS {
        match &command.kind {
            SlashCommandKind::ForEach => commands.extend(for_each_template_commands()),
            _ => commands.push(SlashCommandMetadata {
                name: command.name.to_owned(),
                description: command.description.to_owned(),
                kind: command.kind.clone(),
            }),
        }
    }
    commands
}

fn for_each_template_commands() -> [SlashCommandMetadata; 2] {
    [
        SlashCommandMetadata {
            name: "/for-each --items".to_owned(),
            description: "Fan out over an explicit item list".to_owned(),
            kind: SlashCommandKind::ForEachTemplate {
                template: ForEachTemplateKind::Items,
            },
        },
        SlashCommandMetadata {
            name: "/for-each --from-prompt".to_owned(),
            description: "Fan out over items extracted from a prompt".to_owned(),
            kind: SlashCommandKind::ForEachTemplate {
                template: ForEachTemplateKind::FromPrompt,
            },
        },
    ]
}

fn static_slash_command_by_name(name: &str) -> Option<&'static StaticSlashCommandMetadata> {
    SLASH_COMMANDS.iter().find(|command| command.name == name)
}

pub(in crate::tui) fn split_slash_command_line(line: &str) -> (&str, &str) {
    let token_end = line.find(char::is_whitespace).unwrap_or(line.len());
    (&line[..token_end], &line[token_end..])
}

pub(in crate::tui) fn slash_command_rejects_image_attachments(token: &str) -> bool {
    matches!(
        token,
        "/audit-codebase"
            | "/for-each"
            | "/git"
            | "/preview-ui-changes"
            | "/suggest-features"
            | "/terminal"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_mode_requires_an_exact_first_token_and_parses_only_one_skill() {
        let skills = vec!["inspect".to_owned()];
        for input in ["/Plan", "/reviewing", "/default!", "text /plan"] {
            assert!(chat_mode_input(input, &skills).is_none());
        }
        for rest in ["/review", "/exit now", "/ins", "text /inspect"] {
            let input = format!(" \t/plan\n{rest}");
            let parsed = chat_mode_input(&input, &skills).unwrap();
            assert_eq!(parsed.preset, InteractivePreset::Plan);
            assert_eq!(parsed.prompt, rest);
            assert!(parsed.skill.is_none());
        }
        let parsed = chat_mode_input("/review /inspect /default", &skills).unwrap();
        assert_eq!(parsed.skill, Some("inspect"));
        assert_eq!(parsed.prompt, "/default");
    }

    #[test]
    fn for_each_parser_accepts_literal_items_and_options() {
        let command = parse_for_each_command(
            r#"--items [ a ,b,b] --do 'Update {{item}} docs and {{item}} tests' --serial --max-items 3"#,
        )
        .unwrap();

        assert!(command.serial);
        assert_eq!(command.max_items, 3);
        assert_eq!(
            command.source,
            ForEachCommandSource::Literal(vec!["a".to_owned(), "b".to_owned(), "b".to_owned()])
        );
        assert_eq!(
            command.prompt_template,
            "Update {{item}} docs and {{item}} tests"
        );
    }

    #[test]
    fn for_each_parser_accepts_spaces_in_literal_items() {
        let command =
            parse_for_each_command(r#"--items [login flow,billing page] --do 'Do {{item}}'"#)
                .unwrap();

        assert_eq!(
            command.source,
            ForEachCommandSource::Literal(vec!["login flow".to_owned(), "billing page".to_owned()])
        );
    }

    #[test]
    fn for_each_parser_accepts_escaped_literal_item_delimiters() {
        let command =
            parse_for_each_command(r#"--items [one\,two,three\],path\\name] --do 'Do {{item}}'"#)
                .unwrap();

        assert_eq!(
            command.source,
            ForEachCommandSource::Literal(vec![
                "one,two".to_owned(),
                "three]".to_owned(),
                r#"path\name"#.to_owned()
            ])
        );
    }

    #[test]
    fn for_each_parser_accepts_prompt_source() {
        let command = parse_for_each_command(
            r#"--from-prompt 'List the modules needing docs' --do 'Update docs for {{item}}'"#,
        )
        .unwrap();

        assert_eq!(command.max_items, FOR_EACH_DEFAULT_MAX_ITEMS);
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("List the modules needing docs".to_owned())
        );
        assert!(!command.serial);
    }

    #[test]
    fn for_each_parser_rejects_parallel_flag() {
        assert!(parse_for_each_command(r#"--items [one] --do 'Do {{item}}' --parallel"#).is_err());
    }

    const REPRODUCER_PROMPT: &str = "don't change the Dashboard provider usage warnings";

    #[test]
    fn leading_dependency_parser_reproducer_apostrophe_preserves_prompt() {
        let (depends_on, prompt) = parse_leading_dependencies(REPRODUCER_PROMPT);

        assert!(depends_on.is_empty());
        assert_eq!(prompt, REPRODUCER_PROMPT);
    }

    #[test]
    fn leading_dependency_parser_accepts_repeatable_flags() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let (depends_on, prompt) = parse_leading_dependencies(&format!(
            "--depends-on {first} --depends-on {second} implement this"
        ));

        assert_eq!(depends_on, vec![first, second]);
        assert_eq!(prompt, "implement this");
    }

    #[test]
    fn leading_dependency_parser_stops_before_task_flags() {
        let dependency = Uuid::new_v4();
        let (depends_on, prompt) = parse_leading_dependencies(&format!(
            "--depends-on {dependency} --items [one] --do 'Handle {{{{item}}}}'"
        ));

        assert_eq!(depends_on, vec![dependency]);
        assert_eq!(prompt, "--items [one] --do 'Handle {{item}}'");

        let (depends_on, prompt) = parse_leading_dependencies("--depends-on not-a-uuid task");
        assert!(depends_on.is_empty());
        assert_eq!(prompt, "--depends-on not-a-uuid task");
    }

    #[test]
    fn leading_dependency_parser_unmatched_quotes_are_literal_prompt_text() {
        for input in [
            "don't stop believing",
            "\"unfinished double quote",
            "'unfinished single quote",
        ] {
            let (depends_on, prompt) = parse_leading_dependencies(input);
            assert!(depends_on.is_empty(), "{input:?}");
            assert_eq!(prompt, input, "{input:?}");
        }

        let (depends_on, prompt) = parse_leading_dependencies("  \t don't stop believing");
        assert!(depends_on.is_empty());
        assert_eq!(prompt, "don't stop believing");
    }

    #[test]
    fn leading_dependency_parser_accepts_quoted_uuids_and_tab_separator() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let third = Uuid::new_v4();
        let (depends_on, prompt) = parse_leading_dependencies(&format!(
            "  --depends-on {first}\t--depends-on '{second}' --depends-on \"{third}\" don't stop"
        ));

        assert_eq!(depends_on, vec![first, second, third]);
        assert_eq!(prompt, "don't stop");
    }

    #[test]
    fn leading_dependency_parser_apostrophes_after_valid_dependencies() {
        let dependency = Uuid::new_v4();
        let (depends_on, prompt) =
            parse_leading_dependencies(&format!("--depends-on {dependency} {REPRODUCER_PROMPT}"));

        assert_eq!(depends_on, vec![dependency]);
        assert_eq!(prompt, REPRODUCER_PROMPT);
    }

    #[test]
    fn leading_dependency_parser_malformed_pairs_are_literal_prompt_text() {
        for input in [
            "--depends-on not-a-uuid task",
            "--depends-on 'unterminated task",
            "--depends-on \"unterminated task",
            "--depends-on",
            "--depends-onx task",
            "--depends-on-value task",
            "implement this",
            "",
            "   ",
        ] {
            let (depends_on, prompt) = parse_leading_dependencies(input);
            assert!(depends_on.is_empty(), "{input:?}");
            assert_eq!(prompt, input.trim_start(), "{input:?}");
        }
    }

    #[test]
    fn leading_dependency_parser_valid_then_malformed_keeps_valid_dependency() {
        let dependency = Uuid::new_v4();
        let (depends_on, prompt) = parse_leading_dependencies(&format!(
            "--depends-on {dependency} --depends-on not-a-uuid do it"
        ));
        assert_eq!(depends_on, vec![dependency]);
        assert_eq!(prompt, "--depends-on not-a-uuid do it");

        let (depends_on, prompt) = parse_leading_dependencies(&format!(
            "--depends-on {dependency} --depends-on 'unterminated do it"
        ));
        assert_eq!(depends_on, vec![dependency]);
        assert_eq!(prompt, "--depends-on 'unterminated do it");
    }

    #[test]
    fn audit_codebase_parser_accepts_min_severity_and_aliases() {
        let high = parse_audit_codebase_command("--min-severity high queue apply").unwrap();
        assert_eq!(high.min_severity, Some(AuditSeverity::High));
        assert_eq!(high.focus, "queue apply");

        let warning = parse_audit_codebase_command("--min-severity warning").unwrap();
        assert_eq!(warning.min_severity, Some(AuditSeverity::Medium));

        let default = parse_audit_codebase_command("queue apply").unwrap();
        assert_eq!(default.min_severity, None);
        assert_eq!(default.focus, "queue apply");
    }

    #[test]
    fn audit_codebase_parser_rejects_invalid_min_severity() {
        assert!(parse_audit_codebase_command("--min-severity").is_err());
        assert!(parse_audit_codebase_command("--min-severity high --min-severity low").is_err());
        assert!(parse_audit_codebase_command("--min-severity severe").is_err());
    }

    #[test]
    fn for_each_parser_rejects_invalid_commands() {
        for args in [
            r#"--items '["one"]' --do 'Do {{item}}'"#,
            r#"--items [one --do 'Do {{item}}'"#,
            r#"--items [] --do 'Do {{item}}'"#,
            r#"--items [one,,two] --do 'Do {{item}}'"#,
            r#"--items one --do 'Do {{item}}'"#,
            r#"--items [one]--do 'Do {{item}}'"#,
            r#"--items [one]"#,
            r#"--items [one] --do 'Do it'"#,
            r#"--items [one] --from-prompt 'list' --do 'Do {{item}}'"#,
            r#"--prompt 'list' --do 'Do {{item}}'"#,
            r#"--from-prompt ' ' --do 'Do {{item}}'"#,
            r#"--items [one] --do 'Do {{item}}' --max-items 0"#,
            r#"--items [one] --do 'Do {{item}}' --serial --serial"#,
            r#"--items [one] --do 'Do {{item}}' --parallel --parallel"#,
            r#"--items [one] --do 'Do {{item}}' --serial --parallel"#,
            r#"--items [one] --do 'Do {{item}}' --parallel --serial"#,
        ] {
            assert!(parse_for_each_command(args).is_err(), "{args}");
        }
    }

    fn for_each_template_command(template: ForEachTemplateKind) -> SlashCommandMetadata {
        SlashCommandMetadata {
            name: "/for-each".to_owned(),
            description: String::new(),
            kind: SlashCommandKind::ForEachTemplate { template },
        }
    }

    fn for_each_command() -> SlashCommandMetadata {
        SlashCommandMetadata {
            name: "/for-each".to_owned(),
            description: String::new(),
            kind: SlashCommandKind::ForEach,
        }
    }

    #[test]
    fn for_each_parser_accepts_quote_free_items_and_templates() {
        let command = parse_for_each_command(
            r#"--items [auth, billing] --do Update {{item}}'s docs and don't break "v1" APIs"#,
        )
        .unwrap();

        assert_eq!(
            command.source,
            ForEachCommandSource::Literal(vec!["auth".to_owned(), "billing".to_owned()])
        );
        assert_eq!(
            command.prompt_template,
            r#"Update {{item}}'s docs and don't break "v1" APIs"#
        );
        assert!(!command.serial);
        assert_eq!(command.max_items, FOR_EACH_DEFAULT_MAX_ITEMS);
    }

    #[test]
    fn for_each_parser_accepts_quote_free_prompt_and_template_special_characters() {
        let source_prompt = "Find 'static usages, C:\\Users\\dev\\notes, JSON {\"a\": \"b\"}, and don't break \"v1\"\nline two with --release flags";
        let args = format!(
            "--from-prompt {source_prompt} --do Update {{{{item}}}}'s docs and don't break \"v1\" APIs --serial --max-items 5"
        );
        let command = parse_for_each_command(&args).unwrap();

        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt(source_prompt.to_owned())
        );
        assert_eq!(
            command.prompt_template,
            "Update {{item}}'s docs and don't break \"v1\" APIs"
        );
        assert!(command.serial);
        assert_eq!(command.max_items, 5);
    }

    #[test]
    fn for_each_parser_allows_remaining_flags_after_quote_free_values() {
        let command = parse_for_each_command(
            "--from-prompt List forms --do Do {{item}} --serial --max-items 5",
        )
        .unwrap();

        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("List forms".to_owned())
        );
        assert_eq!(command.prompt_template, "Do {{item}}");
        assert!(command.serial);
        assert_eq!(command.max_items, 5);
    }

    #[test]
    fn for_each_parser_keeps_seen_flags_literal_inside_unquoted_prompts() {
        let command = parse_for_each_command(
            "--serial --max-items 5 --items [a] --do Handle --serial, --max-items, --from-prompt, and --do for {{item}}",
        )
        .unwrap();
        assert_eq!(
            command.prompt_template,
            "Handle --serial, --max-items, --from-prompt, and --do for {{item}}"
        );
        assert!(command.serial);
        assert_eq!(command.max_items, 5);

        let command =
            parse_for_each_command("--from-prompt List --items [a] --do Do {{item}}").unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("List --items [a]".to_owned())
        );
        assert_eq!(command.prompt_template, "Do {{item}}");

        for args in [
            "--items [a] --from-prompt list --do Do {{item}}",
            "--from-prompt 'list' --items [a] --do 'Do {{item}}'",
        ] {
            let error = parse_for_each_command(args).unwrap_err().to_string();
            assert!(
                error.contains("use either --items or --from-prompt"),
                "{args}: {error}"
            );
        }
    }

    #[test]
    fn for_each_parser_ignores_flags_inside_inline_code_spans() {
        let cases = [
            (
                "--from-prompt List `--serial` forms --do Do {{item}}",
                "List `--serial` forms",
            ),
            (
                "--from-prompt Run `cmd --serial --max-items 5` now --do Do {{item}}",
                "Run `cmd --serial --max-items 5` now",
            ),
            (
                "--from-prompt Use ``code ` --serial`` now --do Do {{item}}",
                "Use ``code ` --serial`` now",
            ),
        ];
        for (args, expected) in cases {
            let command = parse_for_each_command(args).unwrap();
            assert_eq!(
                command.source,
                ForEachCommandSource::Prompt(expected.to_owned()),
                "{args}"
            );
            assert!(!command.serial, "{args}");
            assert_eq!(command.max_items, FOR_EACH_DEFAULT_MAX_ITEMS, "{args}");
            assert_eq!(command.prompt_template, "Do {{item}}", "{args}");
        }
    }

    #[test]
    fn for_each_parser_ignores_flags_inside_fenced_code_blocks() {
        let command = parse_for_each_command(
            "--from-prompt ```\nline with --serial\n\ninner ` backtick\n``\n```\nList crates --do Do {{item}}",
        )
        .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt(
                "```\nline with --serial\n\ninner ` backtick\n``\n```\nList crates".to_owned()
            )
        );
        assert!(!command.serial);
        assert_eq!(command.prompt_template, "Do {{item}}");

        let command = parse_for_each_command(
            "--from-prompt Intro\n   ```\n--serial\n   ````\nAfter fence --serial --do Do {{item}}",
        )
        .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt(
                "Intro\n   ```\n--serial\n   ````\nAfter fence".to_owned()
            )
        );
        assert!(command.serial);
        assert_eq!(command.prompt_template, "Do {{item}}");

        let command =
            parse_for_each_command("--items [a] --do ```\n--serial\n```\nDo {{item}} --serial")
                .unwrap();
        assert_eq!(command.prompt_template, "```\n--serial\n```\nDo {{item}}");
        assert!(command.serial);
    }

    #[test]
    fn for_each_parser_does_not_let_unmatched_backticks_swallow_flags() {
        let command =
            parse_for_each_command("--from-prompt List ` stray --serial --do Do {{item}}").unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("List ` stray".to_owned())
        );
        assert!(command.serial);
        assert_eq!(command.prompt_template, "Do {{item}}");

        let command =
            parse_for_each_command("--from-prompt ```\nList --serial --do Do {{item}}").unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("```\nList".to_owned())
        );
        assert!(command.serial);
        assert_eq!(command.prompt_template, "Do {{item}}");

        let input = "--from-prompt `List\n\n--serial and closing` --do Do {{item}}";
        let tokens = scan_for_each_tokens(input, 0, false);
        match tokens.first().copied() {
            Some(ForEachToken::PromptFlag {
                value: ForEachPromptValue::Unquoted { span: Some(span) },
                ..
            }) => assert_eq!(span.slice(input), "`List"),
            other => panic!("unexpected first token {other:?}"),
        }
        assert!(matches!(
            tokens.get(1).copied(),
            Some(ForEachToken::Serial { .. })
        ));
    }

    #[test]
    fn for_each_parser_supports_standalone_terminator() {
        let command = parse_for_each_command(
            r#"--from-prompt List crates --do -- Fix --serial and "quoted" start for {{item}}"#,
        )
        .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("List crates".to_owned())
        );
        assert_eq!(
            command.prompt_template,
            r#"Fix --serial and "quoted" start for {{item}}"#
        );
        assert!(!command.serial);

        let command = parse_for_each_command(
            r#"--from-prompt List crates --do -- "quoted" start for {{item}}"#,
        )
        .unwrap();
        assert_eq!(command.prompt_template, r#""quoted" start for {{item}}"#);

        for args in [
            "--items [a] --do --",
            "--from-prompt --",
            "--from-prompt -- --do Do {{item}}",
            "--from-prompt -- List crates --do Do {{item}}",
        ] {
            assert!(parse_for_each_command(args).is_err(), "{args}");
        }

        let command =
            parse_for_each_command("--do Do {{item}} --from-prompt -- List --serial crates")
                .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("List --serial crates".to_owned())
        );
        assert_eq!(command.prompt_template, "Do {{item}}");
        assert!(!command.serial);
    }

    #[test]
    fn for_each_parser_rejects_blank_unquoted_values_before_remaining_flags() {
        for args in [
            "--from-prompt  --do Do {{item}}",
            "--items [a] --do --serial",
            "--from-prompt --do Do {{item}}",
            "--items [a] --from-prompt  --do Do {{item}}",
        ] {
            assert!(parse_for_each_command(args).is_err(), "{args}");
        }
    }

    #[test]
    fn for_each_parser_rejects_duplicate_max_items_but_keeps_seen_flag_in_prompt() {
        let error =
            parse_for_each_command("--items [a] --do Do {{item}} --max-items 5 --max-items 3")
                .unwrap_err()
                .to_string();
        assert!(error.contains("provided more than once"), "{error}");

        let command = parse_for_each_command(
            "--items [a] --max-items 5 --do Use --max-items once for {{item}}",
        )
        .unwrap();
        assert_eq!(command.max_items, 5);
        assert_eq!(command.prompt_template, "Use --max-items once for {{item}}");
    }

    #[test]
    fn for_each_parser_preserves_explicit_quote_compatibility() {
        let command =
            parse_for_each_command(r#"--items [a] --do 'It\'s \\fine {{item}} \n C:\Users\dev'"#)
                .unwrap();
        assert_eq!(
            command.prompt_template,
            "It's \\fine {{item}} \\n C:\\Users\\dev"
        );

        let command = parse_for_each_command(
            r#"--from-prompt "don't \"quotes\" at C:\Users\dev \d+ \n" --do "Do {{item}} \\ and \"ok\" done""#,
        )
        .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("don't \"quotes\" at C:\\Users\\dev \\d+ \\n".to_owned())
        );
        assert_eq!(command.prompt_template, "Do {{item}} \\ and \"ok\" done");

        let command = parse_for_each_command(
            r#"--from-prompt 'C:\Users\dev\files' --do 'Write C:\Users\dev\{{item}}'"#,
        )
        .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt(r"C:\Users\dev\files".to_owned())
        );
        assert_eq!(command.prompt_template, r"Write C:\Users\dev\{{item}}");

        for args in [
            r#"--items [a] --do 'Do {{item}}"#,
            r#"--items [a] --do "Do {{item}}"#,
        ] {
            let error = parse_for_each_command(args).unwrap_err().to_string();
            assert!(error.contains("missing closing"), "{args}: {error}");
        }

        let error = parse_for_each_command("--items [a] --do 'Do {{item}}'extra")
            .unwrap_err()
            .to_string();
        assert!(error.contains("must be followed by whitespace"), "{error}");

        assert!(parse_for_each_command("--items [one] --do 'Do {{item}}' --parallel").is_err());
    }

    #[test]
    fn for_each_parser_handles_unicode_values_and_scanner_clamps_start() {
        let command = parse_for_each_command(
            "--from-prompt café 🎉 \"smart\" --do Fix {{item}}'s café --serial",
        )
        .unwrap();
        assert_eq!(
            command.source,
            ForEachCommandSource::Prompt("café 🎉 \"smart\"".to_owned())
        );
        assert_eq!(command.prompt_template, "Fix {{item}}'s café");
        assert!(command.serial);

        let input =
            "--items [é, 日本] --from-prompt café 🎉 \"smart\" --do Fix {{item}}'s café --serial";
        for start in 0..=input.len() {
            let tokens = scan_for_each_tokens(input, start, true);
            for token in tokens {
                let mut spans = Vec::new();
                match token {
                    ForEachToken::LeadingDependsOn { flag_span, value } => {
                        spans.push(flag_span);
                        if let Some(value) = value {
                            spans.push(value.span);
                        }
                    }
                    ForEachToken::Items { flag_span, value } => {
                        spans.push(flag_span);
                        if let ForEachItemsValue::BracketList { span, .. } = value {
                            spans.push(span);
                        }
                    }
                    ForEachToken::PromptFlag {
                        flag_span, value, ..
                    } => {
                        spans.push(flag_span);
                        match value {
                            ForEachPromptValue::Quoted { raw_span, .. } => spans.push(raw_span),
                            ForEachPromptValue::Unquoted { span: Some(span) } => spans.push(span),
                            ForEachPromptValue::VerbatimAfterTerminator {
                                terminator_span,
                                span,
                            } => {
                                spans.push(terminator_span);
                                if let Some(span) = span {
                                    spans.push(span);
                                }
                            }
                            ForEachPromptValue::Unquoted { span: None } => {}
                        }
                    }
                    ForEachToken::Serial { flag_span } => spans.push(flag_span),
                    ForEachToken::MaxItems { flag_span, value } => {
                        spans.push(flag_span);
                        if let Some(value) = value {
                            spans.push(value.span);
                        }
                    }
                    ForEachToken::FlagPrefix { span } | ForEachToken::Other { span } => {
                        spans.push(span);
                    }
                }
                for span in spans {
                    assert!(input.is_char_boundary(span.start), "{input:?} {span:?}");
                    assert!(input.is_char_boundary(span.end), "{input:?} {span:?}");
                    assert!(span.start <= span.end, "{input:?} {span:?}");
                    assert!(span.end <= input.len(), "{input:?} {span:?}");
                }
            }
        }
    }

    #[test]
    fn completed_slash_prompt_uses_quote_free_for_each_templates() {
        let expected_items = "/for-each --items []\n--do Do {{item}}";
        let expected_from_prompt = "/for-each --from-prompt \n--do Do {{item}}";
        for (prefix, leading_len) in [("", 0), ("  ", 2)] {
            let prompt = format!("{prefix}/for");
            for command in [
                for_each_command(),
                for_each_template_command(ForEachTemplateKind::Items),
            ] {
                let completed = completed_slash_prompt(&prompt, &command);
                assert_eq!(completed.prompt, format!("{prefix}{expected_items}"));
                assert_eq!(completed.cursor, leading_len + "/for-each --items [".len());
            }

            let completed = completed_slash_prompt(
                &prompt,
                &for_each_template_command(ForEachTemplateKind::FromPrompt),
            );
            assert_eq!(completed.prompt, format!("{prefix}{expected_from_prompt}"));
            assert_eq!(
                completed.cursor,
                leading_len + "/for-each --from-prompt ".len()
            );
        }
    }

    #[test]
    fn for_each_two_line_templates_parse_validate_and_format_single_line_history_hints() {
        let items_cmd =
            parse_for_each_command("--items [auth, billing]\n--do Update {{item}} docs").unwrap();
        assert_eq!(
            items_cmd.source,
            ForEachCommandSource::Literal(vec!["auth".to_owned(), "billing".to_owned()])
        );
        assert_eq!(items_cmd.prompt_template, "Update {{item}} docs");

        let from_prompt_cmd =
            parse_for_each_command("--from-prompt List modules needing docs\n--do Update {{item}}")
                .unwrap();
        assert_eq!(
            from_prompt_cmd.source,
            ForEachCommandSource::Prompt("List modules needing docs".to_owned())
        );
        assert_eq!(from_prompt_cmd.prompt_template, "Update {{item}}");

        let blank_err = parse_for_each_command("--from-prompt \n--do Do {{item}}")
            .unwrap_err()
            .to_string();
        assert!(
            blank_err.contains("--from-prompt requires a prompt"),
            "{blank_err}"
        );

        let items = for_each_template_command(ForEachTemplateKind::Items);
        let from_prompt = for_each_template_command(ForEachTemplateKind::FromPrompt);
        let history = vec![
            "/for-each --items [auth, billing]\n--do Update {{item}} docs".to_owned(),
            "/for-each --from-prompt List modules\n--do Update {{item}}".to_owned(),
            "/for-each --from-prompt \n--do Do {{item}}".to_owned(),
        ];
        assert_eq!(
            slash_command_row_hint(&items, &history),
            Some("last: --items [auth, billing] --do Update {{item}} docs".to_owned())
        );
        assert_eq!(
            slash_command_row_hint(&from_prompt, &history),
            Some("last: --from-prompt List modules --do Update {{item}}".to_owned())
        );
    }

    #[test]
    fn for_each_generic_and_row_hints_use_quote_free_templates() {
        let generic = "[--serial] [--max-items <n>] --do Do {{item}} [leading --depends-on <task>]";
        for template in [ForEachTemplateKind::Items, ForEachTemplateKind::FromPrompt] {
            let command = for_each_template_command(template);
            assert_eq!(slash_command_generic_hint(&command), Some(generic));
            assert_eq!(
                slash_command_row_hint(&command, &[]),
                Some(generic.to_owned())
            );
        }
        assert_eq!(slash_command_generic_hint(&for_each_command()), None);

        let items = for_each_template_command(ForEachTemplateKind::Items);
        let from_prompt = for_each_template_command(ForEachTemplateKind::FromPrompt);
        let legacy = vec!["/for-each --items [a, b] --do 'Do {{item}}'".to_owned()];
        assert_eq!(
            slash_command_row_hint(&items, &legacy),
            Some("last: --items [a, b] --do 'Do {{item}}'".to_owned())
        );
        assert_eq!(
            slash_command_row_hint(&from_prompt, &legacy),
            Some(generic.to_owned())
        );
    }

    #[test]
    fn for_each_history_hints_collapse_whitespace_and_filter_templates() {
        let items = for_each_template_command(ForEachTemplateKind::Items);
        let from_prompt = for_each_template_command(ForEachTemplateKind::FromPrompt);
        let history = vec![
            "/for-each --items [auth, billing] --do Update   {{item}}'s \"quoted\"\n  docs"
                .to_owned(),
            "/for-each --from-prompt List\n  forms --do How does {{item}} \"handle\" it?"
                .to_owned(),
        ];
        assert_eq!(
            slash_command_row_hint(&items, &history),
            Some("last: --items [auth, billing] --do Update {{item}}'s \"quoted\" docs".to_owned())
        );
        assert_eq!(
            slash_command_row_hint(&from_prompt, &history),
            Some("last: --from-prompt List forms --do How does {{item}} \"handle\" it?".to_owned())
        );

        let terminator_history = vec![
            "/for-each --items [a] --do -- Fix --serial and \"quoted\" {{item}}".to_owned(),
            "/for-each --do Do {{item}} --from-prompt -- List --serial crates".to_owned(),
        ];
        assert_eq!(
            slash_command_row_hint(&items, &terminator_history),
            Some("last: --items [a] --do -- Fix --serial and \"quoted\" {{item}}".to_owned())
        );
        assert_eq!(
            slash_command_row_hint(&from_prompt, &terminator_history),
            Some("last: --do Do {{item}} --from-prompt -- List --serial crates".to_owned())
        );

        let dependency = Uuid::new_v4();
        let depends_history = vec![
            format!("/for-each --depends-on {dependency} --items [a] --do Do {{{{item}}}}"),
            format!(
                "/for-each --depends-on '{dependency}' --from-prompt List crates --do Do {{{{item}}}}"
            ),
        ];
        assert_eq!(
            slash_command_row_hint(&items, &depends_history),
            Some(format!(
                "last: --depends-on {dependency} --items [a] --do Do {{{{item}}}}"
            ))
        );
        assert_eq!(
            slash_command_row_hint(&from_prompt, &depends_history),
            Some(format!(
                "last: --depends-on '{dependency}' --from-prompt List crates --do Do {{{{item}}}}"
            ))
        );
    }

    #[test]
    fn for_each_history_hints_skip_invalid_entries_and_fall_back() {
        let generic = "[--serial] [--max-items <n>] --do Do {{item}} [leading --depends-on <task>]";
        let items = for_each_template_command(ForEachTemplateKind::Items);
        let valid = "/for-each --items [old] --do Old {{item}}".to_owned();
        let expected_old = "last: --items [old] --do Old {{item}}".to_owned();
        let invalid_entries = [
            "/for-each --from-prompt  --do Do {{item}}".to_owned(),
            "/for-each --items [a] --do 'Do {{item}}".to_owned(),
            "/for-each --items [a] --do Do".to_owned(),
            "/for-each --items [a] --do Do {{item}} --max-items 5 --max-items 3".to_owned(),
            "/for-each --depends-on not-a-uuid --items [a] --do Do {{item}}".to_owned(),
            "/for-each --depends-on --items [a] --do Do {{item}}".to_owned(),
            "/for-each --items [a] --parallel --do 'Do {{item}}'".to_owned(),
            "/for-each --items [] --do Do {{item}}".to_owned(),
            "/for-each --from-prompt ' ' --do Do {{item}}".to_owned(),
            "/for-each --items [a] --do Do {{item}} --max-items 0".to_owned(),
            "/for-each --items [a] --items [b] --do Do {{item}}".to_owned(),
            "/for-each --items [a] --from-prompt list --do Do {{item}}".to_owned(),
            "/for-each --items [a] --do Do {{item}} --max-items --serial".to_owned(),
        ];
        for invalid in invalid_entries {
            let history = vec![valid.clone(), invalid.clone()];
            assert_eq!(
                slash_command_row_hint(&for_each_command(), &history),
                Some(expected_old.clone()),
                "history entry {invalid:?}"
            );
            let only_invalid = vec![invalid.clone()];
            assert_eq!(
                slash_command_row_hint(&for_each_command(), &only_invalid),
                None,
                "history entry {invalid:?}"
            );
            assert_eq!(
                slash_command_row_hint(&items, &only_invalid),
                Some(generic.to_owned()),
                "history entry {invalid:?}"
            );
        }
    }
}
