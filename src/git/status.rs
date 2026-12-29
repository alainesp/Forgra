pub(crate) fn conflict_status(cwd: &Utf8Path) -> Result<String> {
    fn display(path: &str) -> String {
        if !path.contains(" -> ")
            && !path.contains(['"', '\\'])
            && !path.chars().any(char::is_control)
        {
            return path.to_owned();
        }
        let mut text = String::from("\"");
        for c in path.chars() {
            match c {
                '"' | '\\' => {
                    text.push('\\');
                    text.push(c);
                }
                c if c.is_ascii_control() => text.push_str(&format!("\\{:03o}", c as u8)),
                _ => text.push(c),
            }
        }
        text.push('"');
        text
    }
    let bytes = run_git_bytes_at(cwd, ["status", "--porcelain=v1", "-z"])?;
    let mut text = String::new();
    for entry in parse_git_status_porcelain_z(&bytes) {
        let Some(dest) = entry.paths.first() else {
            continue;
        };
        text.push_str(&entry.status);
        text.push(' ');
        if let Some(old) = entry.paths.get(1) {
            text.push_str(&display(old));
            text.push_str(" -> ");
        }
        text.push_str(&display(dest));
        text.push('\n');
    }
    Ok(text)
}

pub(crate) struct ParsedGitConflictStatusRow<'a> {
    pub(crate) line: &'a str,
    pub(crate) status: Option<(char, char)>,
    pub(crate) remainder: &'a str,
    pub(crate) original_path: Option<String>,
    pub(crate) destination_path: Option<String>,
}

pub(crate) fn parse_git_conflict_status_row(line: &str) -> ParsedGitConflictStatusRow<'_> {
    let malformed = || ParsedGitConflictStatusRow {
        line,
        status: None,
        remainder: line,
        original_path: None,
        destination_path: None,
    };
    let bytes = line.as_bytes();
    if bytes.len() < 4 || bytes[2] != b' ' || !bytes[0].is_ascii() || !bytes[1].is_ascii() {
        return malformed();
    }
    let remainder = &line[3..];
    if remainder.is_empty() {
        return malformed();
    }
    let status = (bytes[0] as char, bytes[1] as char);
    let decode = |raw: &str| {
        if raw.is_empty() {
            return None;
        }
        if !raw.starts_with('"') {
            return Some(raw.to_owned());
        }
        let mut escaped = false;
        for (i, c) in raw.char_indices().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
            }
            if c == '"' {
                return (i + 1 == raw.len() && i > 1)
                    .then(|| crate::git::decode_git_c_style_quoted_path(raw));
            }
        }
        None
    };
    let mut original_path = None;
    let destination_path = if matches!(status.0, 'R' | 'C') || matches!(status.1, 'R' | 'C') {
        split_git_conflict_rename_remainder(remainder).and_then(|(old, new)| {
            if !new.starts_with('"') && new.contains(" -> ") {
                return None;
            }
            let path = decode(new)?;
            original_path = Some(decode(old)?);
            Some(path)
        })
    } else {
        decode(remainder)
    };
    ParsedGitConflictStatusRow {
        line,
        status: Some(status),
        remainder,
        original_path,
        destination_path,
    }
}

fn split_git_conflict_rename_remainder(remainder: &str) -> Option<(&str, &str)> {
    if remainder.starts_with('"') {
        let bytes = remainder.as_bytes();
        let mut index = 1;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => index += 2,
                b'"' => {
                    let old = &remainder[..=index];
                    let new = remainder[index + 1..].strip_prefix(" -> ")?;
                    return Some((old, new));
                }
                _ => index += 1,
            }
        }
        None
    } else {
        remainder.split_once(" -> ")
    }
}

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use camino::{Utf8Component, Utf8Path};

use super::commands::run_git_bytes_at;
use super::repo::GitRepo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitStatusEntry {
    pub(crate) status: String,
    pub(crate) paths: Vec<String>,
}

impl GitStatusEntry {
    pub(crate) fn touches_path(&self, path: &str) -> bool {
        !self.status.is_empty() && self.paths.iter().any(|entry_path| entry_path == path)
    }

