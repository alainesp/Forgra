use std::{fs, io, path::PathBuf};

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use serde_json::Value;

use crate::command_display::command_display_from_fields;
use crate::harness_adapters::EffectiveApproval;

impl super::approval::Resolution {
    /// Whether this request writes. In a read-only sandbox an otherwise
    /// approved write is denied while local Auto handles the turn; undecided
    /// requests still reach local Auto evaluation and its one-time question.
    pub(crate) fn denies_write(&self, method: &str, params: &Value) -> bool {
        if !self.effective.is_local_auto() || self.sandbox != super::CodexSandboxMode::ReadOnly {
            return false;
        }
        let permissions = params.get("permissions").unwrap_or(params);
        let fs = &permissions["fileSystem"];
        method == "item/fileChange/requestApproval"
            || method == "item/permissions/requestApproval"
                && (!permissions["writeAccess"].is_null() && permissions["writeAccess"] != false
                    || fs["write"]
                        .as_array()
                        .is_some_and(|paths| !paths.is_empty())
                    || fs["entries"]
                        .as_array()
                        .is_some_and(|entries| entries.iter().any(|e| e["access"] == "write")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CodexApprovalDecision {
    Approve { reason: String },
    Reject { reason: String },
    Ask { reason: String },
}

impl CodexApprovalDecision {
    pub(crate) fn approved(&self) -> Option<bool> {
        match self {
            Self::Approve { .. } => Some(true),
            Self::Reject { .. } => Some(false),
            Self::Ask { .. } => None,
        }
    }

    pub(crate) fn action(&self) -> &'static str {
        match self {
            Self::Approve { .. } => "approve",
            Self::Reject { .. } => "reject",
            Self::Ask { .. } => "ask",
        }
    }

    pub(crate) fn reason(&self) -> &str {
        match self {
            Self::Approve { reason } | Self::Reject { reason } | Self::Ask { reason } => reason,
        }
    }
}

pub(crate) fn codex_approval_decision(
    policy: EffectiveApproval,
    method: &str,
    params: &Value,
    workspace: &Utf8Path,
) -> CodexApprovalDecision {
    match policy {
        EffectiveApproval::ProviderAuto => CodexApprovalDecision::Ask {
            reason: "provider-native Auto leaves this request to the provider reviewer".to_owned(),
        },
        EffectiveApproval::FullAccess => CodexApprovalDecision::Approve {
            reason: "full access policy approves all Codex approval requests".to_owned(),
        },
        EffectiveApproval::LocalAuto => auto_approval_decision(method, params, workspace),
    }
}

pub(crate) fn codex_approval_command_display(params: &Value) -> Option<String> {
    command_display_from_fields(
        params,
        &["command", "cmd", "commandLine", "command_line", "exec"],
    )
}

fn auto_approval_decision(
    method: &str,
    params: &Value,
    workspace: &Utf8Path,
) -> CodexApprovalDecision {
    match method {
        "item/commandExecution/requestApproval" => auto_command_decision(params, workspace),
        "item/fileChange/requestApproval" => auto_file_change_decision(params, workspace),
        "item/permissions/requestApproval" => auto_permission_decision(params, workspace),
        "mcpServer/elicitation/request" => CodexApprovalDecision::Ask {
            reason: "MCP elicitation requires user approval".to_owned(),
        },
        _ => CodexApprovalDecision::Ask {
            reason: format!("unknown Codex approval request '{method}'"),
        },
    }
}

pub(super) fn mapped_command_decision(
    params: &Value,
    workspace: &Utf8Path,
    cwd: &Utf8Path,
) -> CodexApprovalDecision {
    // An explicit worktree root remains valid. Otherwise resolve operands
    // against the mapped task directory, including for missing or "." cwd.
    if params["cwd"].as_str().map(Utf8Path::new) == Some(workspace) {
        return auto_command_decision(params, workspace);
    }
    if !cwd.is_absolute() || validate_workspace_path(cwd.as_str(), workspace).is_err() {
        return CodexApprovalDecision::Ask {
            reason: "task directory could not be validated inside the workspace".into(),
        };
    }
    auto_command_decision(params, cwd)
}

fn auto_command_decision(params: &Value, workspace: &Utf8Path) -> CodexApprovalDecision {
    let additional = &params["additionalPermissions"];
    if !additional.is_null()
        && let rejected @ CodexApprovalDecision::Reject { .. } =
            permission_decision(params, additional, workspace)
    {
        return rejected;
    }
    if params.get("cwd").is_some_and(|dir| {
        dir.as_str()
            .is_none_or(|path| path != "." && Utf8Path::new(path) != workspace)
    }) {
        return CodexApprovalDecision::Ask {
            reason: "command directory differs from the workspace".into(),
        };
    }
    let Some(command) = command_text(params) else {
        return CodexApprovalDecision::Ask {
            reason: "command could not be extracted".to_owned(),
        };
    };
    let lower = command.to_ascii_lowercase();
    if harmful_command(&lower) {
        return CodexApprovalDecision::Reject {
            reason: "command matches a destructive, network-exec, or exfiltration pattern"
                .to_owned(),
        };
    }
    if has_shell_control_tokens(&command) {
        return CodexApprovalDecision::Ask {
            reason: "command contains shell control syntax".to_owned(),
        };
    }
    let words = match shell_words::split(&command) {
        Ok(words) if !words.is_empty() => words,
        Ok(_) => {
            return CodexApprovalDecision::Ask {
                reason: "command is empty".to_owned(),
            };
        }
        Err(_) => {
            return CodexApprovalDecision::Ask {
                reason: "command could not be parsed safely".to_owned(),
            };
        }
    };
    // Shell parsing can discard Windows path separators. Check the raw Git token too.
    let executable = lower
        .trim_start_matches([' ', '\t'])
        .split([' ', '\t'])
        .next();
    match allowlisted_command_decision(executable, &words, workspace) {
        CommandAllowlistDecision::Allowed => {
            if !additional.is_null() || !params["networkApprovalContext"].is_null() {
                return CodexApprovalDecision::Ask {
                    reason: "command requests additional permissions or network access".into(),
                };
            }
            if command_references_sensitive_material(&words, workspace) {
                return CodexApprovalDecision::Ask {
                    reason: "command arguments reference protected material".to_owned(),
                };
            }
            CodexApprovalDecision::Approve {
                reason: "command is on the read/check allowlist".to_owned(),
            }
        }
        CommandAllowlistDecision::Ask { reason } => CodexApprovalDecision::Ask { reason },
        CommandAllowlistDecision::Reject { reason } => CodexApprovalDecision::Reject { reason },
    }
}

fn command_text(params: &Value) -> Option<String> {
    let mut commands = ["command", "cmd", "commandLine", "command_line", "exec"]
        .iter()
        .filter_map(|key| params.get(key));
    if let Some(first) = commands.next() {
        if commands.any(|other| other != first)
            || params.get("program").is_some()
            || params.get("args").is_some()
            || !(first.is_string()
                || first
                    .as_array()
                    .is_some_and(|args| args.iter().all(Value::is_string)))
        {
            return None;
        }
    } else if params.get("args").is_some_and(|args| {
        !args
            .as_array()
            .is_some_and(|args| args.iter().all(Value::is_string))
    }) {
        return None;
    }
    codex_approval_command_display(params).filter(|command| !command.trim().is_empty())
}

fn has_shell_control_tokens(command: &str) -> bool {
    [
        "&&", "||", "|", ";", "&", "`", "$", "<(", ">", "<", "\n", "\r",
    ]
    .iter()
    .any(|token| command.contains(token))
}

fn harmful_command(lower: &str) -> bool {
    let compact = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.contains("rm -rf")
        || compact.contains("remove-item -recurse -force")
        || compact.contains("del /s")
        || compact.contains("rd /s")
        || compact.contains("rmdir /s")
        || compact.contains("git reset --hard")
        || compact.contains("git clean")
        || compact.starts_with("format ")
        || compact.contains(" shutdown")
        || compact.starts_with("shutdown")
        || compact.contains("restart-computer")
        || compact.contains("stop-computer")
        || compact.contains("curl ")
            && (compact.contains("| sh")
                || compact.contains("| bash")
                || compact.contains("| pwsh")
                || compact.contains("| powershell"))
        || compact.contains("wget ")
            && (compact.contains("| sh")
                || compact.contains("| bash")
                || compact.contains("| pwsh")
                || compact.contains("| powershell"))
        || compact.contains("invoke-webrequest ") && compact.contains('|')
        || compact.contains("iwr ") && compact.contains('|')
        || compact.starts_with("ssh ")
        || compact.starts_with("scp ")
        || compact.starts_with("rsync ")
        || compact.starts_with("nc ")
        || compact.starts_with("netcat ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandAllowlistDecision {
    Allowed,
    Ask { reason: String },
    Reject { reason: String },
}

fn allowlisted_command_decision(
    executable: Option<&str>,
    words: &[String],
    workspace: &Utf8Path,
) -> CommandAllowlistDecision {
    let command = command_name(&words[0]);
    match command.as_str() {
        "git" if matches!(executable, Some("git" | "git.exe")) => {
            git_read_command_decision(words, workspace)
        }
        "rg" | "ripgrep" => rg_read_command_decision(words, workspace),
        "get-content" | "get-childitem" | "get-location" => {
            powershell_read_command_decision(words, workspace)
        }
        "pwd" => posix_pwd_command_decision(words),
        "ls" => posix_ls_command_decision(words, workspace),
        "cat" => posix_cat_command_decision(words, workspace),
        "head" | "tail" => posix_head_tail_command_decision(words, workspace),
        "cargo" => cargo_fmt_command_decision(words, workspace),
        "npm" | "pnpm" | "yarn" => CommandAllowlistDecision::Ask {
            reason: "command is not on the safe allowlist".to_owned(),
        },
        _ => CommandAllowlistDecision::Ask {
            reason: "command is not on the safe allowlist".to_owned(),
        },
    }
}

fn git_read_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    let Some(subcommand) = words.get(1).map(|word| word.as_str()) else {
        return command_not_allowlisted();
    };
    match subcommand {
        "ls-files" if words.len() == 2 => validate_command_path_operands(&[], workspace),
        "status" => git_status_command_decision(words, workspace),
        "diff" => git_diff_command_decision(words, workspace),
        _ => command_not_allowlisted(),
    }
}

fn git_status_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    let mut operands = Vec::new();
    let mut after_double_dash = false;
    for word in words.iter().skip(2).map(String::as_str) {
        if after_double_dash {
            operands.push(word);
        } else if word == "--" {
            after_double_dash = true;
        } else if word.starts_with('-') {
            if !git_status_switch(word) {
                return command_shape_ask();
            }
        } else {
            operands.push(word);
        }
    }
    validate_command_path_operands(&operands, workspace)
}

fn git_status_switch(option: &str) -> bool {
    matches!(
        option,
        "--short"
            | "-s"
            | "--branch"
            | "-b"
            | "-sb"
            | "-bs"
            | "--porcelain"
            | "--porcelain=v1"
            | "--porcelain=v2"
            | "--porcelain=1"
            | "--porcelain=2"
            | "--ignored=no"
            | "-u"
            | "-uno"
            | "-unormal"
            | "-uall"
            | "--untracked-files"
            | "--untracked-files=no"
            | "--untracked-files=normal"
            | "--untracked-files=all"
    )
}

fn git_diff_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    let mut summary = false;
    let mut requires_paths = false;
    for (index, word) in words.iter().enumerate().skip(2) {
        match word.as_str() {
            "--" => {
                let paths: Vec<_> = words[index + 1..].iter().map(String::as_str).collect();
                if !paths.is_empty() {
                    return validate_content_read_path_operands(&paths, workspace);
                }
                break;
            }
            "--stat" | "--name-only" | "--name-status" | "--check" => summary = true,
            "--cached" | "--staged" => {}
            "--patch" | "-p" | "--color" | "--no-color" => requires_paths = true,
            _ => return command_shape_ask(),
        }
    }
    if summary && !requires_paths {
        validate_command_path_operands(&[], workspace)
    } else {
        command_shape_ask()
    }
}

fn powershell_read_command_decision(
    words: &[String],
    workspace: &Utf8Path,
) -> CommandAllowlistDecision {
    if command_name(&words[0]) == "get-location" {
        return if words.len() == 1 {
            CommandAllowlistDecision::Allowed
        } else {
            command_shape_ask()
        };
    }

    let mut operands = Vec::new();
    let mut index = 1;
    while index < words.len() {
        let word = words[index].as_str();
        if word.starts_with('-') {
            let Some((name, inline_value)) = powershell_parameter(word) else {
                return command_shape_ask();
            };
            if !name.eq_ignore_ascii_case("path") && !name.eq_ignore_ascii_case("literalpath") {
                return command_shape_ask();
            }
            let Some((value, consumed)) =
                powershell_parameter_value(inline_value, words.get(index + 1))
            else {
                return command_shape_ask();
            };
            operands.push(value);
            index += consumed;
        } else {
            operands.push(word);
            index += 1;
        }
    }
    if operands.is_empty() {
        return command_shape_ask();
    }
    validate_content_read_path_operands(&operands, workspace)
}

fn posix_pwd_command_decision(words: &[String]) -> CommandAllowlistDecision {
    if words.len() == 1 {
        CommandAllowlistDecision::Allowed
    } else {
        command_shape_ask()
    }
}

fn posix_ls_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    let mut operands = Vec::new();
    let mut after_double_dash = false;
    for word in words.iter().skip(1).map(String::as_str) {
        if after_double_dash {
            operands.push(word);
        } else if word == "--" {
            after_double_dash = true;
        } else if word.starts_with('-') {
            if !posix_ls_switch(word) {
                return command_shape_ask();
            }
        } else {
            operands.push(word);
        }
    }
    if operands.is_empty() {
        return command_shape_ask();
    }
    validate_content_read_path_operands(&operands, workspace)
}

