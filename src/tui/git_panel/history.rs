use super::git_command::{
    run_tui_git_at, run_tui_git_bytes_at, run_tui_git_checked_at, run_tui_git_raw_at,
};
use super::*;

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(in crate::tui) fn load_git_history(base: &Utf8Path) -> GitHistorySnapshot {
    match try_load_git_history(base) {
        Ok(snapshot) => snapshot,
        Err(error) => GitHistorySnapshot::unavailable(format!("{error:#}")),
    }
}

pub(in crate::tui) fn try_load_git_history(base: &Utf8Path) -> Result<GitHistorySnapshot> {
    let refs = parse_git_history_refs(&run_tui_git_at(
        base,
        [
            "for-each-ref",
            "--format=%(objectname)\t%(*objectname)\t%(refname)\t%(refname:short)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?);
    let Some(head) = resolve_history_revision(base, "HEAD^{commit}")? else {
        return Ok(GitHistorySnapshot::default());
    };
    let upstream = resolve_history_revision(base, "@{upstream}^{commit}")?;
    let mut statuses = BTreeMap::new();
    if let Some(upstream) = &upstream {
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
        "--format=%x1f%H%x1f%h%x1f%s".to_owned(),
        "--max-count=50".to_owned(),
        head,
    ];
    args.extend(upstream);

    let output = run_tui_git_checked_at(base, args)?;
    Ok(GitHistorySnapshot {
        commits: parse_git_history_log(&output.stdout, &refs, &statuses),
        error: None,
    })
}

fn resolve_history_revision(base: &Utf8Path, revision: &str) -> Result<Option<String>> {
    let output = run_tui_git_raw_at(base, ["rev-parse", "--verify", "--quiet", revision])?;
    Ok(output.success.then(|| output.stdout.trim().to_owned()))
}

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
            let fields = line[marker + 1..].splitn(3, '\x1f').collect::<Vec<_>>();
            if fields.len() != 3 {
                return None;
            }
            let sha = fields[0].trim();
            let short_sha = fields[1].trim();
            let subject = fields[2].trim();
            if sha.is_empty() || short_sha.is_empty() {
                return None;
            }
            Some(GitHistoryCommit {
                sha: sha.to_owned(),
                short_sha: short_sha.to_owned(),
                subject: subject.to_owned(),
                refs: refs.get(sha).cloned().unwrap_or_default(),
                status: statuses
                    .get(sha)
                    .copied()
                    .unwrap_or(GitHistoryCommitStatus::Unmarked),
            })
        })
        .collect()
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