    fn is_staged(&self) -> bool {
        self.status
            .as_bytes()
            .first()
            .is_some_and(|status| !matches!(status, b' ' | b'?' | b'!'))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitNameStatusEntry {
    pub(crate) status: String,
    pub(crate) paths: Vec<String>,
}

impl GitRepo {
    pub(crate) fn dirty_paths(&self) -> Result<BTreeSet<String>> {
        let entries = self.dirty_status_entries()?;
        Ok(status_entries_dirty_paths(&entries))
    }

    pub(crate) fn dirty_status_entries(&self) -> Result<Vec<GitStatusEntry>> {
        let status = run_git_bytes_at(&self.root, ["status", "--porcelain=v1", "-z"])?;
        Ok(parse_git_status_porcelain_z(&status))
    }

    pub(crate) fn staged_paths(&self) -> Result<Vec<String>> {
        let status = run_git_bytes_at(&self.root, ["status", "--porcelain=v1", "-z"])?;
        Ok(
            status_entries_staged_paths(&parse_git_status_porcelain_z(&status))
                .into_iter()
                .collect(),
        )
    }

    pub(crate) fn normalize_selected_paths(&self, paths: &[String]) -> Result<Vec<String>> {
        if paths.is_empty() {
            bail!("no paths selected for commit");
        }
        let mut seen = BTreeSet::new();
        let mut normalized = Vec::new();
        for path in paths {
            let path = normalize_selected_path(&self.root, path)?;
            if seen.insert(path.clone()) {
                normalized.push(path);
            }
        }
        if normalized.is_empty() {
            bail!("no paths selected for commit");
        }
        Ok(normalized)
    }
}

pub(super) fn run_git_nul_path_list<const N: usize>(
    cwd: &Utf8Path,
    args: [&str; N],
) -> Result<Vec<String>> {
    Ok(parse_nul_terminated_paths(&run_git_bytes_at(cwd, args)?)
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

pub(crate) fn parse_nul_terminated_paths(output: &[u8]) -> Vec<String> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

pub(crate) fn parse_git_status_porcelain_z(output: &[u8]) -> Vec<GitStatusEntry> {
    let fields = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>();
    let mut entries = Vec::new();
    let mut index = 0;

    while index < fields.len() {
        let field = fields[index];
        index += 1;
        if field.len() < 3 {
            continue;
        }
        if field.starts_with(b"## ") {
            continue;
        }

        let status = String::from_utf8_lossy(&field[..2]).into_owned();
        let path_start = if field.get(2) == Some(&b' ') { 3 } else { 2 };
        let mut paths = vec![String::from_utf8_lossy(&field[path_start..]).into_owned()];
        if status
            .as_bytes()
            .iter()
            .any(|byte| matches!(byte, b'R' | b'C'))
            && let Some(from_path) = fields.get(index)
        {
            paths.push(String::from_utf8_lossy(from_path).into_owned());
            index += 1;
        }
        entries.push(GitStatusEntry { status, paths });
    }

    entries
}

pub(crate) fn status_entries_dirty_paths(entries: &[GitStatusEntry]) -> BTreeSet<String> {
    entries
        .iter()
        .flat_map(|entry| entry.paths.iter().cloned())
        .filter(|path| !path.is_empty())
        .collect()
}

pub(crate) fn status_entries_staged_paths(entries: &[GitStatusEntry]) -> BTreeSet<String> {
    entries
        .iter()
        .filter(|entry| entry.is_staged())
        .flat_map(|entry| entry.paths.iter().cloned())
        .filter(|path| !path.is_empty())
        .collect()
}

fn normalize_selected_path(root: &Utf8Path, raw: &str) -> Result<String> {
    if raw.is_empty() {
        bail!("selected path is empty");
    }

    let path = Utf8Path::new(raw);
    if path.is_absolute() {
        bail!("selected path must be repo-relative: {raw}");
    }

    let mut has_prefix_or_root = false;
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Utf8Component::Prefix(_) | Utf8Component::RootDir => {
                has_prefix_or_root = true;
            }
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => {
                bail!("selected path cannot contain parent components: {raw}");
            }
            Utf8Component::Normal(part) => parts.push(part.to_owned()),
        }
    }

    if has_prefix_or_root {
        bail!("selected path must be repo-relative: {raw}");
    }
    if parts.is_empty() {
        bail!("selected path is empty after normalization: {raw}");
    }

    let normalized = parts.join("/");
    if root.join(&normalized).is_dir() {
        bail!("selected path is a directory, not a file: {normalized}");
    }
    Ok(normalized)
}

pub(crate) fn parse_git_name_status_z(output: &[u8]) -> Vec<GitNameStatusEntry> {
    let fields = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>();
    let mut entries = Vec::new();
    let mut index = 0;

    while index < fields.len() {
        let status = String::from_utf8_lossy(fields[index]).into_owned();
        index += 1;
        if index >= fields.len() {
            break;
        }

        let status_kind = status.as_bytes().first().copied();
        let mut paths = Vec::new();
        if matches!(status_kind, Some(b'R' | b'C')) {
            paths.push(String::from_utf8_lossy(fields[index]).into_owned());
            index += 1;
            if let Some(path) = fields.get(index) {
                paths.push(String::from_utf8_lossy(path).into_owned());
                index += 1;
            }
        } else {
            paths.push(String::from_utf8_lossy(fields[index]).into_owned());
            index += 1;
        }
        entries.push(GitNameStatusEntry { status, paths });
    }

    entries
}

/// One entry from `git diff --raw -z` output with old/new object IDs and
/// the literal path or old/new rename pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawDiffEntry {
    pub(crate) status: String,
    pub(crate) old_mode: String,
    pub(crate) new_mode: String,
    pub(crate) old_oid: String,
    pub(crate) new_oid: String,
    pub(crate) paths: Vec<String>,
}

impl RawDiffEntry {
    pub(crate) fn is_rename_or_copy(&self) -> bool {
        self.status.starts_with('R') || self.status.starts_with('C')
    }

