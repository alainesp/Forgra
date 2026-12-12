use std::borrow::Cow;
use std::path::Path;

use serde_json::Value;

const MAX_UNWRAP_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KnownShell {
    PowerShell,
    Cmd,
    Posix,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommandSource {
    Explicit,
    Transcript,
}

pub(crate) fn normalize_shell_command_display(command: &str) -> String {
    unwrap_command(command, CommandSource::Explicit, MAX_UNWRAP_DEPTH)
        .unwrap_or_else(|| command.to_owned())
}

pub(crate) fn normalize_codex_shell_wrapper_lines(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let end = line.trim_end().len();
        let trimmed = line[..end].trim_start();
        let command = trimmed.strip_prefix("$ ").map_or(trimmed, str::trim_start);
        if let Some(payload) = unwrap_command(command, CommandSource::Transcript, MAX_UNWRAP_DEPTH)
        {
            normalized.push_str(&line[..end - command.len()]);
            normalized.push_str(&payload);
            normalized.push_str(&line[end..]);
        } else {
            normalized.push_str(line);
        }
    }
    normalized
}

fn unwrap_command(command: &str, source: CommandSource, depth: usize) -> Option<String> {
    if depth == 0 {
        return None;
    }
    let mut tail = command;
    let shell = known_shell_name(&take_word(&mut tail, None)?)?;
    if source == CommandSource::Transcript && depth == MAX_UNWRAP_DEPTH && shell == KnownShell::Cmd
    {
        return None;
    }
    let raw_args = tail;
    let escape = match (source, shell) {
        (CommandSource::Transcript, KnownShell::Posix) => Some('\\'),
        (CommandSource::Transcript, KnownShell::PowerShell) => Some('`'),
        _ => None,
    };
    let args = std::iter::from_fn(|| take_word(&mut tail, escape));
    if !consume_command_flag(shell, source, args) {
        // Explicit command records also feed auto-approval. Keep its PowerShell
        // fallback opaque, including script, encoded and unknown arguments.
        let raw_args = raw_args.trim();
        return (source == CommandSource::Explicit
            && shell == KnownShell::PowerShell
            && !raw_args.is_empty())
        .then(|| raw_args.to_owned());
    }

    let payload = match shell {
        KnownShell::PowerShell => Cow::Borrowed(powershell_payload(tail.trim(), source)?),
        KnownShell::Posix | KnownShell::Cmd => {
            let raw = tail;
            let first = take_word(&mut tail, escape)?;
            if tail.trim().is_empty() {
                first
            } else if shell == KnownShell::Cmd && balanced_quotes(tail, None) {
                Cow::Borrowed(raw.trim())
            } else {
                return None;
            }
        }
    };
    if payload.trim().is_empty() {
        return None;
    }
    Some(unwrap_command(&payload, source, depth - 1).unwrap_or_else(|| payload.into_owned()))
}

