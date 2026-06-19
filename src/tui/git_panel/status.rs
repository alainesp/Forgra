use super::git_command::{run_tui_git_at, run_tui_git_bytes_at};
use super::*;

pub(in crate::tui) fn try_load_git_status(base: &Utf8Path) -> Result<GitStatusSnapshot> {
    let output = run_tui_git_bytes_at(base, ["status", "--porcelain=v1", "--branch", "-z"])?;
    let mut snapshot = parse_git_status_porcelain_z(&output);
    snapshot.stashes = load_git_stashes(base)?;
    Ok(snapshot)
}

pub(in crate::tui) fn parse_git_status_porcelain_z(output: &[u8]) -> GitStatusSnapshot {
    let mut snapshot = GitStatusSnapshot::default();
    for field in output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
    {
        if let Some(branch) = field.strip_prefix(b"## ") {
            snapshot.branch = parse_git_branch(&String::from_utf8_lossy(branch));
            continue;
        }
    }
    for entry in crate::git::parse_git_status_porcelain_z(output) {
        push_git_status_entry(&mut snapshot.groups, &entry);
    }
    snapshot
}

fn push_git_status_entry(groups: &mut GitStatusGroups, entry: &crate::git::GitStatusEntry) {
    if entry.status.len() < 2 {
        return;
    }
    let path = entry.paths.first().cloned().unwrap_or_default();
    if path.is_empty() {
        return;
    }
    let old_path = entry.paths.get(1).cloned();
    let mut status_chars = entry.status.chars();
    let index = status_chars.next().unwrap_or(' ');
    let worktree = status_chars.next().unwrap_or(' ');

    if index == '?' && worktree == '?' {
        groups
            .untracked
            .push(git_change_entry(GitFileStatus::Untracked, path, old_path));
        return;
    }
    if is_conflict_status(index, worktree) {
        groups
            .conflicts
            .push(git_change_entry(GitFileStatus::Conflict, path, old_path));
        return;
    }
    if index == 'R' || worktree == 'R' {
        groups.renamed.push(git_change_entry(
            GitFileStatus::Renamed,
            path.clone(),
            old_path.clone(),
        ));
    }
    if index == 'D' || worktree == 'D' {
        groups.deleted.push(git_change_entry(
            GitFileStatus::Deleted,
            path.clone(),
            old_path.clone(),
        ));
    }
    if is_changed_status(index) {
        groups.staged.push(git_change_entry(
            GitFileStatus::Staged,
            path.clone(),
            old_path.clone(),
        ));
    }
    if is_changed_status(worktree) {
        groups
            .unstaged
            .push(git_change_entry(GitFileStatus::Unstaged, path, old_path));
    }
}

fn git_change_entry(
    status: GitFileStatus,
    path: String,
    old_path: Option<String>,
) -> GitChangeEntry {
    match old_path {
        Some(old_path) => GitChangeEntry::renamed(status, path, old_path),
        None => GitChangeEntry::new(status, path),
    }
}

fn load_git_stashes(base: &Utf8Path) -> Result<Vec<GitStashEntry>> {
    let output = run_tui_git_at(base, ["stash", "list", "--format=%gd%x1f%gs"])?;
    Ok(parse_git_stash_list(&output))
}

pub(in crate::tui) fn parse_git_stash_list(output: &str) -> Vec<GitStashEntry> {
    output
        .lines()
        .filter_map(|line| {
            let (reference, subject) = line.split_once('\x1f')?;
            let index = parse_stash_index(reference)?;
            Some(GitStashEntry {
                reference: reference.to_owned(),
                index,
                subject: subject.trim().to_owned(),
            })
        })
        .collect()
}

fn parse_stash_index(reference: &str) -> Option<usize> {
    reference
        .strip_prefix("stash@{")?
        .strip_suffix('}')?
        .parse()
        .ok()
}

pub(in crate::tui) fn parse_git_branch(text: &str) -> Option<String> {
    let branch = text
        .trim()
        .strip_prefix("No commits yet on ")
        .unwrap_or_else(|| text.trim());
    let branch = branch.split("...").next().unwrap_or(branch).trim();
    if branch.is_empty() {
        None
    } else {
        Some(branch.to_owned())
    }
}

pub(in crate::tui) fn is_conflict_status(index: char, worktree: char) -> bool {
    matches!(index, 'U')
        || matches!(worktree, 'U')
        || matches!((index, worktree), ('A', 'A') | ('D', 'D'))
}

pub(in crate::tui) fn is_changed_status(status: char) -> bool {
    !matches!(status, ' ' | '?' | '!')
}

pub(in crate::tui) fn explorer_row_status(
    base: &Utf8Path,
    row: &ExplorerRow,
    snapshot: &GitStatusSnapshot,
) -> Option<GitFileStatus> {
    let relative = row.path.strip_prefix(base).ok()?;
    let relative = relative.as_str().replace('\\', "/");
    let relative = relative.trim_end_matches('/');
    if relative.is_empty() {
        return None;
    }
    let dir_prefix = format!("{relative}/");
    git_status_paths(snapshot)
        .into_iter()
        .filter_map(|(path, status)| {
            if path == relative || (row.is_dir && path.starts_with(&dir_prefix)) {
                Some(status)
            } else {
                None
            }
        })
        .max()
}

pub(in crate::tui) fn git_status_paths(
    snapshot: &GitStatusSnapshot,
) -> Vec<(String, GitFileStatus)> {
    let mut paths = Vec::new();
    for (_, entries, status) in snapshot.groups.groups() {
        push_status_paths(&mut paths, entries, status);
    }
    paths
}

pub(in crate::tui) fn push_status_paths(
    paths: &mut Vec<(String, GitFileStatus)>,
    entries: &[GitChangeEntry],
    status: GitFileStatus,
) {
    for entry in entries {
        paths.push((entry.path.replace('\\', "/"), status));
        if let Some(old_path) = &entry.old_path {
            paths.push((old_path.replace('\\', "/"), status));
        }
    }
}
