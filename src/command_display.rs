use std::path::Path;

use serde_json::Value;

const MAX_UNWRAP_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KnownShell {
    PowerShell,
    Cmd,
    Posix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    text: String,
    start: usize,
    end: usize,
}

enum ShellCommandUnwrap {
    Recurse(String),
    Final(String),
}

pub(crate) fn normalize_shell_command_display(command: &str) -> String {
    normalize_shell_command_display_with_depth(command, MAX_UNWRAP_DEPTH)
}

pub(crate) fn normalize_codex_shell_wrapper_lines(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (body, line_ending) = if let Some(body) = line.strip_suffix("\r\n") {
            (body, "\r\n")
        } else if let Some(body) = line.strip_suffix('\n') {
            (body, "\n")
        } else {
            (line, "")
        };
        normalized.push_str(&normalize_codex_shell_wrapper_line(body));
        normalized.push_str(line_ending);
    }
    normalized
}

fn normalize_codex_shell_wrapper_line(line: &str) -> String {
    let leading_len = line.len() - line.trim_start_matches(char::is_whitespace).len();
    let trailing_start = line.trim_end_matches(char::is_whitespace).len();
    if leading_len >= trailing_start {
        return line.to_owned();
    }

    let trimmed = &line[leading_len..trailing_start];
    let (marker, command) = trimmed
        .strip_prefix("$ ")
        .map_or(("", trimmed), |command| ("$ ", command));
    if !is_codex_shell_wrapper_command(command) {
        return line.to_owned();
    }
    let command = normalize_shell_command_display(command);
    if command == trimmed.strip_prefix(marker).unwrap_or(trimmed) {
        return line.to_owned();
    }

    format!(
        "{}{marker}{command}{}",
        &line[..leading_len],
        &line[trailing_start..]
    )
}

fn is_codex_shell_wrapper_command(command: &str) -> bool {
    lex_command_line_token(command, 0).is_some_and(|(executable, _)| {
        matches!(
            known_shell_name(&executable.text),
            Some(KnownShell::PowerShell | KnownShell::Posix)
        )
    })
}

fn normalize_shell_command_display_with_depth(command: &str, max_depth: usize) -> String {
    let mut current = command.to_owned();
    for _ in 0..max_depth {
        let Some(unwrap) = unwrap_shell_command_string(&current) else {
            break;
        };
        let (next, recurse) = match unwrap {
            ShellCommandUnwrap::Recurse(next) => (next, true),
            ShellCommandUnwrap::Final(next) => (next, false),
        };
        if next.trim().is_empty() || next == current {
            break;
        }
        current = next;
        if !recurse {
            break;
        }
    }
    current
}

fn normalize_shell_command_display_words(words: &[String]) -> String {
    let display = shell_words::join(words.iter().map(String::as_str));
    let Some(unwrap) = unwrap_shell_command_words(words) else {
        return display;
    };
    let (next, recurse) = match unwrap {
        ShellCommandUnwrap::Recurse(next) => (next, true),
        ShellCommandUnwrap::Final(next) => (next, false),
    };
    if next.trim().is_empty() || next == display {
        return display;
    }
    if recurse {
        normalize_shell_command_display_with_depth(&next, MAX_UNWRAP_DEPTH - 1)
    } else {
        next
    }
}

fn command_display_from_value(value: &Value) -> Option<String> {
    match value {
        Value::String(command) => Some(normalize_shell_command_display(command)),
        Value::Array(parts) => {
            let parts = parts
                .iter()
                .filter_map(json_value_display_text)
                .collect::<Vec<_>>();
            (!parts.is_empty()).then(|| normalize_shell_command_display_words(&parts))
        }
        _ => json_value_display_text(value),
    }
}

pub(crate) fn command_display_from_fields(value: &Value, command_keys: &[&str]) -> Option<String> {
    for key in command_keys {
        if let Some(command) = value
            .get(key)
            .and_then(command_display_from_value)
            .filter(|command| !command.trim().is_empty())
        {
            return Some(command);
        }
    }
    command_display_from_program_args(value)
}

