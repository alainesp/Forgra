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

fn normalize_shell_command_display(command: &str) -> String {
    normalize_shell_command_display_with_depth(command, MAX_UNWRAP_DEPTH)
}

fn normalize_shell_command_display_with_depth(command: &str, max_depth: usize) -> String {
    let mut current = command.to_owned();
    for _ in 0..max_depth {
        let Some(next) = unwrap_shell_command_string(&current) else {
            break;
        };
        if next.trim().is_empty() || next == current {
            break;
        }
        current = next;
    }
    current
}

fn normalize_shell_command_display_words(words: &[String]) -> String {
    let display = shell_words::join(words.iter().map(String::as_str));
    let Some(next) = unwrap_shell_command_words(words) else {
        return display;
    };
    if next.trim().is_empty() || next == display {
        return display;
    }
    normalize_shell_command_display_with_depth(&next, MAX_UNWRAP_DEPTH - 1)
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

fn unwrap_shell_command_string(command: &str) -> Option<String> {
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
        KnownShell::Cmd => Some(payload_tail_text(command, &tokens, payload_index)),
        KnownShell::Posix => tokens.get(payload_index).map(|token| token.text.clone()),
    }
}

fn unwrap_powershell_command_string(command: &str) -> Option<String> {
    let (executable, mut cursor) = lex_command_line_token(command, 0)?;
    if known_shell_name(&executable.text) != Some(KnownShell::PowerShell) {
        return None;
    }

    loop {
        let (option, next_cursor) = lex_command_line_token(command, cursor)?;
        let option_name = option.text.to_ascii_lowercase();
        if matches!(
            option_name.as_str(),
            "-encodedcommand" | "-enc" | "-file" | "-f"
        ) {
            return None;
        }
        if matches!(option_name.as_str(), "-command" | "-c") {
            let payload = command.get(next_cursor..)?.trim();
            if payload.is_empty() {
                return None;
            }
            return remove_outer_transport_quotes(payload);
        }
        if powershell_option_takes_value(&option_name) {
            let (_, next_cursor) = lex_command_line_token(command, next_cursor)?;
            cursor = next_cursor;
            continue;
        }
        if !is_powershell_switch(&option_name) {
            return None;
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
        "-login" | "-mta" | "-noexit" | "-nologo" | "-noninteractive" | "-noprofile" | "-sta"
    )
}

fn remove_outer_transport_quotes(payload: &str) -> Option<String> {
    let first = payload.chars().next()?;
    if !matches!(first, '\'' | '"') {
        return Some(payload.to_owned());
    }
    let inner = payload
        .strip_prefix(first)
        .and_then(|inner| inner.strip_suffix(first))?;
    if is_single_transport_quoted_payload(payload, first) {
        Some(inner.to_owned())
    } else {
        Some(payload.to_owned())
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

fn unwrap_shell_command_words(words: &[String]) -> Option<String> {
    let shell = words.first().and_then(|word| known_shell_name(word))?;
    let tokens = words
        .iter()
        .enumerate()
        .map(|(index, word)| Token {
            text: word.clone(),
            start: index,
            end: index + 1,
        })
        .collect::<Vec<_>>();
    let payload_index = shell_payload_index(shell, &tokens)?;
    match shell {
        KnownShell::PowerShell | KnownShell::Cmd => {
            let payload = words.get(payload_index..)?;
            match payload {
                [] => None,
                [command] => Some(command.clone()),
                _ => Some(shell_words::join(payload.iter().map(String::as_str))),
            }
        }
        KnownShell::Posix => words.get(payload_index).cloned(),
    }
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
    for (index, token) in tokens.iter().enumerate().skip(1) {
        let arg = token.text.as_str();
        let has_command_flag = arg == "-c"
            || arg
                .strip_prefix('-')
                .filter(|flags| !flags.starts_with('-'))
                .is_some_and(|flags| flags.chars().any(|flag| flag == 'c'));
        if has_command_flag {
            return (index + 1 < tokens.len()).then_some(index + 1);
        }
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
    }

    #[test]
    fn preserves_complex_powershell_payload_as_opaque_text() {
        let command = r#""C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe" -Command 'rg -n "''^'"\s*//|"'^'"\s*#\[test\]|"'^'"\s*fn [a-zA-Z0-9_]+\" src/tui/shell/settings/prompts.rs; "'$global:LASTEXITCODE=0'"#;
        let payload = r#"rg -n "''^'"\s*//|"'^'"\s*#\[test\]|"'^'"\s*fn [a-zA-Z0-9_]+\" src/tui/shell/settings/prompts.rs; "'$global:LASTEXITCODE=0"#;

        assert_eq!(normalize_shell_command_display(command), payload);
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
            "powershell -EncodedCommand abc"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -File script.ps1"),
            "pwsh -File script.ps1"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -Command"),
            "pwsh -Command"
        );
        assert_eq!(
            normalize_shell_command_display("pwsh -Command 'unterminated"),
            "pwsh -Command 'unterminated"
        );
        assert_eq!(
            normalize_shell_command_display(r#"pwsh "-NoProfile -Command "cargo test""#),
            r#"pwsh "-NoProfile -Command "cargo test""#
        );
        assert_eq!(
            normalize_shell_command_display("pwsh unexpected -Command cargo test"),
            "pwsh unexpected -Command cargo test"
        );
        assert_eq!(
            command_display_from_value(&json!(["pwsh", "unexpected", "-Command", "cargo test"])),
            Some("pwsh unexpected -Command 'cargo test'".to_owned())
        );
        assert_eq!(
            command_display_from_fields(
                &json!({
                    "program": "pwsh",
                    "args": ["-File", "script.ps1"]
                }),
                &[]
            ),
            Some("pwsh -File script.ps1".to_owned())
        );
    }

    #[test]
    fn quotes_full_launch_commands() {
        assert_eq!(
            shell_quote_command_line(
                "opencode",
                &[
                    "run".to_owned(),
                    "--interactive".to_owned(),
                    "inspect changes".to_owned()
                ]
            ),
            "opencode run --interactive 'inspect changes'"
        );
    }
}
