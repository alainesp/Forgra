use super::*;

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
        } => Some("--do 'Do {{item}}' [--serial] [--max-items <n>] [leading --depends-on <task>]"),
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::FromPrompt,
        } => Some("--do 'Do {{item}}' [--serial] [--max-items <n>] [leading --depends-on <task>]"),
        SlashCommandKind::Git => Some("[--queue-commit] <git args>; commit [--stage-all]"),
        SlashCommandKind::Serial => Some("[--depends-on <task>] <task>"),
        SlashCommandKind::SuggestFeatures => Some("[focus]"),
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
    BracketList,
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
    let mut cursor = 0;
    let mut parts = Vec::new();
    let mut for_each_template = None;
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
        if matches!(
            kind,
            SlashCommandKind::ForEachTemplate { .. } | SlashCommandKind::ForEach
        ) && slash_history_flag_value(kind, base_flag).is_none()
        {
            return Ok(None);
        }
        if let Some(template) = for_each_template_for_flag(base_flag)
            && for_each_template.replace(template).is_some()
        {
            return Ok(None);
        }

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
                SlashHistoryFlagValue::BracketList => {
                    let Some((start, end)) = next_slash_history_bracket_list(input, cursor)? else {
                        return Ok(None);
                    };
                    Some((input[start..end].to_owned(), end))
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
        for_each_template,
    }))
}

fn slash_history_scan_mode(kind: &SlashCommandKind) -> SlashHistoryScanMode {
    match kind {
        SlashCommandKind::Git => SlashHistoryScanMode::Anywhere,
        SlashCommandKind::AuditCodebase | SlashCommandKind::ForEachTemplate { .. } => {
            SlashHistoryScanMode::UntilFreeText
        }
        SlashCommandKind::WorkflowSelector { .. }
        | SlashCommandKind::InteractiveSelector { .. }
        | SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::Acp
        | SlashCommandKind::Exit
        | SlashCommandKind::ForEach
        | SlashCommandKind::Backlog
        | SlashCommandKind::SuggestFeatures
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
        SlashCommandKind::ForEachTemplate { .. } | SlashCommandKind::ForEach => match flag {
            "--depends-on" | "--from-prompt" | "--do" | "--max-items" => {
                Some(SlashHistoryFlagValue::Word)
            }
            "--items" => Some(SlashHistoryFlagValue::BracketList),
            "--serial" => Some(SlashHistoryFlagValue::None),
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
        SlashCommandKind::InteractiveSelector { .. }
        | SlashCommandKind::ChatPicker(_)
        | SlashCommandKind::ChatMode(_)
        | SlashCommandKind::Acp
        | SlashCommandKind::Exit
        | SlashCommandKind::SuggestFeatures
        | SlashCommandKind::Terminal
        | SlashCommandKind::Skill { .. } => None,
    }
}

fn for_each_template_for_flag(flag: &str) -> Option<ForEachTemplateKind> {
    match flag {
        "--items" => Some(ForEachTemplateKind::Items),
        "--from-prompt" => Some(ForEachTemplateKind::FromPrompt),
        _ => None,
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

fn next_slash_history_bracket_list(input: &str, start: usize) -> Result<Option<(usize, usize)>> {
    let mut cursor = skip_composer_syntax_whitespace(input, start);
    if cursor >= input.len() || !input[cursor..].starts_with('[') {
        return Ok(None);
    }

    let list_start = cursor;
    cursor += '['.len_utf8();
    let mut escaped = false;
    while cursor < input.len() {
        let ch = input[cursor..]
            .chars()
            .next()
            .expect("cursor is within history input");
        cursor += ch.len_utf8();
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ']' => return Ok(Some((list_start, cursor))),
            _ => {}
        }
    }
    bail!("slash history bracket list is missing a closing ']'");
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
            let insertion = "/for-each --items [] --do 'Do {{item}}' ";
            let prompt = format!("{}{}", &prompt[..leading_len], insertion);
            return CompletedSlashPrompt {
                prompt,
                cursor: leading_len + "/for-each --items [".len(),
            };
        }
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::FromPrompt,
        } => {
            let insertion = "/for-each --from-prompt '' --do 'Do {{item}}' ";
            let prompt = format!("{}{}", &prompt[..leading_len], insertion);
            return CompletedSlashPrompt {
                prompt,
                cursor: leading_len + "/for-each --from-prompt '".len(),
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
        SlashCommandKind::Git => git_command_spec(parse_git_args(rest)?),
        SlashCommandKind::Terminal => {
            terminal_command_spec((!rest.trim().is_empty()).then_some(rest))
        }
    };
    Ok(Some(spec))
}

pub(in crate::tui) fn parse_for_each_command(args: &str) -> Result<ForEachCommand> {
    let mut literal_items = None;
    let mut from_prompt = None;
    let mut prompt_template = None;
    let mut serial = false;
    let mut max_items = FOR_EACH_DEFAULT_MAX_ITEMS;
    let mut parser = ForEachArgParser::new(args);

    while let Some(flag) = parser.next_word()? {
        match flag.as_str() {
            "--items" => {
                reject_duplicate_flag(&literal_items, "--items")?;
                literal_items = Some(parser.next_items()?);
            }
            "--from-prompt" => {
                reject_duplicate_flag(&from_prompt, "--from-prompt")?;
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--from-prompt requires a prompt"))?;
                let value = value.trim();
                if value.is_empty() {
                    bail!("--from-prompt cannot be blank");
                }
                from_prompt = Some(value.to_owned());
            }
            "--do" => {
                reject_duplicate_flag(&prompt_template, "--do")?;
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--do requires a prompt template"))?;
                let value = value.trim();
                if value.is_empty() {
                    bail!("--do cannot be blank");
                }
                if !value.contains(FOR_EACH_ITEM_PLACEHOLDER) {
                    bail!("--do must include {FOR_EACH_ITEM_PLACEHOLDER}");
                }
                prompt_template = Some(value.to_owned());
            }
            "--serial" => {
                if serial {
                    bail!("--serial was provided more than once");
                }
                serial = true;
            }
            "--max-items" => {
                let value = parser
                    .next_word()?
                    .ok_or_else(|| anyhow!("--max-items requires a positive integer"))?;
                max_items = value
                    .parse::<usize>()
                    .with_context(|| "--max-items requires a positive integer")?;
                if max_items == 0 {
                    bail!("--max-items must be greater than zero");
                }
            }
            _ if flag.starts_with("--") => bail!("unknown /for-each flag '{flag}'"),
            _ => bail!("unexpected /for-each argument '{flag}'"),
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
        max_items,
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

    fn next_items(&mut self) -> Result<Vec<String>> {
        self.skip_whitespace();
        if self.position >= self.input.len() {
            bail!("--items requires a bracket list");
        }
        if !self.input[self.position..].starts_with('[') {
            bail!("--items value must begin with '['");
        }

        let start = self.position;
        self.position += '['.len_utf8();
        let mut escaped = false;
        while let Some(ch) = self.peek_char() {
            self.advance_char(ch);
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                ']' => {
                    let raw = &self.input[start..self.position];
                    if self.peek_char().is_some_and(|next| !next.is_whitespace()) {
                        bail!("--items bracket list must be followed by whitespace");
                    }
                    return parse_for_each_items(raw);
                }
                _ => {}
            }
        }
        bail!("--items is missing a closing ']'");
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
        "/audit-codebase" | "/for-each" | "/git" | "/suggest-features" | "/terminal"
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
}
