use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use clap::Parser;
use tempfile::{NamedTempFile, TempDir};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::bounded_process::{ProcessOptions, ProcessTermination, run_async_command};
use crate::git::{GitRepo, mirrored_task_process_cwd, run_git_bytes_at};
use crate::log_redaction::redact_secrets;
use crate::project_environment::ProjectCommandEnvironment;

// Cargo chooses the targets and rustfmt follows the module graph.
#[derive(Parser)]
struct FormatCheck {
    #[arg(long)]
    all: bool,
    #[arg(short = 'p', long = "package", num_args = 1..)]
    packages: Vec<String>,
    #[arg(long)]
    manifest_path: Option<Utf8PathBuf>,
    #[arg(long)]
    check: bool,
}

impl FormatCheck {
    fn from_command(command: &[String]) -> Option<Self> {
        let [cargo, fmt, args @ ..] = command else {
            return None;
        };
        if cargo != "cargo" || fmt != "fmt" {
            return None;
        }
        let separator = args
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(args.len());
        let (args, rustfmt) = args.split_at(separator);
        if !rustfmt.is_empty() && rustfmt != ["--", "--check"] {
            return None;
        }
        let check = Self::try_parse_from(std::iter::once(fmt).chain(args)).ok()?;
        (check.check || !rustfmt.is_empty()).then_some(check)
    }

    fn mirrored_manifest(
        &self,
        root: &Utf8Path,
        cwd: &Utf8Path,
        copy: &Utf8Path,
    ) -> Result<Option<Utf8PathBuf>> {
        if let Some(path) = &self.manifest_path {
            ensure!(
                path.file_name() == Some("Cargo.toml"),
                "expected a Cargo.toml manifest"
            );
            let manifest = cwd.join(path).canonicalize_utf8()?;
            let relative = manifest
                .strip_prefix(root)
                .context("manifest is outside the task worktree")?;
            let mirrored = copy.join(relative);
            ensure!(
                mirrored.is_file(),
                "manifest is missing from the source copy"
            );
            Ok(Some(mirrored))
        } else {
            ensure!(
                cwd.strip_prefix(root)?
                    .ancestors()
                    .any(|dir| copy.join(dir).join("Cargo.toml").is_file()),
                "no Cargo manifest in the isolated source copy"
            );
            Ok(None)
        }
    }