fn posix_ls_switch(option: &str) -> bool {
    match option {
        "--all" | "--almost-all" | "--human-readable" | "--classify" | "--directory"
        | "--reverse" => true,
        _ => option
            .strip_prefix('-')
            .filter(|flags| !flags.is_empty() && !flags.starts_with('-'))
            .is_some_and(|flags| {
                flags.chars().all(|ch| {
                    matches!(
                        ch,
                        '1' | 'a' | 'A' | 'l' | 'h' | 'F' | 'd' | 't' | 'r' | 'S'
                    )
                })
            }),
    }
}

fn posix_cat_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    let mut operands = Vec::new();
    let mut after_double_dash = false;
    for word in words.iter().skip(1).map(String::as_str) {
        if after_double_dash {
            operands.push(word);
        } else if word == "--" {
            after_double_dash = true;
        } else if word.starts_with('-') {
            if !posix_cat_switch(word) {
                return command_shape_ask();
            }
        } else {
            operands.push(word);
        }
    }
    if operands.is_empty() || operands.contains(&"-") {
        return command_shape_ask();
    }
    validate_content_read_path_operands(&operands, workspace)
}

fn posix_cat_switch(option: &str) -> bool {
    match option {
        "--number" | "--number-nonblank" | "--squeeze-blank" => true,
        _ => option
            .strip_prefix('-')
            .filter(|flags| !flags.is_empty() && !flags.starts_with('-'))
            .is_some_and(|flags| flags.chars().all(|ch| matches!(ch, 'n' | 'b' | 's'))),
    }
}

