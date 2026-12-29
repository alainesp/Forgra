//! A blocked attempt has an editable working copy, a private index and the objects
//! referenced by HEAD and all index stages. Publication is owned by task metadata.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Seek, Write};
use std::process::Stdio;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use super::commands::{
    checked_git_output_with_index, git_command, run_git_at, run_git_bytes_at, run_git_status_at,
};
use super::patch::git_index_path_at;
use crate::artifacts::{copy_file_atomic, read_json, utf8_path_buf, write_atomic_text, write_json};

fn working_paths(worktree: &Utf8Path) -> Result<BTreeSet<Utf8PathBuf>> {
    let paths = run_git_bytes_at(
        worktree,
        [
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    )?;
    std::str::from_utf8(&paths)?
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(|name| {
            let path = Utf8Path::new(name);
            validate_relative(path)?;
            ensure!(
                !name.ends_with('/'),
                "cannot capture nested worktree {name}"
            );
            Ok(path.to_owned())
        })
        .collect()
}

pub(super) fn has_non_directory_parent(root: &Utf8Path, path: &Utf8Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|p| fs::symlink_metadata(root.join(p)).is_ok_and(|m| !m.file_type().is_dir()))
}

pub(crate) fn capture(worktree: &Utf8Path, directory: &Utf8Path, task: Uuid) -> Result<()> {
    let head = capture_files(worktree, directory)?;
    protect_head(worktree, task, &head)
}

// A chat may have committed the implementation. Keep its index and files, but
// restore them against the workflow's original base, including staged deletions.
pub(crate) fn capture_chat(
    worktree: &Utf8Path,
    directory: &Utf8Path,
    task: Uuid,
    base: &str,
) -> Result<()> {
    capture_files_at(worktree, directory, base)?;
    protect_head(worktree, task, base)
}

fn protect_head(worktree: &Utf8Path, task: Uuid, head: &str) -> Result<()> {
    run_git_status_at(
        worktree,
        [
            "update-ref",
            &format!("refs/forgra/recovery/{task}"),
            head.trim(),
        ],
    )
}

// Keep both snapshots reachable until the task metadata selects the winner.
pub(crate) fn stage_fix_head(repo: &Utf8Path, task: Uuid, head: &str) -> Result<()> {
    run_git_status_at(
        repo,
        ["update-ref", &format!("refs/forgra/fix/{task}"), head],
    )
}

pub(crate) fn finish_fix_head(repo: &Utf8Path, task: Uuid, head: Option<&str>) -> Result<()> {
    if let Some(head) = head {
        protect_head(repo, task, head)?;
    }
    run_git_status_at(
        repo,
        ["update-ref", "-d", &format!("refs/forgra/fix/{task}")],
    )
}

// Private rehearsals must not replace the durable recovery ref.
pub(crate) fn capture_files(worktree: &Utf8Path, directory: &Utf8Path) -> Result<String> {
    let head = run_git_at(worktree, ["rev-parse", "--verify", "HEAD"])?;
    capture_files_at(worktree, directory, &head)?;
    Ok(head)
}