    fn cargo_command(&self, manifest: Option<&Utf8Path>) -> Vec<String> {
        let mut cmd = vec!["cargo".into(), "fmt".into()];
        if self.all {
            cmd.push("--all".into());
        }
        for package in &self.packages {
            cmd.extend(["--package".into(), package.clone()]);
        }
        if let Some(path) = manifest {
            cmd.extend(["--manifest-path".into(), path.to_string()]);
        }
        cmd.push("--".into());
        cmd
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn format_edited_files(
    worktree: &Utf8Path,
    cwd: &Utf8Path,
    inherited_patch: Option<&Utf8Path>,
    commands: &[Vec<String>],
    timeout: Duration,
    environment: &ProjectCommandEnvironment,
    cancel: &CancellationToken,
    mut record: impl FnMut(String) -> Result<()>,
) -> Result<()> {
    let checks: Vec<_> = commands
        .iter()
        .filter_map(|c| FormatCheck::from_command(c))
        .collect();
    if checks.is_empty() {
        return Ok(());
    }
    record("Preparing to format task-edited Rust files.".into())?;
    let result = prepare_formatting(
        worktree,
        cwd,
        inherited_patch,
        &checks,
        timeout,
        environment,
        cancel,
    )
    .await;
    let mut committed = false;
    let result = match result {
        Ok(Some((_staging, replacements))) => {
            let installed = install_replacements(replacements, cancel)?;
            if installed.is_ok() {
                committed = true;
            }
            installed
        }
        Ok(None) => Ok(0),
        Err(error) => Err(error),
    };
    let cancelled = !committed && cancel.is_cancelled();
    let note = match result {
        _ if cancelled => "Rust formatting cancelled.".into(),
        Ok(count) => format!("Rust formatting updated {count} of the task-edited files."),
        Err(error) => format!(
            "Rust formatting skipped: {}. Continuing to Checks.",
            super::bounded_prompt_text(&redact_secrets(&format!("{error:#}")), 2048)
        ),
    };
    record(note)?;
    ensure!(!cancel.is_cancelled(), super::USER_ABORT_ERROR);
    Ok(())
}

async fn prepare_formatting(
    worktree: &Utf8Path,
    cwd: &Utf8Path,
    inherited_patch: Option<&Utf8Path>,
    checks: &[FormatCheck],
    timeout: Duration,
    environment: &ProjectCommandEnvironment,
    cancel: &CancellationToken,
) -> Result<Option<(TempDir, Vec<Replacement>)>> {
    let root = worktree.canonicalize_utf8()?;
    let cwd = cwd.canonicalize_utf8()?;
    let mut originals = BTreeMap::new();
    for changed in GitRepo::added_or_modified_files_since_patch(&root, inherited_patch)? {
        let path = Utf8PathBuf::from(changed);
        if path.extension() == Some("rs") && regular_source_file(&root, &path)? {
            let bytes = fs::read(root.join(&path))?;
            originals.insert(path, bytes);
        }
    }
    if originals.is_empty() {
        return Ok(None);
    }

    let temp = private_source_copy(&root)?;
    let copy = Utf8Path::from_path(temp.path())
        .context("non-UTF-8 temporary directory")?
        .canonicalize_utf8()?;
    let options = ProcessOptions {
        deadline: Instant::now() + timeout,
        timeout,
        termination: ProcessTermination::ProcessTree,
    };
    let copy_cwd = mirrored_task_process_cwd(&root, &copy, &cwd)?;
    let source_root = root.clone();
    let destination = copy.clone();
    let cancellation = cancel.clone();
    let temp = tokio::task::spawn_blocking(move || -> Result<_> {
        copy_sources(&source_root, &destination, options.deadline, &cancellation)?;
        Ok(temp)
    })
    .await??;
    let mut formatted = BTreeMap::new();
    for check in checks {
        let manifest = check.mirrored_manifest(&root, &cwd, &copy)?;
        let mut cmd = check.cargo_command(manifest.as_deref());
        // Validate Cargo's selected targets before invoking RUSTFMT so an external
        // path dependency is never handed to a configured formatter.
        verify_cargo_format_targets_contained(
            check,
            manifest,
            &copy,
            &copy_cwd,
            options,
            environment,
            cancel,
        )
        .await?;
        let run = |args: &[String]| {
            run_async_command(
                crate::task_checks::project_tokio_command(&copy_cwd, args, environment),
                "cargo fmt",
                options,
                Some(cancel),
            )
        };
        // Rustfmt's Auto mode can preserve an already formatted file's BOM or CRLFs
        // even though its stdout representation omits them. Let check mode select edits.
        let mut preview = cmd.clone();
        preview.extend(["--check", "--files-with-diff"].map(str::to_owned));
        let preview = run(&preview).await?;
        if preview.status.success() {
            continue;
        }
        let selected = files_needing_format(&copy, &copy_cwd, &originals, preview)?;
        // Even an initially clean external dependency can change. Never invoke file emission.
        cmd.extend(["--emit", "stdout"].map(str::to_owned));
        let labeled = formatter_stdout(run(&cmd).await?)?;
        if selected.is_empty() {
            continue;
        }
        cmd.push("--quiet".into());
        let plain = formatter_stdout(run(&cmd).await?)?;
        collect_formatted_files(&copy, &selected, &labeled, &plain, &mut formatted)?;
    }
    let staging = private_source_copy(&root)?;
    let staging_path = Utf8Path::from_path(staging.path())
        .context("non-UTF-8 staging directory")?
        .canonicalize_utf8()?;
    let replacements = stage_replacements(&root, &staging_path, originals, formatted)?;
    // Remove the heavy source mirror before mutating the worktree so cancellation
    // during mirror cleanup aborts cleanly without leaving installed formatter edits.
    drop(temp);
    ensure!(!cancel.is_cancelled(), "formatting cancelled");
    if replacements.is_empty() {
        return Ok(None);
    }
    Ok(Some((staging, replacements)))
}

#[derive(serde::Deserialize)]
struct FormatMetadata {
    workspace_root: Utf8PathBuf,
    packages: Vec<FormatPackage>,
}

#[derive(serde::Deserialize)]
struct FormatPackage {
    name: String,
    manifest_path: Utf8PathBuf,
    targets: Vec<FormatTarget>,
    dependencies: Vec<FormatDependency>,
}

#[derive(serde::Deserialize)]
struct FormatTarget {
    src_path: Utf8PathBuf,
}

#[derive(serde::Deserialize)]
struct FormatDependency {
    path: Option<Utf8PathBuf>,
}

fn contained_format_path(copy: &Utf8Path, path: &Utf8Path) -> Result<Utf8PathBuf> {
    let resolved = path
        .canonicalize_utf8()
        .with_context(|| format!("resolving {path}"))?;
    ensure!(
        resolved.starts_with(copy),
        "cargo fmt selected a path outside the source copy"
    );
    Ok(resolved)
}

async fn verify_cargo_format_targets_contained(
    check: &FormatCheck,
    manifest: Option<Utf8PathBuf>,
    copy: &Utf8Path,
    copy_cwd: &Utf8Path,
    options: ProcessOptions<Instant>,
    environment: &ProjectCommandEnvironment,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut pending = vec![manifest];
    let mut visited = BTreeSet::new();
    while let Some(manifest) = pending.pop() {
        if manifest.as_ref().is_some_and(|path| visited.contains(path)) {
            continue;
        }
        let mut args = ["cargo", "metadata", "--no-deps", "--format-version", "1"]
            .map(str::to_owned)
            .to_vec();
        if let Some(path) = &manifest {
            args.extend(["--manifest-path".into(), path.to_string()]);
        }
        let output = run_async_command(
            crate::task_checks::project_tokio_command(copy_cwd, &args, environment),
            "cargo metadata",
            options,
            Some(cancel),
        )
        .await?;
        ensure!(
            output.status.success(),
            "cargo metadata failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let metadata: FormatMetadata =
            serde_json::from_slice(&output.stdout).context("parsing cargo metadata JSON")?;
        let selected_dir = manifest
            .as_deref()
            .and_then(Utf8Path::parent)
            .unwrap_or(copy_cwd);
        let workspace_scope = metadata.packages.len() == 1
            || metadata.workspace_root.canonicalize_utf8()? == selected_dir;
        for package in metadata.packages {
            let package_manifest = package.manifest_path.canonicalize_utf8()?;
            if !check.all {
                let selected = if check.packages.is_empty() {
                    workspace_scope || package_manifest.parent() == Some(selected_dir)
                } else {
                    check.packages.contains(&package.name)
                };
                if !selected {
                    continue;
                }
            }
            ensure!(
                package_manifest.starts_with(copy),
                "cargo fmt selected a path outside the source copy"
            );
            if !visited.insert(package_manifest) {
                continue;
            }
            for target in package.targets {
                contained_format_path(copy, &target.src_path)?;
            }
            if check.all {
                // cargo-fmt follows declared local dependencies even when their feature is disabled.
                for dir in package.dependencies.into_iter().filter_map(|dep| dep.path) {
                    let path = dir.join("Cargo.toml");
                    pending.push(Some(contained_format_path(copy, &path)?));
                }
            }
        }
    }
    Ok(())
}

fn private_source_copy(root: &Utf8Path) -> Result<TempDir> {
    // A sibling inherits the worktree's ancestor rustfmt and toolchain configuration.
    let mut builder = tempfile::Builder::new();
    builder.prefix("forgra-rustfmt-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(root.parent().context("missing task worktree parent")?)?)
}

#[cfg(all(test, unix))]
#[test]
fn source_copy_is_private_at_creation() {
    use std::os::unix::fs::PermissionsExt;

    let (_temp, worktree) = crate::test_support::temp_utf8_dir();
    let copy = private_source_copy(&worktree).unwrap();
    assert_eq!(
        fs::metadata(copy.path()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

fn formatter_stdout(output: std::process::Output) -> Result<String> {
    ensure!(
        output.status.success(),
        "cargo fmt failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    String::from_utf8(output.stdout).context("non-UTF-8 cargo fmt output")
}

fn files_needing_format(
    copy: &Utf8Path,
    cwd: &Utf8Path,
    originals: &BTreeMap<Utf8PathBuf, Vec<u8>>,
    output: std::process::Output,
) -> Result<BTreeSet<Utf8PathBuf>> {
    let mut selected = BTreeSet::new();
    ensure!(
        output.status.code() == Some(1) && !output.stdout.is_empty(),
        "cargo fmt failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    for line in std::str::from_utf8(&output.stdout)?.lines() {
        let name = line
            .strip_prefix("Incorrect newline style in ")
            .unwrap_or(line);
        let path = cwd.join(name).canonicalize_utf8()?;
        let relative = path
            .strip_prefix(copy)
            .context("cargo fmt selected a path outside the source copy")?;
        if originals.contains_key(relative) {
            selected.insert(relative.to_owned());
        }
    }
    Ok(selected)
}

fn collect_formatted_files(
    copy: &Utf8Path,
    selected: &BTreeSet<Utf8PathBuf>,
    labeled: &str,
    mut plain: &str,
    formatted: &mut BTreeMap<Utf8PathBuf, Vec<u8>>,
) -> Result<()> {
    // Stable rustfmt emits an unescaped "path:\n\n" header per file. Quiet stdout is
    // the same byte stream without headers. Match the payload independently so source
    // lines resembling headers, blank lines and CRLFs are never stripped as framing.
    let mut missing = selected.clone();
    let mut lines = labeled.split_inclusive('\n').peekable();
    while let Some(header) = lines.next() {
        let path = Utf8Path::new(
            header
                .strip_suffix(":\n")
                .context("invalid rustfmt header")?,
        );
        ensure!(
            path.is_absolute() && lines.next() == Some("\n"),
            "invalid rustfmt header"
        );
        let path = path.canonicalize_utf8()?;
        let relative = path
            .strip_prefix(copy)
            .context("cargo fmt selected a path outside the source copy")?;
        let start = plain;
        while let Some(line) = lines.peek()
            && let Some(rest) = plain.strip_prefix(*line)
        {
            plain = rest;
            lines.next();
        }
        if selected.contains(relative) {
            missing.remove(relative);
            let contents = &start.as_bytes()[..start.len() - plain.len()];
            if let Some(previous) = formatted.insert(relative.to_owned(), contents.to_vec()) {
                ensure!(
                    previous == contents,
                    "conflicting rustfmt outputs for {relative}"
                );
            }
        }
    }
    ensure!(plain.is_empty(), "inconsistent rustfmt output");
    ensure!(missing.is_empty(), "incomplete rustfmt output");
    Ok(())
}

fn stage_replacements(
    root: &Utf8Path,
    copy: &Utf8Path,
    originals: BTreeMap<Utf8PathBuf, Vec<u8>>,
    formatted: BTreeMap<Utf8PathBuf, Vec<u8>>,
) -> Result<Vec<Replacement>> {
    let mut replacements = Vec::new();
    for (path, contents) in formatted {
        let original = &originals[&path];
        if &contents != original {
            ensure!(
                regular_source_file(root, &path)?,
                "task file changed during formatting"
            );
            let target = root.join(path);
            ensure!(
                fs::read(&target)? == *original,
                "task file changed during formatting"
            );
            replacements.push(Replacement {
                formatted: stage_file(copy, &target, &contents)?,
                original: stage_file(copy, &target, original)?,
                target,
            });
        }
    }
    Ok(replacements)
}

fn regular_source_file(root: &Utf8Path, relative: &Utf8Path) -> Result<bool> {
    let path = root.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => Ok(metadata.is_file() && path.canonicalize_utf8()? == path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn copy_sources(
    root: &Utf8Path,
    copy: &Utf8Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<()> {
    let visible = run_git_bytes_at(
        root,
        [
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    )?;
    let visible: BTreeSet<_> = std::str::from_utf8(&visible)?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(Utf8Path::new)
        .collect();
    let mut config_links = Vec::new();
    let mut directories = vec![root.to_owned()];
    while let Some(dir) = directories.pop() {
        for entry in dir.read_dir_utf8()? {
            ensure!(!cancel.is_cancelled(), "formatting cancelled");
            ensure!(Instant::now() < deadline, "source copy timed out");
            let entry = entry?;
            if [".git", ".forgra"]
                .iter()
                .any(|reserved| reserved.eq_ignore_ascii_case(entry.file_name()))
            {
                continue;
            }
            let source = entry.path();
            let file_type = entry.file_type()?;
            let relative = source.strip_prefix(root)?;
            let dest = copy.join(relative);
            if file_type.is_symlink() || file_type.is_dir() {
                let resolved = source.canonicalize_utf8();
                if file_type.is_symlink() || resolved.as_deref().ok() != Some(source) {
                    if is_format_configuration(relative) {
                        config_links.push(relative.to_owned());
                    }
                    if let Some(target) = resolved
                        .as_ref()
                        .ok()
                        .and_then(|path| path.strip_prefix(root).ok())
                    {
                        mirror_link(&copy.join(target), &dest, source.is_dir())?;
                    }
                    continue;
                }
                fs::create_dir_all(dest)?;
                directories.push(source.to_owned());
            } else if file_type.is_file()
                && (visible.contains(relative) || could_be_rust_source(source)?)
            {
                fs::copy(source, dest)?;
            }
        }
    }
    // An internal link can also be dangling in the finished mirror, for example
    // when it points into an excluded directory.
    for relative in config_links {
        ensure!(
            copy.join(&relative).try_exists()?,
            "cannot safely mirror formatter configuration {relative}"
        );
    }
    Ok(())
}

fn is_format_configuration(path: &Utf8Path) -> bool {
    let matches = |name: Option<&str>, expected: &str| {
        name.is_some_and(|name| {
            name == expected || (cfg!(windows) && name.eq_ignore_ascii_case(expected))
        })
    };
    let name = path.file_name();
    [
        "rustfmt.toml",
        ".rustfmt.toml",
        "rust-toolchain",
        "rust-toolchain.toml",
        "Cargo.toml",
        ".cargo",
    ]
    .into_iter()
    .any(|expected| matches(name, expected))
        || (matches(path.parent().and_then(Utf8Path::file_name), ".cargo")
            && (matches(name, "config.toml") || matches(name, "config")))
}

// Ignored modules (including custom #[path] names) and Cargo/rustfmt configuration are
// UTF-8. Avoid duplicating binary build artifacts from a warm worktree.
fn could_be_rust_source(path: &Utf8Path) -> Result<bool> {
    let mut reader = BufReader::new(fs::File::open(path)?);
    Ok(match std::str::from_utf8(reader.fill_buf()?) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none(), // The probe may end inside a code point.
    })
}

fn mirror_link(target: &Utf8Path, dest: &Utf8Path, is_directory: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    if is_directory {
        std::os::windows::fs::symlink_dir(target, dest)
    } else {
        std::os::windows::fs::symlink_file(target, dest)
    }
    #[cfg(unix)]
    {
        let _ = is_directory;
        std::os::unix::fs::symlink(target, dest)
    }
}

struct Replacement {
    target: Utf8PathBuf,
    original: NamedTempFile,
    formatted: NamedTempFile,
}

fn stage_file(staging: &Utf8Path, target: &Utf8Path, bytes: &[u8]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(staging)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.as_file()
        .set_permissions(fs::metadata(target)?.permissions())?;
    Ok(file)
}

// A formatter or staging failure leaves the worktree alone. A failed rollback is a runner
// error and must escape best-effort handling before a partial patch can be recorded.
fn install_replacements(
    replacements: Vec<Replacement>,
    cancel: &CancellationToken,
) -> Result<Result<usize>> {
    let mut installed = Vec::new();
    let result = (|| {
        for replacement in replacements {
            ensure!(!cancel.is_cancelled(), "formatting cancelled");
            replacement.formatted.persist(&replacement.target)?;
            installed.push((replacement.target, replacement.original));
        }
        ensure!(!cancel.is_cancelled(), "formatting cancelled");
        Ok(installed.len())
    })();
    if result.is_err() {
        for (target, original) in installed.into_iter().rev() {
            original
                .persist(&target)
                .with_context(|| format!("restoring original source {target}"))?;
        }
    }
    Ok(result)
}
