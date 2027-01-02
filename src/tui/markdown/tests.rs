use std::fmt::Write as _;

use camino::Utf8Path;
use pulldown_cmark::Alignment;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};

use super::ansi as semantic_ansi;
use super::layout::soft_wrap_semantic_line;
use super::mermaid::{
    self as semantic_mermaid, COMPLEX_FLOWCHART_STATEMENT_THRESHOLD, mermaid_render_options,
};
use super::model::{
    MarkdownPosition, MarkdownSourceLineSpan, Run, SemanticAnsiLine, SemanticColor,
    SemanticMarkdownPalette, SemanticModifiers, SemanticSpan, SemanticStyle, TableState,
};
use super::renderer::MarkdownRenderer;
use super::{
    MarkdownPreviewOptions, MarkdownPreviewText, SharedLink, ansi_sgr_lines,
    assistant_markdown_text, assistant_preview, document_links, is_markdown_path,
    markdown_preview_text, markdown_preview_text_with_source_map, render_mermaid_lines,
    subtask_preview,
};
use crate::tui::config::ThemePalette;
use crate::tui::selectable_text::{
    SelectableTextBody, SelectableTextPosition, SelectableTextRange,
};
use crate::tui::shared::soft_wrap_line;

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

    assert!(plain.contains("Title"));
    assert!(plain.contains("☑ done"));
    assert!(plain.contains("☐ todo"));
    assert!(plain.contains("│ quote bold"));
    assert!(plain.contains("label"));
    assert!(!plain.contains("https://example.com"));
    assert!(plain.contains("[image: alt text]"));
    assert!(plain.contains("<div>plain html</div>"));
    assert!(plain.contains("A    │     B"));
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
    assert!(plain.contains("[image] │ [image: wide chart]"));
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

    assert!(plain.contains("界 │ x"));
    assert!(!plain.contains("界  │ x"));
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
        plain.contains("bench.py:717 │ news (example.org)"),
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
        ("`[note](a.rs)`", "[note](a.rs)"),
        ("```\n[note](a.rs)\n```", "│ [note](a.rs)"),
    ] {
        assert_eq!(plain_text(&render(source)).trim(), expected, "{source}");
    }
    let image = "[![alt](img.png)](docs/page.md)";
    assert_eq!(
        render(image),
        markdown_preview_text(&[image.into()], palette, Default::default())
    );
}

#[test]
fn markdown_document_themes_and_guarded_reflow() {
    let _guard = crate::tui::guarded_fs::forbid_io();
    for p in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
    ] {
        for ascii in [false, true] {
            for width in [40, 40, 14] {
                let opts = MarkdownPreviewOptions {
                    ascii,
                    max_width: Some(width),
                    color: true,
                };
                let doc = assistant_preview(
                    "# Heading\n\n> [!TIP]\n> **bold *word***\n\n| A | Long column |\n|---|---|\n| abcdefgh | 界界界界界 |\n\n```unknown-lang\n  x\n```",
                    p,
                    opts,
                );
                let plain = plain_text(&doc.text);
                assert!(plain.contains("Tip"), "{plain}");
                assert!(doc.text.lines.iter().all(|l| l.width() <= width), "{plain}");
                assert!(
                    doc.text.lines[0].spans[0]
                        .style
                        .add_modifier
                        .contains(Modifier::BOLD | Modifier::UNDERLINED)
                );
                assert!(doc.text.lines.iter().flat_map(|l| &l.spans).any(|s| {
                    s.content == "word"
                        && s.style
                            .add_modifier
                            .contains(Modifier::BOLD | Modifier::ITALIC)
                }));
                if width == 14 {
                    assert!(plain.contains("A: abcdefgh"));
                }
            }
        }
    }
}

#[test]
fn markdown_source_fragments_and_links() {
    let doc = assistant_preview(
        "## Heading\n\nA [link](https://example.org) and `cmd`\n\n```rs\n  abc\n```\n\nEnd",
        ThemePalette::default(),
        Default::default(),
    );
    let copy = |row, a, b| {
        doc.copy_fragment(
            0,
            SelectableTextPosition { row, column: a },
            SelectableTextPosition { row, column: b },
            false,
        )
    };
    assert_eq!(copy(0, 0, 7), "## Heading");
    assert_eq!(copy(0, 2, 4), "ad");
    assert_eq!(copy(1, 2, 6), "[link](https://example.org)");
    assert_eq!(copy(1, 3, 5), "in");
    assert_eq!(doc.link_at(1, 9).as_deref(), Some("https://example.org"));
    assert_eq!(copy(3, 0, 7), "  abc");
    assert_eq!(doc.link_at(3, 3), None);
}

#[test]
fn markdown_table_rows_commands_and_streaming_selection() {
    let source = "Intro `cargo test`.\n\n| A | B |\n|---|---|\n| **界** | xyz |\n| end | ok |";
    let preview = |source: &str, width| {
        assistant_preview(
            source,
            ThemePalette::default(),
            MarkdownPreviewOptions {
                max_width: Some(width),
                ..Default::default()
            },
        )
    };
    let doc = preview(source, 40);
    let pos = |row, column| SelectableTextPosition { row, column };
    assert_eq!(
        doc.copy_fragment(0, pos(0, 6), pos(0, 16), false),
        "cargo test"
    );
    assert_eq!(doc.copy_fragment(0, pos(4, 0), pos(4, 2), false), "界");
    assert_eq!(
        doc.copy_fragment(0, pos(4, 0), pos(4, 9), false),
        "| **界** | xyz |"
    );
    let old = SelectableTextBody::from_markdown_preview(doc, 40);
    let new =
        SelectableTextBody::from_markdown_preview(preview(&format!("{source}\n\nNext"), 8), 8);
    let anchor = new.remap_position(&old, pos(0, 6)).unwrap();
    let focus = new.remap_position(&old, pos(0, 16)).unwrap();
    assert_eq!(
        new.selected_text(SelectableTextRange { anchor, focus })
            .as_deref(),
        Some("cargo test")
    );
}

#[test]
fn markdown_bare_links_and_alerts_without_color() {
    let opts = MarkdownPreviewOptions {
        ascii: true,
        color: false,
        max_width: Some(50),
    };
    for (tag, label) in [
        ("TIP", "Tip"),
        ("CAUTION", "Caution"),
        ("IMPORTANT", "Important"),
        ("WARNING", "Warning"),
        ("NOTE", "Note"),
    ] {
        let doc = assistant_preview(
            &format!("> [!{tag}]\n> Read https://example.org. `https://inert`"),
            ThemePalette::light(),
            opts,
        );
        assert!(plain_text(&doc.text).contains(label));
        assert!(
            doc.text
                .lines
                .iter()
                .flat_map(|l| &l.spans)
                .all(|s| s.style.fg.is_none())
        );
        assert_eq!(doc.link_at(1, 8).as_deref(), Some("https://example.org"));
        assert_eq!(doc.link_at(1, 31), None);
    }
}

