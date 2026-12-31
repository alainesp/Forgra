use super::git_command::{run_tui_git_at, run_tui_git_bytes_at};
use super::*;

pub(in crate::tui) fn try_load_git_status(base: &Utf8Path) -> Result<GitStatusSnapshot> {
    // One status command carries branch, upstream, ahead/behind, changed
    // paths, and the reported stash count. Listing stashes is a separate
    // demand-driven facet (`try_load_git_stashes`).
    let output = run_tui_git_bytes_at(
        base,
        ["status", "--porcelain=v2", "--branch", "--show-stash", "-z"],
    )?;
    Ok(parse_git_status_porcelain_v2(&output))
}

pub(in crate::tui) fn try_load_git_stashes(base: &Utf8Path) -> Result<Vec<GitStashEntry>> {
    load_git_stashes(base)
}

/// Parse `git status --porcelain=v2 --branch --show-stash -z` into the same
/// snapshot shape the v1 parser produces.
pub(in crate::tui) fn parse_git_status_porcelain_v2(output: &[u8]) -> GitStatusSnapshot {
    let mut snapshot = GitStatusSnapshot::default();
    let mut fields = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .peekable();
    while let Some(field) = fields.next() {
        let text = String::from_utf8_lossy(field);
        if let Some(head) = text.strip_prefix("# branch.head ") {
            let head = head.trim();
            snapshot.branch = Some(v1_branch_label(head));
            continue;
        }
        if let Some(oid) = text.strip_prefix("# branch.oid ") {
            snapshot.head_oid = Some(oid.trim().to_owned());
            continue;
        }
        if let Some(upstream) = text.strip_prefix("# branch.upstream ") {
            snapshot.upstream = Some(upstream.trim().to_owned());
            continue;
        }
        if let Some(ab) = text.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(value) = part.strip_prefix('+') {
                    snapshot.ahead = value.parse().unwrap_or(0);
                } else if let Some(value) = part.strip_prefix('-') {
                    snapshot.behind = value.parse().unwrap_or(0);
                }
            }
            continue;
        }
        if let Some(stash) = text.strip_prefix("# stash ") {
            snapshot.stash_count = stash.trim().parse().ok();
            continue;
        }
        if text.starts_with('#') {
            continue;
        }
        let mut parts = text.splitn(9, ' ');
        // v2 uses `.` for unmodified; the snapshot groups use v1's space.
        let v1_xy = |xy: &str| xy.replace('.', " ");
        match parts.next() {
            Some("1") => {
                let xy = parts.next().unwrap_or_default();
                let path = parts.nth(6).unwrap_or_default();
                if !path.is_empty() {
                    push_git_status_entry(
                        &mut snapshot.groups,
                        &crate::git::GitStatusEntry {
                            status: v1_xy(xy),
                            paths: vec![path.to_owned()],
                        },
                    );
                }
            }
            Some("2") => {
                let xy = parts.next().unwrap_or_default();
                // Ninth field is "<score> <path>".
                let path = parts
                    .nth(6)
                    .and_then(|field| field.split_once(' ').map(|(_, rest)| rest))
                    .unwrap_or_default();
                let old_path = fields
                    .next()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
                if !path.is_empty() {
                    let mut paths = vec![path.to_owned()];
                    if let Some(old) = old_path {
                        paths.push(old);
                    }
                    push_git_status_entry(
                        &mut snapshot.groups,
                        &crate::git::GitStatusEntry {
                            status: v1_xy(xy),
                            paths,
                        },
                    );
                }
            }
            Some("u") => {
                let xy = parts.next().unwrap_or_default();
                let path = text.splitn(11, ' ').nth(10).unwrap_or_default();
                if !path.is_empty() {
                    push_git_status_entry(
                        &mut snapshot.groups,
                        &crate::git::GitStatusEntry {
                            status: v1_xy(xy),
                            paths: vec![path.to_owned()],
                        },
                    );
                }
            }
            Some("?") => {
                // Preserve leading whitespace in the literal pathname.
                let path = text.strip_prefix("? ").unwrap_or_default();
                if !path.is_empty() {
                    push_git_status_entry(
                        &mut snapshot.groups,
                        &crate::git::GitStatusEntry {
                            status: "??".to_owned(),
                            paths: vec![path.to_owned()],
                        },
                    );
                }
            }
            _ => {}
        }
    }
    // Git omits the `# stash` header entirely when the count is zero.
    if snapshot.stash_count.is_none() && snapshot.branch.is_some() {
        snapshot.stash_count = Some(0);
    }
    snapshot.groups.parent_depths = distinguishing_parents(&snapshot.groups);
    snapshot
}

/// Match the legacy v1 branch label for detached HEADs.
fn v1_branch_label(head: &str) -> String {
    if head == "(detached)" || head.starts_with("(detached from ") {
        "HEAD (no branch)".to_owned()
    } else {
        head.to_owned()
    }
}

#[cfg_attr(not(test), allow(dead_code))]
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

#[cfg_attr(not(test), allow(dead_code))]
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

fn git_status_groups_fingerprint(snapshot: &GitStatusSnapshot) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (status, entries) in snapshot.groups.groups() {
        std::mem::discriminant(&status).hash(&mut hasher);
        entries.len().hash(&mut hasher);
        for entry in entries {
            entry.path.hash(&mut hasher);
            entry.old_path.hash(&mut hasher);
            snapshot.groups.change(entry).hash(&mut hasher);
        }
    }
    hasher.finish()
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct ExplorerGitStatusIndex {
    fingerprint: Option<u64>,
    files: std::collections::HashMap<String, GitFileStatus>,
    directories: std::collections::HashMap<String, GitFileStatus>,
}

impl ExplorerGitStatusIndex {
    pub(in crate::tui) fn rebuild(&mut self, snapshot: &GitStatusSnapshot) {
        self.fingerprint = Some(git_status_groups_fingerprint(snapshot));
        self.files.clear();
        self.directories.clear();
        for (path, status) in git_status_paths(snapshot) {
            self.files
                .entry(path.clone())
                .and_modify(|current| *current = (*current).max(status))
                .or_insert(status);
            let mut prefix = path.as_str();
            while let Some(index) = prefix.rfind('/') {
                prefix = &path[..index];
                if prefix.is_empty() {
                    break;
                }
                self.directories
                    .entry(prefix.to_owned())
                    .and_modify(|current| *current = (*current).max(status))
                    .or_insert(status);
            }
        }
    }

    pub(in crate::tui) fn matches(&self, snapshot: &GitStatusSnapshot) -> bool {
        self.fingerprint == Some(git_status_groups_fingerprint(snapshot))
    }

    pub(in crate::tui) fn status(
        &self,
        base: &Utf8Path,
        row: &ExplorerRow,
    ) -> Option<GitFileStatus> {
        let relative = row.path.strip_prefix(base).ok()?;
        let relative = relative.as_str().replace('\\', "/");
        let relative = relative.trim_end_matches('/');
        if relative.is_empty() {
            return None;
        }
        if row.is_dir {
            self.directories.get(relative).copied()
        } else {
            self.files.get(relative).copied()
        }
    }
}

#[cfg(test)]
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