fn capture_files_at(worktree: &Utf8Path, directory: &Utf8Path, head: &str) -> Result<()> {
    let files = directory.join("files");
    fs::create_dir(&files)?;
    let stages = run_git_bytes_at(worktree, ["ls-files", "--stage", "-z"])?;
    let mut gitlinks = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for entry in std::str::from_utf8(&stages)?.split_terminator('\0') {
        let (header, path) = entry.split_once('\t').context("invalid index entry")?;
        let mut fields = header.split(' ');
        if fields.next() == Some("160000") {
            gitlinks.insert(path);
        } else {
            ids.insert(fields.next().context("missing index object")?);
        }
    }
    let paths = working_paths(worktree)?;
    let tree = run_git_bytes_at(worktree, ["ls-tree", "-r", "-z", head.trim()])?;
    let mut absent = BTreeSet::new();
    for entry in std::str::from_utf8(&tree)?.split_terminator('\0') {
        let (header, name) = entry.split_once('\t').context("invalid HEAD tree entry")?;
        ids.remove(
            header
                .split_whitespace()
                .last()
                .context("missing tree object")?,
        );
        let path = Utf8Path::new(name);
        validate_relative(path)?;
        if !paths.contains(path) && !has_non_directory_parent(worktree, path) {
            // A staged deletion has already disappeared from the index. Remember
            // actual absences while leaving ignored, untracked working copies alone.
            match fs::symlink_metadata(worktree.join(path)) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    absent.insert(path.to_owned());
                }
                Err(err) => return Err(err.into()),
                Ok(_) => {}
            }
        }
    }
    for relative in paths {
        if has_non_directory_parent(worktree, &relative) {
            continue;
        }
        let source = worktree.join(&relative);
        match fs::symlink_metadata(&source) {
            Ok(meta) if meta.is_dir() && !meta.is_symlink() => {
                // A tracked file can be replaced by a directory. Its new children
                // have their own entries, unless Git treats it as a nested repository.
                ensure!(
                    !source.join(".git").try_exists()?,
                    "cannot capture nested worktree {source}"
                );
                if gitlinks.contains(relative.as_str()) {
                    ensure!(
                        fs::read_dir(&source)?.next().is_none(),
                        "nonempty submodule {source} requires manual recovery"
                    );
                    fs::create_dir_all(files.join(&relative))?;
                }
            }
            Ok(_) => copy_entry(&source, &files.join(relative))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                absent.insert(relative);
            }
            Err(error) => return Err(error.into()),
        }
    }
    let index = directory.join("index");
    copy_file_atomic(git_index_path_at(worktree)?, &index)?;
    checked_git_output_with_index(
        worktree,
        [
            "update-index",
            "--no-split-index",
            "--no-fsmonitor",
            "--no-untracked-cache",
        ],
        &index,
    )?;
    File::options().write(true).open(&index)?.sync_all()?;
    write_json(directory.join("absent.json"), &absent)?;
    write_atomic_text(directory.join("head"), head)?;
    // The shared ref keeps the detached history reachable, including through git gc.
    // Only staged objects outside the captured tree need their own recovery pack.
    let mut input = tempfile::tempfile_in(directory)?;
    for id in ids {
        writeln!(input, "{id}")?;
    }
    input.rewind()?;
    let pack = File::create(directory.join("objects.pack"))?;
    let mut command = git_command(worktree);
    command
        .args(["pack-objects", "--stdout", "--quiet"])
        .stdin(input)
        .stdout(pack.try_clone()?)
        .stderr(Stdio::piped());
    super::note_git_spawn_args(&[std::ffi::OsString::from("pack-objects")]);
    let output = command.spawn()?.wait_with_output()?;
    ensure!(
        output.status.success(),
        "packing recovery objects: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    pack.sync_all()?;
    Ok(())
}

pub(crate) fn release_head(repo: &Utf8Path, task: Uuid) -> Result<()> {
    run_git_status_at(
        repo,
        ["update-ref", "-d", &format!("refs/forgra/recovery/{task}")],
    )
}

#[derive(Debug, thiserror::Error)]
#[error("existing directory or file obstructs recovery at {0}")]
pub(crate) struct DestinationCollision(Utf8PathBuf);

