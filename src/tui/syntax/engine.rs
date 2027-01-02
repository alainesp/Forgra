use std::sync::OnceLock;

use camino::Utf8Path;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Color as SyntectColor, Style as SyntectStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::runtime_config::tui_document::ColorValue;

pub(crate) const SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT: usize = 8 * 1024;
const OBJECTIVE_C_SCAN_LINES: usize = 64;
const OBJECTIVE_C_MARKERS: &[&str] = &[
    "@interface",
    "@implementation",
    "@protocol",
    "@property",
    "@class",
    "@end",
    "#import",
    "NS_ASSUME_NONNULL_BEGIN",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TextStyle {
    pub(crate) fg: Option<ColorValue>,
}

impl TextStyle {
    pub(crate) const fn plain() -> Self {
        Self { fg: None }
    }

    pub(crate) const fn with_fg(color: ColorValue) -> Self {
        Self { fg: Some(color) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HighlightedSpan {
    pub(crate) text: String,
    pub(crate) style: TextStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HighlightedLine {
    pub(crate) spans: Vec<HighlightedSpan>,
}

pub(crate) fn highlight_lines_for_path(
    path: Option<&Utf8Path>,
    lines: &[String],
    light: bool,
) -> Vec<HighlightedLine> {
    let Some(syntax) = syntax_for_path_and_lines(path, lines) else {
        return plain_lines(lines);
    };
    highlight_with_syntax(syntax, lines, light)
}

pub(crate) fn highlight_lines_for_language(
    language: Option<&str>,
    lines: &[String],
    light: bool,
) -> Vec<HighlightedLine> {
    let Some(syntax) = syntax_for_language(language) else {
        return plain_lines(lines);
    };
    highlight_with_syntax(syntax, lines, light)
}

pub(crate) fn highlight_with_syntax(
    syntax: &SyntaxReference,
    lines: &[String],
    light: bool,
) -> Vec<HighlightedLine> {
    let mut highlighter = HighlightLines::new(syntax, syntax_theme(light));
    let mut line_buf = String::new();
    lines
        .iter()
        .map(|line| {
            if line.len() > SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT {
                return plain_line(line);
            }
            let appended_newline = !line.ends_with('\n');
            line_buf.clear();
            line_buf.push_str(line);
            if appended_newline {
                line_buf.push('\n');
            }
            match highlighter.highlight_line(&line_buf, syntax_set()) {
                Ok(ranges) => {
                    let mut spans = ranges
                        .into_iter()
                        .map(|(style, text)| HighlightedSpan {
                            text: text.to_owned(),
                            style: syntect_style(style),
                        })
                        .collect::<Vec<_>>();
                    if appended_newline {
                        strip_synthetic_newline(&mut spans);
                    }
                    HighlightedLine { spans }
                }
                Err(_) => plain_line(line),
            }
        })
        .collect()
}

fn strip_synthetic_newline(spans: &mut Vec<HighlightedSpan>) {
    while let Some(last) = spans.last_mut() {
        if last.text.is_empty() {
            spans.pop();
            continue;
        }
        if last.text.ends_with('\n') {
            last.text.pop();
            if last.text.is_empty() {
                spans.pop();
            }
        }
        break;
    }
}

fn plain_lines(lines: &[String]) -> Vec<HighlightedLine> {
    lines.iter().map(|line| plain_line(line)).collect()
}

fn plain_line(line: &str) -> HighlightedLine {
    HighlightedLine {
        spans: vec![HighlightedSpan {
            text: line.to_owned(),
            style: TextStyle::plain(),
        }],
    }
}

pub(crate) fn syntax_set() -> &'static SyntaxSet {
    static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAX_SET.get_or_init(two_face::syntax::extra_newlines)
}

pub(crate) fn syntax_theme(light: bool) -> &'static Theme {
    static THEME_SET: OnceLock<ThemeSet> = OnceLock::new();
    let themes = THEME_SET.get_or_init(ThemeSet::load_defaults);
    themes
        .themes
        .get(if light {
            "InspiredGitHub"
        } else {
            "base16-ocean.dark"
        })
        .or_else(|| themes.themes.values().next())
        .expect("syntect default themes are available")
}

pub(crate) fn is_plain_text(syntax: &SyntaxReference) -> bool {
    std::ptr::eq(syntax, syntax_set().find_syntax_plain_text()) || syntax.name == "Plain Text"
}

pub(crate) fn syntax_for_path_and_lines(
    path: Option<&Utf8Path>,
    lines: &[String],
) -> Option<&'static SyntaxReference> {
    if let Some(path) = path
        && let Some(syntax) = syntax_for_path(path, lines)
    {
        return (!is_plain_text(syntax)).then_some(syntax);
    }
    let mut first_line = lines.first()?.clone();
    if !first_line.ends_with('\n') {
        first_line.push('\n');
    }
    syntax_set()
        .find_syntax_by_first_line(&first_line)
        .filter(|syntax| !is_plain_text(syntax))
}

pub(crate) fn syntax_for_path(
    path: &Utf8Path,
    lines: &[String],
) -> Option<&'static SyntaxReference> {
    let file_name = path.file_name()?;
    let lower_name = file_name.to_ascii_lowercase();
    if let Some(syntax) = syntax_for_special_file_name(&lower_name) {
        return Some(syntax);
    }
    if let Some(syntax) = syntax_for_compound_suffix(&lower_name) {
        return Some(syntax);
    }
    if let Some(extension) = path.extension() {
        let extension = extension.to_ascii_lowercase();
        if let Some(syntax) = syntax_for_extension(&extension, lines) {
            return Some(syntax);
        }
    }
    syntax_set()
        .find_syntax_by_extension(file_name)
        .or_else(|| {
            path.extension()
                .and_then(|extension| syntax_set().find_syntax_by_extension(extension))
        })
}

fn syntax_for_special_file_name(lower_name: &str) -> Option<&'static SyntaxReference> {
    if lower_name == "dockerfile"
        || lower_name == "containerfile"
        || lower_name.starts_with("dockerfile.")
        || lower_name.starts_with("containerfile.")
    {
        return find_syntax_by_names(&["Dockerfile"]);
    }
    if lower_name == ".env" || lower_name.starts_with(".env.") {
        return find_syntax_by_names(&["DotENV", "Bourne Again Shell (bash)"]);
    }
    match lower_name {
        "cmakelists.txt" => find_syntax_by_names(&["CMake"]),
        "cargo.lock" => find_syntax_by_names(&["TOML"]),
        ".clang-format" | ".clang-tidy" => find_syntax_by_names(&["YAML"]),
        ".gitignore" | ".dockerignore" | ".ignore" | ".rgignore" => {
            find_syntax_by_names(&["Git Ignore"])
        }
        ".gitattributes" => find_syntax_by_names(&["Git Attributes"]),
        ".gitmodules" | ".gitconfig" => find_syntax_by_names(&["Git Config"]),
        ".editorconfig" | ".npmrc" => find_syntax_by_names(&["INI"]),
        "tsconfig.json" | "jsconfig.json" | ".prettierrc" | ".eslintrc" | ".babelrc"
        | "flake.lock" => find_syntax_by_names(&["JSON"]),
        "build" | "build.bazel" | "workspace" | "workspace.bazel" | "module.bazel" => {
            find_syntax_by_names(&["Starlark", "Python"])
        }
        "meson.build" | "meson_options.txt" | "meson.options" => {
            find_syntax_by_names(&["Meson", "Python"])
        }
        "justfile" | ".justfile" => find_syntax_by_names(&["Just", "Makefile"]),
        _ => None,
    }
}

