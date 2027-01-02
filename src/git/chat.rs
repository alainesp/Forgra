//! Snapshot both layers independently. The real index is never used for staging a snapshot.
use super::run_git_raw_with_env_at;
use anyhow::{Result, ensure};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};

fn git<const N: usize>(root: &Utf8Path, args: [&str; N]) -> Result<String> {
    Ok(super::run_git_at(root, args)?.trim().to_owned())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub head: String,
    index: String,
    files: String,
    pub paths: Vec<String>,
}

impl Snapshot {
    pub fn read(root: &Utf8Path) -> Result<Self> {
        Self::inspect(root, false)
    }

    pub fn unmerged(&self) -> bool {
        self.index.starts_with("unmerged:")
    }

    pub fn inspect(root: &Utf8Path, allow_unmerged: bool) -> Result<Self> {
        let head = git(root, ["rev-parse", "HEAD"])?;
        let index = match git(root, ["write-tree"]) {
            Err(_) if allow_unmerged && !git(root, ["ls-files", "-u"])?.is_empty() => {
                use sha2::{Digest, Sha256};
                let entries = super::run_git_bytes_at(root, ["ls-files", "--stage", "-z"])?;
                format!("unmerged:{:x}", Sha256::digest(entries))
            }
            result => result?,
        };
        let unmerged = index.starts_with("unmerged:");
        let dir = crate::repo_temp::tempdir_for_git_worktree(root, "forgra-git-chat-")?;
        let alternate = dir.path().join("index");
        let run = |args: &[&str]| -> Result<String> {
            let result = run_git_raw_with_env_at(root, args, [("GIT_INDEX_FILE", &alternate)])?;
            ensure!(result.success, "{}", result.stderr);
            Ok(result.stdout.trim().to_owned())
        };
        run(&["read-tree", if unmerged { &head } else { &index }])?;
        run(&["add", "-A", "--", ".", ":(exclude,glob)**/.forgra/**"])?;
        let files = run(&["write-tree"])?;
        let mut paths = Vec::new();
        for tree in [if unmerged { "--cached" } else { &index }, &files] {
            let names = super::run_git_bytes_at(
                root,
                [
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    &head,
                    tree,
                    "--",
                ],
            )?;
            for name in names.split(|c| *c == 0).filter(|s| !s.is_empty()) {
                let name = std::str::from_utf8(name)?;
                ensure!(
                    !name.split('/').any(|s| s.eq_ignore_ascii_case(".forgra")),
                    "Runtime data cannot be transferred"
                );
                paths.push(name.to_owned());
            }
        }
        paths.sort();
        paths.dedup();
        Ok(Self {
            head,
            index,
            files,
            paths,
        })
    }

    // Replay only the chat delta on the last durable implementation. Dirt left
    // behind by a strict read-only step must never become part of that patch.
    pub fn task_patch(
        &self,
        root: &Utf8Path,
        initial: &Self,
        patch: Option<&Utf8Path>,
    ) -> Result<Vec<u8>> {
        let Some(patch) = patch else {
            return super::run_git_bytes_at(
                root,
                ["diff", "--binary", &initial.head, &self.files, "--"],
            );
        };
        let dir = crate::repo_temp::tempdir_for_git_worktree(root, "forgra-git-chat-patch-")?;
        let index = crate::artifacts::utf8_path_buf(dir.path().join("index"), "chat patch index")?;
        let run = |args: &[&str]| super::commands::run_git_at_with_index(root, args, &index);
        run(&["read-tree", &initial.head])?;
        if patch.try_exists()? && patch.metadata()?.len() > 0 {
            run(&["apply", "--cached", "--3way", patch.as_str()])?;
        }
        let durable = run(&["write-tree"])?;
        let edited = merge(root, &initial.files, durable.trim(), &self.files)?;
        super::run_git_bytes_at(root, ["diff", "--binary", &initial.head, &edited, "--"])
    }

    pub fn verify(&self, root: &Utf8Path) -> Result<()> {
        ensure!(
            &Self::inspect(root, self.unmerged())? == self,
            "Changes in {root} since preview. Inspect again."
        );
        Ok(())
    }
}