    pub(crate) fn has_old_blob(&self) -> bool {
        self.old_mode != "000000" && self.old_oid.bytes().any(|byte| byte != b'0')
    }

    pub(crate) fn has_new_blob(&self) -> bool {
        self.new_mode != "000000" && self.new_oid.bytes().any(|byte| byte != b'0')
    }
}

/// Parse `git diff --raw -z` output. Each header is followed by one path, or
/// old then new paths for renames/copies.
pub(crate) fn parse_raw_diff_entries(output: &[u8]) -> Vec<RawDiffEntry> {
    let fields: Vec<&[u8]> = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    let mut entries = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let header = String::from_utf8_lossy(fields[index]);
        index += 1;
        let mut parts = header.trim_start_matches(':').split_whitespace();
        let old_mode = parts.next().unwrap_or_default().to_owned();
        let new_mode = parts.next().unwrap_or_default().to_owned();
        let old_oid = parts.next().unwrap_or_default().to_owned();
        let new_oid = parts.next().unwrap_or_default().to_owned();
        let status = parts.next().unwrap_or_default().to_owned();
        let rename = status.starts_with('R') || status.starts_with('C');
        let mut paths = Vec::new();
        for _ in 0..if rename { 2 } else { 1 } {
            let Some(path) = fields.get(index) else {
                break;
            };
            paths.push(String::from_utf8_lossy(path).into_owned());
            index += 1;
        }
        if paths.is_empty() {
            continue;
        }
        entries.push(RawDiffEntry {
            status,
            old_mode,
            new_mode,
            old_oid,
            new_oid,
            paths,
        });
    }
    entries
}

