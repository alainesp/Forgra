//! Repository context, invocation intent, spawn observation, and batch primitives.
//!
//! A [`RepoContext`] carries already-resolved paths. It is never authorization
//! evidence: trust decisions use a fresh [`VerifiedRepoHandle`] instead.
use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};

use super::commands::{git_command, run_git_raw_with_env_at};
use super::repo::managed_slot_for_git_root;
use crate::bounded_process::run_interactive;
use crate::workflows::types::HarnessKind;

/// Intent attached to one Git request. Background inspection must never fetch
/// or take optional locks; explicit and mutating work keeps its usual behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Mutation/QueueOrCapture complete the intent taxonomy for callers.
pub(crate) enum GitInvocationIntent {
    BackgroundInspection,
    ExplicitLoad,
    Mutation,
    QueueOrCapture,
}

thread_local! {
    static GIT_INTENT: std::cell::Cell<Option<GitInvocationIntent>> =
        const { std::cell::Cell::new(None) };
}

// Git work is blocking, so intent is scoped synchronously inside the
// blocking closure that spawns Git.
pub(crate) fn with_git_intent_sync<R>(intent: GitInvocationIntent, work: impl FnOnce() -> R) -> R {
    let previous = GIT_INTENT.with(|cell| cell.replace(Some(intent)));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    GIT_INTENT.with(|cell| cell.set(previous));
    match result {
        Ok(value) => value,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

pub(crate) fn active_git_intent() -> Option<GitInvocationIntent> {
    GIT_INTENT.with(|cell| cell.get())
}

/// Environment for background inspection. Applied in `git_command_for_platform`
/// through the active intent; kept here so tests can assert the exact set.
pub(crate) fn background_inspection_env() -> [(&'static str, &'static str); 5] {
    [
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_LAZY_FETCH", "0"),
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("LC_ALL", "C"),
    ]
}

// Test-only spawn observer. Attached to one operation's thread; there is no
// production counter or exposed diagnostic state.
#[cfg(test)]
thread_local! {
    static SPAWN_LOG: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct SpawnObserverGuard;

#[cfg(test)]
impl SpawnObserverGuard {
    pub(crate) fn start() -> Self {
        SPAWN_LOG.with(|log| *log.borrow_mut() = Some(Vec::new()));
        Self
    }

    pub(crate) fn recorded() -> Vec<String> {
        SPAWN_LOG.with(|log| log.borrow().clone().unwrap_or_default())
    }

    pub(crate) fn count() -> usize {
        Self::recorded().len()
    }

    pub(crate) fn count_matching(needle: &str) -> usize {
        Self::recorded()
            .iter()
            .filter(|label| label.contains(needle))
            .count()
    }
}

#[cfg(test)]
impl Drop for SpawnObserverGuard {
    fn drop(&mut self) {
        SPAWN_LOG.with(|log| *log.borrow_mut() = None);
    }
}

#[cfg(test)]
pub(crate) fn note_git_spawn() {
    SPAWN_LOG.with(|log| {
        if let Some(entries) = log.borrow_mut().as_mut() {
            entries.push("git".to_owned());
        }
    });
}

#[cfg(test)]
pub(crate) fn note_git_spawn_args(args: &[std::ffi::OsString]) {
    let label = git_spawn_label(args);
    SPAWN_LOG.with(|log| {
        if let Some(entries) = log.borrow_mut().as_mut() {
            match entries.last_mut() {
                Some(last) if last == "git" => *last = label,
                _ => entries.push(label),
            }
        }
    });
}

#[cfg(not(test))]
pub(crate) fn note_git_spawn() {}

#[cfg(not(test))]
pub(crate) fn note_git_spawn_args(_args: &[std::ffi::OsString]) {}

#[cfg(test)]
fn git_spawn_label(args: &[std::ffi::OsString]) -> String {
    let tokens = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if token == "-c" || token == "-C" {
            index += 2;
            continue;
        }
        if token.starts_with('-') {
            index += 1;
            continue;
        }
        return format!("git {token}");
    }
    "git".to_owned()
}

/// Immutable resolved paths for one worktree. Derived from a single combined
/// `rev-parse` invocation; safe to reuse for path calculations only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoContext {
    pub(crate) root: Utf8PathBuf,
    pub(crate) git_dir: Utf8PathBuf,
    pub(crate) common_dir: Utf8PathBuf,
    pub(crate) index_path: Utf8PathBuf,
}

impl RepoContext {
    /// Resolve all paths in one invocation. A path that is not a repository
    /// yields `Ok(None)`; fatal Git, ownership, configuration, or malformed
    /// gitfile errors remain errors, preserving the previous distinction.
    pub(crate) fn resolve(target: &Utf8Path) -> Result<Option<Self>> {
        let output = run_git_raw_with_env_at(
            target,
            [
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--absolute-git-dir",
                "--git-common-dir",
                "--git-path",
                "index",
            ],
            [("LC_ALL", "C")],
        )?;
        if !output.success {
            if output
                .stderr
                .lines()
                .any(|line| line.starts_with("fatal: not a git repository ("))
            {
                return Ok(None);
            }
            bail!(
                "resolving repository context at {target}: {}",
                output.stderr.trim_end()
            );
        }
        parse_repo_context_output(target, &output.stdout).map(Some)
    }

    pub(crate) fn identity(&self) -> &Utf8Path {
        &self.common_dir
    }

    pub(crate) fn info_dir(&self) -> Utf8PathBuf {
        // Canonicalization introduces a Windows verbatim prefix; Git and the
        // legacy trust-path lookup use ordinary paths.
        let common = super::commands::git_env_path(&self.common_dir);
        Utf8Path::new(common.as_ref()).join("info")
    }

    /// Repository trust record path for one harness, matching
    /// `crate::trust_store::trust_path` without another Git invocation.
    pub(crate) fn trust_path(&self, harness: HarnessKind) -> Utf8PathBuf {
        // The trust record is named for the provider id, not the `agy`
        // command: `forgra-antigravity-trust.json`.
        let stem = match harness.real_kind() {
            HarnessKind::Antigravity => "antigravity",
            other => other.command_name(),
        };
        self.info_dir().join(format!("forgra-{stem}-trust.json"))
    }
}

fn parse_repo_context_output(target: &Utf8Path, stdout: &str) -> Result<RepoContext> {
    let mut lines = stdout.lines();
    let mut next = |what: &str| -> Result<Utf8PathBuf> {
        let line = lines
            .next()
            .filter(|line| !line.is_empty())
            .with_context(|| format!("missing {what} in git rev-parse output at {target}"))?;
        Ok(Utf8PathBuf::from(line.trim_end_matches(['\r', '\n'])))
    };
    // Preserve the legacy discovery form for the root (raw --show-toplevel
    // output): callers compare it against user-supplied paths directly.
    // Git/common/index paths are canonicalized, matching the legacy
    // common-dir discovery.
    let root = next("worktree root")?;
    let git_dir = next("git directory")?
        .canonicalize_utf8()
        .with_context(|| format!("canonicalizing git directory for {target}"))?;
    let common_dir = next("common directory")?
        .canonicalize_utf8()
        .with_context(|| format!("canonicalizing git common directory for {target}"))?;
    let mut index_path = next("index path")?;
    if index_path.is_relative() {
        index_path = root.join(index_path);
    }
    // Match the canonicalized forms above even when the index sits under a
    // short-name or symlinked temporary directory.
    index_path = index_path
        .canonicalize_utf8()
        .unwrap_or_else(|_| match index_path.parent() {
            Some(parent) => match parent.canonicalize_utf8() {
                Ok(parent) => parent.join(index_path.file_name().unwrap_or("index")),
                Err(_) => index_path.clone(),
            },
            None => index_path.clone(),
        });
    Ok(RepoContext {
        root,
        git_dir,
        common_dir,
        index_path,
    })
}

/// Operation-scoped verification result. Constructed only by fresh discovery
/// plus the managed-worktree owner check; a cached [`RepoContext`] cannot be
/// converted into one. Callers must not persist or reuse it across operations.
#[derive(Debug, Clone)]
pub(crate) struct VerifiedRepoHandle {
    context: RepoContext,
    state_root: Utf8PathBuf,
    in_git: bool,
}

impl VerifiedRepoHandle {
    pub(crate) fn verify(target: &Utf8Path) -> Result<Self> {
        let context = RepoContext::resolve(target)?
            .ok_or_else(|| anyhow::anyhow!("target '{}' is not a git repository", target))?;
        Self::verify_resolved(target, context)
    }

    fn verify_resolved(_target: &Utf8Path, context: RepoContext) -> Result<Self> {
        let Some(slot) = managed_slot_for_git_root(&context.root) else {
            return Ok(Self {
                state_root: context.root.clone(),
                context,
                in_git: true,
            });
        };
        let owner_context = RepoContext::resolve(&slot.owner)?.ok_or_else(|| {
            anyhow::anyhow!(
                "Cannot verify Forgra-managed worktree owner '{}' for {}",
                slot.owner,
                context.root
            )
        })?;
        let same_root = super::repo::same_existing_path(&owner_context.root, &slot.owner);
        if !same_root || context.identity() != owner_context.identity() {
            bail!(
                "Cannot verify Forgra-managed worktree owner '{}' for {}",
                slot.owner,
                context.root
            );
        }
        Ok(Self {
            state_root: slot.owner,
            context,
            in_git: true,
        })
    }

    /// Verified chat location: one fresh resolution; directory outside Git
    /// falls back to the chat directory itself.
    pub(crate) fn verify_chat_location(cwd: &Utf8Path) -> Result<(Self, Option<Utf8PathBuf>)> {
        match RepoContext::resolve(cwd)? {
            Some(context) => {
                let common = context.common_dir.clone();
                Ok((Self::verify_resolved(cwd, context)?, Some(common)))
            }
            None => Ok((
                Self {
                    context: RepoContext {
                        root: cwd.to_path_buf(),
                        git_dir: cwd.to_path_buf(),
                        common_dir: cwd.to_path_buf(),
                        index_path: cwd.join(".git/index"),
                    },
                    state_root: cwd.to_path_buf(),
                    in_git: false,
                },
                None,
            )),
        }
    }

    pub(crate) fn state_root(&self) -> &Utf8Path {
        &self.state_root
    }

    pub(crate) fn common_dir(&self) -> Option<&Utf8Path> {
        self.in_git.then(|| self.context.common_dir.as_path())
    }

    pub(crate) fn info_dir(&self) -> Option<Utf8PathBuf> {
        self.in_git.then(|| self.context.info_dir())
    }
}

/// One object from [`cat_file_batch_at`]. Missing and oversized objects are
/// values, not errors, so one bad OID never fails unrelated objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BatchObject {
    Object {
        spec: String,
        oid: String,
        kind: String,
        bytes: Vec<u8>,
    },
    Missing {
        spec: String,
    },
    TooLarge {
        spec: String,
        oid: String,
        size: u64,
    },
    Error {
        spec: String,
        message: String,
    },
}