fn merge(root: &Utf8Path, base: &str, ours: &str, theirs: &str) -> Result<String> {
    let result = super::run_git_raw_at(
        root,
        [
            "merge-tree",
            "--write-tree",
            "--name-only",
            &format!("--merge-base={base}"),
            ours,
            theirs,
        ],
    )?;
    ensure!(
        result.success,
        "Cannot merge changes\n{}{}",
        result.stdout,
        result.stderr
    );
    Ok(result
        .stdout
        .lines()
        .next()
        .ok_or_else(|| anyhow::anyhow!("Missing merged tree"))?
        .to_owned())
}

#[cfg(test)]
thread_local! {static FAIL_BEFORE:std::cell::Cell<Option<usize>>=const{std::cell::Cell::new(None)};}

#[cfg(test)]
thread_local! {static INTERRUPT_BEFORE:std::cell::Cell<Option<usize>>=const{std::cell::Cell::new(None)};}

struct Change<'a> {
    root: &'a Utf8Path,
    cached: bool,
    before: &'a str,
    after: &'a str,
    head: &'a str,
    patch: camino::Utf8PathBuf,
}

impl Change<'_> {
    fn apply(&self, mode: &str) -> Result<()> {
        if mode != "--check" {
            let current = Snapshot::read(self.root)?;
            let actual = if self.cached {
                current.index
            } else {
                current.files
            };
            let expected = if mode == "--reverse" {
                self.after
            } else {
                self.before
            };
            ensure!(
                current.head == self.head && actual == expected,
                "Concurrent changes at {}",
                self.root
            );
        }
        let mut args = vec!["apply", "--whitespace=nowarn"];
        if self.cached {
            args.push("--cached");
        }
        if !mode.is_empty() {
            args.push(mode);
        }
        args.push(self.patch.as_str());
        super::run_git_checked_at(self.root, args)?;
        Ok(())
    }
}

// Recovery must use exactly the same patch numbering and layer order as apply.
fn changes<'a>(
    source: &'a Utf8Path,
    from: &'a Snapshot,
    dest: &'a Utf8Path,
    to: &'a Snapshot,
    cleanup: bool,
    journal: &Utf8Path,
    (files, staged, clean): (&'a str, &'a str, &'a str),
) -> Vec<Change<'a>> {
    let mut changes = Vec::new();
    for (root, before, after, cached) in [
        (dest, &to.files, files, false),
        (dest, &to.index, staged, true),
        (source, &from.files, clean, false),
        (source, &from.index, clean, true),
    ] {
        if before == after || (source == root && !cleanup) {
            continue;
        }
        changes.push(Change {
            before,
            after,
            head: if root == source { &from.head } else { &to.head },
            root,
            cached,
            patch: journal.join(format!("{}.patch", changes.len())),
        });
    }
    changes
}

/// Only reverse a prefix of the recorded operations. A crash can occur on
/// either side of git apply, or during the reverse pass itself.
pub(crate) fn recover_transfer(root: &Utf8Path, slot: &Utf8Path, journal: &Utf8Path) -> Result<()> {
    use crate::artifacts::{read_json, write_json};
    use camino::Utf8PathBuf;
    let (source, from, dest, to, cleanup): (Utf8PathBuf, Snapshot, Utf8PathBuf, Snapshot, bool) =
        read_json(journal.join("before.json"))?;
    let (last, path, cached, before, after): (usize, Utf8PathBuf, bool, String, String) =
        read_json(journal.join("applying.json"))?;
    ensure!(
        if cleanup {
            source == root && dest == slot
        } else {
            source == slot && dest == root
        },
        "Transfer checkouts changed"
    );
    let staged = merge(&dest, &from.head, &to.index, &from.index)?;
    let files = merge(&dest, &from.head, &to.files, &from.files)?;
    let clean = git(&source, ["rev-parse", "HEAD^{tree}"])?;
    let changes = changes(
        &source,
        &from,
        &dest,
        &to,
        cleanup,
        journal,
        (&files, &staged, &clean),
    );
    ensure!(
        changes.get(last).is_some_and(|c| c.root == path
            && c.cached == cached
            && c.before == before
            && c.after == after),
        "Transfer journal changed"
    );
    let src = Snapshot::read(&source)?;
    let dst = Snapshot::read(&dest)?;
    ensure!(
        src.head == from.head && dst.head == to.head,
        "Checkout HEAD changed"
    );
    let mut expected_src = from.clone();
    let mut expected_dst = to.clone();
    let mut count = 0;
    while src.index != expected_src.index
        || src.files != expected_src.files
        || dst.index != expected_dst.index
        || dst.files != expected_dst.files
    {
        ensure!(count <= last, "Unrecognized changes during transfer");
        let change = &changes[count];
        let snapshot = if change.root == source {
            &mut expected_src
        } else {
            &mut expected_dst
        };
        if change.cached {
            snapshot.index = change.after.to_owned();
        } else {
            snapshot.files = change.after.to_owned();
        }
        count += 1;
    }
    if cleanup && count == changes.len() && journal.join("verified.json").try_exists()? {
        return write_json(journal.join("complete.json"), &slot);
    }
    for change in changes[..count].iter().rev() {
        change.apply("--reverse")?;
    }
    from.verify(&source)?;
    to.verify(&dest)?;
    write_json(journal.join("rolled-back.json"), &true)
}