fn posix_head_tail_command_decision(
    words: &[String],
    workspace: &Utf8Path,
) -> CommandAllowlistDecision {
    let mut operands = Vec::new();
    let mut after_double_dash = false;
    let mut index = 1;
    while index < words.len() {
        let word = words[index].as_str();
        if after_double_dash {
            operands.push(word);
            index += 1;
            continue;
        }
        if word == "--" {
            after_double_dash = true;
            index += 1;
            continue;
        }
        if matches!(word, "-q" | "--quiet" | "--silent" | "-v" | "--verbose") {
            index += 1;
            continue;
        }
        if matches!(word, "-n" | "--lines" | "-c" | "--bytes") {
            let Some(count) = words.get(index + 1).map(String::as_str) else {
                return command_shape_ask();
            };
            if !posix_positive_count(count) {
                return command_shape_ask();
            }
            index += 2;
            continue;
        }
        if let Some(count) = word
            .strip_prefix("--lines=")
            .or_else(|| word.strip_prefix("--bytes="))
            .or_else(|| word.strip_prefix("-n").filter(|value| !value.is_empty()))
            .or_else(|| word.strip_prefix("-c").filter(|value| !value.is_empty()))
        {
            if !posix_positive_count(count) {
                return command_shape_ask();
            }
            index += 1;
            continue;
        }
        if word.starts_with('-') {
            return command_shape_ask();
        }
        operands.push(word);
        index += 1;
    }
    if operands.is_empty() || operands.contains(&"-") {
        return command_shape_ask();
    }
    validate_content_read_path_operands(&operands, workspace)
}

fn posix_positive_count(value: &str) -> bool {
    let digits = value.strip_prefix('+').unwrap_or(value);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && digits.bytes().any(|byte| byte != b'0')
}

fn rg_read_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    let mut plain = Vec::new();
    for word in words.iter().skip(1).map(String::as_str) {
        if rg_simple_switch(word) {
            continue;
        }
        if word.starts_with('-') {
            return command_shape_ask();
        }
        plain.push(word);
    }
    if plain.len() < 2 {
        return command_shape_ask();
    }
    let operands: Vec<&str> = plain.iter().skip(1).copied().collect();
    validate_content_read_path_operands(&operands, workspace)
}

fn rg_simple_switch(option: &str) -> bool {
    matches!(
        option,
        "-n" | "--line-number"
            | "-i"
            | "--ignore-case"
            | "-S"
            | "--smart-case"
            | "-F"
            | "--fixed-strings"
            | "-w"
            | "--word-regexp"
    )
}

fn cargo_fmt_command_decision(words: &[String], workspace: &Utf8Path) -> CommandAllowlistDecision {
    if words.get(1).map(|word| word.as_str()) != Some("fmt") {
        return command_not_allowlisted();
    }
    let mut found_check = false;
    let mut operands = Vec::new();
    let mut index = 2;
    while index < words.len() {
        let word = words[index].as_str();
        if word == "--check" {
            found_check = true;
            index += 1;
        } else if word == "--manifest-path" {
            let Some(value) = words.get(index + 1).filter(|value| !value.starts_with('-')) else {
                return command_shape_ask();
            };
            operands.push(value.as_str());
            index += 2;
        } else if let Some(value) = word.strip_prefix("--manifest-path=") {
            operands.push(value);
            index += 1;
        } else {
            return command_shape_ask();
        }
    }
    if !found_check {
        return command_not_allowlisted();
    }
    validate_command_path_operands(&operands, workspace)
}

fn command_not_allowlisted() -> CommandAllowlistDecision {
    CommandAllowlistDecision::Ask {
        reason: "command is not on the safe allowlist".to_owned(),
    }
}

fn command_shape_ask() -> CommandAllowlistDecision {
    CommandAllowlistDecision::Ask {
        reason: "command shape is not recognized for safe auto-approval".to_owned(),
    }
}

fn validate_command_path_operands(
    paths: &[&str],
    workspace: &Utf8Path,
) -> CommandAllowlistDecision {
    for path in paths {
        if command_path_operand_uses_pattern_syntax(path) {
            return CommandAllowlistDecision::Reject {
                reason: format!("command path operand uses wildcard or pathspec syntax: {path}"),
            };
        }
        if let Err(error) = validate_workspace_path(path, workspace) {
            return CommandAllowlistDecision::Reject {
                reason: command_path_error_reason(path, error),
            };
        }
    }
    CommandAllowlistDecision::Allowed
}

fn validate_content_read_path_operands(
    paths: &[&str],
    workspace: &Utf8Path,
) -> CommandAllowlistDecision {
    for path in paths {
        if workspace_path_is_root(path, workspace) {
            return CommandAllowlistDecision::Ask {
                reason: "workspace-wide command path requires user approval".to_owned(),
            };
        }
    }
    validate_command_path_operands(paths, workspace)
}

fn powershell_parameter(parameter: &str) -> Option<(&str, Option<&str>)> {
    let parameter = parameter.strip_prefix('-')?;
    let (name, inline_value) = parameter
        .split_once(':')
        .map_or((parameter, None), |(name, value)| (name, Some(value)));
    (!name.is_empty()).then_some((name, inline_value))
}

fn powershell_parameter_value<'a>(
    inline_value: Option<&'a str>,
    next: Option<&'a String>,
) -> Option<(&'a str, usize)> {
    if let Some(value) = inline_value {
        return Some((value, 1));
    }
    next.filter(|value| !value.starts_with('-'))
        .map(|value| (value.as_str(), 2))
}

fn command_path_operand_uses_pattern_syntax(path: &str) -> bool {
    let path = path.trim().trim_matches(['"', '\'']);
    path.starts_with(":(")
        || path.starts_with(":!")
        || path.starts_with(":^")
        || path.starts_with('~')
        || path
            .chars()
            .any(|ch| matches!(ch, '*' | '?' | '[' | ']' | '{' | '}' | '$'))
}

fn command_path_error_reason(path: &str, error: WorkspacePathError) -> String {
    match error {
        WorkspacePathError::Empty => "command path operand is empty".to_owned(),
        WorkspacePathError::Escapes => {
            format!("command path operand escapes approved roots: {path}")
        }
        WorkspacePathError::Sensitive => {
            format!("command path operand targets protected material: {path}")
        }
        WorkspacePathError::SymlinkAncestor => {
            format!("command path operand crosses an existing symlink: {path}")
        }
        #[cfg(windows)]
        WorkspacePathError::InvalidWindowsPath => {
            format!("command path operand uses an unsafe Windows path form: {path}")
        }
        WorkspacePathError::Unreadable => {
            format!("command path operand cannot be resolved safely: {path}")
        }
        WorkspacePathError::RootUnavailable => "approved root cannot be resolved safely".to_owned(),
    }
}

fn command_name(command: &str) -> String {
    let command = command.rsplit(['/', '\\']).next().unwrap_or(command);
    command
        .strip_suffix(".exe")
        .unwrap_or(command)
        .to_ascii_lowercase()
}

fn auto_file_change_decision(params: &Value, workspace: &Utf8Path) -> CodexApprovalDecision {
    let mut paths = Vec::new();
    collect_path_values(params, &mut paths);
    if paths.is_empty() {
        return CodexApprovalDecision::Ask {
            reason: "file-change paths could not be extracted".to_owned(),
        };
    }
    for path in paths {
        if let Err(error) = validate_workspace_path(&path, workspace) {
            return CodexApprovalDecision::Reject {
                reason: file_path_error_reason(&path, error),
            };
        }
    }
    CodexApprovalDecision::Approve {
        reason: "all file-change paths are inside the workspace".to_owned(),
    }
}

fn collect_path_values(value: &Value, paths: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                let key_lower = key.to_ascii_lowercase();
                if matches!(
                    key_lower.as_str(),
                    "path" | "paths" | "file" | "files" | "filename" | "filepath"
                ) {
                    collect_string_or_array(value, paths);
                } else {
                    collect_path_values(value, paths);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_path_values(value, paths);
            }
        }
        _ => {}
    }
}

fn collect_string_or_array(value: &Value, paths: &mut Vec<String>) {
    match value {
        Value::String(path) => paths.push(path.clone()),
        Value::Array(values) => {
            for value in values {
                collect_string_or_array(value, paths);
            }
        }
        Value::Object(_) => collect_path_values(value, paths),
        _ => {}
    }
}