#[test]
fn markdown_partial_copy_respects_structure_and_link_boundaries() {
    let copy = |source: &str, (a, b), (c, d)| {
        let doc = assistant_preview(source, ThemePalette::default(), Default::default());
        doc.copy_fragment(
            0,
            SelectableTextPosition { row: a, column: b },
            SelectableTextPosition { row: c, column: d },
            false,
        )
    };
    let link = "An [inner **link**](https://foo.bar) here";
    assert_eq!(copy(link, (0, 6), (0, 10)), "er l");
    assert_eq!(
        copy(link, (0, 1), (0, 26)),
        "n [inner **link**](https://foo.bar) he"
    );
    let reference = "A [link][ref] end\n\n[ref]: https://foo.bar";
    assert_eq!(
        copy(reference, (0, 2), (0, 6)),
        "[link][ref]\n\n[ref]: https://foo.bar"
    );
    let code = "Prose here\n\n```sh\n  one\n\n  two\n```\n\nEnd";
    assert_eq!(
        copy(code, (0, 6), (4, 7)),
        "here\n\n```sh\n  one\n\n  two\n```"
    );
    assert_eq!(copy(code, (2, 5), (4, 5)), "ne\n\n  t");
    assert_eq!(copy(code, (2, 0), (4, 7)), "  one\n\n  two");
    let crlf = code.replace('\n', "\r\n");
    assert_eq!(copy(&crlf, (2, 0), (4, 7)), "  one\r\n\r\n  two");
    assert_eq!(copy(&crlf, (0, 0), (0, 10)), "Prose here");
    let list = "- `one`\n- `two`";
    assert_eq!(copy(list, (0, 0), (1, 5)), list);
    let command = "- `echo ok`";
    assert_eq!(copy(command, (0, 0), (0, 9)), command);
    assert_eq!(copy(command, (0, 2), (0, 9)), "echo ok");
    let nested = "- parent\n  - `echo ok`";
    assert_eq!(copy(nested, (1, 2), (1, 11)), "  - `echo ok`");
    assert_eq!(copy(nested, (1, 4), (1, 11)), "echo ok");
    assert_eq!(copy("- [go](a.md)", (0, 2), (0, 4)), "[go](a.md)");
    let endpoints = "**first**\n\n- `whole`\n\n~~last~~";
    assert_eq!(copy(endpoints, (0, 2), (4, 2)), "rst\n\n- `whole`\n\nla");
    assert_eq!(copy(endpoints, (0, 0), (2, 3)), "**first**\n\nw");
    assert_eq!(copy(endpoints, (0, 2), (2, 7)), "rst\n\n- `whole`");
    let table = "| A | B |\n|---|---|\n| `one` | `two` |";
    assert_eq!(copy(table, (2, 0), (2, 9)), "| `one` | `two` |");
    assert_eq!(copy(table, (2, 0), (2, 3)), "one");
    for source in ["> `cargo test`", "**`cargo test`**", "~~*`cargo test`*~~"] {
        let start = if source.starts_with('>') { 2 } else { 0 };
        assert_eq!(copy(source, (0, start), (0, start + 10)), "cargo test");
    }
    assert_eq!(copy("# `title`", (0, 0), (0, 5)), "# `title`");
    let single = "| A |\n|---|\n| `one` |";
    assert_eq!(copy(single, (2, 0), (2, 3)), "| `one` |");
    let code = "```sh\n\none\n\n```";
    assert_eq!(copy(code, (1, 2), (1, 5)), "one");
    assert_eq!(copy(code, (0, 0), (1, 5)), "\none");
    assert_eq!(copy(code, (1, 2), (2, 2)), "one\n");
    assert_eq!(copy(code, (0, 0), (2, 2)), "\none\n");
    for (row, start) in [("| `one` | |", 0), ("| | **one** |", 4)] {
        let table = format!("| A | B |\n|---|---|\n{row}");
        assert_eq!(copy(&table, (2, start), (2, start + 3)), "one");
        assert_eq!(copy(&table, (2, 0), (2, 7)), row);
    }
    for tag in ["NOTE", "TIP"] {
        let alert = format!("> [!{tag}]\n> Read this");
        let text = format!("Before\n\n{alert}\n\nAfter");
        assert_eq!(copy(&text, (2, 0), (3, 11)), alert);
        assert_eq!(copy(&text, (3, 0), (3, 11)), "> Read this");
    }
}