/// Read many objects through one `cat-file --batch-command` process using
/// explicit `info` then `contents` framing. Oversized contents are consumed
/// incrementally and discarded so later objects stay in sync. The child lives
/// for this call only and is reaped by the bounded-process runner.
pub(crate) fn cat_file_batch_at(
    cwd: &Utf8Path,
    specs: &[String],
    max_bytes: u64,
    timeout: Duration,
) -> Result<Vec<BatchObject>> {
    cat_file_batch_inner(cwd, None, specs, max_bytes, timeout)
}

#[allow(dead_code)]
pub(crate) fn cat_file_batch_at_with_index(
    cwd: &Utf8Path,
    index_path: &Utf8Path,
    specs: &[String],
    max_bytes: u64,
    timeout: Duration,
) -> Result<Vec<BatchObject>> {
    cat_file_batch_inner(cwd, Some(index_path), specs, max_bytes, timeout)
}

fn cat_file_batch_inner(
    cwd: &Utf8Path,
    index_path: Option<&Utf8Path>,
    specs: &[String],
    max_bytes: u64,
    timeout: Duration,
) -> Result<Vec<BatchObject>> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut command = git_command(cwd);
    if let Some(index) = index_path {
        command.env(
            "GIT_INDEX_FILE",
            super::commands::git_env_path(index).as_ref(),
        );
    }
    command.args(["cat-file", "--batch-command"]);
    note_git_spawn_args(&[std::ffi::OsString::from("cat-file")]);
    let specs = specs.to_vec();
    let result = run_interactive(command, "git cat-file", timeout, move |input, output| {
        batch_exchange(input, output, &specs, max_bytes)
    })?;
    result.ok_or_else(|| anyhow::anyhow!("git cat-file --batch-command failed"))
}