fn syntax_for_compound_suffix(lower_name: &str) -> Option<&'static SyntaxReference> {
    if lower_name.ends_with(".d.ts")
        || lower_name.ends_with(".d.mts")
        || lower_name.ends_with(".d.cts")
    {
        return find_syntax_by_names(&["TypeScript"]);
    }
    if lower_name.ends_with(".cmake.in") {
        return find_syntax_by_names(&["CMake"]);
    }
    if lower_name.ends_with(".h.in") || lower_name.ends_with(".hpp.in") {
        return find_syntax_by_names(&["C++"]);
    }
    None
}

fn syntax_for_extension(extension: &str, lines: &[String]) -> Option<&'static SyntaxReference> {
    match extension {
        "h" => {
            if looks_like_objective_c(lines) {
                if looks_like_cpp(lines) {
                    find_syntax_by_names(&["Objective-C++"])
                } else {
                    find_syntax_by_names(&["Objective-C"])
                }
            } else {
                find_syntax_by_names(&["C++"])
            }
        }
        "s" | "asm" => find_syntax_by_names(&["x86_64 Assembly", "ARM Assembly"]),
        "ixx" | "cppm" | "cxxm" | "ccm" | "mpp" | "tpp" | "txx" | "tcc" | "inl" | "ipp" | "cu"
        | "cuh" | "ino" => find_syntax_by_names(&["C++"]),
        "mjs" | "cjs" => find_syntax_by_names(&["JavaScript", "JavaScript (Babel)"]),
        "mts" | "cts" => find_syntax_by_names(&["TypeScript"]),
        "jsx" => find_syntax_by_names(&["JSX", "JavaScript (Babel)", "JavaScript"]),
        "tsx" => find_syntax_by_names(&["TSX", "TypeScriptReact", "TypeScript"]),
        "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" => {
            find_syntax_by_names(&["JSONC", "JSON"])
        }
        "csproj" | "fsproj" | "vbproj" | "vcxproj" | "props" | "targets" | "xaml" | "axaml"
        | "nuspec" | "plist" | "resx" | "manifest" => find_syntax_by_names(&["XML"]),
        "bzl" | "bazel" => find_syntax_by_names(&["Starlark", "Python"]),
        "scss" => find_syntax_by_names(&["SCSS", "CSS"]),
        "sass" => find_syntax_by_names(&["Sass", "SCSS", "CSS"]),
        "less" => find_syntax_by_names(&["Less", "CSS"]),
        "wgsl" => find_syntax_by_names(&["WGSL", "GLSL", "C++"]),
        "hlsl" | "fx" | "metal" => find_syntax_by_names(&["HLSL", "Metal", "GLSL", "C++"]),
        "fs" | "fsi" | "fsx" => find_syntax_by_names(&["F#"]),
        "astro" => find_syntax_by_names(&["Astro", "HTML"]),
        "conf" => find_syntax_by_names(&["nginx", "INI"]),
        "ini" | "cfg" => find_syntax_by_names(&["INI"]),
        "toml" => find_syntax_by_names(&["TOML"]),
        "proto" => find_syntax_by_names(&["Protocol Buffer"]),
        "graphql" | "gql" => find_syntax_by_names(&["GraphQL"]),
        "tf" | "tfvars" | "hcl" => find_syntax_by_names(&["Terraform"]),
        "nix" => find_syntax_by_names(&["Nix"]),
        "kt" | "kts" => find_syntax_by_names(&["Kotlin"]),
        "swift" => find_syntax_by_names(&["Swift"]),
        "zig" => find_syntax_by_names(&["Zig"]),
        "dart" => find_syntax_by_names(&["Dart"]),
        "ex" | "exs" => find_syntax_by_names(&["Elixir"]),
        "ps1" | "psm1" | "psd1" => find_syntax_by_names(&["PowerShell"]),
        "vue" => find_syntax_by_names(&["Vue Component"]),
        "svelte" => find_syntax_by_names(&["Svelte"]),
        "glsl" | "vert" | "frag" => find_syntax_by_names(&["GLSL"]),
        "cmake" => find_syntax_by_names(&["CMake"]),
        "dockerfile" => find_syntax_by_names(&["Dockerfile"]),
        _ => None,
    }
}