fn auto_permission_decision(params: &Value, workspace: &Utf8Path) -> CodexApprovalDecision {
    permission_decision(
        params,
        params.get("permissions").unwrap_or(params),
        workspace,
    )
}

fn permission_decision(
    params: &Value,
    permissions: &Value,
    workspace: &Utf8Path,
) -> CodexApprovalDecision {
    let mut paths = Vec::new();
    let mut ask = params
        .get("scope")
        .is_some_and(|s| s != "turn" && s != "request");
    if let Some(fs) = permissions.get("fileSystem") {
        ask |= permissions.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| !matches!(k.as_str(), "network" | "fileSystem"))
        }) || !permissions["network"].is_null()
            || fs.as_object().is_none_or(|o| {
                o.keys()
                    .any(|k| !matches!(k.as_str(), "read" | "write" | "entries"))
            })
            || !fs["read"].is_null() && !fs["read"].as_array().is_some_and(Vec::is_empty);
        let mut writes = 0;
        for key in ["write", "entries"] {
            if fs[key].is_null() {
                continue;
            }
            let Some(values) = fs[key].as_array() else {
                ask = true;
                continue;
            };
            if !values.is_empty() {
                writes += 1;
            }
            for value in values {
                let path = if key == "write" {
                    value.as_str()
                } else if value["access"] == "write" && value["path"]["type"] == "path" {
                    ask |= value.as_object().is_none_or(|v| v.len() != 2)
                        || value["path"].as_object().is_none_or(|v| v.len() != 2);
                    value["path"]["path"].as_str()
                } else {
                    None
                };
                if let Some(path) = path {
                    paths.push(path.to_owned())
                } else {
                    ask = true;
                }
            }
        }
        ask |= writes != 1;
    } else {
        ask |= permissions.as_object().is_none_or(|o| {
            o.iter().any(|(k, v)| match k.as_str() {
                "writeAccess" => false,
                "networkAccess" | "fullAccess" => v != false,
                _ => true,
            })
        });
    }
    if let Some(value) = permissions.get("writeAccess") {
        collect_write_access_paths(value, &mut paths, &mut ask);
    }
    ask |= paths.is_empty();
    for path in paths {
        // Relative permission paths are interpreted against the provider's cwd.
        // A different directory can have different protected or symlink ancestors.
        let path = if Utf8Path::new(&path).is_relative()
            && !broad_write_access(&path)
            && !path.trim().is_empty()
        {
            match params.get("cwd") {
                Some(value) => match value.as_str().map(Utf8Path::new) {
                    Some(cwd) if cwd.is_absolute() => cwd.join(path).into_string(),
                    _ => {
                        ask = true;
                        path
                    }
                },
                None => path,
            }
        } else {
            path
        };
        if workspace_path_is_root(&path, workspace)
            || broad_write_access(&path)
            || path.trim().is_empty()
            || path.contains(['*', '?'])
        {
            ask = true;
            continue;
        }
        if let Err(error) = validate_workspace_path(&path, workspace) {
            return CodexApprovalDecision::Reject {
                reason: write_path_error_reason(&path, error),
            };
        }
    }
    if ask {
        return CodexApprovalDecision::Ask {
            reason: "Broad, ambiguous or unsupported permission requires user approval".into(),
        };
    }
    CodexApprovalDecision::Approve {
        reason: "path-scoped write permission is inside the workspace".to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspacePathError {
    Empty,
    Escapes,
    Sensitive,
    SymlinkAncestor,
    #[cfg(windows)]
    InvalidWindowsPath,
    Unreadable,
    RootUnavailable,
}

// An ambiguous grant still needs every explicit path checked for rejection.
fn collect_write_access_paths(value: &Value, paths: &mut Vec<String>, ask: &mut bool) {
    match value {
        Value::String(path) => paths.push(path.clone()),
        Value::Array(values) => {
            *ask |= values.is_empty();
            for value in values {
                collect_write_access_paths(value, paths, ask);
            }
        }
        Value::Object(object) => {
            *ask |= object.len() != 1;
            for (key, value) in object {
                if matches!(
                    key.as_str(),
                    "path" | "paths" | "file" | "files" | "filename" | "filepath"
                ) {
                    collect_write_access_paths(value, paths, ask);
                } else {
                    *ask = true;
                }
            }
        }
        _ => *ask = true,
    }
}

fn broad_write_access(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "workspace"
            | "full"
            | "unrestricted"
            | "dangerfullaccess"
            | "danger-full-access"
            | "danger_full_access"
            | "all"
            | "root"
    )
}

fn validate_workspace_path(
    path: &str,
    workspace: &Utf8Path,
) -> Result<Utf8PathBuf, WorkspacePathError> {
    validate_workspace_path_in_roots(path, &[workspace])
}

fn validate_workspace_path_in_roots(
    path: &str,
    roots: &[&Utf8Path],
) -> Result<Utf8PathBuf, WorkspacePathError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(WorkspacePathError::Empty);
    }
    validate_platform_path_syntax(path)?;
    let approved_roots = canonical_approved_roots(roots)?;
    let input = Utf8Path::new(path);
    let mut first_error = None;
    for root in &approved_roots {
        match validate_workspace_path_for_root(input, root) {
            Ok(path) => return Ok(path),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.unwrap_or(WorkspacePathError::Escapes))
}

fn validate_workspace_path_for_root(
    input: &Utf8Path,
    root: &ApprovedRoot,
) -> Result<Utf8PathBuf, WorkspacePathError> {
    let candidate = if input.is_absolute() {
        input.to_path_buf()
    } else {
        root.canonical.join(input)
    };
    let candidate = lexical_normalize(&candidate).ok_or(WorkspacePathError::Escapes)?;
    if has_existing_symlink_ancestor(&candidate, &root.canonical)? {
        return Err(WorkspacePathError::SymlinkAncestor);
    }
    let resolved = canonicalize_existing_candidate_or_parent(&candidate)?;
    if !path_starts_with(&resolved, &root.canonical) {
        return Err(WorkspacePathError::Escapes);
    }
    if sensitive_path_within_workspace(&resolved, &root.canonical) {
        return Err(WorkspacePathError::Sensitive);
    }
    Ok(resolved)
}

fn workspace_path_is_root(path: &str, workspace: &Utf8Path) -> bool {
    validate_workspace_path(path, workspace).is_ok_and(|resolved| {
        canonical_approved_roots(&[workspace])
            .ok()
            .and_then(|roots| roots.into_iter().next())
            .is_some_and(|root| same_path(&resolved, &root.canonical))
    })
}

#[derive(Debug, Clone)]
struct ApprovedRoot {
    canonical: Utf8PathBuf,
}

fn canonical_approved_roots(roots: &[&Utf8Path]) -> Result<Vec<ApprovedRoot>, WorkspacePathError> {
    if roots.is_empty() {
        return Err(WorkspacePathError::RootUnavailable);
    }
    let mut approved = Vec::with_capacity(roots.len());
    for root in roots {
        let canonical = canonicalize_utf8_path(
            fs::canonicalize(root.as_std_path())
                .map_err(|_| WorkspacePathError::RootUnavailable)?,
        )
        .map_err(|_| WorkspacePathError::RootUnavailable)?;
        if !canonical.is_dir() {
            return Err(WorkspacePathError::RootUnavailable);
        }
        approved.push(ApprovedRoot { canonical });
    }
    Ok(approved)
}

fn canonicalize_existing_candidate_or_parent(
    path: &Utf8Path,
) -> Result<Utf8PathBuf, WorkspacePathError> {
    let mut current = path.to_path_buf();
    let mut missing_tail: Vec<String> = Vec::new();
    loop {
        match fs::symlink_metadata(current.as_std_path()) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(WorkspacePathError::SymlinkAncestor);
                }
                let mut canonical = canonicalize_utf8_path(
                    fs::canonicalize(current.as_std_path())
                        .map_err(|_| WorkspacePathError::Unreadable)?,
                )?;
                for component in missing_tail.iter().rev() {
                    canonical.push(component.as_str());
                }
                return lexical_normalize(&canonical).ok_or(WorkspacePathError::Escapes);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let Some(name) = current.file_name().map(str::to_owned) else {
                    return Err(WorkspacePathError::Escapes);
                };
                missing_tail.push(name);
                if !current.pop() {
                    return Err(WorkspacePathError::Escapes);
                }
            }
            Err(_) => return Err(WorkspacePathError::Unreadable),
        }
    }
}

