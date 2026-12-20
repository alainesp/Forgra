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
            break;
        }
    }
    for entry in crate::git::parse_git_status_porcelain_z(output) {
        push_git_status_entry(&mut snapshot.groups, &entry);
    }
    snapshot.groups.parent_depths = distinguishing_parents(&snapshot.groups);
    snapshot
}

// Sort a separate index from the basename outward. Only adjacent names can
// have the longest shared suffix. Keep the group vectors in Git order.
fn distinguishing_parents(groups: &GitStatusGroups) -> BTreeMap<String, usize> {
    let mut paths: Vec<_> = groups.changes.keys().collect();
    fn parts(path: &str) -> impl Iterator<Item = &str> {
        path.trim_end_matches('/').rsplit('/')
    }
    paths.sort_unstable_by(|a, b| parts(a).cmp(parts(b)));
    let mut depths = BTreeMap::new();
    for pair in paths.windows(2) {
        let shared = parts(pair[0])
            .zip(parts(pair[1]))
            .take_while(|(a, b)| a == b)
            .count();
        if shared > 0 {
            for &path in pair {
                let depth = depths.entry(path.clone()).or_insert(0);
                *depth = shared.max(*depth);
            }
        }
    }
    depths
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
            .changes
            .entry(path.clone())
            .or_insert([index, worktree]);
        groups
            .untracked
            .push(git_change_entry(GitFileStatus::Untracked, path, old_path));
        return;
    }
    groups.changes.insert(path.clone(), [index, worktree]);
    if is_conflict_status(index, worktree) {
        groups
            .conflicts
            .push(git_change_entry(GitFileStatus::Conflict, path, old_path));
        return;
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
    let output = run_tui_git_at(base, ["stash", "list", "--format=%H%x1f%gd%x1f%gs"])?;
    Ok(parse_git_stash_list(&output))
}

pub(in crate::tui) fn parse_git_stash_list(output: &str) -> Vec<GitStashEntry> {
    output
        .lines()
        .filter_map(|line| {
            let (oid, rest) = line.split_once('\x1f')?;
            let (reference, subject) = rest.split_once('\x1f')?;
            let index = parse_stash_index(reference)?;
            Some(GitStashEntry {
                oid: oid.to_owned(),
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
    for (status, entries) in snapshot.groups.groups() {
        for entry in entries {
            let decoration = match snapshot.groups.change(entry).0 {
                'R' => GitFileStatus::Renamed,
                'D' => GitFileStatus::Deleted,
                _ => status,
            };
            paths.push((entry.path.replace('\\', "/"), decoration));
            if let Some(old_path) = &entry.old_path {
                paths.push((old_path.replace('\\', "/"), decoration));
            }
        }
    }
    paths
}
