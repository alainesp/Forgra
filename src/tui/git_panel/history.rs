use super::git_command::{run_tui_git_bytes_at, run_tui_git_checked_at, run_tui_git_raw_at};
use super::*;

#[cfg(test)]
pub(in crate::tui) fn load_git_history(base: &Utf8Path) -> GitHistorySnapshot {
    match try_load_git_history_with_upstream(base, None, None) {
        Ok(snapshot) => snapshot,
        Err(error) => GitHistorySnapshot::unavailable(format!("{error:#}")),
    }
}

#[allow(dead_code)]
pub(in crate::tui) fn try_load_git_history(base: &Utf8Path) -> Result<GitHistorySnapshot> {
    try_load_git_history_with_upstream(base, None, None)
}

/// History load reusing the upstream and HEAD oid already reported by the
/// status snapshot in the same refresh, avoiding separate rev-parse calls.
pub(in crate::tui) fn try_load_git_history_with_upstream(
    base: &Utf8Path,
    upstream_name: Option<&str>,
    head_oid: Option<&str>,
) -> Result<GitHistorySnapshot> {
    try_load_git_history_inner(base, upstream_name.map(str::to_owned), head_oid, None)
}

pub(in crate::tui) fn try_load_git_history_with_status(
    base: &Utf8Path,
    upstream_name: Option<&str>,
    head_oid: Option<&str>,
    ahead: usize,
    behind: usize,
) -> Result<GitHistorySnapshot> {
    try_load_git_history_inner(
        base,
        upstream_name.map(str::to_owned),
        head_oid,
        Some((ahead, behind)),
    )
}

fn try_load_git_history_inner(
    base: &Utf8Path,
    upstream_name: Option<String>,
    head_oid: Option<&str>,
    status_counts: Option<(usize, usize)>,
) -> Result<GitHistorySnapshot> {
    if head_oid == Some("(initial)") {
        return Ok(GitHistorySnapshot::default());
    }
    let head =
        match head_oid.filter(|oid| oid.len() >= 7 && oid.bytes().all(|b| b.is_ascii_hexdigit())) {
            Some(oid) => oid.to_owned(),
            None => match resolve_history_revision(base, "HEAD^{commit}")? {
                Some(head) => head,
                None => return Ok(GitHistorySnapshot::default()),
            },
        };
    let upstream = match upstream_name {
        // The status snapshot already proved this upstream exists; the
        // rev-list range and log both accept the symbolic name directly.
        Some(name) => Some(name),
        // Status ran in this refresh and reported no upstream.
        None if head_oid.is_some() => None,
        None => resolve_history_revision(base, "@{upstream}^{commit}")?,
    };
    let mut statuses = BTreeMap::new();
    if let Some(upstream) = &upstream
        && status_counts != Some((0, 0))
    {
        let range = format!("{head}...{upstream}");
        let output = run_tui_git_checked_at(
            base,
            [
                "rev-list",
                "--left-right",
                "--date-order",
                "--max-count=50",
                &range,
            ],
        )?;
        for line in output.stdout.lines() {
            let line = line.trim();
            let status = match line.chars().next() {
                Some('<') => GitHistoryCommitStatus::LocalOnly,
                Some('>') => GitHistoryCommitStatus::UpstreamOnly,
                _ => continue,
            };
            let sha = line[1..].trim();
            if !sha.is_empty() {
                statuses.insert(sha.to_owned(), status);
            }
        }
    }

    let mut args = vec![
        "log".to_owned(),
        "--graph".to_owned(),
        "--date-order".to_owned(),
        "--decorate=full".to_owned(),
        "--format=%x1f%H%x1f%h%x1f%D%x1f%s".to_owned(),
        "--max-count=50".to_owned(),
        head,
    ];
    args.extend(upstream);

    let output = run_tui_git_checked_at(base, args)?;
    Ok(GitHistorySnapshot {
        commits: parse_git_history_log(&output.stdout, &BTreeMap::new(), &statuses),
        error: None,
    })
}