fn batch_exchange(
    mut input: impl Write,
    output: impl Read,
    specs: &[String],
    max_bytes: u64,
) -> Result<Vec<BatchObject>> {
    let mut reader = BufReader::new(output);
    let mut results = Vec::with_capacity(specs.len());
    for spec in specs {
        results.push(batch_one(&mut input, &mut reader, spec, max_bytes)?);
    }
    drop(input);
    Ok(results)
}

fn read_header_line(reader: &mut impl BufRead) -> Result<String> {
    let mut line = String::new();
    let count = reader.by_ref().take(512).read_line(&mut line)?;
    if count == 0 {
        bail!("unexpected end of git cat-file output");
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

fn batch_one(
    input: &mut impl Write,
    reader: &mut impl BufRead,
    spec: &str,
    max_bytes: u64,
) -> Result<BatchObject> {
    writeln!(input, "info {spec}")?;
    input.flush()?;
    let header = read_header_line(reader)?;
    if header == format!("{spec} missing") || header.ends_with(" missing") {
        return Ok(BatchObject::Missing {
            spec: spec.to_owned(),
        });
    }
    let mut parts = header.splitn(3, ' ');
    let oid = parts.next().unwrap_or_default().to_owned();
    let kind = parts.next().unwrap_or_default().to_owned();
    let Some(size) = parts
        .next()
        .and_then(|text| text.trim().parse::<u64>().ok())
    else {
        return Ok(BatchObject::Error {
            spec: spec.to_owned(),
            message: format!("invalid git cat-file header: {header}"),
        });
    };
    if kind != "blob" {
        // `info` does not emit contents, so the reader is still positioned at
        // the next response header. Fault this object without desynchronizing.
        return Ok(BatchObject::Error {
            spec: spec.to_owned(),
            message: format!("git object {oid} is {kind}, not blob"),
        });
    }
    if size > max_bytes {
        // `info` already delivered the complete response. Report oversized
        // blobs without streaming their contents; the reader remains aligned
        // for the next object.
        return Ok(BatchObject::TooLarge {
            spec: spec.to_owned(),
            oid,
            size,
        });
    }
    writeln!(input, "contents {spec}")?;
    input.flush()?;
    let contents_header = read_header_line(reader)?;
    if contents_header.ends_with(" missing") {
        return Ok(BatchObject::Missing {
            spec: spec.to_owned(),
        });
    }
    let mut cparts = contents_header.splitn(3, ' ');
    let _coid = cparts.next();
    let _ckind = cparts.next();
    let csize = cparts
        .next()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .with_context(|| format!("invalid git cat-file contents header: {contents_header}"))?;
    if csize != size {
        bail!("git cat-file size changed for {spec}");
    }
    let mut bytes = vec![0u8; size as usize];
    reader.read_exact(&mut bytes)?;
    let mut terminator = [0u8; 1];
    reader.read_exact(&mut terminator)?;
    if terminator[0] != b'\n' {
        bail!("invalid git cat-file terminator for {spec}");
    }
    Ok(BatchObject::Object {
        spec: spec.to_owned(),
        oid,
        kind,
        bytes,
    })
}

/// Multi-path diff with NUL-delimited literal paths on stdin. Empty path sets
/// do no work. Paths are never interpreted as patterns or shell syntax.
pub(crate) fn run_git_diff_paths_at(
    cwd: &Utf8Path,
    diff_args: &[&str],
    paths: &[String],
    timeout: Duration,
) -> Result<Vec<u8>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut command = git_command(cwd);
    command.args(["--literal-pathspecs"]);
    let (program, rest) = match diff_args.split_first() {
        Some((program, rest)) => (*program, rest),
        None => ("diff", &[][..]),
    };
    command.arg(program);
    command.args(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    command.args(rest);
    note_git_spawn_args(&[std::ffi::OsString::from("diff")]);
    let payload = paths
        .iter()
        .flat_map(|path| {
            let mut bytes = path.as_bytes().to_vec();
            bytes.push(0);
            bytes
        })
        .collect::<Vec<u8>>();
    let result = run_interactive(
        command,
        "git diff",
        timeout,
        move |mut input, mut output| {
            let writer = std::thread::spawn(move || {
                let _ = input.write_all(&payload);
                let _ = input.flush();
            });
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes)?;
            let _ = writer.join();
            Ok(bytes)
        },
    )?;
    match result {
        Some(bytes) => Ok(bytes),
        // Git releases in common use reject --pathspec-from-file for diff.
        // Fall back to literal argv pathspecs in chunks sized to stay under
        // command-line limits; argv entries are never shell-quoted, so spaces,
        // quotes, and newlines in paths remain literal.
        None => run_diff_argv_fallback(cwd, diff_args, paths, timeout),
    }
}

fn run_diff_argv_fallback(
    cwd: &Utf8Path,
    diff_args: &[&str],
    paths: &[String],
    timeout: Duration,
) -> Result<Vec<u8>> {
    // Leave headroom for the fixed arguments on Windows (32K limit) and keep
    // the chunks large enough that ordinary path sets stay in one process.
    let chunk_budget = if cfg!(windows) { 24_000 } else { 128_000 };
    let mut output = Vec::new();
    let mut chunk: Vec<&String> = Vec::new();
    let mut chunk_bytes = 0usize;
    let flush = |chunk: &mut Vec<&String>, out: &mut Vec<u8>| -> Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        let mut command = git_command(cwd);
        command.args(["--literal-pathspecs"]);
        command.args(diff_args);
        command.arg("--");
        for path in chunk.iter() {
            command.arg(path.as_str());
        }
        note_git_spawn_args(&[std::ffi::OsString::from("diff")]);
        let result = run_interactive(command, "git diff", timeout, move |input, mut stdout| {
            drop(input);
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes)?;
            Ok(bytes)
        })?;
        match result {
            Some(bytes) => out.extend(bytes),
            None => bail!("git diff with literal pathspecs failed"),
        }
        chunk.clear();
        Ok(())
    };
    for path in paths {
        chunk_bytes += path.len() + 1;
        chunk.push(path);
        if chunk_bytes >= chunk_budget && chunk.len() > 1 {
            flush(&mut chunk, &mut output)?;
            chunk_bytes = 0;
        }
    }
    flush(&mut chunk, &mut output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::temp_git_repo;
    use std::fs;

    #[test]
    fn combined_resolution_matches_legacy_discovery() {
        let (temp, repo) = temp_git_repo();
        let nested = repo.root.join("a/b");
        fs::create_dir_all(&nested).unwrap();
        let context = RepoContext::resolve(&nested).unwrap().unwrap();
        assert!(crate::git::repo::same_existing_path(
            &context.root,
            &repo.root
        ));
        assert!(context.git_dir.ends_with(".git"));
        assert_eq!(context.common_dir, context.git_dir);
        assert!(context.index_path.ends_with(".git/index"));
        assert!(super::super::repo::same_existing_path(
            &context.index_path,
            &super::super::patch::git_index_path_at(&repo.root).unwrap()
        ));
        let trust = context.trust_path(crate::workflows::types::HarnessKind::Codex);
        let legacy = repo.root.join(
            super::super::run_git_at(
                &repo.root,
                ["rev-parse", "--git-path", "info/forgra-codex-trust.json"],
            )
            .unwrap()
            .trim(),
        );
        assert_eq!(trust, legacy);
        drop(temp);
    }

    #[test]
    fn resolution_distinguishes_non_repo_from_fatal() {
        let (temp, root) = crate::test_support::temp_utf8_dir();
        let plain = root.join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert!(RepoContext::resolve(&plain).unwrap().is_none());

        let broken = root.join(FORGRA_BROKEN_DIR);
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join(".git"), "gitdir: /nonexistent/forgra-probe\n").unwrap();
        assert!(RepoContext::resolve(&broken).is_err());
        drop(temp);
    }

    const FORGRA_BROKEN_DIR: &str = "broken";

    #[test]
    fn linked_worktree_context_shares_common_dir() {
        let (temp, repo) = temp_git_repo();
        fs::write(repo.root.join("file.txt"), "x\n").unwrap();
        crate::git::run_git_at(&repo.root, ["add", "."]).unwrap();
        crate::git::run_git_at(&repo.root, ["commit", "-m", "init"]).unwrap();
        let linked = repo
            .root
            .parent()
            .unwrap()
            .join(format!("linked-probe-{}", uuid::Uuid::new_v4()));
        let linked = linked.to_path_buf();
        crate::git::run_git_at(&repo.root, ["worktree", "add", linked.as_str(), "HEAD"]).unwrap();
        let main = RepoContext::resolve(&repo.root).unwrap().unwrap();
        let other = RepoContext::resolve(&linked).unwrap().unwrap();
        assert_eq!(main.common_dir, other.common_dir);
        assert_ne!(main.git_dir, other.git_dir);
        assert!(other.index_path.starts_with(&other.git_dir));
        assert!(super::super::repo::same_existing_path(
            &other.index_path,
            &super::super::patch::git_index_path_at(&linked).unwrap()
        ));
        let linked_trust = other.trust_path(crate::workflows::types::HarnessKind::Codex);
        let legacy_linked_trust = {
            let relative = super::super::run_git_at(
                &linked,
                ["rev-parse", "--git-path", "info/forgra-codex-trust.json"],
            )
            .unwrap();
            linked.join(relative.trim())
        };
        assert_eq!(linked_trust, legacy_linked_trust);
        crate::git::run_git_at(
            &repo.root,
            ["worktree", "remove", "--force", linked.as_str()],
        )
        .unwrap();
        drop(temp);
    }

    #[test]
    fn batch_reader_handles_missing_binary_and_oversized_objects() {
        let (temp, repo) = temp_git_repo();
        fs::write(repo.root.join("text.txt"), "hello\n").unwrap();
        fs::write(repo.root.join("bin.dat"), [0u8, 1, 2, 0]).unwrap();
        super::super::run_git_at(&repo.root, ["add", "."]).unwrap();
        super::super::run_git_at(&repo.root, ["commit", "-m", "init"]).unwrap();
        let specs = vec![
            "HEAD:text.txt".to_owned(),
            "0000000000000000000000000000000000000001".to_owned(),
            "HEAD:bin.dat".to_owned(),
        ];
        let results = cat_file_batch_at(&repo.root, &specs, 1024, Duration::from_secs(10)).unwrap();
        assert_eq!(results.len(), 3);
        match &results[0] {
            BatchObject::Object { bytes, .. } => assert_eq!(bytes, b"hello\n"),
            other => panic!("expected object, got {other:?}"),
        }
        assert!(matches!(results[1], BatchObject::Missing { .. }));
        match &results[2] {
            BatchObject::Object { bytes, .. } => assert_eq!(bytes, &[0, 1, 2, 0]),
            other => panic!("expected binary object, got {other:?}"),
        }
        // Oversized objects are reported, not fatal, and do not desync later reads.
        let results = cat_file_batch_at(&repo.root, &specs, 2, Duration::from_secs(10)).unwrap();
        assert!(matches!(results[0], BatchObject::TooLarge { .. }));
        assert!(matches!(results[1], BatchObject::Missing { .. }));
        assert!(matches!(results[2], BatchObject::TooLarge { .. }));
        assert!(
            cat_file_batch_at(&repo.root, &[], 2, Duration::from_secs(10))
                .unwrap()
                .is_empty()
        );
        // A non-blob object faults only itself and leaves later responses aligned.
        let specs = vec!["HEAD^{tree}".to_owned(), "HEAD:text.txt".to_owned()];
        let results = cat_file_batch_at(&repo.root, &specs, 1024, Duration::from_secs(10)).unwrap();
        assert!(matches!(
            &results[0],
            BatchObject::Error { message, .. } if message.contains("not blob")
        ));
        assert!(matches!(&results[1], BatchObject::Object { bytes, .. } if bytes == b"hello\n"));
        drop(temp);
    }

    #[test]
    fn pathspec_diff_handles_unusual_paths_without_spawning_for_empty() {
        let (temp, repo) = temp_git_repo();
        fs::write(repo.root.join("base.txt"), "base\n").unwrap();
        super::super::run_git_at(&repo.root, ["add", "."]).unwrap();
        super::super::run_git_at(&repo.root, ["commit", "-m", "init"]).unwrap();
        let weird = "with space and 'quote'.txt";
        fs::write(repo.root.join(weird), "weird\n").unwrap();
        super::super::run_git_at(&repo.root, ["add", "--", weird]).unwrap();
        super::super::run_git_at(&repo.root, ["commit", "-m", "add weird"]).unwrap();
        fs::write(repo.root.join(weird), "weird changed\n").unwrap();
        let _observer = crate::git::SpawnObserverGuard::start();
        // Empty path set does no work.
        assert!(
            run_git_diff_paths_at(&repo.root, &["diff", "HEAD"], &[], Duration::from_secs(10),)
                .unwrap()
                .is_empty()
        );
        assert_eq!(crate::git::SpawnObserverGuard::count(), 0);
        let out = run_git_diff_paths_at(
            &repo.root,
            &["diff", "HEAD"],
            &[weird.to_owned()],
            Duration::from_secs(10),
        )
        .unwrap();
        // One spawn where Git supports pathspec-from-file for diff, or two
        // when the literal argv fallback engages after rejection.
        assert!(matches!(crate::git::SpawnObserverGuard::count(), 1 | 2));
        drop(_observer);
        assert!(String::from_utf8_lossy(&out).contains("weird changed"));
        drop(temp);
    }

    #[test]
    fn spawn_observer_records_background_status_without_queue_context() {
        let (temp, repo) = temp_git_repo();
        let _observer = crate::git::SpawnObserverGuard::start();
        let output = with_git_intent_sync(GitInvocationIntent::BackgroundInspection, || {
            super::super::run_git_at(&repo.root, ["status", "--porcelain=v1", "-z"])
        })
        .unwrap();
        assert!(output.is_empty());
        assert_eq!(crate::git::SpawnObserverGuard::count(), 1);
        assert_eq!(
            crate::git::SpawnObserverGuard::count_matching("git status"),
            1
        );
        drop(temp);
    }

    #[test]
    fn verified_handle_matches_legacy_state_root() {
        let (temp, repo) = temp_git_repo();
        let handle = VerifiedRepoHandle::verify(&repo.root).unwrap();
        assert_eq!(
            handle.state_root().canonicalize_utf8().unwrap(),
            repo.root.canonicalize_utf8().unwrap()
        );
        assert_eq!(
            super::super::GitRepo::verified_state_root(&repo.root).unwrap(),
            handle.state_root().to_path_buf()
        );
        drop(temp);
    }

    #[test]
    fn background_intent_env_is_stable() {
        let env = background_inspection_env();
        assert!(env.contains(&("GIT_OPTIONAL_LOCKS", "0")));
        assert!(env.contains(&("GIT_NO_LAZY_FETCH", "1")));
        assert!(env.contains(&("GIT_TERMINAL_PROMPT", "0")));
    }
}