fn normalize_shell_command_display_words(words: &[String]) -> String {
    let Some(shell) = words.first().and_then(|word| known_shell_name(word)) else {
        return shell_words::join(words);
    };
    let args = &words[1..];
    let mut options = args.iter();
    if !consume_command_flag(shell, CommandSource::Explicit, &mut options) {
        return if shell == KnownShell::PowerShell && !args.is_empty() {
            shell_words::join(args)
        } else {
            shell_words::join(words)
        };
    }

    let payload = match options.as_slice() {
        [command] if !command.trim().is_empty() => Cow::Borrowed(command.as_str()),
        rest @ [_, _, ..] if shell != KnownShell::Posix => Cow::Owned(shell_words::join(rest)),
        _ => return shell_words::join(words),
    };
    unwrap_command(&payload, CommandSource::Explicit, MAX_UNWRAP_DEPTH - 1)
        .unwrap_or_else(|| payload.into_owned())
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

// Stop at the command flag so the caller can render the remaining raw text
// or structured arguments without re-lexing the payload.
fn consume_command_flag(
    shell: KnownShell,
    source: CommandSource,
    mut args: impl Iterator<Item = impl AsRef<str>>,
) -> bool {
    while let Some(arg) = args.next() {
        let arg = arg.as_ref();
        match shell {
            KnownShell::PowerShell => match arg.to_ascii_lowercase().as_str() {
                "-command" | "-c" => return true,
                "-configurationname" | "-custompipename" | "-executionpolicy" | "-inputformat"
                | "-outputformat" | "-settingsfile" | "-version" | "-windowstyle"
                | "-workingdirectory" => {
                    if args.next().is_none() {
                        return false;
                    }
                }
                "-interactive" | "-login" | "-mta" | "-noexit" | "-nologo" | "-noninteractive"
                | "-noprofile" | "-noprofileloadtime" | "-sta" => {}
                _ => return false,
            },
            KnownShell::Cmd => match arg.to_ascii_lowercase().as_str() {
                "/c" | "/k" => return true,
                "/d" | "/s" | "/q" | "/a" | "/u" | "/e:on" | "/e:off" | "/f:on" | "/f:off"
                | "/v:on" | "/v:off" => {}
                _ if source == CommandSource::Transcript => return false,
                _ => {}
            },
            KnownShell::Posix => {
                if matches!(arg, "--login" | "--noprofile" | "--norc") {
                    continue;
                }
                let Some(flags) = arg.strip_prefix('-') else {
                    return false;
                };
                if flags.is_empty() || !flags.bytes().all(|flag| matches!(flag, b'l' | b'c')) {
                    return false;
                }
                if flags.contains('c') {
                    return true;
                }
            }
        }
    }
    false
}

fn powershell_payload(payload: &str, source: CommandSource) -> Option<&str> {
    if let Some(quote @ ('\'' | '"')) = payload.chars().next()
        && let Some(inner) = payload[1..].strip_suffix(quote)
        && is_single_transport_quoted_payload(payload, quote, source)
    {
        return Some(inner);
    }
    (source == CommandSource::Explicit || balanced_quotes(payload, Some('`'))).then_some(payload)
}

fn is_single_transport_quoted_payload(payload: &str, quote: char, source: CommandSource) -> bool {
    let other_quote = if quote == '\'' { b'"' } else { b'\'' };
    let quote = quote as u8;
    let bytes = payload.as_bytes();
    let mut inside_other_quote = false;

    let mut chars = payload.char_indices().skip(1);
    while let Some((index, ch)) = chars.next() {
        if index == bytes.len() - 1 {
            return !inside_other_quote;
        }
        let byte = bytes[index];
        // A doubled delimiter or a backtick escape can consume the final
        // quote. In transcripts it must then have a separate terminator.
        if source == CommandSource::Transcript
            && ((quote == b'"' && ch == '`')
                || (!inside_other_quote && byte == quote && bytes[index + 1] == quote))
        {
            chars.next();
            continue;
        }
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
        if previous == other_quote || next == other_quote {
            continue;
        }
        if source == CommandSource::Transcript || (previous != quote && next != quote) {
            return false;
        }
    }

    false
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

fn balanced_quotes(text: &str, escape: Option<char>) -> bool {
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match quote {
            None | Some('"') if Some(ch) == escape => {
                if chars.next().is_none() {
                    return false;
                }
            }
            Some(active) if ch == active => quote = None,
            None if matches!(ch, '\'' | '"') => quote = Some(ch),
            _ => {}
        }
    }
    quote.is_none()
}

// Borrow plain words. Only transcript parsing interprets shell escapes.
fn take_word<'a>(tail: &mut &'a str, escape: Option<char>) -> Option<Cow<'a, str>> {
    let text = tail.trim_start();
    if text.is_empty() {
        return None;
    }
    let mut word = String::new();
    let mut start = 0;
    let mut end = text.len();
    let mut quote = None;
    let mut chars = text.char_indices();
    while let Some((index, ch)) = chars.next() {
        match quote {
            None if ch.is_whitespace() => {
                end = index;
                break;
            }
            None | Some('"') if Some(ch) == escape => {
                let (_, escaped) = chars.next()?;
                if ch == '\\' && quote.is_some() && !matches!(escaped, '$' | '`' | '"' | '\\') {
                    continue;
                }
            }
            Some(active) if ch == active => quote = None,
            None if matches!(ch, '\'' | '"') => quote = Some(ch),
            _ => continue,
        }
        word.push_str(&text[start..index]);
        start = index + 1;
    }
    if quote.is_some() {
        return None;
    }
    *tail = &text[end..];
    if start == 0 {
        Some(Cow::Borrowed(&text[..end]))
    } else {
        word.push_str(&text[start..end]);
        Some(Cow::Owned(word))
    }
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
        assert_eq!(normalize_codex_shell_wrapper_lines(command), payload);
        assert_eq!(
            normalize_codex_shell_wrapper_lines(inverse_command),
            inverse_payload
        );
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
    fn transcript_keeps_prose_scripts_and_incomplete_commands_verbatim() {
        for line in [
            "PowerShell is available on Windows.",
            "PowerShell -Command",
            "pwsh -NoProfile -c ''",
            "pwsh -Command \"  \"",
            "pwsh -Command 'unterminated",
            "pwsh -c Write-Output \"partial",
            "pwsh -c 'left' + 'partial",
            "pwsh -c 'echo hi''",
            "pwsh -c ''echo hi'",
            "pwsh -c \"echo hi\"\"",
            "pwsh -c \"echo hi`\"",
            "pwsh -c Write-Output \"hi`\"",
            "pwsh -c Write-Output `",
            "pwsh -WorkingDirectory 'partial -Command echo",
            "pwsh -WorkingDirectory \"partial`\" -Command echo",
            "pwsh -WorkingDirectory -Command echo",
            "pwsh -File script.ps1 -Command arg",
            "pwsh -f build.ps1",
            "pwsh ./build.ps1",
            "pwsh -EncodedCommand abc",
            "powershell.exe -enc abc",
            "pwsh -Unknown -c pwd",
            "bash -lc 'unfinished",
            r#"bash -lc "echo \"hi"#,
            r#"bash -lc "echo hi\""#,
            "sh -c ''",
            "cmd /C echo hello",
        ] {
            let text = format!("  {line} \r\n\t$ {line}\n{line}");
            assert_eq!(normalize_codex_shell_wrapper_lines(&text), text);
        }
    }

    #[test]
    fn transcript_handles_shell_escapes_without_changing_explicit_commands() {
        for (command, expected) in [
            ("pwsh -c 'echo it''s fine'", "echo it''s fine"),
            ("pwsh -c 'echo hi'''", "echo hi''"),
            ("pwsh -c \"echo `\"hi`\"\"", "echo `\"hi`\""),
            ("pwsh -c Write-Output `\"", "Write-Output `\""),
            (r#"bash -lc "echo \"hi\"""#, r#"echo "hi""#),
            (r#"sh -c 'echo \"hi'"#, r#"echo \"hi"#),
        ] {
            assert_eq!(normalize_codex_shell_wrapper_lines(command), expected);
        }
        assert_eq!(
            normalize_shell_command_display("pwsh -c 'echo hi''"),
            "echo hi'"
        );
        assert_eq!(
            normalize_shell_command_display(r#"bash -lc "echo \"hi"#),
            r#"echo \hi"#
        );
    }

    #[test]
    fn nested_cmd_requires_recognized_options_only_in_transcripts() {
        let command = "pwsh -Command 'cmd /Unknown /C echo test'";
        assert_eq!(
            normalize_codex_shell_wrapper_lines(command),
            "cmd /Unknown /C echo test"
        );
        assert_eq!(normalize_shell_command_display(command), "echo test");
        assert_eq!(
            normalize_codex_shell_wrapper_lines("pwsh -c 'cmd /d /S /C echo test'"),
            "echo test"
        );
    }

    #[test]
    fn transcript_shortens_only_complete_layers_of_nested_commands() {
        let text = concat!(
            "  $   pwsh -c git status --short  \r\n",
            "\tPowerShell -Command 'bash -lc \"cargo test\"'\n",
            "sh -c 'pwsh -File build.ps1'\r\n",
            "pwsh -c \"PowerShell is a shell\"\n",
            "pwsh -c 'cmd /C echo hi'\n",
            "bash -c pwd",
        );
        assert_eq!(
            normalize_codex_shell_wrapper_lines(text),
            "  $   git status --short  \r\n\tcargo test\npwsh -File build.ps1\r\nPowerShell is a shell\necho hi\npwd"
        );
        let deep = format!("{}pwd", "pwsh -c ".repeat(9));
        assert_eq!(normalize_codex_shell_wrapper_lines(&deep), "pwsh -c pwd");
    }

    #[test]
    fn powershell_options_consume_the_same_arguments_in_all_forms() {
        for (args, expected) in [
            (
                vec![
                    "-NoLogo",
                    "-WorkingDirectory",
                    "src lib",
                    "-C",
                    "git status",
                ],
                "git status",
            ),
            (
                vec!["-ExecutionPolicy", "-Command", "-NoProfile", "-c", "pwd"],
                "pwd",
            ),
            (vec!["-Version", "-c"], "-Version -c"),
            (vec!["-WindowStyle"], "-WindowStyle"),
            (vec!["-NoProfile", "-Command"], "pwsh -NoProfile -Command"),
            (vec!["-Unknown", "-c", "pwd"], "-Unknown -c pwd"),
            (vec!["-enc", "abc"], "-enc abc"),
            (vec!["-File", "build.ps1"], "-File build.ps1"),
        ] {
            let raw = format!("pwsh {}", shell_words::join(&args));
            assert_eq!(normalize_shell_command_display(&raw), expected);
            let program = json!({"program": "pwsh", "args": args});
            assert_eq!(
                command_display_from_fields(&program, &[]).as_deref(),
                Some(expected)
            );
            let words = std::iter::once("pwsh").chain(args).collect::<Vec<_>>();
            assert_eq!(
                command_display_from_value(&json!(words)).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn structured_powershell_preserves_argument_boundaries_and_literal_quotes() {
        for (args, expected) in [
            (
                json!(["-c", "echo", "two words", ""]),
                "echo 'two words' ''",
            ),
            (json!(["-c", "'quoted'"]), "'quoted'"),
            (json!(["-c", ""]), "pwsh -c ''"),
            (json!(["-c", "bash -lc 'git status'"]), "git status"),
        ] {
            let value = json!({"program": "pwsh", "args": args});
            assert_eq!(
                command_display_from_fields(&value, &[]).as_deref(),
                Some(expected)
            );
        }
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