fn command_display_from_program_args(value: &Value) -> Option<String> {
    let program = value
        .get("program")
        .and_then(Value::as_str)
        .filter(|program| !program.trim().is_empty())?;
    let mut parts = vec![program.to_owned()];
    if let Some(args) = value.get("args").and_then(Value::as_array) {
        parts.extend(args.iter().filter_map(json_value_display_text));
    }
    Some(normalize_shell_command_display_words(&parts)).filter(|command| !command.trim().is_empty())
}

pub(crate) fn shell_quote_command_line(program: &str, args: &[String]) -> String {
    shell_words::join(std::iter::once(program).chain(args.iter().map(String::as_str)))
}

pub(crate) fn shell_name_for_display(command: &Path) -> String {
    let label = executable_label(command);
    let stem = strip_exe_suffix(&label);
    match known_shell_name(stem) {
        Some(_) => stem.to_ascii_lowercase(),
        None => label,
    }
}

fn unwrap_shell_command_string(command: &str) -> Option<ShellCommandUnwrap> {
    if let Some(payload) = unwrap_powershell_command_string(command) {
        return Some(payload);
    }
    let tokens = lex_command_line(command)?;
    let shell = tokens
        .first()
        .and_then(|token| known_shell_name(&token.text))?;
    if shell == KnownShell::PowerShell {
        return None;
    }
    let payload_index = shell_payload_index(shell, &tokens)?;
    match shell {
        KnownShell::PowerShell => None,
        KnownShell::Cmd => Some(ShellCommandUnwrap::Recurse(payload_tail_text(
            command,
            &tokens,
            payload_index,
        ))),
        KnownShell::Posix => tokens
            .get(payload_index)
            .map(|token| ShellCommandUnwrap::Recurse(token.text.clone())),
    }
}

fn unwrap_powershell_command_string(command: &str) -> Option<ShellCommandUnwrap> {
    let (executable, mut cursor) = lex_command_line_token(command, 0)?;
    if known_shell_name(&executable.text) != Some(KnownShell::PowerShell) {
        return None;
    }
    let raw_tail = command.get(cursor..)?.trim();
    if raw_tail.is_empty() {
        return None;
    }

    loop {
        let Some((option, next_cursor)) = lex_command_line_token(command, cursor) else {
            return Some(ShellCommandUnwrap::Final(raw_tail.to_owned()));
        };
        let option_name = option.text.to_ascii_lowercase();
        if matches!(
            option_name.as_str(),
            "-encodedcommand" | "-enc" | "-file" | "-f"
        ) {
            return Some(ShellCommandUnwrap::Final(raw_tail.to_owned()));
        }
        if matches!(option_name.as_str(), "-command" | "-c") {
            let payload = command.get(next_cursor..)?.trim();
            if payload.is_empty() {
                return None;
            }
            return Some(ShellCommandUnwrap::Recurse(remove_outer_transport_quotes(
                payload,
            )));
        }
        if powershell_option_takes_value(&option_name) {
            let Some((_, next_cursor)) = lex_command_line_token(command, next_cursor) else {
                return Some(ShellCommandUnwrap::Final(raw_tail.to_owned()));
            };
            cursor = next_cursor;
            continue;
        }
        if !is_powershell_switch(&option_name) {
            return Some(ShellCommandUnwrap::Final(raw_tail.to_owned()));
        }
        cursor = next_cursor;
    }
}

fn powershell_option_takes_value(option: &str) -> bool {
    matches!(
        option,
        "-configurationname"
            | "-custompipename"
            | "-executionpolicy"
            | "-inputformat"
            | "-outputformat"
            | "-settingsfile"
            | "-version"
            | "-windowstyle"
            | "-workingdirectory"
    )
}

fn is_powershell_switch(option: &str) -> bool {
    matches!(
        option,
        "-interactive"
            | "-login"
            | "-mta"
            | "-noexit"
            | "-nologo"
            | "-noninteractive"
            | "-noprofile"
            | "-noprofileloadtime"
            | "-sta"
    )
}

fn remove_outer_transport_quotes(payload: &str) -> String {
    let Some(first) = payload.chars().next() else {
        return String::new();
    };
    if !matches!(first, '\'' | '"') {
        return payload.to_owned();
    }
    let Some(inner) = payload
        .strip_prefix(first)
        .and_then(|inner| inner.strip_suffix(first))
    else {
        return payload.to_owned();
    };
    if is_single_transport_quoted_payload(payload, first) {
        inner.to_owned()
    } else {
        payload.to_owned()
    }
}