#[test]
fn markdown_reflow_preserves_markers_decoded_urls_and_tab_columns() {
    let _guard = crate::tui::guarded_fs::forbid_io();
    let body = |source: &str, width| {
        let doc = assistant_preview(
            source,
            ThemePalette::default(),
            MarkdownPreviewOptions {
                max_width: Some(width),
                ..Default::default()
            },
        );
        SelectableTextBody::from_markdown_preview(doc, width)
    };
    let pos = |row, column| SelectableTextPosition { row, column };
    for (source, start, end, expected) in [
        ("- [x] item", 0, 6, "- [x] item"),
        ("- [x] item", 2, 6, "item"),
        ("- [ ] item", 0, 6, "- [ ] item"),
        ("10. `item`", 0, 8, "10. `item`"),
        ("10. `item`", 2, 8, "item"),
        ("- item", 0, 6, "- item"),
        ("```\n\tfoo\n```", 2, 5, "foo"),
        ("```\n\tfoo\n```", 0, 5, "\tfoo"),
        ("https://ex.org/?a=1&amp;other=value", 18, 24, "1&othe"),
        ("https://ex.org/?a=1&amp;other=value", 20, 25, "other"),
    ] {
        let source = format!("{source}\n\nNext");
        let old = body(&source, 60);
        let range = SelectableTextRange {
            anchor: pos(0, start),
            focus: pos(0, end),
        };
        assert_eq!(
            old.selected_text(range).as_deref(),
            Some(expected),
            "{source}"
        );
        for width in [7, 60] {
            let next = body(&format!("{source} grows"), width);
            let anchor = next.remap_position(&old, range.anchor).unwrap();
            let focus = next.remap_position(&old, range.focus).unwrap();
            assert_eq!(
                next.selected_text(SelectableTextRange { anchor, focus })
                    .as_deref(),
                Some(expected),
                "{source}, width {width}"
            );
            let wide = body(&format!("{source} grows"), 60);
            let anchor = wide.remap_position(&next, anchor).unwrap();
            let focus = wide.remap_position(&next, focus).unwrap();
            assert_eq!(
                wide.selected_text(SelectableTextRange { anchor, focus })
                    .as_deref(),
                Some(expected),
                "{source}, width {width} to 60"
            );
        }
    }
    let row = "| `one` | |";
    let source = format!("Intro\n\n| A | B |\n|---|---|\n{row}\n\nNext");
    let wide = body(&source, 60);
    let stacked = body(&source, 6);
    for (end, expected) in [(3, "one"), (7, row)] {
        let anchor = stacked.remap_position(&wide, pos(4, 0)).unwrap();
        let focus = stacked.remap_position(&wide, pos(4, end)).unwrap();
        assert_eq!(
            stacked
                .selected_text(SelectableTextRange { anchor, focus })
                .as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn markdown_shared_hints_and_bare_url_delimiters() {
    let render = |source: &str| {
        markdown_preview_text_with_source_map(
            &[source.into()],
            ThemePalette::default(),
            Default::default(),
        )
    };
    for (dest, hint) in [
        ("src/main.rs#l42", "main.rs:42"),
        ("src/main.rs#L42:3", "main.rs:42"),
        ("https://example.org/docs", "example.org"),
    ] {
        let doc = render(&format!("[open]({dest})"));
        assert_eq!(plain_text(&doc.text).trim(), format!("open ({hint})"));
        assert_eq!(doc.link_at(0, 6).as_deref(), Some(dest));
    }
    for url in [
        "file:///C:/docs/a%23b(1).md#part",
        "https://ex.org/_abc_/foo",
        "http://ex.org/**abc**/foo",
        "https://ex.org/~abc~/foo",
    ] {
        let doc = render(&format!("See {url}. *after* `{url}`"));
        assert!(plain_text(&doc.text).starts_with(&format!("See {url}. after")));
        for col in 4..4 + url.len() {
            assert_eq!(doc.link_at(0, col).as_deref(), Some(url));
        }
        assert_eq!(doc.link_at(0, 4 + url.len()), None);
        assert_eq!(doc.link_at(0, 14 + url.len()), None);
    }
    let doc = render("**https://ex.org/**");
    assert_eq!(doc.link_at(0, 0).as_deref(), Some("https://ex.org/"));
}

#[test]
fn markdown_tables_keep_list_prefix_and_continuation_indent() {
    for (marker, prefix) in [("- ", "• "), ("10. ", "10. "), ("- parent\n  - ", "  • ")] {
        let indent = " ".repeat(prefix.chars().count());
        let source = format!("{marker}| A | B |\n{indent}|---|---|\n{indent}| one | two |");
        let doc = assistant_preview(&source, ThemePalette::default(), Default::default());
        let plain = plain_text(&doc.text);
        assert!(plain.contains(&format!("{prefix}A   │ B")), "{plain}");
        assert!(plain.contains(&format!("\n{indent}one │ two")), "{plain}");
    }
}

#[test]
fn markdown_copy_wrapped_formatting_and_interleaved_table_links() {
    let render = |text: &str, width| {
        markdown_preview_text_with_source_map(
            &text.split('\n').map(str::to_owned).collect::<Vec<_>>(),
            ThemePalette::default(),
            MarkdownPreviewOptions {
                max_width: Some(width),
                ..Default::default()
            },
        )
    };
    let pos = |row, column| SelectableTextPosition { row, column };
    let wrapped = render("**bold** and", 4);
    assert_eq!(
        wrapped.copy_fragment(0, pos(0, 1), pos(1, 2), false),
        "old an"
    );
    let joined = render("**bold**and", 4);
    assert_eq!(
        joined.copy_fragment(0, pos(0, 1), pos(1, 2), false),
        "oldan"
    );
    let linked = render("[bold](a.md) *and*", 4);
    let after_hint = linked
        .text
        .lines
        .iter()
        .position(|line| line.to_string().contains("and"))
        .unwrap();
    assert_eq!(
        linked.copy_fragment(0, pos(0, 1), pos(after_hint, 2), false),
        "old an"
    );

    let row = "| [abcdefghijkl](page.md) | otherdata |";
    let doc = render(&format!("| A | B |\n|---|---|\n{row}"), 19);
    let copy = |start, end| doc.copy_fragment(0, start, end, false);
    assert_eq!(copy(pos(2, 0), pos(2, 8)), "abcdefgh");
    assert_eq!(copy(pos(3, 0), pos(3, 4)), "ijkl");
    assert_eq!(
        copy(pos(2, 0), pos(3, 4)),
        "[abcdefghijkl](page.md)otherdat"
    );
    assert_eq!(copy(pos(2, 0), pos(3, 12)), row);
}

#[test]
fn markdown_list_fences_keep_prefixes_and_copy_only_code_indentation() {
    let pos = |row, column| SelectableTextPosition { row, column };
    let doc = assistant_preview(
        "10. ```sh\n    abcdef\n      hi\n    ```",
        ThemePalette::default(),
        MarkdownPreviewOptions {
            max_width: Some(10),
            ascii: true,
            ..Default::default()
        },
    );
    assert_eq!(
        plain_text(&doc.text).trim_end(),
        "10. | abcd\n    | ef\n    |   hi"
    );
    assert_eq!(
        doc.copy_fragment(0, pos(0, 0), pos(2, 10), false),
        "abcdef\n  hi"
    );
    assert_eq!(doc.copy_fragment(0, pos(1, 7), pos(2, 9), false), "f\n  h");
    let source = "- Item\n\n  ```python\n  if ok:\n      run()\n  ```";
    let doc = assistant_preview(source, ThemePalette::default(), Default::default());
    assert!(plain_text(&doc.text).contains("  │ if ok:\n  │     run()"));
    assert_eq!(
        doc.copy_fragment(0, pos(2, 0), pos(3, 13), false),
        "if ok:\n    run()"
    );
    assert_eq!(doc.copy_fragment(0, pos(0, 0), pos(3, 13), false), source);
}

#[test]
fn markdown_mermaid_selection_copies_original_source_inside_document() {
    let _guard = crate::tui::guarded_fs::forbid_io();
    let diagram = "```mermaid\ngraph LR\n  A --> B\n```";
    let source = format!("Before\n\n{diagram}\n\nAfter");
    let doc = assistant_preview(&source, ThemePalette::default(), Default::default());
    let pos = |row, column| SelectableTextPosition { row, column };
    assert!(!plain_text(&doc.text).contains("render failed"));
    let end = doc.layout.len() - 4;
    assert_eq!(
        doc.copy_fragment(0, pos(2, 0), pos(end, 100), false),
        diagram
    );
    assert_eq!(doc.copy_fragment(0, pos(2, 1), pos(2, 3), false), diagram);
    assert_eq!(
        doc.copy_fragment(0, pos(0, 2), pos(end, 100), false),
        format!("fore\n\n{diagram}")
    );
    let body = SelectableTextBody::from_markdown_preview(doc, 80);
    assert_eq!(
        body.selected_text(SelectableTextRange {
            anchor: pos(2, 0),
            focus: pos(end + 1, 0),
        })
        .as_deref(),
        Some(diagram)
    );
}

#[test]
fn markdown_selectable_reflow_and_single_reply_copy() {
    let _guard = crate::tui::guarded_fs::forbid_io();
    let preview = |source| assistant_preview(source, ThemePalette::default(), Default::default());
    for source in ["`echo ok`", "```sh\necho ok\n```"] {
        let mut doc = preview(source);
        let mut lines = vec![Line::raw("User")];
        lines.append(&mut doc.text.lines);
        let mut body = SelectableTextBody::from_exact_text(Text::from(lines), 40);
        body.attach_markdown(1, doc);
        let focus = body.select_all_positions().unwrap().1;
        let copy = |row| {
            body.selected_text(SelectableTextRange {
                anchor: SelectableTextPosition { row, column: 0 },
                focus,
            })
            .unwrap()
        };
        assert_eq!(copy(1), "echo ok");
        assert_eq!(copy(0), format!("User\n{source}"));
    }
    for width in [6, 6, 9] {
        let body =
            SelectableTextBody::from_markdown_preview(preview("> > > > deep\n\n[go](a.md)"), width);
        let doc = &body.documents[0].1;
        assert_eq!(doc.layout.len(), body.rows.len());
        let row = body
            .rows
            .iter()
            .position(|r| r.text.starts_with("go"))
            .unwrap();
        assert_eq!(doc.link_at(row, 0).as_deref(), Some("a.md"));
        assert_eq!(
            body.selected_text(SelectableTextRange {
                anchor: SelectableTextPosition { row, column: 0 },
                focus: SelectableTextPosition { row, column: 2 },
            })
            .as_deref(),
            Some("[go](a.md)")
        );
    }
}

#[test]
fn markdown_wrapped_urls_and_stacked_headers() {
    let render = |source: &str, width| {
        assistant_preview(
            source,
            ThemePalette::default(),
            MarkdownPreviewOptions {
                max_width: Some(width),
                ..Default::default()
            },
        )
    };
    let doc = render(
        "(https://example.org/abc(def)). https://example.org/a?x=1&amp;y=2",
        90,
    );
    assert_eq!(
        doc.link_at(0, 1).as_deref(),
        Some("https://example.org/abc(def)")
    );
    assert_eq!(
        doc.link_at(0, 35).as_deref(),
        Some("https://example.org/a?x=1&y=2")
    );
    let quoted = render(
        "\"https://example.org/docs\", “https://example.org/(a)”",
        90,
    );
    assert_eq!(
        quoted.link_at(0, 1).as_deref(),
        Some("https://example.org/docs")
    );
    assert_eq!(quoted.link_at(0, 25), None);
    assert_eq!(
        quoted.link_at(0, 30).as_deref(),
        Some("https://example.org/(a)")
    );
    let url = format!("https://example.org/{}", "a/".repeat(4096));
    let links = document_links(&[(0, render(&url, 9))]);
    assert!(links.len() > 1000);
    assert!(
        links
            .iter()
            .all(|l| SharedLink::ptr_eq(&l.link, &links[0].link))
    );
    assert_eq!(
        plain_text(&render("hello world", 5).text).trim(),
        "hello\nworld"
    );
    assert_eq!(
        plain_text(&render("10. one  \n    two", 30).text).trim_end(),
        "10. one\n    two"
    );
    for suffix in ["", "\n| one | two |"] {
        let table = render(&format!("| [*Key*](a.md) | Value |\n|---|---|{suffix}"), 10);
        assert!(plain_text(&table.text).contains("Key"));
        assert_eq!(table.link_at(0, 0).as_deref(), Some("a.md"));
        assert!(
            table.layout[0][0]
                .span
                .style
                .modifiers
                .contains(SemanticModifiers::ITALIC | SemanticModifiers::UNDERLINED)
        );
        assert!(
            table.text.lines[0].spans[0]
                .style
                .add_modifier
                .contains(Modifier::ITALIC | Modifier::UNDERLINED)
        );
        assert!(
            table
                .layout
                .iter()
                .flatten()
                .any(|r| r.span.content.contains("md") && r.link.is_some())
        );
    }
}

#[test]
fn subtask_mermaid_fallback_keeps_details_and_original_source() {
    for graph in [
        "invalid".to_owned(),
        "flowchart TD\nA --> B".into(),
        format!("flowchart TD\n{}", "A --> B\n".repeat(50)),
    ] {
        let source = format!("```mermaid\n{graph}\n```\n\n## Details");
        let preview = subtask_preview(
            &source,
            ThemePalette::default(),
            MarkdownPreviewOptions {
                max_width: Some(30),
                ascii: true,
                ..Default::default()
            },
            1,
        );
        assert_eq!(plain_text(&preview.text).trim(), "Details");
        assert_eq!(preview.source_lines.join("\n"), source);
    }
}

fn fence_plain(source: &str) -> String {
    plain_text(&assistant_preview(source, ThemePalette::default(), Default::default()).text)
}

fn row_with(doc: &MarkdownPreviewText, needle: &str) -> usize {
    doc.text
        .lines
        .iter()
        .position(|line| line.to_string().contains(needle))
        .unwrap_or_else(|| panic!("no rendered row contains {needle:?}"))
}

#[test]
fn markdown_nested_fences_render_as_one_block_and_copy() {
    let inner = "# Inner heading\nProse with **bold** stays literal.\n| A | B |\n|---|---|---|\n| 1 | 2 |\n\n```rust\nfn one() {}\n```\n\nMiddle prose\n\n```rust\nfn two() {}\n```";
    let source = format!(
        "Before\n\n```markdown\n{inner}\n```\n\nAfter *emph* paragraph\n\n```rust\nfn three() {{}}\n```\n"
    );
    let doc = assistant_preview(&source, ThemePalette::default(), Default::default());
    let plain = plain_text(&doc.text);
    assert!(plain.contains("│ # Inner heading"), "{plain}");
    assert!(
        plain.contains("│ Prose with **bold** stays literal."),
        "{plain}"
    );
    assert!(plain.contains("│ |---|---|---|"), "{plain}");
    assert!(plain.contains("│ fn one() {}"), "{plain}");
    assert!(plain.contains("│ fn two() {}"), "{plain}");
    let lines: Vec<&str> = plain.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.contains("# Inner heading"))
        .unwrap();
    let after = lines
        .iter()
        .position(|line| line.trim() == "After emph paragraph")
        .unwrap();
    assert!(
        lines[start..after - 1]
            .iter()
            .all(|line| line.contains('│')),
        "{plain}"
    );
    assert!(plain.contains("│ fn three() {}"), "{plain}");

    let pos = |row, column| SelectableTextPosition { row, column };
    let first = row_with(&doc, "# Inner heading");
    let two = row_with(&doc, "fn two() {}");
    assert_eq!(
        doc.copy_fragment(0, pos(first, 0), pos(two + 1, 100), false),
        inner
    );
    let one = row_with(&doc, "fn one() {}");
    let middle = row_with(&doc, "Middle prose");
    assert_eq!(
        doc.copy_fragment(0, pos(one, 5), pos(middle, 8), false),
        "one() {}\n```\n\nMiddle"
    );
}

#[test]
fn markdown_nested_fence_streaming_prefixes_stay_in_block() {
    let open = "```markdown\n# Heading\n```rust\nfn a() {}\n";
    let plain = fence_plain(open);
    assert!(plain.contains("│ # Heading"), "{plain}");
    assert!(plain.contains("│ fn a() {}"), "{plain}");

    let after_inner = format!("{open}```\n\nMiddle\n");
    let plain = fence_plain(&after_inner);
    assert!(plain.contains("│ Middle"), "{plain}");
    assert!(plain.lines().any(|line| line.trim() == "│ ```"), "{plain}");

    let after_outer = format!("{after_inner}```\n\nAfter\n");
    let plain = fence_plain(&after_outer);
    assert!(plain.contains("│ Middle"), "{plain}");
    assert!(plain.lines().any(|line| line.trim() == "After"), "{plain}");
}

#[test]
fn markdown_nested_fences_containers_and_variants() {
    let cases = [
        // Tilde outer fence switched in the shadow to backticks.
        "~~~markdown\n# Inside\n~~~rust\nfn x() {}\n~~~\n~~~\n\nAfter\n",
        // Longer runs and case-insensitive labels.
        "````MARKDOWN\n# Inside\n````Rust\nfn x() {}\n````\n``````\n\nAfter\n",
        // List item with the `md` alias.
        "- ```md\n  # Inside\n  ```rust\n  fn x() {}\n  ```\n  ```\n\nAfter\n",
        // Blockquote.
        "> ```markdown\n> # Inside\n> ```rust\n> fn x() {}\n> ```\n> ```\n\nAfter\n",
        // Blockquote containing a list item.
        "> - ```markdown\n>   # Inside\n>   ```rust\n>   fn x() {}\n>   ```\n>   ```\n\nAfter\n",
        // Nested list item.
        "- parent\n  - ```markdown\n    # Inside\n    ```rust\n    fn x() {}\n    ```\n    ```\n\nAfter\n",
        // Indented outer fence with varying inner indentation.
        "  ```markdown\n  # Inside\n ```rust\n fn x() {}\n ```\n  ```\n\nAfter\n",
        // Ordered list item.
        "1. ```markdown\n   # Inside\n   ```rust\n   fn x() {}\n   ```\n   ```\n\nAfter\n",
        // Blockquote markers without a following space, then extra indent.
        ">```markdown\n># Inside\n>   ```rust\n>fn x() {}\n>```\n>```\n\nAfter\n",
        // Nested blockquote.
        ">> ```markdown\n>> # Inside\n>> ```rust\n>> fn x() {}\n>> ```\n>> ```\n\nAfter\n",
        // Blockquote inside a list item.
        "- > ```markdown\n  > # Inside\n  > ```rust\n  > fn x() {}\n  > ```\n  > ```\n\nAfter\n",
        // Tilde inner block inside a backtick outer block.
        "```markdown\n# Inside\n~~~rust\nfn x() {}\n~~~\n```\n\nAfter\n",
        // Loose list item with the fence on its own line.
        "- Item\n\n  ```markdown\n  # Inside\n  ```rust\n  fn x() {}\n  ```\n  ```\n\nAfter\n",
        // Loose nested list item, indented past three columns.
        "- parent\n\n  - child\n\n    ```markdown\n    # Inside\n    ```rust\n    fn x() {}\n    ```\n    ```\n\nAfter\n",
        // Loose wide ordered marker.
        "10. Item\n\n    ```markdown\n    # Inside\n    ```rust\n    fn x() {}\n    ```\n    ```\n\nAfter\n",
    ];
    for source in cases {
        let plain = fence_plain(source);
        assert!(plain.contains("# Inside"), "{source}\n{plain}");
        assert!(plain.contains("fn x() {}"), "{source}\n{plain}");
        assert!(
            plain.lines().any(|line| line.trim() == "After"),
            "{source}\n{plain}"
        );
    }
    let plain = fence_plain(cases[2]);
    assert!(plain.contains("│ # Inside"), "{plain}");
    let plain = fence_plain(cases[3]);
    assert!(plain.contains("│ │ # Inside"), "{plain}");
}

#[test]
fn markdown_nested_fence_untouched_cases_keep_standard_rendering() {
    // A longer outer fence already contains the shorter inner fences.
    let plain = fence_plain("````markdown\n# Inside\n```rust\nfn x() {}\n```\n````\n\nAfter\n");
    assert!(plain.contains("│ # Inside"), "{plain}");
    assert!(plain.lines().any(|line| line.trim() == "After"), "{plain}");

    // A non-Markdown outer label keeps standard pairing.
    let plain = fence_plain("```text\ninside\n```rust\nfn x() {}\n```\n\nAfter *emph*\n");
    assert!(plain.contains("│ fn x() {}"), "{plain}");
    assert!(
        plain.lines().any(|line| line.trim() == "After emph"),
        "{plain}"
    );

    // A bare inner fence remains ambiguous and closes the outer block.
    let plain = fence_plain("```markdown\ninside\n```\n\nAfter *emph*\n");
    assert!(plain.contains("│ inside"), "{plain}");
    assert!(
        plain.lines().any(|line| line.trim() == "After emph"),
        "{plain}"
    );

    // Fence-looking text inside another code block is not a candidate.
    let plain =
        fence_plain("~~~rust\n```markdown\n```rust\nfn fake() {}\n```\n```\n~~~\n\nAfter *emph*\n");
    assert!(plain.contains("│ fn fake() {}"), "{plain}");
    assert!(
        plain.lines().any(|line| line.trim() == "After emph"),
        "{plain}"
    );
}

#[test]
fn markdown_nested_fence_unfinished_inner_pairing() {
    let source = "```markdown\n```rust\nfn unfinished() {}\n```\n";
    let doc = assistant_preview(source, ThemePalette::default(), Default::default());
    let plain = plain_text(&doc.text);
    assert!(
        plain.lines().any(|line| line.trim() == "│ ```rust"),
        "{plain}"
    );
    assert!(
        plain
            .lines()
            .any(|line| line.trim() == "│ fn unfinished() {}"),
        "{plain}"
    );
    assert!(plain.lines().any(|line| line.trim() == "│ ```"), "{plain}");
    let pos = |row, column| SelectableTextPosition { row, column };
    let fn_row = row_with(&doc, "fn unfinished() {}");
    assert_eq!(
        doc.copy_fragment(0, pos(fn_row - 1, 0), pos(fn_row + 1, 100), false),
        "```rust\nfn unfinished() {}\n```"
    );

    // An unfinished block of the other fence character treats a
    // would-be outer closer as literal content.
    let plain = fence_plain("```markdown\n~~~rust\nfn x() {}\n```\n");
    assert!(
        plain.lines().any(|line| line.trim() == "│ ~~~rust"),
        "{plain}"
    );
    assert!(plain.lines().any(|line| line.trim() == "│ ```"), "{plain}");

    // In a list, the recovered block ends with the list item.
    let plain = fence_plain(
        "- ```markdown\n  ```rust\n  fn x() {}\n  ```\n  still in list code\n\nAfter\n",
    );
    assert!(plain.contains("│ still in list code"), "{plain}");
    assert!(plain.lines().any(|line| line.trim() == "After"), "{plain}");
}

#[test]
fn markdown_nested_fence_alternate_collision_stays_standard() {
    // A bare tilde fence inside the intended outer block would close
    // the tilde shadow early, so the original rendering stands.
    let plain = fence_plain(
        "```markdown\n# Heading\n~~~\n```rust\nfn x() {}\n```\nmore intended outer content\n```\n\nAfter\n",
    );
    assert!(plain.contains("│ # Heading"), "{plain}");
    assert!(
        plain
            .lines()
            .any(|line| line.trim() == "more intended outer content"),
        "{plain}"
    );
    assert!(
        plain.lines().any(|line| line.trim() == "│ After"),
        "{plain}"
    );

    // The outer info string contains a backtick, which is invalid for
    // the alternate backtick fence.
    let plain = fence_plain("~~~markdown `\n```rust\nfn x() {}\n~~~\nmore intended content\n");
    assert!(plain.contains("│ fn x() {}"), "{plain}");
    assert!(
        plain
            .lines()
            .any(|line| line.trim() == "more intended content"),
        "{plain}"
    );

    // Closing an alternate-character inner block is itself a bare
    // alternate fence in the covered content.
    let plain = fence_plain(
        "```markdown\n~~~rust\nfn x() {}\n```\n~~~\nmore intended outer content\n```\n\nAfter intended\n",
    );
    assert!(plain.contains("│ fn x() {}"), "{plain}");
    assert!(
        plain.lines().any(|line| line.trim() == "│ After intended"),
        "{plain}"
    );

    // A trailing tab on the intended closer is not a closing fence
    // pulldown-cmark recognizes, so the rewrite stays unsafe.
    let plain = fence_plain("```markdown\n```rust\nfn x() {}\n```\n```\t\n\nAfter\n```\n\nFinal\n");
    assert!(
        plain.lines().any(|line| line.trim() == "│ After"),
        "{plain}"
    );
    assert!(plain.lines().any(|line| line.trim() == "Final"), "{plain}");
}

#[test]
fn markdown_nested_fences_sequential_skipped_and_short_inner() {
    // A second outer block hidden by the broken parse's pairing is
    // recovered once the first block is repaired.
    let plain = fence_plain(
        "```markdown\n```rust\nfn one() {}\n```\n```\n\nMiddle *prose*\n\n```markdown\n```rust\nfn two() {}\n```\n```\n\nAfter\n",
    );
    assert!(plain.contains("│ fn one() {}"), "{plain}");
    assert!(plain.contains("│ fn two() {}"), "{plain}");
    assert!(
        plain.lines().any(|line| line.trim() == "Middle prose"),
        "{plain}"
    );
    assert!(plain.lines().any(|line| line.trim() == "After"), "{plain}");

    // A candidate created by the premature close but covered by the
    // accepted repair is skipped, not repaired on its own.
    let plain = fence_plain(
        "```markdown\n```rust\nfn x() {}\n```\n\nSome prose\n\n```markdown\nstill intended outer content\n```\n```\n\nAfter\n",
    );
    assert!(plain.contains("│ still intended outer content"), "{plain}");
    assert!(plain.lines().any(|line| line.trim() == "After"), "{plain}");

    // A bare fence shorter than its inner opener does not close it.
    let plain = fence_plain("```markdown\n````rust\nfn x() {}\n```\n````\n```\n\nAfter\n");
    assert!(plain.lines().any(|line| line.trim() == "│ ```"), "{plain}");
    assert!(plain.lines().any(|line| line.trim() == "After"), "{plain}");

    // CRLF sources keep their line endings in whole-block copy.
    let source = "```markdown\n```rust\nfn x() {}\n```\n```\n\nAfter\n";
    let doc = assistant_preview(
        &source.replace('\n', "\r\n"),
        ThemePalette::default(),
        Default::default(),
    );
    let pos = |row, column| SelectableTextPosition { row, column };
    let fn_row = row_with(&doc, "fn x() {}");
    assert_eq!(
        doc.copy_fragment(0, pos(fn_row - 1, 0), pos(fn_row + 1, 100), false),
        "```rust\r\nfn x() {}\r\n```"
    );
}

#[test]
fn markdown_nested_fence_container_copy() {
    let pos = |row, column| SelectableTextPosition { row, column };
    let inner = "# Inside\n```rust\nfn x() {}\n```";
    for source in [
        "- ```markdown\n  # Inside\n  ```rust\n  fn x() {}\n  ```\n  ```\n\nAfter\n",
        "> ```markdown\n> # Inside\n> ```rust\n> fn x() {}\n> ```\n> ```\n\nAfter\n",
    ] {
        let doc = assistant_preview(source, ThemePalette::default(), Default::default());
        let first = row_with(&doc, "# Inside");
        let fn_row = row_with(&doc, "fn x() {}");
        assert_eq!(
            doc.copy_fragment(0, pos(first, 0), pos(fn_row + 1, 100), false),
            inner,
            "{source}"
        );
    }
}

#[test]
fn semantic_ansi_sgr_lines_parses_truecolor_resets_osc_and_trailing_newlines() {
    let base = SemanticStyle::default()
        .fg(SemanticColor::Gray)
        .bg(SemanticColor::Black);
    let source = concat!(
        "\x1b]0;ignored title\x07",
        "plain ",
        "\x1b[38;2;10;20;30;48;2;40;50;60mrgb",
        "\x1b[39m fg-reset",
        "\x1b[49m bg-reset",
        "\x1b]8;;https://example.org\x1b\\link\x1b]8;;\x1b\\",
        "\x1b[0m\n",
        "\x1b[38;2;1;2;3mnext\x1b[m end\n"
    );

    let lines = semantic_ansi::ansi_sgr_lines(source, base);
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0].spans,
        vec![
            SemanticSpan::styled("plain ", base),
            SemanticSpan::styled(
                "rgb",
                SemanticStyle::default()
                    .fg(SemanticColor::Rgb(10, 20, 30))
                    .bg(SemanticColor::Rgb(40, 50, 60)),
            ),
            SemanticSpan::styled(
                " fg-reset",
                SemanticStyle::default()
                    .fg(SemanticColor::Gray)
                    .bg(SemanticColor::Rgb(40, 50, 60)),
            ),
            SemanticSpan::styled(" bg-reset", base),
            SemanticSpan::styled("link", base),
        ]
    );
    assert_eq!(
        lines[1].spans,
        vec![
            SemanticSpan::styled(
                "next",
                SemanticStyle::default()
                    .fg(SemanticColor::Rgb(1, 2, 3))
                    .bg(SemanticColor::Black),
            ),
            SemanticSpan::styled(" end", base),
        ]
    );

    // Without trailing newline, final empty or non-empty line is preserved.
    let no_trailing = semantic_ansi::ansi_sgr_lines("a\nb", base);
    assert_eq!(no_trailing.len(), 2);
    assert_eq!(no_trailing[1].spans, vec![SemanticSpan::styled("b", base)]);

    let empty = semantic_ansi::ansi_sgr_lines("", base);
    assert_eq!(empty, vec![SemanticAnsiLine::default()]);

    // TUI adapter matches semantic parser converted via `Line::from`.
    let ratatui_lines = ansi_sgr_lines(source, Style::from(base));
    let expected_lines = lines.into_iter().map(Line::from).collect::<Vec<_>>();
    assert_eq!(ratatui_lines, expected_lines);
}