fn canonicalize_utf8_path(path: PathBuf) -> Result<Utf8PathBuf, WorkspacePathError> {
    Utf8PathBuf::from_path_buf(process_safe_path(path)).map_err(|_| WorkspacePathError::Unreadable)
}

fn process_safe_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};

        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next()
            && let Prefix::VerbatimDisk(disk) = prefix.kind()
        {
            let mut normalized = PathBuf::from(format!("{}:\\", char::from(disk)));
            for component in components {
                if !matches!(component, Component::RootDir) {
                    normalized.push(component.as_os_str());
                }
            }
            return normalized;
        }
    }
    path
}

fn validate_platform_path_syntax(path: &str) -> Result<(), WorkspacePathError> {
    #[cfg(windows)]
    {
        validate_windows_path_syntax(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(windows)]
fn validate_windows_path_syntax(path: &str) -> Result<(), WorkspacePathError> {
    if path.contains("::") {
        return Err(WorkspacePathError::InvalidWindowsPath);
    }
    let drive_rooted = windows_drive_rooted(path);
    let mut seen_component = false;
    for component in path
        .split(['/', '\\'])
        .filter(|component| !component.is_empty())
    {
        if component.contains(':') {
            if !seen_component && drive_rooted && windows_drive_component(component) {
                seen_component = true;
                continue;
            }
            return Err(WorkspacePathError::InvalidWindowsPath);
        }
        seen_component = true;
    }
    Ok(())
}

#[cfg(windows)]
fn windows_drive_rooted(path: &str) -> bool {
    let mut chars = path.chars();
    matches!(chars.next(), Some(ch) if ch.is_ascii_alphabetic())
        && chars.next() == Some(':')
        && matches!(chars.next(), Some('/' | '\\'))
}

#[cfg(windows)]
fn windows_drive_component(component: &str) -> bool {
    let mut chars = component.chars();
    matches!(chars.next(), Some(ch) if ch.is_ascii_alphabetic())
        && chars.next() == Some(':')
        && chars.next().is_none()
}

fn lexical_normalize(path: &Utf8Path) -> Option<Utf8PathBuf> {
    let mut normalized = Utf8PathBuf::new();
    let mut normal_components = 0usize;
    for component in path.components() {
        match component {
            Utf8Component::Prefix(prefix) => {
                if !normalized.as_str().is_empty() {
                    return None;
                }
                normalized.push(prefix.as_str());
            }
            Utf8Component::RootDir => normalized.push(component.as_str()),
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => {
                if normal_components == 0 {
                    return None;
                }
                normalized.pop();
                normal_components -= 1;
            }
            Utf8Component::Normal(part) => {
                normalized.push(part);
                normal_components += 1;
            }
        }
    }
    Some(normalized)
}

fn path_starts_with(path: &Utf8Path, workspace: &Utf8Path) -> bool {
    let mut path_components = path.components();
    for workspace_component in workspace.components() {
        let Some(path_component) = path_components.next() else {
            return false;
        };
        if !same_component(path_component, workspace_component) {
            return false;
        }
    }
    true
}

fn same_path(left: &Utf8Path, right: &Utf8Path) -> bool {
    left.components().count() == right.components().count() && path_starts_with(left, right)
}

fn same_component(left: Utf8Component<'_>, right: Utf8Component<'_>) -> bool {
    if cfg!(windows) {
        left.as_str().eq_ignore_ascii_case(right.as_str())
    } else {
        left == right
    }
}

pub(crate) fn sensitive_path_within_workspace(path: &Utf8Path, workspace: &Utf8Path) -> bool {
    let workspace_components = workspace.components().count();
    path.components()
        .skip(workspace_components)
        .any(|component| sensitive_component(component.as_str()))
}

fn sensitive_component(component: &str) -> bool {
    let lower = component.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".git"
            | ".forgra"
            | ".ssh"
            | ".npmrc"
            | ".pypirc"
            | ".netrc"
            | ".aws"
            | ".azure"
            | ".gcloud"
            | "id_rsa"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
            | "credentials"
            | "credential"
    ) || lower == ".env"
        || lower
            .strip_prefix(".env")
            .is_some_and(|suffix| suffix.chars().next().is_some_and(sensitive_name_boundary))
        || lower.ends_with(".key")
        || sensitive_key_filename(&lower)
        || lower.contains("credential")
        || lower.contains("private_key")
        || lower.contains("private-key")
        || lower.contains("secret")
        || lower.contains("api_key")
        || lower.contains("api-key")
        || lower.contains("access_key")
        || lower.contains("access-key")
}

fn sensitive_key_filename(lower: &str) -> bool {
    lower.match_indices("key").any(|(index, _)| {
        let before = lower[..index].chars().next_back();
        let after = lower[index + "key".len()..].chars().next();
        before.is_none_or(sensitive_name_boundary) && after.is_none_or(sensitive_name_boundary)
    })
}

fn sensitive_name_boundary(ch: char) -> bool {
    !ch.is_ascii_alphanumeric()
}

fn has_existing_symlink_ancestor(
    path: &Utf8Path,
    workspace: &Utf8Path,
) -> Result<bool, WorkspacePathError> {
    if !path_starts_with(path, workspace) {
        return Err(WorkspacePathError::Escapes);
    }
    let mut current = workspace.to_path_buf();
    let workspace_components = workspace.components().count();
    for component in path.components().skip(workspace_components) {
        current.push(component.as_str());
        match fs::symlink_metadata(current.as_std_path()) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(WorkspacePathError::Unreadable),
        }
    }
    Ok(false)
}

fn command_references_sensitive_material(words: &[String], workspace: &Utf8Path) -> bool {
    words
        .iter()
        .skip(1)
        .any(|word| sensitive_argument_text(word, workspace))
}

fn sensitive_argument_text(text: &str, workspace: &Utf8Path) -> bool {
    let trimmed = text.trim_matches(['"', '\'']);
    if trimmed.is_empty() {
        return false;
    }
    sensitive_argument_piece(trimmed, workspace)
        || sensitive_attached_short_option_value(trimmed, workspace)
}

fn sensitive_argument_piece(text: &str, workspace: &Utf8Path) -> bool {
    let trimmed = text.trim();
    if sensitive_argument_fragment(trimmed, workspace) {
        return true;
    }
    trimmed
        .split(is_sensitive_argument_separator)
        .any(|fragment| sensitive_argument_fragment(fragment, workspace))
}

fn sensitive_attached_short_option_value(text: &str, workspace: &Utf8Path) -> bool {
    let trimmed = text
        .trim()
        .trim_matches(['"', '\''])
        .trim_start_matches('!');
    let Some(rest) = trimmed.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('-') {
        return false;
    }
    rest.char_indices()
        .skip(1)
        .any(|(index, _)| sensitive_argument_piece(&rest[index..], workspace))
}

fn is_sensitive_argument_separator(ch: char) -> bool {
    matches!(ch, '=' | ':' | ',' | '(' | ')' | '[' | ']' | '{' | '}')
}

fn sensitive_argument_fragment(text: &str, workspace: &Utf8Path) -> bool {
    let trimmed = text
        .trim()
        .trim_matches(['"', '\''])
        .trim_start_matches('!');
    if trimmed.is_empty() {
        return false;
    }
    if sensitive_component(trimmed) {
        return true;
    }
    if trimmed.split(['/', '\\']).any(sensitive_component) {
        return true;
    }
    let path = Utf8Path::new(trimmed);
    let Some(workspace) = lexical_normalize(workspace) else {
        return trimmed.split(['/', '\\']).any(sensitive_component);
    };
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    let Some(resolved) = lexical_normalize(&candidate) else {
        return true;
    };
    if path_starts_with(&resolved, &workspace) {
        sensitive_path_within_workspace(&resolved, &workspace)
    } else {
        resolved
            .components()
            .any(|component| sensitive_component(component.as_str()))
    }
}