fn is_single_transport_quoted_payload(payload: &str, quote: char) -> bool {
    let other_quote = if quote == '\'' { b'"' } else { b'\'' };
    let quote = quote as u8;
    let bytes = payload.as_bytes();
    let mut inside_other_quote = false;

    for index in 1..bytes.len().saturating_sub(1) {
        let byte = bytes[index];
        if byte == other_quote {
            inside_other_quote = !inside_other_quote;
            continue;
        }
        if byte != quote || inside_other_quote {
            continue;
        }

        // A standalone matching quote closes the leading literal before the
        // payload ends. Adjacent quote transitions are part of the transport
        // quoting shape used by complex PowerShell command records.
        let previous = bytes[index - 1];
        let next = bytes[index + 1];
        let touches_quote = matches!(previous, b'\'' | b'"') || matches!(next, b'\'' | b'"');
        if !touches_quote {
            return false;
        }
    }

    !inside_other_quote
}

fn unwrap_shell_command_words(words: &[String]) -> Option<ShellCommandUnwrap> {
    let shell = words.first().and_then(|word| known_shell_name(word))?;
    if shell == KnownShell::PowerShell && words.len() == 1 {
        return None;
    }
    let tokens = words
        .iter()
        .enumerate()
        .map(|(index, word)| Token {
            text: word.clone(),
            start: index,
            end: index + 1,
        })
        .collect::<Vec<_>>();
    if shell == KnownShell::PowerShell && powershell_has_empty_command_mode(&tokens) {
        return None;
    }
    let Some(payload_index) = shell_payload_index(shell, &tokens) else {
        return (shell == KnownShell::PowerShell).then(|| {
            ShellCommandUnwrap::Final(shell_words::join(words.iter().skip(1).map(String::as_str)))
        });
    };
    match shell {
        KnownShell::PowerShell | KnownShell::Cmd => {
            let payload = words.get(payload_index..)?;
            match payload {
                [] => None,
                [command] => Some(ShellCommandUnwrap::Recurse(command.clone())),
                _ => Some(ShellCommandUnwrap::Recurse(shell_words::join(
                    payload.iter().map(String::as_str),
                ))),
            }
        }
        KnownShell::Posix => words
            .get(payload_index)
            .cloned()
            .map(ShellCommandUnwrap::Recurse),
    }
}

fn powershell_has_empty_command_mode(tokens: &[Token]) -> bool {
    let mut index = 1;
    while let Some(token) = tokens.get(index) {
        let arg = token.text.to_ascii_lowercase();
        if matches!(arg.as_str(), "-command" | "-c") {
            return index + 1 == tokens.len();
        }
        if powershell_option_takes_value(&arg) {
            if tokens.get(index + 1).is_none() {
                return false;
            }
            index += 2;
            continue;
        }
        if !is_powershell_switch(&arg) {
            return false;
        }
        index += 1;
    }
    false
}

fn shell_payload_index(shell: KnownShell, tokens: &[Token]) -> Option<usize> {
    match shell {
        KnownShell::PowerShell => powershell_payload_index(tokens),
        KnownShell::Cmd => cmd_payload_index(tokens),
        KnownShell::Posix => posix_payload_index(tokens),
    }
}

fn powershell_payload_index(tokens: &[Token]) -> Option<usize> {
    let mut index = 1;
    while let Some(token) = tokens.get(index) {
        let arg = token.text.to_ascii_lowercase();
        if matches!(arg.as_str(), "-command" | "-c") {
            return (index + 1 < tokens.len()).then_some(index + 1);
        }
        if matches!(arg.as_str(), "-encodedcommand" | "-enc" | "-file" | "-f") {
            return None;
        }
        if powershell_option_takes_value(&arg) {
            tokens.get(index + 1)?;
            index += 2;
            continue;
        }
        if !is_powershell_switch(&arg) {
            return None;
        }
        index += 1;
    }
    None
}

fn cmd_payload_index(tokens: &[Token]) -> Option<usize> {
    for (index, token) in tokens.iter().enumerate().skip(1) {
        if matches!(token.text.to_ascii_lowercase().as_str(), "/c" | "/k") {
            return (index + 1 < tokens.len()).then_some(index + 1);
        }
    }
    None
}