#[test]
fn semantic_mermaid_render_lines_produces_unicode_and_ascii_lines() {
    let base = SemanticStyle::default().fg(SemanticColor::White);
    let source = "graph LR\n  A[Build] --> B[Test]\n";

    let unicode =
        semantic_mermaid::render_mermaid_lines(source, base, MarkdownPreviewOptions::default())
            .expect("unicode mermaid should render");
    let unicode_plain = unicode
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(unicode_plain.contains("Build"));
    assert!(unicode_plain.contains("Test"));
    assert!(unicode_plain.contains('┌'));

    let ascii = semantic_mermaid::render_mermaid_lines(
        source,
        base,
        MarkdownPreviewOptions {
            ascii: true,
            ..Default::default()
        },
    )
    .expect("ascii mermaid should render");
    let ascii_plain = ascii
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(ascii_plain.contains("Build"));
    assert!(ascii_plain.contains('+'));
    assert!(ascii_plain.is_ascii());

    // TUI wrapper matches semantic producer converted via `Line::from`.
    let palette = ThemePalette::default();
    let expected = semantic_mermaid::render_mermaid_lines(
        source,
        palette.text_style().into(),
        MarkdownPreviewOptions::default(),
    )
    .unwrap()
    .into_iter()
    .map(Line::from)
    .collect::<Vec<_>>();
    let adapted = render_mermaid_lines(source, palette, MarkdownPreviewOptions::default()).unwrap();
    assert_eq!(adapted, expected);
}