fn resolve_history_revision(base: &Utf8Path, revision: &str) -> Result<Option<String>> {
    let output = run_tui_git_raw_at(base, ["rev-parse", "--verify", "--quiet", revision])?;
    Ok(output.success.then(|| output.stdout.trim().to_owned()))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::tui) fn parse_git_history_refs(output: &str) -> BTreeMap<String, Vec<GitHistoryRef>> {
    let mut refs: BTreeMap<String, Vec<GitHistoryRef>> = BTreeMap::new();
    for line in output.lines() {
        let parts = split_git_history_ref_fields(line);
        if parts.len() != 4 {
            continue;
        }
        let object = parts[0].trim();
        let peeled = parts[1].trim();
        let full = parts[2].trim();
        let short = parts[3].trim();
        if object.is_empty() || full.is_empty() || short.is_empty() {
            continue;
        }
        let Some(kind) = git_history_ref_kind(full) else {
            continue;
        };
        if kind == GitHistoryRefKind::Remote && full.ends_with("/HEAD") {
            continue;
        }
        let sha = if peeled.is_empty() { object } else { peeled };
        refs.entry(sha.to_owned()).or_default().push(GitHistoryRef {
            name: short.to_owned(),
            kind,
        });
    }
    for refs in refs.values_mut() {
        refs.sort_by_key(|reference| (reference.kind_sort_key(), reference.name.clone()));
    }
    refs
}

fn split_git_history_ref_fields(line: &str) -> Vec<&str> {
    if line.contains('\x1f') {
        line.split('\x1f').collect()
    } else {
        line.split('\t').collect()
    }
}

fn git_history_ref_kind(full: &str) -> Option<GitHistoryRefKind> {
    if full.starts_with("refs/heads/") {
        Some(GitHistoryRefKind::Local)
    } else if full.starts_with("refs/remotes/") {
        Some(GitHistoryRefKind::Remote)
    } else if full.starts_with("refs/tags/") {
        Some(GitHistoryRefKind::Tag)
    } else {
        None
    }
}

impl GitHistoryRef {
    fn kind_sort_key(&self) -> u8 {
        match self.kind {
            GitHistoryRefKind::Local => 0,
            GitHistoryRefKind::Remote => 1,
            GitHistoryRefKind::Tag => 2,
        }
    }
}

pub(in crate::tui) fn parse_git_history_log(
    output: &str,
    refs: &BTreeMap<String, Vec<GitHistoryRef>>,
    statuses: &BTreeMap<String, GitHistoryCommitStatus>,
) -> Vec<GitHistoryCommit> {
    output
        .lines()
        .filter_map(|line| {
            let marker = line.find('\x1f')?;
            let fields = line[marker + 1..].splitn(4, '\x1f').collect::<Vec<_>>();
            // Four fields carry %D decorations before the subject; legacy
            // three-field lines fall back to the caller-supplied refs map.
            let (sha, short_sha, decorations, subject) = match fields.len() {
                4 => (
                    fields[0].trim(),
                    fields[1].trim(),
                    fields[2].trim(),
                    fields[3].trim(),
                ),
                3 => (fields[0].trim(), fields[1].trim(), "", fields[2].trim()),
                _ => return None,
            };
            if sha.is_empty() || short_sha.is_empty() {
                return None;
            }
            let commit_refs = if decorations.is_empty() {
                refs.get(sha).cloned().unwrap_or_default()
            } else {
                parse_git_history_decorations(decorations)
            };
            Some(GitHistoryCommit {
                sha: sha.to_owned(),
                short_sha: short_sha.to_owned(),
                subject: subject.to_owned(),
                refs: commit_refs,
                status: statuses
                    .get(sha)
                    .copied()
                    .unwrap_or(GitHistoryCommitStatus::Unmarked),
            })
        })
        .collect()
}