pub(super) fn parse_git_name_status_z_paths(output: &[u8]) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for entry in parse_git_name_status_z(output) {
        paths.extend(entry.paths);
    }
    paths
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use crate::git::test_support::temp_git_repo;

    use super::*;

    #[test]
    fn conflict_rows_distinguish_literal_arrows() {
        let row = parse_git_conflict_status_row(r#"R  "a -> b" -> "new λ""#);
        assert_eq!(row.original_path.as_deref(), Some("a -> b"));
        assert_eq!(row.destination_path.as_deref(), Some("new λ"));
        assert_eq!(
            parse_git_conflict_status_row("C  old -> new")
                .original_path
                .as_deref(),
            Some("old")
        );
        assert_eq!(
            parse_git_conflict_status_row(" M a -> b")
                .destination_path
                .as_deref(),
            Some("a -> b")
        );
        for invalid in ["R  a -> b -> c", "C  old -> \"unterminated", "R  old"] {
            assert!(
                parse_git_conflict_status_row(invalid)
                    .destination_path
                    .is_none()
            );
        }
    }

    #[test]
    fn parses_nul_status_and_name_status_paths() {
        let status = b"## main...origin/main\0 M spaced name.txt\0R  new name.txt\0old name.txt\0";
        let entries = parse_git_status_porcelain_z(status);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            status_entries_dirty_paths(&entries),
            BTreeSet::from([
                "old name.txt".to_owned(),
                "new name.txt".to_owned(),
                "spaced name.txt".to_owned(),
            ])
        );
        assert_eq!(
            status_entries_staged_paths(&entries),
            BTreeSet::from(["new name.txt".to_owned(), "old name.txt".to_owned()])
        );

        let name_status =
            b"M\0plain.txt\0R100\0old name.txt\0new name.txt\0C100\0src.txt\0copy.txt\0";
        let entries = parse_git_name_status_z(name_status);
        assert_eq!(
            entries,
            vec![
                GitNameStatusEntry {
                    status: "M".to_owned(),
                    paths: vec!["plain.txt".to_owned()],
                },
                GitNameStatusEntry {
                    status: "R100".to_owned(),
                    paths: vec!["old name.txt".to_owned(), "new name.txt".to_owned()],
                },
                GitNameStatusEntry {
                    status: "C100".to_owned(),
                    paths: vec!["src.txt".to_owned(), "copy.txt".to_owned()],
                },
            ]
        );

        let changed = parse_git_name_status_z_paths(name_status);
        assert_eq!(
            changed,
            BTreeSet::from([
                "copy.txt".to_owned(),
                "new name.txt".to_owned(),
                "old name.txt".to_owned(),
                "plain.txt".to_owned(),
                "src.txt".to_owned(),
            ])
        );
    }

    #[test]
    fn selected_path_normalization_rejects_unsafe_paths_and_directories() {
        let (_temp, repo) = temp_git_repo();
        fs::create_dir_all(repo.root.join("dir")).unwrap();
        let absolute = if cfg!(windows) {
            "C:/outside.txt"
        } else {
            "/outside.txt"
        };

        for path in ["", ".", "../escape.txt", "dir/../escape.txt", absolute] {
            assert!(
                repo.normalize_selected_paths(&[path.to_owned()]).is_err(),
                "expected selected path to be rejected: {path:?}"
            );
        }

        let directory_error = repo
            .normalize_selected_paths(&["dir/.".to_owned()])
            .unwrap_err();
        assert!(format!("{directory_error:#}").contains("directory"));

        let normalized = repo
            .normalize_selected_paths(&["./dir/./file.txt".to_owned(), "dir/file.txt".to_owned()])
            .unwrap();
        assert_eq!(normalized, vec!["dir/file.txt".to_owned()]);

        let spaced = repo
            .normalize_selected_paths(&[
                " leading.txt".to_owned(),
                "trailing.txt ".to_owned(),
                "./dir/./ spaced name.txt ".to_owned(),
                " leading.txt".to_owned(),
            ])
            .unwrap();
        assert_eq!(
            spaced,
            vec![
                " leading.txt".to_owned(),
                "trailing.txt ".to_owned(),
                "dir/ spaced name.txt ".to_owned()
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn literal_path_staging_handles_pathspec_looking_filenames() {
        let (_temp, repo) = temp_git_repo();
        let magic = ":(glob)*.txt";
        fs::write(repo.root.join(magic), "magic\n").unwrap();
        fs::write(repo.root.join("other.txt"), "other\n").unwrap();

        repo.stage_paths(&[magic.to_owned()]).unwrap();

        assert_eq!(repo.staged_paths().unwrap(), vec![magic.to_owned()]);
        let status = repo.status_porcelain().unwrap();
        assert!(status.contains("A  :(glob)*.txt"), "{status}");
        assert!(status.contains("?? other.txt"), "{status}");
    }
}