#[test]
fn semantic_table_state_renders_wide_narrow_stacked_and_forecast_modes() {
    let palette = SemanticMarkdownPalette {
        text: SemanticColor::White,
        muted: SemanticColor::Gray,
        accent: SemanticColor::Cyan,
        renamed: SemanticColor::Magenta,
        warning: SemanticColor::Yellow,
        error: SemanticColor::Red,
        success: SemanticColor::Green,
        link: SemanticColor::LightBlue,
    };

    let mut table = TableState::new(
        vec![Alignment::Left, Alignment::Right],
        Some(MarkdownSourceLineSpan { start: 3, end: 5 }),
    );
    table.start_row();
    table.start_cell();
    table.append(Run::decoration("Metric", palette.text_style()));
    table.finish_cell(0..6);
    table.start_cell();
    table.append(Run::decoration("Score", palette.text_style()));
    table.finish_cell(9..14);

    table.start_row();
    table.start_cell();
    let mut cell = Run::decoration("Speed", palette.text_style());
    cell.source = Some(20..25);
    table.append(cell);
    table.finish_cell(20..25);
    table.start_cell();
    table.finish_cell(28..28);

    let row_text = |runs: &[Run]| -> String {
        runs.iter()
            .map(|r| r.span.content.as_str())
            .collect::<String>()
    };

    let wide = table.render_lines(palette, 40, false, false);
    assert_eq!(wide.len(), 3);
    assert_eq!(row_text(&wide[0].1), "Metric │ Score");
    assert_eq!(wide[0].1[0].span.style.fg, Some(SemanticColor::Cyan));
    assert!(
        wide[0].1[0]
            .span
            .style
            .modifiers
            .contains(SemanticModifiers::BOLD)
    );
    assert!(row_text(&wide[1].1).chars().all(|ch| ch == '─'));
    assert_eq!(row_text(&wide[2].1), "Speed  │      ");
    assert!(wide[2].1.iter().any(|r| r.source == Some(28..28)));

    let stacked = table.render_lines(palette, 8, false, false);
    let stacked_lines = stacked
        .iter()
        .map(|(_, runs)| row_text(runs))
        .collect::<Vec<_>>();
    assert!(
        stacked_lines.iter().any(|line| line.starts_with("Metric:")),
        "{stacked_lines:?}"
    );
    assert!(
        stacked_lines.iter().any(|line| line.starts_with("Score:")),
        "{stacked_lines:?}"
    );
    assert_eq!(stacked[0].1[0].source, None);

    let forecast = table.render_lines(palette, 40, true, true);
    assert_eq!(forecast.len(), 2);
    assert_eq!(row_text(&forecast[0].1), "Metric  Score");
    assert_eq!(forecast[0].1[0].span.style.fg, Some(SemanticColor::White));
    assert!(
        forecast[0].1[0]
            .span
            .style
            .modifiers
            .contains(SemanticModifiers::BOLD)
    );
    assert_eq!(row_text(&forecast[1].1), "Speed        ");
}

