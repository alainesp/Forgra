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
    if !git_revision_resolves(base, "HEAD^{commit}")? {
        return Ok(GitHistorySnapshot {
            commits: Vec::new(),
            error: None,
        });
    }

    let upstream_resolves = git_revision_resolves(base, "@{upstream}^{commit}")?;
    let shared_commits = if upstream_resolves {
        Some(load_git_history_upstream_commits(base)?)
    } else {
        None
    };

    let mut args = vec![
        "log".to_owned(),
        "--graph".to_owned(),
        "--date-order".to_owned(),
        "--format=%x1f%H%x1f%h%x1f%s".to_owned(),
        "--max-count=50".to_owned(),
        "HEAD".to_owned(),
    ];
    if upstream_resolves {
        args.push("@{upstream}".to_owned());
    }

    let output = run_tui_git_checked_at(base, args)?;
    Ok(GitHistorySnapshot {
        commits: parse_git_history_log_with_shared_commits(
            &output.stdout,
            &refs,
            shared_commits.as_ref(),
        ),
        error: None,
    })
}

fn load_git_history_upstream_commits(base: &Utf8Path) -> Result<BTreeSet<String>> {
    let output = run_tui_git_checked_at(
        base,
        ["rev-list", "--date-order", "--max-count=50", "@{upstream}"],
    )?;
    Ok(parse_git_history_shared_commits(&output.stdout))
}

fn parse_git_history_shared_commits(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn git_revision_resolves(base: &Utf8Path, revision: &str) -> Result<bool> {
    let output = run_tui_git_raw_at(base, ["rev-parse", "--verify", "--quiet", revision])?;
    Ok(output.success)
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

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(in crate::tui) fn parse_git_history_log(
    output: &str,
    refs: &BTreeMap<String, Vec<GitHistoryRef>>,
) -> Vec<GitHistoryCommit> {
    parse_git_history_log_with_shared_commits(output, refs, None)
}

fn parse_git_history_log_with_shared_commits(
    output: &str,
    refs: &BTreeMap<String, Vec<GitHistoryRef>>,
    shared_commits: Option<&BTreeSet<String>>,
) -> Vec<GitHistoryCommit> {
    output
        .lines()
        .filter_map(|line| {
            let marker = line.find('\x1f')?;
            let graph = &line[..marker];
            let fields = line[marker + 1..].split('\x1f').collect::<Vec<_>>();
            if fields.len() != 3 {
                return None;
            }
            let sha = fields[0].trim();
            let short_sha = fields[1].trim();
            let subject = fields[2].trim();
            if sha.is_empty() || short_sha.is_empty() {
                return None;
            }
            let mut commit = GitHistoryCommit {
                sha: sha.to_owned(),
                short_sha: short_sha.to_owned(),
                subject: subject.to_owned(),
                refs: refs.get(sha).cloned().unwrap_or_default(),
                shared_with_remote: false,
                lane: git_graph_lane_index(graph),
            };
            commit.shared_with_remote = shared_commits
                .map(|commits| commits.contains(sha))
                .unwrap_or_else(|| commit.has_remote_ref());
            Some(commit)
        })
        .collect()
}

fn git_graph_lane_index(graph: &str) -> usize {
    graph
        .chars()
        .position(|ch| matches!(ch, '*' | 'o'))
        .map(|index| {
            graph[..index]
                .chars()
                .filter(|ch| matches!(ch, '|' | '\\' | '/'))
                .count()
        })
        .unwrap_or(0)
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
    let output =
        crate::git::run_git_checked_at(base, ["rev-list", "--parents", "-n", "1", commit])?.stdout;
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

pub(in crate::tui) fn git_history_rows(
    snapshot: &GitHistorySnapshot,
    expanded_commit: Option<&str>,
    file_cache: &BTreeMap<String, Vec<GitCommitFile>>,
    icon_mode: IconMode,
) -> Vec<GitHistoryLine> {
    if let Some(error) = &snapshot.error {
        return vec![
            GitHistoryLine::plain("history unavailable"),
            GitHistoryLine::plain(error.clone()),
        ];
    }
    if snapshot.commits.is_empty() {
        return vec![GitHistoryLine::plain("No commits found")];
    }
    let mut rows = Vec::new();
    for commit in &snapshot.commits {
        let expanded = expanded_commit == Some(commit.sha.as_str());
        rows.push(GitHistoryLine::commit(commit.clone(), expanded, icon_mode));
        if expanded {
            match file_cache.get(&commit.sha) {
                Some(files) if files.is_empty() => {
                    rows.push(GitHistoryLine::plain("  no changed files"));
                }
                Some(files) => rows.extend(files.iter().cloned().map(GitHistoryLine::file)),
                None => rows.push(GitHistoryLine::plain("  loading files...")),
            }
        }
    }
    rows
}
