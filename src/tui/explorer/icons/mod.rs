mod catalog;

use super::{Color, ExplorerRow, IconMode, Span, Style, ThemePalette, Utf8Path};
use catalog::{EXTENSIONS, FILENAMES};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Icon {
    unicode: &'static str,
    nerd: &'static str,
    dark: u32,
    light: u32,
}

impl Icon {
    const fn new(unicode: &'static str, nerd: &'static str, dark: u32, light: u32) -> Self {
        Self {
            unicode,
            nerd,
            dark,
            light,
        }
    }

    fn color(self, theme: &str, palette: ThemePalette) -> Color {
        let [_, r, g, b] = if theme == "light" {
            self.light
        } else {
            self.dark
        }
        .to_be_bytes();
        if theme != "high-contrast" {
            return Color::Rgb(r, g, b);
        }
        let peak = r.max(g).max(b);
        if peak - r.min(g).min(b) < 32 {
            palette.text
        } else if peak == g {
            palette.success
        } else if peak == b {
            if r > g {
                palette.renamed
            } else {
                palette.accent
            }
        } else if g > b {
            palette.warning
        } else {
            palette.error
        }
    }
}

const FILE: Icon = Icon::new("□", "", 0xA0A7B4, 0x565E69);
const WORKFLOW: Icon = Icon::new("GH", "", 0xBB99FF, 0x6335A0);

fn folder(name: &str, expanded: bool) -> Icon {
    let (dark, light) = match name.to_ascii_lowercase().as_str() {
        "src" | "lib" => (0x68B5FF, 0x155FAD),
        "tests" | "test" => (0x79D790, 0x157339),
        "docs" | "doc" => (0x68DFE7, 0x046979),
        "assets" | "images" => (0xF59CC9, 0xAB3176),
        "config" | ".config" => (0xC4A7FF, 0x6144A1),
        "scripts" | "bin" => (0xF3DD69, 0x816105),
        ".github" => (WORKFLOW.dark, WORKFLOW.light),
        ".cargo" => (0xDEA584, 0x6F5242),
        _ => (0xEAB566, 0x915D16),
    };
    if expanded {
        Icon::new("📂", "", dark, light)
    } else {
        Icon::new("📁", "", dark, light)
    }
}

fn folded(key: &str) -> impl Iterator<Item = u8> + '_ {
    key.bytes().map(|byte| byte.to_ascii_lowercase())
}

// Tables are sorted by folded key, then spelling. Keep case variants adjacent.
fn lookup(table: &[(&str, Icon)], key: &str) -> Option<Icon> {
    let start = table.partition_point(|(candidate, _)| folded(candidate).lt(folded(key)));
    let mut matches = table[start..]
        .iter()
        .take_while(|(candidate, _)| candidate.eq_ignore_ascii_case(key));
    let &(first, fallback) = matches.next()?;
    if first == key {
        return Some(fallback);
    }
    Some(
        matches
            .find(|(candidate, _)| *candidate == key)
            .map_or(fallback, |(_, icon)| *icon),
    )
}

fn resolve(row: &ExplorerRow, root: &Utf8Path) -> Icon {
    let name = row.name.as_str();
    if row.is_dir {
        return folder(name, row.expanded);
    }
    if let Ok(relative) = row.path.strip_prefix(root)
        && let Some(parent) = relative.parent()
    {
        let mut parts = parent.iter();
        match (parts.next(), parts.next(), parts.next()) {
            (Some(dir), Some(sub), None)
                if dir.eq_ignore_ascii_case(".github")
                    && sub.eq_ignore_ascii_case("workflows")
                    && relative.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml")
                    }) =>
            {
                return WORKFLOW;
            }
            (Some(dir), None, None)
                if dir.eq_ignore_ascii_case(".cargo")
                    && name.eq_ignore_ascii_case("config.toml") =>
            {
                return lookup(FILENAMES, "Cargo.toml").unwrap_or(FILE);
            }
            _ => {}
        }
    }
    if let Some(icon) = lookup(FILENAMES, name) {
        return icon;
    }
    for prefix in [".env", "Dockerfile", "Containerfile"] {
        if name
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            && name[prefix.len()..].starts_with('.')
        {
            return lookup(FILENAMES, prefix).unwrap_or(FILE);
        }
    }
    // Each successive dot gives a shorter suffix, ending with the simple extension.
    name.match_indices('.')
        .filter(|(pos, _)| *pos != 0)
        .find_map(|(pos, _)| lookup(EXTENSIONS, &name[pos + 1..]))
        .unwrap_or(FILE)
}

pub(super) fn span(
    row: &ExplorerRow,
    root: &Utf8Path,
    mode: IconMode,
    theme: &str,
    palette: ThemePalette,
) -> Span<'static> {
    if mode == IconMode::Ascii {
        return Span::raw(if row.is_dir { "[D] " } else { "[F] " });
    }
    let icon = resolve(row, root);
    let (glyph, width) = if mode == IconMode::Nerd {
        (icon.nerd, 1)
    } else {
        (icon.unicode, 2)
    };
    let padding = " ".repeat((width + 1usize).saturating_sub(glyph.width()));
    Span::styled(
        format!("{glyph}{padding}"),
        Style::default().fg(icon.color(theme, palette)),
    )
}

#[cfg(all(test, feature = "tui-harness-tests"))]
mod tests;
