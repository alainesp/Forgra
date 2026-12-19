use super::*;
use crate::tui::{
    GitFileStatus, git_status_style, guarded_fs, parse_git_status_porcelain_z, tests::test_app,
};
use ratatui::{Terminal, backend::TestBackend};

fn file(path: &str) -> Icon {
    let root = Utf8Path::new("project");
    let path = root.join(path);
    resolve(
        &ExplorerRow {
            name: path.file_name().unwrap().into(),
            path,
            depth: 0,
            is_dir: false,
            expanded: false,
        },
        root,
    )
}

#[test]
fn explorer_catalog_is_indexed_complete_and_fits() {
    assert_eq!((EXTENSIONS.len(), FILENAMES.len()), (569, 253));
    for table in [EXTENSIONS, FILENAMES] {
        for pair in table.windows(2) {
            let (a, b) = (pair[0].0, pair[1].0);
            assert!((a.to_ascii_lowercase(), a) < (b.to_ascii_lowercase(), b));
        }
        for &(key, icon) in table {
            assert_eq!(lookup(table, key), Some(icon), "{key}");
            assert!((1..=2).contains(&icon.unicode.width()), "{key}");
            assert_eq!(icon.nerd.width(), 1, "{key}");
            assert_eq!(icon.nerd.chars().count(), 1);
            for color in [icon.dark, icon.light] {
                assert!((1..=0xffffff).contains(&color), "{key}");
            }
        }
    }
    for &(name, icon) in FILENAMES {
        assert_eq!(file(name), icon, "{name}");
    }
    for &(ext, icon) in EXTENSIONS {
        assert_eq!(file(&format!("sample.{ext}")), icon, "{ext}");
    }
    assert_eq!(file("x.css").nerd, "");
    assert_eq!(file("x.wgsl").nerd, file("x.glsl").nerd);
}

#[test]
fn explorer_match_priority_and_categories() {
    for (path, expected) in [
        ("lib.Rs", "Rs"),
        ("index.JS", "JS"),
        ("vite.config.ts", "Vi"),
        ("package.json", "⬢"),
        ("Makefile", "⚙"),
        ("main.tf", "Tf"),
        ("AGENTS.md", "AI"),
        ("CLAUDE.md", "AI"),
        ("SKILL.md", "AI"),
        ("Cargo.toml", "Rs"),
        ("Cargo.lock", "Rs"),
        ("yarn.lock", "Yn"),
        ("pyproject.toml", "Py"),
        ("requirements.txt", "Py"),
        ("uv.lock", "Py"),
        (".ENV.local.json", "●"),
        ("app.sqlite", "DB"),
        ("data.hdf5", "Σ"),
        ("notes.docx", "W"),
        ("sound.mp3", "♫"),
        ("photo.JpG", "◩"),
        ("art.psd", "Ps"),
        ("font.ttf", "Aa"),
        ("foo.tar.gz", "▤"),
        ("app.msi", "⬡"),
        ("app.exe", "◆"),
        ("tls.pem", "✧"),
        ("foo.test.TSX", "✓"),
        ("a.spec.js", "✓"),
        ("a.stories.ts", "St"),
        ("types.d.ts", "Dt"),
        (".github/workflows/ci.yml", "GH"),
        (".GitHub/WORKFLOWS/test.YAML", "GH"),
        (".cargo/config.toml", "Rs"),
        ("sub/.cargo/config.toml", "⚙"),
        ("tests/example.ts", "TS"),
        (".github/workflows/nested/ci.yml", "⚙"),
        (".github/workflows/script.py", "Py"),
    ] {
        assert_eq!(file(path).unicode, expected, "{path}");
    }
    assert_eq!(file("unknown.xyzzy"), FILE);
    assert_eq!(file("src/unknown"), FILE);
    for (role, lang) in [
        ("example.stories.ts", "x.ts"),
        ("example.test.tsx", "x.tsx"),
    ] {
        let (a, b) = (file(role), file(lang));
        assert_eq!((a.dark, a.light), (b.dark, b.light));
    }
    for name in [
        "src", "tests", "docs", "assets", "config", "scripts", ".github", ".cargo",
    ] {
        let closed = folder(name, false);
        let open = folder(name, true);
        assert_ne!(closed.dark, folder("other", false).dark);
        assert_ne!(closed.unicode, open.unicode);
        assert_ne!(closed.nerd, open.nerd);
    }
}

#[test]
fn explorer_icons_align_and_keep_git_and_selection_without_io() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    for name in ["src/main.rs", "alpha.rs", "beta.png"] {
        std::fs::write(root.join(name), "").unwrap();
    }
    let mut app = test_app(root.into());
    app.git_status = parse_git_status_porcelain_z(b"## main\0 M alpha.rs\0");
    let _guard = guarded_fs::forbid_io();
    for theme in ["default", "dark", "light", "high-contrast"] {
        app.theme_id = theme.into();
        app.palette = ThemePalette::from_id(theme).unwrap();
        for (mode, x) in [
            (IconMode::Ascii, 7),
            (IconMode::Unicode, 6),
            (IconMode::Nerd, 5),
        ] {
            app.icon_mode = mode;
            for width in [32, 4, 32, 32] {
                let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
                terminal
                    .draw(|f| app.render_explorer_panel(f, f.area()))
                    .unwrap();
                if width == 32 {
                    let buffer = terminal.backend().buffer();
                    assert_eq!(buffer[(x, 1)].symbol(), "s");
                    assert_eq!(buffer[(x, 2)].symbol(), "a");
                    assert_eq!(buffer[(x, 3)].symbol(), "b");
                    let git = git_status_style(Some(GitFileStatus::Unstaged), app.palette)
                        .fg
                        .unwrap();
                    assert_eq!(buffer[(x, 2)].fg, git);
                    let color = match (mode, theme) {
                        (IconMode::Ascii, _) => git,
                        (_, "light") => Color::Rgb(111, 82, 66),
                        (_, "high-contrast") => app.palette.warning,
                        _ => Color::Rgb(222, 165, 132),
                    };
                    assert_eq!(buffer[(3, 2)].fg, color);
                    for col in [1, 3, x, 30] {
                        assert_eq!(buffer[(col, 1)].bg, app.palette.selection_bg);
                        assert_eq!(buffer[(col, 1)].fg, app.palette.selection_fg);
                    }
                }
            }
            app.explorer.toggle_selected_dir().unwrap();
            let mut terminal = Terminal::new(TestBackend::new(20, 8)).unwrap();
            terminal
                .draw(|f| app.render_explorer_panel(f, f.area()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(x + 2, 2)].symbol(), "m");
            assert_eq!(buffer[(x + 3, 1)].symbol(), "/");
            app.explorer.toggle_selected_dir().unwrap();
        }
    }
}
