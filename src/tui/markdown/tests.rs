use std::fmt::Write as _;

use ratatui::style::Color;
use ratatui::text::Text;

use super::mermaid::{COMPLEX_FLOWCHART_STATEMENT_THRESHOLD, mermaid_render_options};
use super::*;

#[test]
fn markdown_path_detection_is_extension_based() {
    assert!(is_markdown_path(Utf8Path::new("README.md")));
    assert!(is_markdown_path(Utf8Path::new("notes.markdown")));
    assert!(is_markdown_path(Utf8Path::new("NOTES.MD")));
    assert!(!is_markdown_path(Utf8Path::new("README")));
    assert!(!is_markdown_path(Utf8Path::new("main.rs")));
}

#[test]
fn renderer_covers_common_gfm_blocks() {
    let source = vec![
        "# Title".to_owned(),
        String::new(),
        "- [x] done".to_owned(),
        "- [ ] todo".to_owned(),
        String::new(),
        "> quote **bold**".to_owned(),
        String::new(),
        "[label](https://example.com)".to_owned(),
        "![alt text](image.png)".to_owned(),
        "<div>plain html</div>".to_owned(),
        String::new(),
        "| A | B |".to_owned(),
        "| :--- | ---: |".to_owned(),
        "| left | right |".to_owned(),
        String::new(),
        "```rust".to_owned(),
        "fn main() {}".to_owned(),
        "```".to_owned(),
        String::new(),
        "```mermaid".to_owned(),
        "graph TD".to_owned(),
        "  A-->B".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let plain = plain_text(&text);

    assert!(plain.contains("# Title"));
    assert!(plain.contains("- [x] done"));
    assert!(plain.contains("- [ ] todo"));
    assert!(plain.contains("> quote bold"));
    assert!(plain.contains("label"));
    assert!(!plain.contains("https://example.com"));
    assert!(plain.contains("[image: alt text]"));
    assert!(plain.contains("<div>plain html</div>"));
    assert!(plain.contains("| A    |     B |"));
    assert!(plain.contains("fn main() {}"));
    assert!(plain.contains("A"));
    assert!(plain.contains("B"));
    assert!(plain.contains('▾') || plain.contains('│'));
    assert!(!plain.contains("Mermaid diagram"));
    assert!(!plain.contains("graph TD"));
    assert!(!plain.contains("A-->B"));
}

#[test]
fn image_labels_share_empty_and_alt_formatting() {
    let source = vec![
        "![](plain.png)".to_owned(),
        "![diagram](diagram.png)".to_owned(),
        String::new(),
        "| Icon | Label |".to_owned(),
        "| --- | --- |".to_owned(),
        "| ![](icon.png) | ![wide chart](chart.png) |".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let plain = plain_text(&text);

    assert!(plain.contains("[image]"));
    assert!(plain.contains("[image: diagram]"));
    assert!(plain.contains("| [image] | [image: wide chart] |"));
}

#[test]
fn markdown_table_alignment_uses_terminal_display_width() {
    let source = vec![
        "| A | B |".to_owned(),
        "| --- | --- |".to_owned(),
        "| 界 | x |".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let plain = plain_text(&text);

    assert!(plain.contains("| 界  | x   |"));
    assert!(!plain.contains("| 界   | x   |"));
}

#[test]
fn fenced_code_uses_syntect_when_language_is_known() {
    let source = vec![
        "```rust".to_owned(),
        "fn main() {}".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let has_styled_fn = text.lines.iter().any(|line| {
        line.spans
            .iter()
            .any(|span| span.content.contains("fn") && span.style.fg != Some(Color::Reset))
    });

    assert!(has_styled_fn);
}

#[test]
fn mermaid_flowchart_renders_diagram_without_source() {
    let source = vec![
        "```mermaid".to_owned(),
        "graph LR".to_owned(),
        "  A[Build] --> B[Test]".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let plain = plain_text(&text);

    assert!(plain.contains("Build"));
    assert!(plain.contains("Test"));
    assert!(plain.contains('┌'));
    assert!(plain.contains('▸'));
    assert!(!plain.contains("graph LR"));
    assert!(!plain.contains("A[Build]"));
    assert!(!plain.contains("```mermaid"));
}

#[test]
fn mermaid_ascii_mode_produces_ascii_only_diagram() {
    let source = vec![
        "```mermaid".to_owned(),
        "graph LR".to_owned(),
        "  A[Build] --> B[Test]".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions {
            ascii: true,
            ..Default::default()
        },
    );
    let plain = plain_text(&text);

    assert!(plain.contains("Build"));
    assert!(plain.contains("Test"));
    assert!(plain.contains('+'));
    assert!(plain.contains('>'));
    assert!(plain.is_ascii());
}

#[test]
fn mermaid_style_colors_become_ratatui_styles() {
    let source = vec![
        "```mermaid".to_owned(),
        "graph LR".to_owned(),
        "  A[Start] --> B[End]".to_owned(),
        "  style A fill:#112233,stroke:#445566,color:#abcdef".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );

    let start = text
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .find(|span| span.content.contains("Start"))
        .expect("styled Start label is rendered");

    assert_eq!(start.style.fg, Some(Color::Rgb(0xab, 0xcd, 0xef)));
    assert_eq!(start.style.bg, Some(Color::Rgb(0x11, 0x22, 0x33)));
}

#[test]
fn complex_flowchart_uses_fast_unconstrained_preview_options() {
    let mut source = "flowchart TB\n".to_owned();
    for index in 0..COMPLEX_FLOWCHART_STATEMENT_THRESHOLD {
        let _ = writeln!(source, "  N{index}[Node {index}] --> N{}", index + 1);
    }

    let options = mermaid_render_options(
        &source,
        MarkdownPreviewOptions {
            max_width: Some(60),
            ..Default::default()
        },
    );

    assert_eq!(options.max_width, None);
    assert_eq!(options.backend, mermaid_text::layout::LayoutBackend::Native);
}

#[test]
fn small_flowchart_keeps_width_constrained_preview_options() {
    let source = "flowchart LR\n  A[Build] --> B[Test]\n";

    let options = mermaid_render_options(
        source,
        MarkdownPreviewOptions {
            max_width: Some(60),
            ..Default::default()
        },
    );

    assert_eq!(options.max_width, Some(60));
    assert_eq!(
        options.backend,
        mermaid_text::layout::LayoutBackend::default()
    );
}

#[test]
fn invalid_mermaid_reports_error_and_source_fallback() {
    let source = vec![
        "```mermaid".to_owned(),
        "not-a-diagram".to_owned(),
        "  A --> B".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let plain = plain_text(&text);

    assert!(plain.contains("Mermaid render failed:"));
    assert!(plain.contains("```mermaid"));
    assert!(plain.contains("not-a-diagram"));
    assert!(plain.contains("  A --> B"));
    assert!(plain.contains("```"));
}

#[test]
fn non_mermaid_fenced_code_stays_literal() {
    let source = vec![
        "```text".to_owned(),
        "graph LR".to_owned(),
        "  A[Build] --> B[Test]".to_owned(),
        "```".to_owned(),
    ];

    let text = markdown_preview_text(
        &source,
        ThemePalette::default(),
        MarkdownPreviewOptions::default(),
    );
    let plain = plain_text(&text);

    assert!(plain.contains("graph LR"));
    assert!(plain.contains("A[Build] --> B[Test]"));
    assert!(!plain.contains("Mermaid render failed:"));
    assert!(!plain.contains('┌'));
}

fn plain_text(text: &Text<'_>) -> String {
    text.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn assistant_references_render_hash_suite_examples() {
    // Hash_Suite c2fadcf0, turns 4 and 5, with synthetic parent directories.
    let palette = ThemePalette::default();
    let source = r"[Benchmark **accounting** notes](C:\repo\README.md#L319)

[Diagnostic trace](/tmp/sha256-boot-xts-512-60s.log)

[GPU accounting code](../src/format_VeraCrypt.cpp:4375:2)

[bench.py](bench.py:717)

[performance.xlsx](./performance.xlsx)

[Release notes](https://github.com:443/project/releases?q=x#latest)";
    let text = assistant_markdown_text(source, palette, Default::default());
    let plain = plain_text(&text);
    assert_eq!(
        plain
            .lines()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>(),
        [
            "Benchmark accounting notes (README.md:319)",
            "Diagnostic trace (sha256-boot-xts-512-60s.log)",
            "GPU accounting code (format_VeraCrypt.cpp:4375)",
            "bench.py:717",
            "performance.xlsx",
            "Release notes (github.com)",
        ]
    );
    assert!(
        text.lines
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| { span.content == ":717" && span.style == palette.muted_style() })
    );
}

#[test]
fn assistant_references_tables_streaming_and_literal_content() {
    let palette = ThemePalette::default();
    let render = |source| assistant_markdown_text(source, palette, Default::default());
    let table = render(
        "| Ref | Site |\n| --- | --- |\n| [`bench.py`](./bench.py#L717-L720) | [**news**](http://example.org/path) |",
    );
    let plain = plain_text(&table);
    assert!(
        plain.contains("| `bench.py`:717 | news (example.org) |"),
        "{plain}"
    );
    for suffix in [":717", " (example.org)"] {
        assert!(
            table
                .lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| { span.content == suffix && span.style == palette.muted_style() })
        );
    }
    for (source, expected) in [
        (r"[docs](C:\src\_internal.rs#L42)", "docs (_internal.rs:42)"),
        (
            "[docs][ref]\n\n[ref]: C:\\src\\_internal.rs#L42",
            "docs (_internal.rs:42)",
        ),
        (r#"[docs](<C:\my src\.config> "title")"#, "docs (.config)"),
        ("[build recipe](Makefile:42)", "build recipe (Makefile:42)"),
        ("[part-2.rs](src/part-2.rs#L2)", "part-2.rs:2"),
        ("[part-L2.rs](src/part-L2.rs#L2)", "part-L2.rs:2"),
        (r"[docs](src/a\(b\).rs)", "docs (a(b).rs)"),
        ("[bench.py#L717C2](src/bench.py#L717C2)", "bench.py#L717C2"),
        ("[bench.py:717](./bench.py#L717)", "bench.py:717"),
        ("[line 717](./bench.py#L717)", "line 717 (bench.py)"),
        ("[GitHub.com](https://github.com/path)", "GitHub.com"),
        (
            "[report](file:///a/my%20report.pdf)",
            "report (my report.pdf)",
        ),
        ("[mail](mailto:user@example.org)", "mail"),
        ("[call](tel:1234)", "call"),
        ("[mybench.py](bench.py:717)", "mybench.py (bench.py:717)"),
        ("[jump](#anchor)", "jump"),
        ("[note](src/a.rs#L1", "[note](src/a.rs#L1"),
        ("[note](src/a.rs#L1)", "note (a.rs:1)"),
        ("`[note](a.rs)`", "`[note](a.rs)`"),
        ("```\n[note](a.rs)\n```", "[note](a.rs)"),
    ] {
        assert_eq!(plain_text(&render(source)).trim(), expected, "{source}");
    }
    let image = "[![alt](img.png)](docs/page.md)";
    assert_eq!(
        render(image),
        markdown_preview_text(&[image.into()], palette, Default::default())
    );
}