fn posix_payload_index(tokens: &[Token]) -> Option<usize> {
    let mut index = 1;
    while let Some(token) = tokens.get(index) {
        let arg = token.text.as_str();
        if arg == "--" {
            return None;
        }
        if matches!(arg, "--login" | "--noprofile" | "--norc") {
            index += 1;
            continue;
        }
        let flags = arg
            .strip_prefix('-')
            .filter(|flags| !flags.is_empty() && !flags.starts_with('-'))?;
        if !flags.chars().all(|flag| matches!(flag, 'l' | 'c')) {
            return None;
        }
        if flags.contains('c') {
            return (index + 2 == tokens.len()).then_some(index + 1);
        }
        index += 1;
    }
    None
}

fn payload_tail_text(command: &str, tokens: &[Token], payload_index: usize) -> String {
    let token = &tokens[payload_index];
    if payload_index + 1 == tokens.len() && token.end == command.trim_end().len() {
        token.text.clone()
    } else {
        command[token.start..].trim().to_owned()
    }
}

fn known_shell_name(command: &str) -> Option<KnownShell> {
    let file_name = command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .trim_matches('"')
        .trim_matches('\'');
    let name = strip_exe_suffix(file_name).to_ascii_lowercase();
    match name.as_str() {
        "powershell" | "pwsh" => Some(KnownShell::PowerShell),
        "cmd" => Some(KnownShell::Cmd),
        "sh" | "bash" | "zsh" | "fish" => Some(KnownShell::Posix),
        _ => None,
    }
}

fn strip_exe_suffix(command: &str) -> &str {
    let bytes = command.as_bytes();
    if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &command[..command.len() - 4]
    } else {
        command
    }
}

fn executable_label(command: &Path) -> String {
    command.file_name().map_or_else(
        || command.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(crate) fn json_value_display_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Null => None,
        value => serde_json::to_string(value).ok(),
    }
}

fn lex_command_line(command: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut cursor = 0;
    while !command.get(cursor..)?.trim().is_empty() {
        let (token, next_cursor) = lex_command_line_token(command, cursor)?;
        tokens.push(token);
        cursor = next_cursor;
    }
    Some(tokens)
}

