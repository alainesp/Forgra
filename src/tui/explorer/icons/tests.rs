use super::*;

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