#[test]
fn semantic_renderer_produces_document_and_layout_ref_without_io() {
    let _guard = crate::tui::guarded_fs::forbid_io();
    let palette = SemanticMarkdownPalette::from(ThemePalette::default());

    let source = "# Title\n\nSee [docs](src/lib.rs#L10) and `cmd`.\n\n```rust\nlet x = 1;\n```\n\n```markdown\n```rust\nfn open() {}\n```\n";
    let plain_doc =
        MarkdownRenderer::new(palette, MarkdownPreviewOptions::default()).render_semantic(source);

    assert!(!plain_doc.lines.is_empty());
    assert_eq!(plain_doc.lines.len(), plain_doc.layout.len());
    assert_eq!(plain_doc.lines.len(), plain_doc.line_source_spans.len());
    assert!(!plain_doc.recovered_unclosed_starts.is_empty());

    let code_row = plain_doc
        .lines
        .iter()
        .position(|line| {
            line.spans
                .iter()
                .any(|span| span.content.contains("let x = 1;"))
        })
        .expect("plain code row exists");
    let code_span = plain_doc.lines[code_row]
        .spans
        .iter()
        .find(|span| span.content.contains("let x = 1;"))
        .unwrap();
    assert_eq!(code_span.style, palette.text_style());

    let layout = plain_doc.layout_ref();
    let link_row = plain_doc
        .lines
        .iter()
        .position(|line| line.spans.iter().any(|span| span.content == "docs"))
        .expect("link row exists");
    assert_eq!(
        layout.link_at(link_row, 4).as_deref(),
        Some("src/lib.rs#L10")
    );
    let offset = layout
        .offset_at(
            0,
            MarkdownPosition {
                row: link_row,
                column: 4,
            },
        )
        .expect("offset at link");
    let mapped = layout.position_of(0, offset).expect("position_of offset");
    assert_eq!(mapped.row, link_row);
    assert_eq!(
        layout.copy_fragment(
            0,
            MarkdownPosition {
                row: link_row,
                column: 4,
            },
            MarkdownPosition {
                row: link_row,
                column: 8,
            },
            false,
        ),
        "[docs](src/lib.rs#L10)"
    );
    let open_row = plain_doc
        .lines
        .iter()
        .position(|line| {
            line.spans
                .iter()
                .any(|span| span.content.contains("fn open() {}"))
        })
        .expect("recovered fence row exists");
    assert_eq!(
        layout.copy_fragment(
            0,
            MarkdownPosition {
                row: open_row - 1,
                column: 0,
            },
            MarkdownPosition {
                row: open_row + 1,
                column: 100,
            },
            false,
        ),
        "```rust\nfn open() {}\n```"
    );

    // Custom injected semantic highlighter populates custom styles without ratatui.
    let custom_style = SemanticStyle::default()
        .fg(SemanticColor::Rgb(12, 34, 56))
        .add_modifier(SemanticModifiers::ITALIC);
    let custom_highlighter =
        |_lang: Option<&str>, lines: &[String], _palette: SemanticMarkdownPalette| {
            lines
                .iter()
                .map(|line| vec![SemanticSpan::styled(line.clone(), custom_style)])
                .collect()
        };
    let custom_doc = MarkdownRenderer::new(palette, MarkdownPreviewOptions::default())
        .with_code_highlighter(&custom_highlighter)
        .render_semantic("```rust\nlet y = 2;\n```");
    let styled_code_span = custom_doc
        .lines
        .iter()
        .flat_map(|line| &line.spans)
        .find(|span| span.content == "let y = 2;")
        .expect("highlighted span");
    assert_eq!(styled_code_span.style, custom_style);

    // `color: false` strips fg/bg from runs and mapped lines while reversing inline code.
    let mono_doc = MarkdownRenderer::new(
        palette,
        MarkdownPreviewOptions {
            color: false,
            ascii: true,
            max_width: Some(20),
        },
    )
    .render_semantic("`cmd`\n\n---\n\n```mermaid\ninvalid\n```");
    assert!(
        mono_doc
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .all(|span| span.style.fg.is_none() && span.style.bg.is_none())
    );
    assert!(
        mono_doc
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| {
                span.content == "cmd" && span.style.modifiers.contains(SemanticModifiers::REVERSED)
            })
    );
}

