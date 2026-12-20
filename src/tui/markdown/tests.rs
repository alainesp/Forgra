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
    #[cfg(feature = "tui-harness-tests")]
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
    #[cfg(feature = "tui-harness-tests")]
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
    #[cfg(feature = "tui-harness-tests")]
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
    #[cfg(feature = "tui-harness-tests")]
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