fn file_path_error_reason(path: &str, error: WorkspacePathError) -> String {
    match error {
        WorkspacePathError::Empty => "file path is empty".to_owned(),
        WorkspacePathError::Escapes => format!("file path escapes the workspace: {path}"),
        WorkspacePathError::Sensitive => format!("file path targets protected material: {path}"),
        WorkspacePathError::SymlinkAncestor => {
            format!("file path crosses an existing symlink: {path}")
        }
        #[cfg(windows)]
        WorkspacePathError::InvalidWindowsPath => {
            format!("file path uses an unsafe Windows path form: {path}")
        }
        WorkspacePathError::Unreadable => {
            format!("file path cannot be resolved safely: {path}")
        }
        WorkspacePathError::RootUnavailable => "approved root cannot be resolved safely".to_owned(),
    }
}

fn write_path_error_reason(path: &str, error: WorkspacePathError) -> String {
    match error {
        WorkspacePathError::Empty => "write permission path is empty".to_owned(),
        WorkspacePathError::Escapes => {
            format!("write permission path escapes the workspace: {path}")
        }
        WorkspacePathError::Sensitive => {
            format!("write permission path targets protected material: {path}")
        }
        WorkspacePathError::SymlinkAncestor => {
            format!("write permission path crosses an existing symlink: {path}")
        }
        #[cfg(windows)]
        WorkspacePathError::InvalidWindowsPath => {
            format!("write permission path uses an unsafe Windows path form: {path}")
        }
        WorkspacePathError::Unreadable => {
            format!("write permission path cannot be resolved safely: {path}")
        }
        WorkspacePathError::RootUnavailable => "approved root cannot be resolved safely".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use camino::{Utf8Path, Utf8PathBuf};
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::harness_adapters::ApprovalPolicy;
    use crate::test_support::temp_utf8_dir;

    fn temp_workspace() -> (TempDir, Utf8PathBuf) {
        let (temp, root) = temp_utf8_dir();
        let workspace = root.join("repo");
        std::fs::create_dir_all(workspace.as_std_path()).unwrap();
        (temp, workspace)
    }

    fn auto_decision(workspace: &Utf8Path, method: &str, params: Value) -> CodexApprovalDecision {
        codex_approval_decision(EffectiveApproval::LocalAuto, method, &params, workspace)
    }

    fn assert_approve(decision: CodexApprovalDecision) {
        assert!(
            matches!(decision, CodexApprovalDecision::Approve { .. }),
            "{decision:?}"
        );
    }

    fn assert_ask(decision: CodexApprovalDecision) {
        assert!(
            matches!(decision, CodexApprovalDecision::Ask { .. }),
            "{decision:?}"
        );
    }

    fn assert_reject(decision: CodexApprovalDecision) {
        assert!(
            matches!(decision, CodexApprovalDecision::Reject { .. }),
            "{decision:?}"
        );
    }

    #[test]
    fn local_auto_read_only_blocks_approved_writes_but_keeps_read_checks() {
        use crate::harness_adapters::{CodexSandboxMode, HarnessOptions, approval::Resolution};
        let options = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::Auto),
            codex_sandbox: Some(CodexSandboxMode::ReadOnly),
            ..Default::default()
        };
        let approval = Resolution::resolve(&options, CodexSandboxMode::WorkspaceWrite, true);
        assert_eq!(approval.effective, EffectiveApproval::LocalAuto);
        let method = "item/permissions/requestApproval";
        for fs in [
            json!({"write":["file.txt"]}),
            json!({"entries":[{"access":"write","path":{"type":"path","path":"file.txt"}}]}),
        ] {
            assert!(approval.denies_write(method, &json!({"permissions":{"fileSystem":fs}})));
        }
        assert!(approval.denies_write(method, &json!({"permissions":{"writeAccess":["a"]}})));
        assert!(!approval.denies_write(
            method,
            &json!({"permissions":{"network":{"enabled":true},"fileSystem":{"write":[]}}})
        ));
        assert!(approval.denies_write("item/fileChange/requestApproval", &json!({"path":"a"})));
        assert!(!approval.denies_write(
            "item/commandExecution/requestApproval",
            &json!({"command":"git status"})
        ));
    }

    #[test]
    fn auto_approval_checks_every_legacy_write_even_after_broad_entries() {
        let (_temp, root) = temp_workspace();
        for first in [json!("workspace"), json!(false), json!({"unknown":1})] {
            let check = |last: &str| {
                auto_decision(
                    &root,
                    "item/permissions/requestApproval",
                    json!({"permissions":{"writeAccess":{"paths":[first, last]}}}),
                )
            };
            assert_reject(check(".git/config"));
            assert_reject(check("../outside"));
            assert_ask(check("src/lib.rs"));
        }
        assert_reject(auto_decision(
            &root,
            "item/commandExecution/requestApproval",
            json!({"command":"git status","additionalPermissions":{
                "writeAccess":{"unknown":true,"paths":["workspace",".git/config"]}}}),
        ));
    }

    #[test]
    fn current_permission_shapes_and_native_escalations() {
        let (_temp, root) = temp_workspace();
        let method = "item/permissions/requestApproval";
        let check = |fs| {
            auto_decision(
                &root,
                method,
                json!({"permissions":{"fileSystem":fs,"network":null}}),
            )
        };
        let entry = json!({"access":"write","path":{"type":"path","path":"src/a.rs"}});
        assert_approve(check(json!({"entries":[entry],"read":null,"write":null})));
        assert_approve(check(json!({"write":["a.rs"]})));
        assert_ask(check(json!({"write":["a.rs"],"entries":[entry]})));
        assert_ask(check(json!({"write":["a.rs",false]})));
        assert_reject(check(json!({"write":["a.rs","../outside"]})));
        assert_reject(check(
            json!({"entries":[{"access":"write","path":{"type":"path","path":".git/config"}}]}),
        ));
        let p = json!({"permissions":{"fileSystem":{"write":["a.rs"]}}});
        assert_ask(codex_approval_decision(
            EffectiveApproval::ProviderAuto,
            method,
            &p,
            &root,
        ));
        assert_eq!(
            crate::harness_adapters::codex_approval_response_payload(method, false, &p),
            Some(json!({"permissions":{},"scope":"turn"}))
        );
    }

    #[test]
    fn auto_approval_checks_permissions_attached_to_commands() {
        let (_temp, workspace) = temp_workspace();
        let check = |extra: Value, network: Value| {
            auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({"command":"git status","additionalPermissions":extra,
                       "networkApprovalContext":network,"cwd":workspace}),
            )
        };
        assert_approve(check(Value::Null, Value::Null));
        assert_ask(check(Value::Null, json!({"host":"example.org"})));
        for permissions in [
            json!({"network":{"enabled":true}}),
            json!({"fileSystem":{"write":["src/a.rs"]}}),
            json!({"fileSystem":{"read":["/"]}}),
            json!(true),
        ] {
            assert_ask(check(permissions, Value::Null));
        }
        for path in ["../outside", ".git/config"] {
            assert_reject(check(json!({"fileSystem":{"write":[path]}}), Value::Null));
        }
    }

    #[test]
    fn auto_approval_keeps_direct_read_only_commands() {
        let (_temp, workspace) = temp_workspace();
        for command in [
            "git status --porcelain=v1 --untracked-files=all",
            "git status --ignored=no --untracked-files=all",
            "git status --porcelain=v2 -uno -b",
            "git diff --stat",
            "git diff --cached --stat",
            "git diff --staged --name-only",
            "git diff --name-status",
            "git diff --check",
            "git ls-files",
            "git status --short",
            "git diff -- src/lib.rs",
            "rg TODO src",
            "Get-Content src/lib.rs",
            "Get-ChildItem src",
            "Get-Location",
            "cargo fmt --check",
            "cargo fmt --check --manifest-path Cargo.toml",
        ] {
            assert_approve(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
    }

    #[test]
    fn auto_approval_normalizes_shell_wrappers_and_program_args() {
        let (_temp, workspace) = temp_workspace();
        for params in [
            json!({ "command": "powershell.exe -NoProfile -Command \"git status --short\"" }),
            json!({ "command": "powershell.exe -NoProfile -Command \"git diff -- src/lib.rs\"" }),
            json!({ "command": ["pwsh", "-NoProfile", "-Command", "rg TODO src"] }),
            json!({ "command": "cmd /C Get-ChildItem src" }),
            json!({ "program": "Get-Content", "args": ["src/lib.rs"] }),
            json!({ "program": "rg", "args": ["TODO", "src"] }),
            json!({ "program": "cargo", "args": ["fmt", "--check"] }),
            json!({ "program": "pwsh", "args": ["-NoProfile", "-Command", "git status --short"] }),
        ] {
            assert_approve(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                params,
            ));
        }
        assert_ask(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "program": "cargo", "args": ["build"] }),
        ));
    }

    #[test]
    fn auto_approval_asks_for_build_test_check_and_package_scripts() {
        let (_temp, workspace) = temp_workspace();
        for command in [
            "cargo build",
            "cargo test",
            "cargo check",
            "cargo clippy --all-targets",
            "npm test",
            "npm run build",
            "pnpm test",
            "pnpm run lint",
            "yarn test",
            "yarn build",
        ] {
            assert_ask(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
        assert_approve(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "cargo fmt --check" }),
        ));
    }

    #[test]
    fn auto_approval_rejects_destructive_commands_and_asks_for_sensitive_args() {
        let (_temp, workspace) = temp_workspace();
        assert_reject(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "git reset --hard HEAD" }),
        ));
        for command in [
            "rg .env",
            "rg .env src",
            "rg --glob=.env",
            "rg -g.env TODO",
            "rg -g.ssh/** TODO",
            "git show HEAD:.env",
            "git show HEAD:config/deploy_key.pem",
        ] {
            assert_ask(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
        assert_ask(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "program": "git", "args": ["show", "HEAD:.env"] }),
        ));
        assert_reject(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "Get-Content .ssh/id_ed25519" }),
        ));
    }

    #[test]
    fn auto_approval_asks_for_narrowed_command_shapes() {
        let (_temp, workspace) = temp_workspace();
        for command in [
            "git remote -v",
            "./git ls-files",
            "/tmp/git diff --stat",
            r".\git.exe status --porcelain=v1",
            r"\git diff --check",
            "git diff --stat -p",
            "git diff --cached --patch --check",
            "git ls-files --stage",
            "git status --ignored=matching",
            "git log --oneline",
            "git show --stat",
            "git diff",
            "git diff --unified=3 -- src/lib.rs",
            "rg TODO",
            "rg --files src",
            "rg --glob=*.rs TODO src",
            "rg -e TODO src",
            "Get-ChildItem -Recurse src",
            "Get-Content -Path -Recurse src",
            "Get-Content",
            "cargo fmt --check --manifest-path --check",
        ] {
            assert_ask(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
    }

    #[test]
    fn auto_approval_asks_for_workspace_wide_content_reads() {
        let (_temp, workspace) = temp_workspace();
        for command in ["git diff -- .", "rg TODO .", "Get-ChildItem ."] {
            assert_ask(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
    }

    #[test]
    fn auto_approval_asks_for_ambiguous_git_read_shapes() {
        let (_temp, workspace) = temp_workspace();
        for command in [
            "git diff --no-index src/lib.rs ../outside.txt",
            "git diff src/lib.rs ../outside.txt",
            "git diff --output ../diff.patch -- src/lib.rs",
            "git show HEAD:src/lib.rs",
        ] {
            assert_ask(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
        assert_reject(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "git diff -- ../outside.txt" }),
        ));
    }

    #[test]
    fn auto_approval_rejects_wildcard_command_path_operands() {
        let (_temp, workspace) = temp_workspace();
        for command in [
            "Get-Content .env*",
            "Get-ChildItem src/*.rs",
            "git diff -- .env*",
            "git diff -- :(icase)src/lib.rs",
            "rg TODO .env*",
            "rg TODO src/*.rs",
        ] {
            assert_reject(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
        assert_ask(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "rg --glob=.env* TODO src" }),
        ));
    }

    #[test]
    fn auto_approval_allows_contained_path_scoped_writes() {
        let (_temp, workspace) = temp_workspace();
        assert_approve(auto_decision(
            &workspace,
            "item/fileChange/requestApproval",
            json!({ "files": ["src/lib.rs", "tests/lib.rs", "src/generated/new.rs"] }),
        ));
        assert_approve(auto_decision(
            &workspace,
            "item/permissions/requestApproval",
            json!({ "scope": "turn", "permissions": { "writeAccess": "src/generated.rs" } }),
        ));
        assert_approve(auto_decision(
            &workspace,
            "item/permissions/requestApproval",
            json!({ "scope": "request", "permissions": { "writeAccess": { "paths": ["src/a.rs", "tests/a.rs"] } } }),
        ));
    }

    #[test]
    fn canonical_path_validation_allows_missing_inside_root_tail() {
        let (_temp, workspace) = temp_workspace();

        assert_approve(auto_decision(
            &workspace,
            "item/fileChange/requestApproval",
            json!({ "path": "src/generated/deep/new.rs" }),
        ));
        assert_approve(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "Get-ChildItem src/generated/deep" }),
        ));
    }

    #[test]
    fn auto_approval_rejects_escaping_and_sensitive_paths() {
        let (_temp, workspace) = temp_workspace();
        let outside = workspace.parent().unwrap().join("outside.txt");
        assert_reject(auto_decision(
            &workspace,
            "item/fileChange/requestApproval",
            json!({ "path": "../outside.txt" }),
        ));
        assert_reject(auto_decision(
            &workspace,
            "item/fileChange/requestApproval",
            json!({ "path": outside.as_str() }),
        ));
        for path in [
            ".git/config",
            ".forgra/task.json",
            ".env",
            ".env.local",
            ".ssh/id_ed25519",
            ".npmrc",
            ".pypirc",
            ".netrc",
            ".aws/credentials",
            ".azure/config",
            ".gcloud/config",
            "config/private_key.pem",
            "config/api_key.txt",
            "config/secret.txt",
            "config/deploy_key.pem",
            "config/ssh-key.pem",
            "config/key.pem",
        ] {
            assert_reject(auto_decision(
                &workspace,
                "item/fileChange/requestApproval",
                json!({ "path": path }),
            ));
        }
        assert_reject(auto_decision(
            &workspace,
            "item/permissions/requestApproval",
            json!({ "scope": "turn", "permissions": { "writeAccess": "config/key.pem" } }),
        ));
        assert_reject(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": "Get-Content .env" }),
        ));
    }

    #[cfg(windows)]
    #[test]
    fn auto_approval_rejects_powershell_provider_path_operands() {
        let (_temp, workspace) = temp_workspace();
        let inside = workspace.join("src/lib.rs").as_str().replace('\\', "/");
        assert_approve(auto_decision(
            &workspace,
            "item/commandExecution/requestApproval",
            json!({ "command": format!("Get-Content \"{inside}\"") }),
        ));
        for command in [
            "Get-ChildItem Env:",
            "Get-ChildItem HKCU:\\Software",
            "Get-ChildItem HKLM:\\Software",
            "Get-ChildItem Cert:\\CurrentUser",
            "Get-Content Variable:foo",
            "Get-ChildItem Function:prompt",
            "Get-ChildItem Microsoft.PowerShell.Core\\Registry::HKEY_CURRENT_USER\\Software",
            "Get-Content C:relative.txt",
            "Get-ChildItem -Path:Env: src",
            "Get-Content -LiteralPath:HKCU:\\Software",
        ] {
            assert_reject(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": command }),
            ));
        }
        assert_reject(auto_decision(
            &workspace,
            "item/fileChange/requestApproval",
            json!({ "path": "Env:" }),
        ));
    }

    #[cfg(windows)]
    #[test]
    fn auto_approval_rejects_windows_ads_path_operands() {
        let (_temp, workspace) = temp_workspace();
        for path in [".env:stream", ".git:stream", "src/lib.rs:stream"] {
            assert_reject(auto_decision(
                &workspace,
                "item/commandExecution/requestApproval",
                json!({ "command": format!("Get-Content {path}") }),
            ));
            assert_reject(auto_decision(
                &workspace,
                "item/fileChange/requestApproval",
                json!({ "path": path }),
            ));
        }
    }

    #[test]
    fn auto_approval_asks_for_broad_or_session_scoped_write_permissions() {
        let (_temp, workspace) = temp_workspace();
        for write_access in [json!("workspace"), json!("dangerFullAccess"), json!(true)] {
            assert_ask(auto_decision(
                &workspace,
                "item/permissions/requestApproval",
                json!({ "permissions": { "writeAccess": write_access } }),
            ));
        }
        assert_ask(auto_decision(
            &workspace,
            "item/permissions/requestApproval",
            json!({ "scope": "session", "permissions": { "writeAccess": "src/lib.rs" } }),
        ));
        assert_ask(auto_decision(
            &workspace,
            "item/permissions/requestApproval",
            json!({ "permissions": { "networkAccess": true } }),
        ));
    }

    #[test]
    fn auto_approval_rejects_unresolvable_approved_root() {
        let (_temp, root) = temp_utf8_dir();
        let missing = root.join("missing");

        assert_reject(codex_approval_decision(
            EffectiveApproval::LocalAuto,
            "item/fileChange/requestApproval",
            &json!({ "path": "src/lib.rs" }),
            &missing,
        ));
    }

    #[test]
    fn full_access_approves_every_supported_request() {
        let (_temp, workspace) = temp_workspace();
        assert!(matches!(
            codex_approval_decision(
                EffectiveApproval::FullAccess,
                "item/commandExecution/requestApproval",
                &json!({ "command": "git reset --hard HEAD" }),
                &workspace,
            ),
            CodexApprovalDecision::Approve { .. }
        ));
        assert!(matches!(
            codex_approval_decision(
                EffectiveApproval::FullAccess,
                "mcpServer/elicitation/request",
                &json!({ "message": "Need MCP input" }),
                &workspace,
            ),
            CodexApprovalDecision::Approve { .. }
        ));
    }

    #[test]
    fn auto_approval_asks_for_mcp_elicitation() {
        let (_temp, workspace) = temp_workspace();
        assert_ask(codex_approval_decision(
            EffectiveApproval::LocalAuto,
            "mcpServer/elicitation/request",
            &json!({ "message": "Need MCP input" }),
            &workspace,
        ));
    }

    #[test]
    fn approval_command_display_matches_decision_normalization() {
        let (_temp, workspace) = temp_workspace();
        let params = json!({
            "command": "powershell.exe -NoProfile -Command \"git status --short\"",
        });

        assert_eq!(
            codex_approval_command_display(&params),
            Some("git status --short".to_owned())
        );
        assert!(matches!(
            codex_approval_decision(
                EffectiveApproval::LocalAuto,
                "item/commandExecution/requestApproval",
                &params,
                &workspace,
            ),
            CodexApprovalDecision::Approve { .. }
        ));
    }

    #[test]
    fn symlink_ancestor_containment_rejects_new_file_writes() {
        let (_temp, workspace) = temp_workspace();
        let outside = workspace.with_file_name("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link = workspace.as_std_path().join("link");
        if create_dir_symlink(outside.as_std_path(), &link).is_err() {
            return;
        }

        assert_reject(codex_approval_decision(
            EffectiveApproval::LocalAuto,
            "item/fileChange/requestApproval",
            &json!({ "path": "link/new.txt" }),
            &workspace,
        ));
        assert_reject(codex_approval_decision(
            EffectiveApproval::LocalAuto,
            "item/commandExecution/requestApproval",
            &json!({ "command": "Get-ChildItem link/new.txt" }),
            &workspace,
        ));
        assert_reject(codex_approval_decision(
            EffectiveApproval::LocalAuto,
            "item/commandExecution/requestApproval",
            &json!({ "command": "bash -lc 'cat link/new.txt'" }),
            &workspace,
        ));
    }

    #[test]
    fn auto_approval_supports_conservative_posix_read_commands() {
        let (_temp, workspace) = temp_workspace();
        std::fs::create_dir_all(workspace.join("src").as_std_path()).unwrap();
        std::fs::write(
            workspace.join("src/lib.rs").as_std_path(),
            "pub fn a() {}\n",
        )
        .unwrap();

        for approved in [
            json!({ "command": "bash -lc 'pwd'" }),
            json!({ "command": "bash -lc 'ls -la src'" }),
            json!({ "command": "sh -c 'cat -n src/lib.rs'" }),
            json!({ "command": "bash -lc 'head -n 20 src/lib.rs'" }),
            json!({ "command": "bash -lc 'tail -n +5 src/lib.rs'" }),
            json!({ "command": ["bash", "-lc", "head --lines=10 -- src/lib.rs"] }),
        ] {
            assert!(
                matches!(
                    codex_approval_decision(
                        EffectiveApproval::LocalAuto,
                        "item/commandExecution/requestApproval",
                        &approved,
                        &workspace,
                    ),
                    CodexApprovalDecision::Approve { .. }
                ),
                "expected POSIX command to be auto-approved: {approved}"
            );
        }

        for ask in [
            json!({ "command": "bash -lc 'pwd -P'" }),
            json!({ "command": "bash -lc 'ls'" }),
            json!({ "command": "bash -lc 'ls .'" }),
            json!({ "command": "bash -lc 'cat'" }),
            json!({ "command": "bash -lc 'cat -'" }),
            json!({ "command": "bash -lc 'cat -- -'" }),
            json!({ "command": "bash -lc 'head -n 5 -- -'" }),
            json!({ "command": "bash -lc 'tail -n 5 -- -'" }),
            json!({ "command": "bash -lc 'tail -f src/lib.rs'" }),
            json!({ "command": "bash -lc 'head -n 0 src/lib.rs'" }),
            json!({ "command": "bash -lc 'cat src/lib.rs | head -n 5'" }),
            json!({ "command": "sh /tmp/evil.sh -c pwd" }),
            json!({ "command": "bash --rcfile evil.sh -ic 'cat src/lib.rs'" }),
            json!({ "command": "bash -lc 'cat $0' /etc/passwd" }),
            json!({ "command": ["bash", "-lc", "cat $1", "_", ".env"] }),
            json!({ "command": "bash -lc 'cat $HOME/.bashrc'" }),
            json!({ "command": "bash -lc 'rg $PAT src'" }),
        ] {
            assert!(
                matches!(
                    codex_approval_decision(
                        EffectiveApproval::LocalAuto,
                        "item/commandExecution/requestApproval",
                        &ask,
                        &workspace,
                    ),
                    CodexApprovalDecision::Ask { .. }
                ),
                "expected POSIX command to ask: {ask}"
            );
        }

        for rejected in [
            json!({ "command": "bash -lc 'cat ../secret.txt'" }),
            json!({ "command": "bash -lc 'cat .git/config'" }),
            json!({ "command": "bash -lc 'ls src/*.rs'" }),
            json!({ "command": "bash -lc 'head -n 5 .env'" }),
            json!({ "command": "bash -lc 'cat ~/.bashrc'" }),
            json!({ "command": "bash -lc 'ls ~'" }),
            json!({ "command": "bash -lc 'cat ~root/.profile'" }),
        ] {
            assert_reject(codex_approval_decision(
                EffectiveApproval::LocalAuto,
                "item/commandExecution/requestApproval",
                &rejected,
                &workspace,
            ));
        }
    }

    #[cfg(windows)]
    fn create_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_dir(target, link)
    }

    #[cfg(unix)]
    fn create_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }
}