#[test]
fn semantic_ratatui_conversions_are_lossless() {
    let colors = [
        SemanticColor::Reset,
        SemanticColor::Black,
        SemanticColor::Red,
        SemanticColor::Green,
        SemanticColor::Yellow,
        SemanticColor::Blue,
        SemanticColor::Magenta,
        SemanticColor::Cyan,
        SemanticColor::Gray,
        SemanticColor::DarkGray,
        SemanticColor::LightRed,
        SemanticColor::LightGreen,
        SemanticColor::LightYellow,
        SemanticColor::LightBlue,
        SemanticColor::LightMagenta,
        SemanticColor::LightCyan,
        SemanticColor::White,
        SemanticColor::Rgb(12, 34, 56),
        SemanticColor::Indexed(196),
    ];
    for color in colors {
        let rt = Color::from(color);
        assert_eq!(SemanticColor::from(rt), color);
    }

    let modifiers = [
        SemanticModifiers::EMPTY,
        SemanticModifiers::BOLD,
        SemanticModifiers::DIM,
        SemanticModifiers::ITALIC,
        SemanticModifiers::UNDERLINED,
        SemanticModifiers::SLOW_BLINK,
        SemanticModifiers::RAPID_BLINK,
        SemanticModifiers::REVERSED,
        SemanticModifiers::HIDDEN,
        SemanticModifiers::CROSSED_OUT,
        SemanticModifiers::BOLD | SemanticModifiers::ITALIC | SemanticModifiers::UNDERLINED,
        SemanticModifiers::from_bits_truncate(u16::MAX),
    ];
    for modifier in modifiers {
        let rt = Modifier::from(modifier);
        let round_tripped = SemanticModifiers::from(rt);
        assert_eq!(round_tripped, modifier);
        assert_eq!(round_tripped.bits(), modifier.bits());
    }

    let style = SemanticStyle::default()
        .fg(SemanticColor::Rgb(100, 150, 200))
        .bg(SemanticColor::Indexed(42))
        .add_modifier(SemanticModifiers::BOLD | SemanticModifiers::CROSSED_OUT);
    let rt_style = Style::from(style);
    assert_eq!(SemanticStyle::from(rt_style), style);

    let span = SemanticSpan::styled("hello 界", style);
    let rt_span = Span::from(span.clone());
    assert_eq!(span.width(), rt_span.width());
    assert_eq!(SemanticSpan::from(rt_span), span);

    let line = SemanticAnsiLine::from_spans(vec![
        SemanticSpan::raw("lead "),
        SemanticSpan::styled("tail", style),
    ]);
    let rt_line = Line::from(line.clone());
    assert_eq!(line.width(), rt_line.width());
    assert_eq!(rt_line.spans.len(), 2);
    assert_eq!(SemanticSpan::from(rt_line.spans[1].clone()), line.spans[1]);
}