fn looks_like_objective_c(lines: &[String]) -> bool {
    lines.iter().take(OBJECTIVE_C_SCAN_LINES).any(|line| {
        OBJECTIVE_C_MARKERS
            .iter()
            .any(|marker| line.contains(marker))
    })
}

fn looks_like_cpp(lines: &[String]) -> bool {
    lines.iter().take(OBJECTIVE_C_SCAN_LINES).any(|line| {
        ["namespace", "class", "template"]
            .iter()
            .any(|keyword| contains_keyword(line, keyword))
            || line.contains("::")
            || line.contains("std::")
    })
}

fn contains_keyword(line: &str, keyword: &str) -> bool {
    line.match_indices(keyword).any(|(start, _)| {
        let before = line[..start].chars().next_back();
        let after = line[start + keyword.len()..].chars().next();
        before != Some('@')
            && !before.is_some_and(|character| character.is_alphanumeric() || character == '_')
            && !after.is_some_and(|character| character.is_alphanumeric() || character == '_')
    })
}

pub(crate) fn syntax_for_language(language: Option<&str>) -> Option<&'static SyntaxReference> {
    let raw = language?.split_whitespace().next()?;
    let raw = raw.split(',').next()?;
    let token = raw.strip_prefix('.').unwrap_or(raw).trim();
    if token.is_empty() {
        return None;
    }
    let lower = token.to_ascii_lowercase();
    if matches!(lower.as_str(), "text" | "txt" | "plain" | "plaintext") {
        return None;
    }
    let syntax = match lower.as_str() {
        "c++" | "cpp" | "cxx" | "cc" | "hpp" | "hxx" | "h" => find_syntax_by_names(&["C++"]),
        "c" => find_syntax_by_names(&["C"]),
        "c#" | "csharp" | "cs" => find_syntax_by_names(&["C#"]),
        "f#" | "fsharp" | "fs" => find_syntax_by_names(&["F#"]),
        "ts" | "typescript" => find_syntax_by_names(&["TypeScript"]),
        "tsx" => find_syntax_by_names(&["TSX", "TypeScriptReact", "TypeScript"]),
        "js" | "javascript" | "mjs" | "cjs" => {
            find_syntax_by_names(&["JavaScript", "JavaScript (Babel)"])
        }
        "jsx" => find_syntax_by_names(&["JSX", "JavaScript (Babel)", "JavaScript"]),
        "sh" | "shell" | "bash" | "zsh" | "console" | "shellsession" => {
            find_syntax_by_names(&["Bourne Again Shell (bash)"])
        }
        "ps1" | "pwsh" | "powershell" => find_syntax_by_names(&["PowerShell"]),
        "bat" | "cmd" | "batch" | "dosbatch" => find_syntax_by_names(&["Batch File"]),
        "py" | "python" | "python3" | "py3" => find_syntax_by_names(&["Python"]),
        "rs" | "rust" => find_syntax_by_names(&["Rust"]),
        "rb" | "ruby" => find_syntax_by_names(&["Ruby"]),
        "kt" | "kotlin" => find_syntax_by_names(&["Kotlin"]),
        "yml" | "yaml" => find_syntax_by_names(&["YAML"]),
        "toml" => find_syntax_by_names(&["TOML"]),
        "jsonc" | "json5" | "jsonl" => find_syntax_by_names(&["JSONC", "JSON"]),
        "docker" | "dockerfile" => find_syntax_by_names(&["Dockerfile"]),
        "cmake" => find_syntax_by_names(&["CMake"]),
        "make" | "makefile" => find_syntax_by_names(&["Makefile"]),
        "proto" | "protobuf" => find_syntax_by_names(&["Protocol Buffer"]),
        "tf" | "terraform" | "hcl" => find_syntax_by_names(&["Terraform"]),
        "gql" | "graphql" => find_syntax_by_names(&["GraphQL"]),
        "objc" | "objective-c" => find_syntax_by_names(&["Objective-C"]),
        "objcpp" | "objective-c++" => find_syntax_by_names(&["Objective-C++"]),
        "asm" | "x86asm" | "nasm" => find_syntax_by_names(&["x86_64 Assembly", "ARM Assembly"]),
        "ini" | "cfg" | "conf" => find_syntax_by_names(&["INI"]),
        "env" | "dotenv" => find_syntax_by_names(&["DotENV"]),
        "diff" | "patch" => find_syntax_by_names(&["Diff"]),
        _ => None,
    };
    syntax
        .or_else(|| syntax_set().find_syntax_by_token(token))
        .or_else(|| syntax_set().find_syntax_by_token(&lower))
        .filter(|syntax| !is_plain_text(syntax))
}