fn lex_command_line_token(command: &str, start: usize) -> Option<(Token, usize)> {
    let mut current = String::new();
    let mut token_start = None;
    let mut quote = None;

    for (relative_index, ch) in command.get(start..)?.char_indices() {
        let index = start + relative_index;
        if quote.is_none() && ch.is_whitespace() {
            if let Some(token_start) = token_start {
                return Some((
                    Token {
                        text: current,
                        start: token_start,
                        end: index,
                    },
                    index,
                ));
            }
            continue;
        }
        if token_start.is_none() {
            token_start = Some(index);
        }
        match quote {
            Some(active) if ch == active => quote = None,
            Some(_) => current.push(ch),
            None if matches!(ch, '\'' | '"') => quote = Some(ch),
            None => current.push(ch),
        }
    }

    if quote.is_some() {
        return None;
    }
    token_start.map(|token_start| {
        (
            Token {
                text: current,
                start: token_start,
                end: command.len(),
            },
            command.len(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_powershell_wrappers() {
        assert_eq!(
            normalize_shell_command_display(
                r#"powershell.exe -NoLogo -NoProfile -Command "cargo test""#
            ),
            "cargo test"
        );
        assert_eq!(
            normalize_shell_command_display(
                r#""C:\Program Files\PowerShell\7\pwsh.exe" -c "Get-ChildItem 'src lib'""#
            ),
            "Get-ChildItem 'src lib'"
        );
        assert_eq!(
            normalize_shell_command_display(
                "pwsh -NoProfile -ExecutionPolicy Bypass -Command cargo test"
            ),
            "cargo test"
        );
        assert_eq!(
            normalize_shell_command_display(
                r#""C:\Windows\System32\WindowsPowerShell\v1.0\PowerShell.EXE" -C "Write-Output ok""#
            ),
            "Write-Output ok"
        );
        assert_eq!(
            normalize_shell_command_display(
                r#"pwsh -Interactive -Command "Get-ChildItem interactive""#
            ),
            "Get-ChildItem interactive"
        );
        assert_eq!(
            normalize_shell_command_display(
                r#"pwsh -NoProfileLoadTime -Command "Get-ChildItem profile""#
            ),
            "Get-ChildItem profile"
        );
    }

    #[test]
    fn preserves_complex_powershell_payload_as_opaque_text() {
        let command = r#""C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe" -Command 'rg -n "''^'"\s*//|"'^'"\s*#\[test\]|"'^'"\s*fn [a-zA-Z0-9_]+\" src/tui/shell/settings/prompts.rs; "'$global:LASTEXITCODE=0'"#;
        let payload = r#"rg -n "''^'"\s*//|"'^'"\s*#\[test\]|"'^'"\s*fn [a-zA-Z0-9_]+\" src/tui/shell/settings/prompts.rs; "'$global:LASTEXITCODE=0"#;
        let inverse_command = r#""C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe" -Command "rg -n '""^"'\s*//|'"^"'\s*#\[test\]|'"^"'\s*fn [a-zA-Z0-9_]+\' src/tui/shell/settings/prompts.rs; '"$global:LASTEXITCODE=0""#;
        let inverse_payload = r#"rg -n '""^"'\s*//|'"^"'\s*#\[test\]|'"^"'\s*fn [a-zA-Z0-9_]+\' src/tui/shell/settings/prompts.rs; '"$global:LASTEXITCODE=0"#;

        assert_eq!(normalize_shell_command_display(command), payload);
        assert_eq!(
            normalize_shell_command_display(inverse_command),
            inverse_payload
        );
        assert_eq!(
            command_display_from_value(&json!([
                r"C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe",
                "-Command",
                payload
            ])),
            Some(payload.to_owned())
        );
        assert_eq!(
            command_display_from_fields(
                &json!({
                    "program": r"C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe",
                    "args": ["-NoProfile", "-Command", payload]
                }),
                &[]
            ),
            Some(payload.to_owned())
        );
    }

    #[test]
    fn preserves_separate_powershell_string_literal_quotes() {
        assert_eq!(
            normalize_shell_command_display("pwsh -Command 'left' + 'right'"),
            "'left' + 'right'"
        );
        assert_eq!(
            normalize_shell_command_display(r#"pwsh -Command "left" + "right""#),
            r#""left" + "right""#
        );
        assert_eq!(
            normalize_shell_command_display(r#"pwsh -Command 'left' + "right""#),
            r#"'left' + "right""#
        );
        assert_eq!(
            normalize_shell_command_display(r#"pwsh -Command "left" + 'right'"#),
            r#""left" + 'right'"#
        );
    }

    #[test]
    fn normalizes_cmd_wrappers() {
        assert_eq!(
            normalize_shell_command_display(r#"C:\Windows\System32\cmd.exe /S /C "echo hi""#),
            "echo hi"
        );
        assert_eq!(
            normalize_shell_command_display("cmd /K git status --short"),
            "git status --short"
        );
    }

    #[test]
    fn normalizes_posix_shell_wrappers() {
        for shell in ["bash", "sh", "zsh", "fish"] {
            assert_eq!(
                normalize_shell_command_display(&format!(r#"{shell} -lc "cargo test""#)),
                "cargo test",
                "{shell}"
            );
            assert_eq!(
                normalize_shell_command_display(&format!(r#"/usr/bin/{shell} -c "echo hi""#)),
                "echo hi",
                "{shell}"
            );
        }
    }

    #[test]
    fn normalizes_array_commands() {
        assert_eq!(
            command_display_from_value(&json!(["pwsh", "-NoProfile", "-Command", "cargo test"])),
            Some("cargo test".to_owned())
        );
        assert_eq!(
            command_display_from_value(&json!([
                "pwsh",
                "-Interactive",
                "-Command",
                "Get-ChildItem interactive"
            ])),
            Some("Get-ChildItem interactive".to_owned())
        );
        assert_eq!(
            command_display_from_value(&json!([
                "pwsh",
                "-NoProfileLoadTime",
                "-Command",
                "Get-ChildItem profile"
            ])),
            Some("Get-ChildItem profile".to_owned())
        );
        assert_eq!(
            command_display_from_value(&json!(["bash", "-lc", "cargo test"])),
            Some("cargo test".to_owned())
        );
        assert_eq!(
            command_display_from_value(&json!(["cmd", "/C", "echo", "two words"])),
            Some("echo 'two words'".to_owned())
        );
    }

    #[test]
    fn formats_program_args_commands() {
        assert_eq!(
            command_display_from_fields(
                &json!({
                    "program": "rg",
                    "args": ["TODO", "src lib", true, 7, { "kind": "json" }]
                }),
                &[]
            ),
            Some(r#"rg TODO 'src lib' true 7 '{"kind":"json"}'"#.to_owned())
        );
        assert_eq!(
            command_display_from_fields(
                &json!({
                    "program": "pwsh",
                    "args": ["-NoProfile", "-Command", "git status --short"]
                }),
                &[]
            ),
            Some("git status --short".to_owned())
        );
    }

    #[test]
    fn canonically_quotes_structured_args() {
        assert_eq!(
            command_display_from_value(&json!([
                r"C:\Tools\run.exe",
                "--flag=value",
                "two words",
                "O'Reilly"
            ])),
            Some(r#"'C:\Tools\run.exe' '--flag=value' 'two words' 'O'\''Reilly'"#.to_owned())
        );
    }

    #[test]
    fn recursively_unwraps_nested_shells() {
        assert_eq!(
            normalize_shell_command_display(r#"powershell -Command 'bash -lc "cargo test"'"#),
            "cargo test"
        );
        assert_eq!(
            command_display_from_value(&json!(["cmd", "/C", "pwsh -Command 'git status --short'"])),
            Some("git status --short".to_owned())
        );
    }

    #[test]
    fn string_and_structured_commands_share_the_unwrap_depth_limit() {
        let nested_cmd = |depth| {
            (0..depth).fold("echo hi".to_owned(), |command, _| {
                format!("cmd /C {command}")
            })
        };

        assert_eq!(normalize_shell_command_display(&nested_cmd(8)), "echo hi");
        assert_eq!(
            normalize_shell_command_display(&nested_cmd(9)),
            "cmd /C echo hi"
        );
        assert_eq!(
            command_display_from_value(&json!(["cmd", "/C", nested_cmd(7)])),
            Some("echo hi".to_owned())
        );
        assert_eq!(
            command_display_from_value(&json!(["cmd", "/C", nested_cmd(8)])),
            Some("cmd /C echo hi".to_owned())
        );
    }

    #[test]
    fn preserves_lexing_boundaries_and_malformed_fallbacks() {
        assert_eq!(
            normalize_shell_command_display("  cmd /C echo hi  "),
            "echo hi"
        );
        assert_eq!(
            normalize_shell_command_display(r#"  "C:\Windows\System32\cmd.exe" /C "echo hi"  "#),
            "echo hi"
        );
        assert_eq!(
            normalize_shell_command_display("  cmd /C 'unterminated  "),
            "  cmd /C 'unterminated  "
        );
    }

    #[test]
    fn recognizes_windows_style_shell_paths_in_structured_commands() {
        assert_eq!(
            command_display_from_value(&json!([r"C:\Windows\System32\cmd.exe", "/C", "echo hi"])),
            Some("echo hi".to_owned())
        );
        assert_eq!(
            command_display_from_fields(
                &json!({
                    "program": r"C:\Program Files\PowerShell\7\pwsh.exe",
                    "args": ["-NoProfile", "-Command", "Get-ChildItem src"]
                }),
                &[]
            ),
            Some("Get-ChildItem src".to_owned())
        );
    }

    #[test]
    fn leaves_uncertain_commands_unchanged() {
        assert_eq!(
            normalize_shell_command_display("python -c 'print(1)'"),
            "python -c 'print(1)'"
        );
        assert_eq!(normalize_shell_command_display("bash -lc"), "bash -lc");
        assert_eq!(
            normalize_shell_command_display("powershell -EncodedCommand abc"),
            "-EncodedCommand abc"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -File script.ps1"),
            "-File script.ps1"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -Command"),
            "pwsh -Command"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -Command 'unterminated"),
            "'unterminated"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -NoProfile -Command 'unterminated"),
            "'unterminated"
        );
        assert_eq!(
            normalize_shell_command_display(r#"pwsh "-NoProfile -Command "cargo test""#),
            r#""-NoProfile -Command "cargo test""#
        );
        assert_eq!(
            normalize_shell_command_display("pwsh unexpected -Command cargo test"),
            "unexpected -Command cargo test"
        );
        assert_eq!(
            command_display_from_value(&json!(["pwsh", "unexpected", "-Command", "cargo test"])),
            Some("unexpected -Command 'cargo test'".to_owned())
        );
        assert_eq!(
            command_display_from_fields(
                &json!({
                    "program": "pwsh",
                    "args": ["-File", "script.ps1"]
                }),
                &[]
            ),
            Some("-File script.ps1".to_owned())
        );
        assert_eq!(
            command_display_from_value(&json!(["pwsh", "-Command"])),
            Some("pwsh -Command".to_owned())
        );
        assert_eq!(
            normalize_shell_command_display(r#""C:\Program Files\PowerShell\7\pwsh.exe""#),
            r#""C:\Program Files\PowerShell\7\pwsh.exe""#
        );
        assert_eq!(
            command_display_from_value(&json!([r"C:\Program Files\PowerShell\7\pwsh.exe"])),
            Some(r#"'C:\Program Files\PowerShell\7\pwsh.exe'"#.to_owned())
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -NoProfile"),
            "-NoProfile"
        );
        assert_eq!(
            normalize_shell_command_display("PoWeRsHeLl.ExE mystery value"),
            "mystery value"
        );
        assert_eq!(
            normalize_shell_command_display(r#"pwsh bash -lc "cargo test""#),
            r#"bash -lc "cargo test""#
        );
        assert_eq!(
            command_display_from_value(&json!(["pwsh", "bash", "-lc", "cargo test"])),
            Some("bash -lc 'cargo test'".to_owned())
        );
    }

    #[test]
    fn normalizes_only_complete_powershell_wrapper_lines() {
        let wrapped = r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command "Get-ChildItem src""#;
        let interactive = r#"pwsh -Interactive -Command "Get-ChildItem interactive""#;
        let profile = r#"pwsh -NoProfileLoadTime -Command "Get-ChildItem profile""#;
        let text = format!(
            "  {wrapped}  \r\n\t$ {wrapped}\n{interactive}\n$ {profile}\nembedded {wrapped}\n  pwsh.exe  \n"
        );

        assert_eq!(
            normalize_codex_shell_wrapper_lines(&text),
            "  Get-ChildItem src  \r\n\t$ Get-ChildItem src\nGet-ChildItem interactive\n$ Get-ChildItem profile\nembedded \"C:\\Program Files\\PowerShell\\7\\pwsh.exe\" -Command \"Get-ChildItem src\"\n  pwsh.exe  \n"
        );
    }

    #[test]
    fn normalizes_complete_posix_shell_wrapper_lines() {
        let bash = "/bin/bash -lc 'git status --short'";
        let bash_split_flags = "bash -l -c 'git status --short'";
        let bash_login = "bash --login --noprofile --norc -c 'git status --short'";
        let sh = r#"sh -c "cargo test""#;
        let script = "bash build.sh -c release";
        let trailing = "bash -lc 'cat $0' /etc/passwd";
        let rcfile = "bash --rcfile evil.sh -ic 'pwd'";
        let text = format!(
            "  {bash}  \n$ {sh}\n{bash_split_flags}\n{bash_login}\nmentions {bash}\n  bash  \n{script}\n{trailing}\n{rcfile}\n"
        );

        assert_eq!(
            normalize_codex_shell_wrapper_lines(&text),
            format!(
                "  git status --short  \n$ cargo test\ngit status --short\ngit status --short\nmentions {bash}\n  bash  \n{script}\n{trailing}\n{rcfile}\n"
            )
        );
        assert_eq!(
            command_display_from_value(&json!(["bash", "-lc", "cat $1", "_", "/etc/passwd"])),
            Some("bash -lc 'cat $1' _ /etc/passwd".to_owned())
        );
        assert_eq!(
            normalize_shell_command_display("sh /tmp/pwn.sh -c pwd"),
            "sh /tmp/pwn.sh -c pwd"
        );
        assert_eq!(
            normalize_shell_command_display("bash -- -c pwd"),
            "bash -- -c pwd"
        );
    }

    #[test]
    fn quotes_full_launch_commands() {
        assert_eq!(
            shell_quote_command_line("agy", &["acp".to_owned(), "inspect changes".to_owned()]),
            "agy acp 'inspect changes'"
        );
    }
}