pub(crate) fn transfer(
    source: &Utf8Path,
    from: &Snapshot,
    dest: &Utf8Path,
    to: &Snapshot,
    cleanup: bool,
    journal: &Utf8Path,
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(
        !from.unmerged() && !to.unmerged(),
        "Resolve merge conflicts before copying changes"
    );
    let staged = merge(dest, &from.head, &to.index, &from.index)?;
    let files = merge(dest, &from.head, &to.files, &from.files)?;
    let clean = git(source, ["rev-parse", "HEAD^{tree}"])?;
    std::fs::create_dir_all(journal)?;
    crate::artifacts::write_json(
        journal.join("before.json"),
        &(source, from, dest, to, cleanup),
    )?;
    let changes = changes(
        source,
        from,
        dest,
        to,
        cleanup,
        journal,
        (&files, &staged, &clean),
    );
    for change in &changes {
        let Change {
            root,
            before,
            after,
            ref patch,
            ..
        } = *change;
        git(
            root,
            [
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--binary",
                "--no-renames",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                &format!("--output={patch}"),
                before,
                after,
                "--",
            ],
        )?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(patch)?
            .sync_all()?;
        change.apply("--check")?;
    }
    from.verify(source)?;
    to.verify(dest)?;
    let verify_dest = || -> Result<()> {
        let current = Snapshot::read(dest)?;
        ensure!(
            current.head == to.head && current.index == staged && current.files == files,
            "Destination changed during transfer"
        );
        Ok(())
    };
    let mut applied = 0;
    let result = (|| -> Result<()> {
        for change in &changes {
            if change.root == source {
                verify_dest()?;
                if !change.cached {
                    from.verify(source)?;
                }
            }
            crate::artifacts::write_json(
                journal.join("applying.json"),
                &(
                    applied,
                    change.root,
                    change.cached,
                    change.before,
                    change.after,
                ),
            )?;
            #[cfg(test)]
            assert_ne!(INTERRUPT_BEFORE.get(), Some(applied));
            #[cfg(test)]
            ensure!(FAIL_BEFORE.get() != Some(applied), "Injected apply failure");
            change.apply("")?;
            applied += 1;
        }
        verify_dest()?;
        if cleanup {
            let current = Snapshot::read(source)?;
            ensure!(
                current.head == from.head && current.paths.is_empty(),
                "Source changed during cleanup"
            );
        } else {
            from.verify(source)?;
        }
        crate::artifacts::write_json(journal.join("verified.json"), &true)?;
        publish()
    })();
    if let Err(error) = result {
        for change in changes[..applied].iter().rev() {
            if change.apply("--reverse").is_err() {
                anyhow::bail!("{error:#}. Inspect recovery data at {journal}");
            }
        }
        from.verify(source)?;
        to.verify(dest)?;
        crate::artifacts::write_json(journal.join("rolled-back.json"), &true)?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn transfer(
        source: &Utf8Path,
        from: &Snapshot,
        dest: &Utf8Path,
        to: &Snapshot,
        cleanup: bool,
        journal: &Utf8Path,
    ) -> Result<()> {
        super::transfer(source, from, dest, to, cleanup, journal, || Ok(()))
    }
    #[test]
    fn task_patch_keeps_non_utf8_delta_bytes() -> Result<()> {
        let (_tmp, repo) = super::super::test_support::temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("legacy.txt"), b"one \xa9\n")?;
        git(root, ["add", "legacy.txt"])?;
        git(root, ["commit", "-m", "base"])?;
        let initial = Snapshot::read(root)?;
        fs::write(root.join("legacy.txt"), b"one \xa9 changed \xab\n")?;
        let current = Snapshot::read(root)?;
        let patch = current.task_patch(root, &initial, None)?;
        assert_eq!(patch, crate::git::GitRepo::diff_binary(root)?);
        assert!(patch.contains(&0xa9) && patch.contains(&0xab));

        let patch_path = root
            .parent()
            .unwrap()
            .join(format!("chat-{}.patch", uuid::Uuid::new_v4()));
        fs::write(&patch_path, &patch)?;
        assert_eq!(
            current.task_patch(root, &initial, Some(&patch_path))?,
            patch
        );
        fs::remove_file(patch_path)?;
        Ok(())
    }

    #[test]
    fn chat_transfer_merge_across_heads_without_copying_commits() -> Result<()> {
        let (_tmp, repo) = super::super::test_support::temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("lines"), "one\ntwo\nthree\nfour\nfive\n")?;
        git(root, ["add", "lines"])?;
        git(root, ["commit", "-m", "base"])?;
        let slot = repo.acquire_pooled_worktree(uuid::Uuid::new_v4(), "chat")?;
        fs::write(slot.join("other"), "committed")?;
        git(&slot, ["add", "other"])?;
        git(&slot, ["commit", "-m", "private commit"])?;
        fs::write(root.join("lines"), "first\ntwo\nthree\nfour\nfive\n")?;
        fs::write(slot.join("lines"), "one\ntwo\nthree\nfour\nlast\n")?;
        git(&slot, ["add", "lines"])?;
        transfer(
            &slot,
            &Snapshot::read(&slot)?,
            root,
            &Snapshot::read(root)?,
            false,
            &root.join(".forgra/test-merge"),
        )?;
        assert_eq!(
            git(root, ["show", ":lines"])?,
            "one\ntwo\nthree\nfour\nlast"
        );
        assert_eq!(
            fs::read_to_string(root.join("lines"))?.replace("\r\n", "\n"),
            "first\ntwo\nthree\nfour\nlast\n"
        );
        assert!(!root.join("other").exists());
        Ok(())
    }

    #[test]
    fn internal_git_temp_operations_use_repo_tmp_without_mutating_worktree() -> Result<()> {
        let (_tmp, repo) = super::super::test_support::temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("demo.txt"), "hello\n")?;
        git(root, ["add", "demo.txt"])?;
        git(root, ["commit", "-m", "base"])?;
        let slot = repo.acquire_pooled_worktree(uuid::Uuid::new_v4(), "temp-test")?;
        let expected_tmp = crate::artifacts::tmp_root(root);

        // `with_isolated_index` places its temporary index inside `<owner>/.forgra/tmp`.
        super::super::GitRepo::with_isolated_index(&slot, |index_path| {
            assert!(
                index_path
                    .as_std_path()
                    .starts_with(expected_tmp.as_std_path()),
                "expected index {index_path} under {expected_tmp}"
            );
            Ok(())
        })?;
        assert!(expected_tmp.is_dir());

        // `Snapshot::inspect` and `Snapshot::task_patch` run cleanly without mutating the slot.
        let initial = Snapshot::read(&slot)?;
        fs::write(slot.join("demo.txt"), "hello\nworld\n")?;
        let changed = Snapshot::read(&slot)?;
        let inspected = Snapshot::inspect(&slot, false)?;
        assert_eq!(inspected.files, changed.files);
        let patch = changed.task_patch(&slot, &initial, None)?;
        assert!(String::from_utf8_lossy(&patch).contains("+world"));
        assert!(!slot.join(".forgra").exists());
        Ok(())
    }
}
