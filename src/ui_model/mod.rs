//! Frontend-agnostic presentation primitives and theme specifications.
//!
//! This module defines style, rich text, and theme data models shared across
//! workspace logic and UI frontends. It deliberately stays free of terminal
//! backend crates (`ratatui`, `crossterm`, `tui_term`) and reuses the canonical
//! color/theme types from [`crate::runtime_config::tui_document`].

pub(crate) mod style;
pub(crate) mod text;
pub(crate) mod theme;

pub(crate) use crate::runtime_config::tui_document::{ColorToken, ColorValue, ThemeId};

pub(crate) use self::style::{SemanticTone, TextModifiers, TextStyle};
pub(crate) use self::text::{StyledLine, StyledSpan, StyledText};
pub(crate) use self::theme::{DiffTint, ReviewFocusColorsSpec, ThemeSpec};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    fn forbidden_crates() -> [String; 3] {
        [
            ["rata", "tui"].concat(),
            ["cross", "term"].concat(),
            ["tui_", "term"].concat(),
        ]
    }

    fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", dir.display()))
            .map(|entry| {
                entry
                    .unwrap_or_else(|error| {
                        panic!("failed to read entry in {}: {error}", dir.display())
                    })
                    .path()
            })
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect_rust_files(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    /// Strip Rust line (`//`) and nested block (`/* ... */`) comments while
    /// preserving line numbers and respecting string, raw-string, and char literals.
    fn strip_rust_comments(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = String::with_capacity(source.len());
        let mut i = 0;

        while i < bytes.len() {
            if let Some((prefix_len, hashes)) = raw_string_start(bytes, i) {
                let start = i;
                i += prefix_len;
                while i < bytes.len() {
                    if bytes[i] == b'"'
                        && bytes.len().saturating_sub(i + 1) >= hashes
                        && bytes[i + 1..i + 1 + hashes].iter().all(|&b| b == b'#')
                    {
                        i += 1 + hashes;
                        break;
                    }
                    i += 1;
                }
                out.push_str(&source[start..i]);
                continue;
            }

            if bytes[i] == b'"'
                || (matches!(bytes[i], b'b' | b'c') && bytes.get(i + 1) == Some(&b'"'))
            {
                let start = i;
                if matches!(bytes[i], b'b' | b'c') {
                    i += 1;
                }
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                out.push_str(&source[start..i]);
                continue;
            }

            if bytes[i] == b'\''
                && let Some(end) = char_literal_end(source, i)
            {
                out.push_str(&source[i..end]);
                i = end;
                continue;
            }

            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }

            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                i += 2;
                let mut depth = 1usize;
                out.push(' ');
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        if bytes[i] == b'\n' {
                            out.push('\n');
                        }
                        i += 1;
                    }
                }
                continue;
            }

            let ch = source[i..].chars().next().expect("valid UTF-8 boundary");
            out.push(ch);
            i += ch.len_utf8();
        }

        out
    }

    fn raw_string_start(bytes: &[u8], idx: usize) -> Option<(usize, usize)> {
        if idx > 0 {
            let prev = bytes[idx - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                return None;
            }
        }
        let mut cursor = idx;
        if matches!(bytes.get(cursor), Some(b'b' | b'c')) {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'r') {
            return None;
        }
        cursor += 1;
        let mut hashes = 0usize;
        while bytes.get(cursor) == Some(&b'#') {
            hashes += 1;
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'"') {
            Some((cursor - idx + 1, hashes))
        } else {
            None
        }
    }

    fn char_literal_end(source: &str, idx: usize) -> Option<usize> {
        let rest = &source[idx + 1..];
        let mut chars = rest.char_indices();
        let (_, first) = chars.next()?;
        if first == '\\' {
            let (_, escaped) = chars.next()?;
            if escaped == '\n' {
                return None;
            }
            for (offset, ch) in chars {
                if ch == '\'' {
                    return Some(idx + 1 + offset + 1);
                }
                if ch == '\n' {
                    return None;
                }
            }
            None
        } else if first != '\'' && first != '\n' {
            let (next_offset, next_ch) = chars.next()?;
            (next_ch == '\'').then_some(idx + 1 + next_offset + 1)
        } else {
            None
        }
    }

    fn find_forbidden_crate_references(source: &str, forbidden: &[String]) -> Vec<(usize, String)> {
        let stripped = strip_rust_comments(source);
        let mut violations = Vec::new();
        for (line_idx, line) in stripped.lines().enumerate() {
            for token in line.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
                if forbidden.iter().any(|name| name == token) {
                    violations.push((line_idx + 1, line.trim().to_owned()));
                    break;
                }
            }
        }
        violations
    }

    #[test]
    fn ui_model_and_workspace_have_zero_tui_crate_imports() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let forbidden = forbidden_crates();
        let mut files = Vec::new();
        for dir in ["src/ui_model", "src/workspace"] {
            let root = manifest_dir.join(dir);
            let before = files.len();
            collect_rust_files(&root, &mut files);
            assert!(
                files.len() > before,
                "expected at least one .rs file under {}",
                root.display()
            );
        }

        let mut violations = Vec::new();
        for path in files {
            let contents = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
            for (line_no, snippet) in find_forbidden_crate_references(&contents, &forbidden) {
                violations.push(format!("{}:{}: {}", path.display(), line_no, snippet));
            }
        }
        assert!(
            violations.is_empty(),
            "forbidden TUI crate references found:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn forbidden_crate_scanner_ignores_comments_and_catches_code() {
        let forbidden = forbidden_crates();
        let sample_clean = format!(
            "//! No {0}, {1}, or {2} here.\n/* nested /* {0}::style::Style */ {1} */\nconst QUOTE: char = '\\'';\nconst NOTE: &str = \"clean\";\n",
            forbidden[0], forbidden[1], forbidden[2]
        );
        assert!(find_forbidden_crate_references(&sample_clean, &forbidden).is_empty());

        let sample_use = format!("use {}::style::Color;\n", forbidden[0]);
        assert_eq!(
            find_forbidden_crate_references(&sample_use, &forbidden).len(),
            1
        );

        let sample_extern = format!("extern crate {};\n", forbidden[1]);
        assert_eq!(
            find_forbidden_crate_references(&sample_extern, &forbidden).len(),
            1
        );

        let sample_path = format!("type Term = {}::widget::PseudoTerminal;\n", forbidden[2]);
        assert_eq!(
            find_forbidden_crate_references(&sample_path, &forbidden).len(),
            1
        );
    }
}