/// Parse `%D` decorations from `--decorate=full` output, e.g.
/// `HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1`.
fn parse_git_history_decorations(text: &str) -> Vec<GitHistoryRef> {
    let mut refs: Vec<GitHistoryRef> = Vec::new();
    for token in text.split(", ") {
        let token = token.trim();
        let target = token.strip_prefix("HEAD -> ").unwrap_or(token);
        let (kind, name) = if let Some(name) = target.strip_prefix("refs/heads/") {
            (GitHistoryRefKind::Local, name)
        } else if let Some(name) = target.strip_prefix("refs/remotes/") {
            (GitHistoryRefKind::Remote, name)
        } else if let Some(name) = target.strip_prefix("tag: refs/tags/") {
            (GitHistoryRefKind::Tag, name)
        } else {
            continue;
        };
        if kind == GitHistoryRefKind::Remote && name.ends_with("/HEAD") {
            continue;
        }
        let reference = GitHistoryRef {
            name: name.to_owned(),
            kind,
        };
        if !refs.contains(&reference) {
            refs.push(reference);
        }
    }
    refs.sort_by_key(|reference| (reference.kind_sort_key(), reference.name.clone()));
    refs
}

pub(in crate::tui) fn load_git_commit_files(
    base: &Utf8Path,
    commit: &str,
    short_commit: &str,
) -> Result<Vec<GitCommitFile>> {
    let parent = git_commit_first_parent(base, commit)?;
    let parent_short = parent.as_deref().map(short_git_sha);
    let output = if let Some(parent) = parent.as_deref() {
        run_tui_git_bytes_at(
            base,
            [
                "diff-tree",
                "--no-commit-id",
                "--name-status",
                "-z",
                "-r",
                "-M",
                parent,
                commit,
            ],
        )?
    } else {
        run_tui_git_bytes_at(
            base,
            [
                "diff-tree",
                "--no-commit-id",
                "--name-status",
                "-z",
                "-r",
                "-M",
                "--root",
                commit,
            ],
        )?
    };
    Ok(parse_git_commit_file_status_z(
        &output,
        commit,
        short_commit,
        parent.as_deref(),
        parent_short.as_deref(),
    ))
}

fn git_commit_first_parent(base: &Utf8Path, commit: &str) -> Result<Option<String>> {
    let output = run_tui_git_checked_at(base, ["rev-list", "--parents", "-n", "1", commit])?.stdout;
    let mut parts = output.split_whitespace();
    let _commit = parts.next();
    Ok(parts.next().map(str::to_owned))
}

pub(in crate::tui) fn short_git_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

pub(in crate::tui) fn parse_git_commit_file_status_z(
    output: &[u8],
    commit: &str,
    short_commit: &str,
    parent: Option<&str>,
    parent_short: Option<&str>,
) -> Vec<GitCommitFile> {
    crate::git::parse_git_name_status_z(output)
        .into_iter()
        .filter_map(|entry| {
            let status = entry.status.trim();
            let status_char = status.chars().next()?;
            let (file_status, old_path, path) = match status_char {
                'A' => (
                    GitCommitFileStatus::Added,
                    None,
                    entry.paths.first()?.as_str(),
                ),
                'M' | 'T' => (
                    GitCommitFileStatus::Modified,
                    None,
                    entry.paths.first()?.as_str(),
                ),
                'D' => (
                    GitCommitFileStatus::Deleted,
                    None,
                    entry.paths.first()?.as_str(),
                ),
                'R' => (
                    GitCommitFileStatus::Renamed,
                    Some(entry.paths.first()?.clone()),
                    entry.paths.get(1)?.as_str(),
                ),
                _ => return None,
            };
            Some(GitCommitFile {
                commit: commit.to_owned(),
                short_commit: short_commit.to_owned(),
                parent: parent.map(str::to_owned),
                parent_short: parent_short.map(str::to_owned),
                path: path.to_owned(),
                old_path,
                status: file_status,
            })
        })
        .collect()
}