pub(crate) fn restore(worktree: &Utf8Path, directory: &Utf8Path) -> Result<()> {
    let head = fs::read_to_string(directory.join("head"))?;
    let head = head.trim();
    ensure!(
        matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid recovery HEAD"
    );
    let mut command = git_command(worktree);
    command
        .args(["unpack-objects", "-q"])
        .stdin(File::open(directory.join("objects.pack"))?);
    super::note_git_spawn_args(&[std::ffi::OsString::from("unpack-objects")]);
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "unpacking recovery objects: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = directory.join("files");
    ensure!(
        fs::symlink_metadata(&files)?.file_type().is_dir(),
        "missing recovery files directory"
    );
    // Enumerate using the destination's intact ignore rules. The private index also
    // records staged paths absent from the editable files (including manual deletions).
    let index = directory.join("index");
    let indexed = checked_git_output_with_index(worktree, ["ls-files", "-z"], &index)?;
    let mut saved_paths: BTreeSet<Utf8PathBuf> =
        match fs::symlink_metadata(directory.join("absent.json")) {
            Ok(meta) if meta.file_type().is_file() => read_json(directory.join("absent.json"))?,
            Ok(_) => bail!("invalid recovery absence list"),
            // Snapshots created before explicit absences still have their original index.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
            Err(err) => return Err(err.into()),
        };
    saved_paths.extend(
        std::str::from_utf8(&indexed.stdout)?
            .split_terminator('\0')
            .map(Utf8PathBuf::from),
    );
    let mut remove = working_paths(worktree)?;
    for path in &saved_paths {
        validate_relative(path)?;
        remove.insert(path.to_owned());
    }
    // Respect the destination index lock and move the detached HEAD without checking
    // out files over ignored caches. Both operations can be replayed.
    run_git_status_at(worktree, ["read-tree", "--reset", head])?;
    run_git_status_at(worktree, ["update-ref", "--no-deref", "HEAD", head])?;
    clear_destination(worktree, &files, remove, &saved_paths)?;
    restore_files(worktree, &files)?;
    copy_file_atomic(index, git_index_path_at(worktree)?)?;
    // The restored .gitignore and index may expose files that were ignored
    // by the previous occupant. Only the editable snapshot supplies new files.
    let others = run_git_bytes_at(
        worktree,
        ["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    for name in std::str::from_utf8(&others)?.split_terminator('\0') {
        let relative = Utf8Path::new(name);
        validate_relative(relative)?;
        let dest = worktree.join(relative);
        if name.ends_with('/') {
            return Err(DestinationCollision(dest).into());
        }
        match fs::symlink_metadata(files.join(relative)) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(DestinationCollision(dest).into());
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn clear_destination(
    worktree: &Utf8Path,
    files: &Utf8Path,
    remove: BTreeSet<Utf8PathBuf>,
    saved_paths: &BTreeSet<Utf8PathBuf>,
) -> Result<()> {
    for relative in remove.into_iter().rev() {
        if has_non_directory_parent(worktree, &relative) {
            continue;
        }
        let dest = worktree.join(&relative);
        match fs::symlink_metadata(&dest) {
            Ok(meta) if meta.file_type().is_dir() => {
                // A nonempty directory may contain ignored files. Preserve it.
                if fs::read_dir(&dest)?.next().is_none() {
                    fs::remove_dir(&dest)?;
                } else if saved_paths.contains(relative.as_path()) {
                    let saved = files.join(&relative);
                    // An empty saved gitlink must not inherit a populated
                    // submodule. Git omits its contents from ls-files --others.
                    if !saved.try_exists()?
                        || (fs::symlink_metadata(&saved)?.file_type().is_dir()
                            && fs::read_dir(saved)?.next().is_none())
                    {
                        return Err(DestinationCollision(dest).into());
                    }
                }
            }
            Ok(_) => remove_working_file(&dest)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        }
        for parent in dest.ancestors().skip(1).take_while(|p| *p != worktree) {
            if fs::remove_dir(parent).is_err() {
                break;
            }
        }
    }
    Ok(())
}

fn restore_files(worktree: &Utf8Path, files: &Utf8Path) -> Result<()> {
    let mut pending = vec![Utf8PathBuf::new()];
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(files.join(&relative))? {
            let entry = entry?;
            let child = relative.join(utf8_path_buf(entry.file_name().into(), "recovery file")?);
            validate_relative(&child)?;
            let dest = worktree.join(&child);
            if entry.file_type()?.is_dir() {
                match fs::create_dir(&dest) {
                    Ok(()) => {}
                    Err(e)
                        if e.kind() == std::io::ErrorKind::AlreadyExists
                            && fs::symlink_metadata(&dest)?.file_type().is_dir() => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        return Err(DestinationCollision(dest).into());
                    }
                    Err(e) => return Err(e.into()),
                }
                pending.push(child);
            } else {
                // Visible destination files were already cleared. Any remaining
                // entry here is a cache that cannot coexist with the snapshot.
                match fs::symlink_metadata(&dest) {
                    Ok(_) => return Err(DestinationCollision(dest).into()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
                copy_entry(&files.join(&child), &dest)?;
            }
        }
    }
    Ok(())
}

pub(super) fn remove_working_file(path: &Utf8Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if fs::symlink_metadata(path)?.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

pub(super) fn validate_relative(path: &Utf8Path) -> Result<()> {
    for component in path.components() {
        let Utf8Component::Normal(part) = component else {
            bail!("invalid recovery path {path}")
        };
        ensure!(
            !part.eq_ignore_ascii_case(".git") && !part.eq_ignore_ascii_case(".forgra"),
            "reserved recovery path {path}"
        );
        #[cfg(windows)]
        ensure!(
            !part.contains(':')
                && !part.ends_with(['.', ' '])
                && !part.eq_ignore_ascii_case("git~1"),
            "invalid Windows recovery path {path}"
        );
    }
    Ok(())
}

pub(crate) fn copy_entry(source: &Utf8Path, dest: &Utf8Path) -> Result<()> {
    let meta = fs::symlink_metadata(source)?;
    fs::create_dir_all(dest.parent().context("missing recovery file parent")?)?;
    if meta.is_symlink() {
        let target = fs::read_link(source)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, dest)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
            if meta.file_type().is_symlink_dir() {
                symlink_dir(target, dest)?;
            } else {
                symlink_file(target, dest)?;
            }
        }
    } else {
        ensure!(meta.is_file(), "unsupported recovery file {source}");
        copy_file_atomic(source, dest)?;
        fs::set_permissions(dest, meta.permissions())?;
    }
    Ok(())
}