pub(crate) fn find_syntax_by_names(names: &[&str]) -> Option<&'static SyntaxReference> {
    names
        .iter()
        .find_map(|name| syntax_set().find_syntax_by_name(name))
}

fn syntect_style(style: SyntectStyle) -> TextStyle {
    TextStyle::with_fg(syntect_color(style.foreground))
}

fn syntect_color(color: SyntectColor) -> ColorValue {
    ColorValue::Rgb(color.r, color.g, color.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(source: &str) -> Vec<String> {
        source.lines().map(str::to_owned).collect()
    }

    fn distinct_fg(lines: &[HighlightedLine]) -> Vec<ColorValue> {
        let mut colors = Vec::new();
        for span in lines.iter().flat_map(|line| &line.spans) {
            if let Some(fg) = span.style.fg
                && !colors.contains(&fg)
            {
                colors.push(fg);
            }
        }
        colors
    }

    fn line_colors(lines: &[HighlightedLine], index: usize) -> Vec<ColorValue> {
        let mut colors = Vec::new();
        for span in &lines[index].spans {
            if let Some(fg) = span.style.fg
                && !colors.contains(&fg)
            {
                colors.push(fg);
            }
        }
        colors
    }

    fn assert_syntax_colors(path: &str, source: &str) {
        let lines = lines_of(source);
        let syntax = syntax_for_path_and_lines(Some(Utf8Path::new(path)), &lines)
            .unwrap_or_else(|| panic!("{path}: no syntax resolved"));
        assert!(!is_plain_text(syntax), "{path}: resolved to Plain Text");
        let highlighted = highlight_lines_for_path(Some(Utf8Path::new(path)), &lines, false);
        assert_eq!(highlighted.len(), lines.len(), "{path}: line count changed");
        for (line, highlighted_line) in lines.iter().zip(&highlighted) {
            let joined = highlighted_line
                .spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>();
            assert_eq!(&joined, line, "{path}: spans changed line bytes");
        }
        let colors = distinct_fg(&highlighted);
        assert!(
            colors.len() >= 2,
            "{path} ({}) produced only {colors:?} foreground colors\nhighlighted={highlighted:?}",
            syntax.name
        );
    }

    fn syntax_name(path: &str, source: &str) -> String {
        let lines = lines_of(source);
        syntax_for_path_and_lines(Some(Utf8Path::new(path)), &lines)
            .unwrap_or_else(|| panic!("{path}: no syntax resolved"))
            .name
            .clone()
    }

    fn assert_prefix_does_not_trap_highlighting(
        path: &str,
        prefix: &str,
        code: &str,
        comment_index: usize,
        code_index: usize,
    ) {
        let source = format!("{prefix}{code}");
        let lines = lines_of(&source);
        let highlighted = highlight_lines_for_path(Some(Utf8Path::new(path)), &lines, false);
        let comment_colors = line_colors(&highlighted, comment_index);
        let code_colors = line_colors(&highlighted, code_index);
        assert!(
            code_colors
                .iter()
                .any(|color| !comment_colors.contains(color)),
            "{path}: line after prefix stayed in comment/preprocessor color {comment_colors:?}\nhighlighted={highlighted:?}"
        );
        assert!(
            distinct_fg(&highlighted).len() >= 3,
            "{path}: expected multiple syntax colors after prefix: {highlighted:?}"
        );
    }

    #[test]
    fn newline_mode_keeps_cpp_highlighting_after_preprocessor_and_comments() {
        assert_prefix_does_not_trap_highlighting(
            "widget.cpp",
            "#pragma once\n#include <iostream>\n// comment\n",
            "namespace demo {\nclass Widget {\npublic:\n    int value() const { return 42; }\n    std::string name = \"widget\";\n};\n}\n",
            2,
            3,
        );
        assert_prefix_does_not_trap_highlighting(
            "widget.hpp",
            "#pragma once\n// comment\n",
            "template <typename T>\nclass Holder {\npublic:\n    T value = 42;\n};\n",
            1,
            2,
        );
    }

    #[test]
    fn newline_mode_keeps_c_highlighting_after_include() {
        assert_prefix_does_not_trap_highlighting(
            "main.c",
            "#include <stdio.h>\n// comment\n",
            "int main(void) {\n    const char *message = \"hello\";\n    return 42;\n}\n",
            1,
            2,
        );
    }

    #[test]
    fn newline_mode_keeps_python_highlighting_after_comment() {
        assert_prefix_does_not_trap_highlighting(
            "main.py",
            "# comment\n",
            "def greet(name):\n    return f\"hi {name} {42}\"\n",
            0,
            1,
        );
    }

    #[test]
    fn newline_mode_keeps_javascript_highlighting_after_comment() {
        assert_prefix_does_not_trap_highlighting(
            "main.js",
            "// comment\n",
            "function add(a, b) {\n    const label = \"sum\";\n    return a + b + 42;\n}\n",
            0,
            1,
        );
    }

    #[test]
    fn newline_mode_keeps_go_highlighting_after_comment() {
        assert_prefix_does_not_trap_highlighting(
            "main.go",
            "// comment\n",
            "package main\nfunc main() {\n    x := 42\n    _ = \"hi\"\n}\n",
            0,
            1,
        );
    }

    #[test]
    fn newline_mode_keeps_bash_highlighting_after_comment() {
        assert_prefix_does_not_trap_highlighting(
            "script.sh",
            "# comment\n",
            "greet() {\n    local name=\"$1\"\n    echo \"hi $name\"\n}\n",
            0,
            1,
        );
    }

    #[test]
    fn common_source_files_resolve_and_highlight() {
        let cpp =
            "#include <iostream>\nnamespace demo {\nclass Widget { public: int value = 42; };\n}\n";
        let c = "#include <stdio.h>\nint main(void) { const char *s = \"hi\"; return 42; }\n";
        let js = "// comment\nfunction add(a, b) { return a + 42; }\nconst s = \"hi\";\n";
        let ts = "interface User { name: string; }\nfunction greet(u: User): string { return \"hi \" + u.name; }\n";
        let xml = "<?xml version=\"1.0\"?>\n<Project><ItemGroup><PackageReference Include=\"x\" Version=\"1.0\" /></ItemGroup></Project>\n";
        let yaml = "name: demo\nitems:\n  - one\n  - 42\nenabled: true\n";
        let toml = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        let shell = "# comment\ngreet() { local name=\"$1\"; echo \"hi $name\"; }\n";
        let assembly = "section .text\nglobal _start\n_start:\n    mov rax, 60\n    syscall\n";
        let cases = [
            ("file.cpp", cpp),
            ("file.cc", cpp),
            ("file.cxx", cpp),
            ("file.hpp", cpp),
            ("file.hxx", cpp),
            ("file.hh", cpp),
            ("widget.h", cpp),
            ("main.c", c),
            ("file.ixx", cpp),
            ("file.cppm", cpp),
            ("file.cu", cpp),
            ("file.cuh", cpp),
            ("file.tpp", cpp),
            ("main.js", js),
            (
                "file.jsx",
                "// comment\nconst el = <div className=\"x\">{value + 42}</div>;\n",
            ),
            ("file.mjs", js),
            ("file.cjs", js),
            ("main.ts", ts),
            (
                "file.tsx",
                "// comment\ninterface Props { name: string; }\nconst App = (p: Props) => <div>{p.name}</div>;\n",
            ),
            ("file.mts", ts),
            ("file.cts", ts),
            ("types.d.ts", "declare interface User { name: string; }\n"),
            (
                "file.html",
                "<!DOCTYPE html>\n<html><head><style>body { color: red; }</style></head><body><div class=\"x\">Hello</div><script>const x = 42;</script></body></html>\n",
            ),
            (
                "file.css",
                "/* comment */\nbody { color: red; margin: 0; }\n",
            ),
            (
                "file.scss",
                "$color: red;\n.btn { color: $color; &:hover { color: blue; } }\n",
            ),
            ("theme.sass", "$color: red\n.btn\n  color: $color\n"),
            ("file.less", "@color: red;\n.btn { color: @color; }\n"),
            (
                "file.vue",
                "<template><div>{{ msg }}</div></template>\n<script>export default { data() { return { msg: \"hi\" }; } }</script>\n",
            ),
            (
                "file.svelte",
                "<script>let name = \"world\";</script>\n<h1>Hello {name}</h1>\n",
            ),
            (
                "file.astro",
                "---\nconst title = \"demo\";\n---\n<h1 class=\"x\">{title}</h1>\n",
            ),
            (
                "main.rs",
                "fn main() { let x: i32 = 42; println!(\"hi {x}\"); }\n",
            ),
            (
                "main.go",
                "package main\nfunc main() { x := 42; _ = \"hi\" }\n",
            ),
            (
                "main.py",
                "# comment\ndef greet(name):\n    return f\"hi {name}\"\n",
            ),
            (
                "Main.java",
                "class Main { public static void main(String[] args) { int x = 42; } }\n",
            ),
            (
                "file.kt",
                "fun main() { val x: Int = 42; println(\"hi $x\") }\n",
            ),
            (
                "file.kts",
                "val x = 42\nfun greet(name: String) = \"hi $name\"\n",
            ),
            (
                "Program.cs",
                "class Program { static void Main() { int x = 42; string s = \"hi\"; } }\n",
            ),
            (
                "Program.fs",
                "let greet name = printfn \"hi %s\" name\nlet x = 42\n",
            ),
            (
                "main.swift",
                "func greet(name: String) -> String { return \"hi \\(name)\" }\nlet x = 42\n",
            ),
            (
                "main.zig",
                "const std = @import(\"std\");\npub fn main() void { var x: u32 = 42; }\n",
            ),
            (
                "main.dart",
                "void main() { var x = 42; print(\"hi $x\"); }\n",
            ),
            (
                "main.rb",
                "def greet(name)\n  \"hi #{name}\"\nend\nx = 42\n",
            ),
            (
                "index.php",
                "<?php\nfunction greet($name) { return \"hi $name\"; }\n$x = 42;\n",
            ),
            (
                "demo.ex",
                "defmodule Demo do\n  def greet(name), do: \"hi #{name}\"\nend\n",
            ),
            (
                "demo.exs",
                "defmodule Demo do\n  def greet(name), do: \"hi #{name}\"\nend\nx = 42\n",
            ),
            (
                "main.lua",
                "local function greet(name)\n  return \"hi \" .. name\nend\nlocal x = 42\n",
            ),
            ("file.sh", shell),
            ("file.bash", shell),
            ("file.zsh", shell),
            (
                "script.ps1",
                "# comment\nfunction Greet($name) { Write-Output \"hi $name\" }\n$x = 42\n",
            ),
            (
                "script.bat",
                "@echo off\nset NAME=world\necho Hello %NAME%\nif exist foo.txt del foo.txt\n",
            ),
            (
                "CMakeLists.txt",
                "cmake_minimum_required(VERSION 3.20)\nproject(demo)\nadd_executable(app main.cpp)\nset(CMAKE_CXX_STANDARD 20)\n",
            ),
            (
                "module.cmake",
                "function(configure_target target)\n  target_compile_features(${target} PRIVATE cxx_std_20)\nendfunction()\n",
            ),
            (
                "Dockerfile",
                "FROM rust:1.80 AS builder\nRUN cargo build --release\nCOPY . /app\nWORKDIR /app\nCMD [\"/app/demo\"]\n",
            ),
            (
                "Dockerfile.dev",
                "FROM rust:1.80\nRUN cargo build --release\nCOPY . /app\n",
            ),
            (
                "Makefile",
                "CC := gcc\nall: app\napp: main.c\n\t$(CC) -o app main.c\n",
            ),
            ("Cargo.toml", toml),
            (
                "Cargo.lock",
                "[[package]]\nname = \"demo\"\nversion = \"0.1.0\"\n",
            ),
            ("config.toml", toml),
            ("config.yaml", yaml),
            ("config.yml", yaml),
            (
                "data.json",
                "{\"name\": \"demo\", \"count\": 42, \"enabled\": true}\n",
            ),
            (
                "data.jsonc",
                "// comment\n{\"name\": \"demo\", \"count\": 42}\n",
            ),
            ("data.json5", "// comment\n{name: 'demo', count: 42}\n"),
            ("data.xml", xml),
            ("app.csproj", xml),
            (
                "app.xaml",
                "<Window><Grid><TextBlock Text=\"Hello\" /></Grid></Window>\n",
            ),
            (
                "config.ini",
                "[section]\nname = demo\ncount = 42\n; comment\n",
            ),
            (
                ".env",
                "# comment\nDATABASE_URL=postgres://localhost/db\nPORT=5432\nDEBUG=true\n",
            ),
            (
                ".env.local",
                "# comment\nDATABASE_URL=postgres://localhost/db\nPORT=5432\n",
            ),
            (".gitignore", "# comment\n*.log\nbuild/\n!keep.txt\n"),
            (
                ".clang-format",
                "BasedOnStyle: LLVM\nIndentWidth: 2\nColumnLimit: 100\n",
            ),
            (
                "schema.sql",
                "SELECT id, name FROM users WHERE active = 1 AND name = 'demo';\n",
            ),
            (
                "schema.graphql",
                "query User($id: ID!) { user(id: $id) { name email } }\n",
            ),
            (
                "schema.proto",
                "syntax = \"proto3\";\nmessage User { string name = 1; int32 age = 2; }\n",
            ),
            (
                "main.tf",
                "resource \"aws_instance\" \"web\" {\n  ami = \"ami-123\"\n  count = 2\n}\n",
            ),
            (
                "config.hcl",
                "resource \"aws_instance\" \"web\" {\n  ami = \"ami-123\"\n  count = 2\n}\n",
            ),
            (
                "default.nix",
                "{ pkgs ? import <nixpkgs> {} }:\npkgs.mkShell { buildInputs = [ pkgs.rustc ]; }\n",
            ),
            (
                "shader.glsl",
                "#version 330 core\nuniform vec3 color;\nvoid main() { gl_FragColor = vec4(color, 1.0); }\n",
            ),
            (
                "shader.wgsl",
                "struct VertexOutput { @builtin(position) pos: vec4<f32> };\n@vertex fn vs_main() -> VertexOutput { var out: VertexOutput; return out; }\n",
            ),
            (
                "shader.hlsl",
                "float4 main(float2 uv) : SV_Target { return float4(uv, 0.0, 1.0); }\n",
            ),
            ("boot.s", assembly),
            ("boot.S", assembly),
            ("boot.asm", assembly),
            (
                "README.md",
                "# Title\n\nSome **bold** and `code` plus [link](https://example.com).\n",
            ),
        ];
        for (path, source) in cases {
            assert_syntax_colors(path, source);
        }
    }

    #[test]
    fn extensionless_files_use_first_line_detection() {
        for (first_line, code, expected) in [
            ("#!/usr/bin/env python3", "print(\"hi\")", "Python"),
            ("#!/bin/bash", "echo \"hi\"", "Bourne Again Shell (bash)"),
        ] {
            let lines = vec![first_line.to_owned(), code.to_owned()];
            let syntax = syntax_for_path_and_lines(Some(Utf8Path::new("script")), &lines)
                .expect("shebang syntax");
            assert_eq!(syntax.name, expected);
            let highlighted =
                highlight_lines_for_path(Some(Utf8Path::new("script")), &lines, false);
            assert!(
                distinct_fg(&highlighted).len() >= 2,
                "{first_line}: {highlighted:?}"
            );
        }
    }

    #[test]
    fn special_file_names_and_compound_suffixes_resolve() {
        let source = "name = 1\n";
        for (name, expected) in [
            ("CMakeLists.txt", "CMake"),
            ("cmakelists.txt", "CMake"),
            ("Dockerfile", "Dockerfile"),
            ("Dockerfile.dev", "Dockerfile"),
            ("Containerfile", "Dockerfile"),
            ("Cargo.toml", "TOML"),
            ("Cargo.lock", "TOML"),
            (".env", "DotENV"),
            (".env.local", "DotENV"),
            (".clang-format", "YAML"),
            (".clang-tidy", "YAML"),
            (".gitignore", "Git Ignore"),
            (".gitattributes", "Git Attributes"),
            (".gitmodules", "Git Config"),
            (".dockerignore", "Git Ignore"),
            (".ignore", "Git Ignore"),
            (".rgignore", "Git Ignore"),
            (".editorconfig", "INI"),
            (".gitconfig", "Git Config"),
            (".npmrc", "INI"),
            ("tsconfig.json", "JSON"),
            ("jsconfig.json", "JSON"),
            (".prettierrc", "JSON"),
            (".eslintrc", "JSON"),
            (".babelrc", "JSON"),
            ("flake.lock", "JSON"),
            ("BUILD", "Python"),
            ("BUILD.bazel", "Python"),
            ("WORKSPACE", "Python"),
            ("WORKSPACE.bazel", "Python"),
            ("MODULE.bazel", "Python"),
            ("meson.build", "Python"),
            ("meson_options.txt", "Python"),
            ("meson.options", "Python"),
            ("Justfile", "Makefile"),
            (".justfile", "Makefile"),
            ("types.d.ts", "TypeScript"),
            ("types.d.mts", "TypeScript"),
            ("types.d.cts", "TypeScript"),
            ("rules.cmake.in", "CMake"),
            ("config.h.in", "C++"),
            ("config.hpp.in", "C++"),
        ] {
            assert_eq!(syntax_name(name, source), expected, "{name}");
        }
    }

    #[test]
    fn ambiguous_extensions_disambiguate_by_content() {
        let cpp_header =
            "#pragma once\nnamespace demo {\nclass Widget { public: int value = 42; };\n}\n";
        assert_eq!(syntax_name("widget.h", cpp_header), "C++");
        assert_syntax_colors("widget.h", cpp_header);

        let objc_header = "#import <Foundation/Foundation.h>\n@interface Widget : NSObject\n@property(nonatomic) int value;\n@end\n";
        assert_eq!(syntax_name("widget.h", objc_header), "Objective-C");
        assert_syntax_colors("widget.h", objc_header);

        let objcxx_header = "#import <Foundation/Foundation.h>\nnamespace demo {\nclass Widget : public NSObject {};\n}\n";
        assert_eq!(syntax_name("widget.h", objcxx_header), "Objective-C++");

        let assembly = "section .text\nglobal _start\n_start:\n    mov rax, 60\n    syscall\n";
        for path in ["boot.s", "boot.S", "boot.asm"] {
            let name = syntax_name(path, assembly);
            assert!(name.contains("Assembly"), "{path} resolved to {name}");
            assert_ne!(name, "R");
            assert_syntax_colors(path, assembly);
        }

        let sass = "$color: red\n.btn\n  color: $color\n";
        assert_eq!(syntax_name("theme.sass", sass), "Sass");
        assert_ne!(syntax_name("theme.sass", sass), "Ruby Haml");

        let cmake = "cmake_minimum_required(VERSION 3.20)\nproject(demo)\n";
        assert_eq!(syntax_name("CMakeLists.txt", cmake), "CMake");
        assert_ne!(syntax_name("CMakeLists.txt", cmake), "Plain Text");

        let fsharp = "let greet name = printfn \"hi %s\" name\nlet x = 42\n";
        assert_eq!(syntax_name("Program.fs", fsharp), "F#");
    }

    #[test]
    fn markdown_fence_aliases_resolve() {
        for (token, expected) in [
            ("cpp", "C++"),
            ("c++", "C++"),
            (".python", "Python"),
            ("ts", "TypeScript"),
            ("tsx", "TypeScriptReact"),
            ("jsx", "JavaScript (Babel)"),
            ("toml", "TOML"),
            ("cmake", "CMake"),
            ("dockerfile", "Dockerfile"),
            ("powershell", "PowerShell"),
            ("pwsh", "PowerShell"),
            ("ps1", "PowerShell"),
            ("shell", "Bourne Again Shell (bash)"),
            ("bash", "Bourne Again Shell (bash)"),
            ("sh", "Bourne Again Shell (bash)"),
            ("csharp", "C#"),
            ("c#", "C#"),
            ("fsharp", "F#"),
            ("kotlin", "Kotlin"),
            ("swift", "Swift"),
            ("zig", "Zig"),
            ("rust,no_run", "Rust"),
        ] {
            let syntax = syntax_for_language(Some(token))
                .unwrap_or_else(|| panic!("fence token {token:?} did not resolve"));
            assert_eq!(syntax.name, expected, "fence token {token:?}");
        }
        for token in ["plaintext", "text", "txt", "plain"] {
            assert!(syntax_for_language(Some(token)).is_none(), "{token}");
            let highlighted =
                highlight_lines_for_language(Some(token), &["fn main() {}".into()], false);
            assert_eq!(highlighted.len(), 1);
            assert_eq!(
                highlighted[0].spans,
                vec![HighlightedSpan {
                    text: "fn main() {}".to_owned(),
                    style: TextStyle::plain(),
                }]
            );
        }
    }

    #[test]
    fn highlighted_spans_preserve_source_bytes_exactly() {
        let lines = vec![
            "fn main() {".to_owned(),
            String::new(),
            "\tlet x = \"héllo 世界\";\r".to_owned(),
            "    // comment".to_owned(),
            "let y = 1;\r\n".to_owned(),
            "}".to_owned(),
            ".long.unicode.雪".to_owned(),
        ];
        let highlighted = highlight_lines_for_path(Some(Utf8Path::new("sample.rs")), &lines, false);
        assert_eq!(highlighted.len(), lines.len());
        assert!(highlighted[1].spans.is_empty());
        for (line, highlighted_line) in lines.iter().zip(&highlighted) {
            let reconstructed = highlighted_line
                .spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>();
            assert_eq!(&reconstructed, line);
        }
    }

    #[test]
    fn oversized_lines_fall_back_to_plain_text() {
        let long = format!(
            "int value = {}; // {}",
            "9".repeat(SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT + 1),
            "x".repeat(16)
        );
        assert!(long.len() > SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT);
        let lines = vec!["int value = 42;".to_owned(), long.clone()];
        let highlighted = highlight_lines_for_path(Some(Utf8Path::new("sample.cpp")), &lines, true);
        assert_eq!(highlighted.len(), 2);
        let short_colors = distinct_fg(&highlighted[..1]);
        assert!(
            short_colors.len() >= 2,
            "short line should remain highlighted: {:?}",
            highlighted[0]
        );
        assert!(
            short_colors
                .iter()
                .all(|color| matches!(color, ColorValue::Rgb(_, _, _))),
            "highlighted tokens should emit RGB colors: {short_colors:?}"
        );
        assert_eq!(
            highlighted[1].spans,
            vec![HighlightedSpan {
                text: long,
                style: TextStyle::plain(),
            }]
        );
    }

    #[test]
    fn plain_text_and_unknown_files_emit_plain_spans() {
        for light in [false, true] {
            for path in ["notes.txt", "mystery.unknown"] {
                let lines = vec![
                    "class Example { int value = 42; }".to_owned(),
                    String::new(),
                ];
                assert!(
                    syntax_for_path_and_lines(Some(Utf8Path::new(path)), &lines).is_none(),
                    "{path} should resolve to plain text"
                );
                let highlighted =
                    highlight_lines_for_path(Some(Utf8Path::new(path)), &lines, light);
                assert_eq!(highlighted.len(), 2);
                assert_eq!(
                    highlighted[0].spans,
                    vec![HighlightedSpan {
                        text: lines[0].clone(),
                        style: TextStyle::plain(),
                    }]
                );
                assert_eq!(
                    highlighted[1].spans,
                    vec![HighlightedSpan {
                        text: String::new(),
                        style: TextStyle::plain(),
                    }]
                );
            }
        }
    }

    #[test]
    fn light_and_dark_themes_produce_distinct_token_colors() {
        let lines = lines_of("namespace demo {\nclass Widget { public: int value = 42; };\n}\n");
        let light_lang = highlight_lines_for_language(Some("cpp"), &lines, true);
        let dark_lang = highlight_lines_for_language(Some("cpp"), &lines, false);
        assert_ne!(distinct_fg(&light_lang), distinct_fg(&dark_lang));

        let light_path = highlight_lines_for_path(Some(Utf8Path::new("widget.cpp")), &lines, true);
        let dark_path = highlight_lines_for_path(Some(Utf8Path::new("widget.cpp")), &lines, false);
        assert_ne!(distinct_fg(&light_path), distinct_fg(&dark_path));

        let plain_light = highlight_lines_for_language(Some("text"), &lines, true);
        assert_eq!(plain_light[0].spans[0].style, TextStyle::plain());
    }
}