#[test]
fn soft_wrap_semantic_line_matches_shared_soft_wrap_line_and_wraps_mermaid_errors() {
    let style_a = SemanticStyle::default().fg(SemanticColor::Cyan);
    let style_b = SemanticStyle::default()
        .fg(SemanticColor::Yellow)
        .add_modifier(SemanticModifiers::BOLD);
    let cases = vec![
        SemanticAnsiLine::default(),
        SemanticAnsiLine::raw(""),
        SemanticAnsiLine::raw("hello world from semantic wrapper"),
        SemanticAnsiLine::raw("    indented paragraph that wraps across multiple rows"),
        SemanticAnsiLine::raw("\tindented with tab and several words"),
        SemanticAnsiLine::raw("界界界界界 abcdefghijkl"),
        SemanticAnsiLine::from_spans(vec![
            SemanticSpan::styled("#define ", style_a),
            SemanticSpan::styled("DCC_MAX_KEY_LENGTH", style_b),
            SemanticSpan::styled("\t27", style_a),
        ]),
        SemanticAnsiLine::from_spans(vec![
            SemanticSpan::styled("  ", style_a),
            SemanticSpan::styled("alpha ", style_a),
            SemanticSpan::styled("beta ", style_b),
            SemanticSpan::styled("gamma delta", style_a),
        ]),
    ];

    for line in &cases {
        let rt_line = Line::from(line.clone());
        for width in [0usize, 1, 5, 8, 12, 20, 40] {
            let semantic_wrapped = soft_wrap_semantic_line(line, width)
                .into_iter()
                .map(Line::from)
                .collect::<Vec<_>>();
            let shared_wrapped = soft_wrap_line(&rt_line, width as u16);
            assert_eq!(
                semantic_wrapped, shared_wrapped,
                "mismatch for line={line:?} width={width}"
            );
        }
    }

    let palette = SemanticMarkdownPalette::from(ThemePalette::default());
    let error_doc = MarkdownRenderer::new(
        palette,
        MarkdownPreviewOptions {
            max_width: Some(12),
            ascii: true,
            color: true,
        },
    )
    .render_semantic("```mermaid\nnot-a-diagram\n```");
    assert!(
        error_doc.lines.iter().all(|line| line.width() <= 12),
        "all wrapped banner and fallback lines must fit max_width: {:?}",
        error_doc.lines
    );
    assert!(error_doc.lines.iter().any(|line| {
        line.spans.iter().any(|span| {
            span.content.contains("Mermaid")
                && span.style.fg == Some(palette.error)
                && span.style.modifiers.contains(SemanticModifiers::BOLD)
        })
    }));
}
