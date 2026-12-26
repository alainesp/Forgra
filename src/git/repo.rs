use std::fs::{self, OpenOptions};
use std::io::Write;
use std::process::Output;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};

use super::commands::{
    GitCommandOutput, git_output, run_git_at, run_git_checked_at, run_git_raw_with_env_at,
    run_git_status_at,
};

#[derive(Debug, Clone)]
pub struct GitRepo {
    pub root: Utf8PathBuf,
}

impl GitRepo {
    pub fn discover(target: &Utf8Path) -> Result<Option<Self>> {
        discover_from_output_result(target, git_output(target, ["rev-parse", "--show-toplevel"]))
    }

    pub fn require(target: &Utf8Path) -> Result<Self> {
        Self::discover(target)?
            .ok_or_else(|| anyhow!("target '{}' is not a git repository", target))
    }

    /// Trust decisions cannot use workspace discovery's stale-slot fallback.
    pub(crate) fn verified_state_root(target: &Utf8Path) -> Result<Utf8PathBuf> {
        let repo = Self::require(target)?;
        let Some(slot) = managed_slot_for_git_root(&repo.root) else {
            return Ok(repo.root);
        };
        let owner = Self::require(&slot.owner)?;
        if !same_existing_path(&owner.root, &slot.owner)
            || repo.common_dir()? != owner.common_dir()?
        {
            bail!(
                "Cannot verify Forgra-managed worktree owner '{}' for {}",
                slot.owner,
                repo.root
            );
        }
        Ok(slot.owner)
    }

    /// Only fall back to the chat directory outside Git. Invalid gitfiles and
    /// unverifiable worktree owners must fail both launch and fork.
    pub(crate) fn verified_chat_location(
        cwd: &Utf8Path,
    ) -> Result<(Utf8PathBuf, Option<Utf8PathBuf>)> {
        let common = Self::discover_common_dir(cwd)?;
        let root = if common.is_some() {
            Self::verified_state_root(cwd)?
        } else {
            cwd.to_owned()
        };
        Ok((root, common))
    }

    pub(crate) fn common_dir(&self) -> Result<Utf8PathBuf> {
        Self::discover_common_dir(&self.root)?
            .with_context(|| format!("no Git repository found at {}", self.root))
    }

    pub(crate) fn discover_common_dir(cwd: &Utf8Path) -> Result<Option<Utf8PathBuf>> {
        let output = run_git_raw_with_env_at(
            cwd,
            ["rev-parse", "--path-format=absolute", "--git-common-dir"],
            [("LC_ALL", "C")],
        )?;
        if !output.success {
            // Git also exits 128 for bad gitfiles, unsafe ownership and configuration errors.
            if output
                .stderr
                .lines()
                .any(|line| line.starts_with("fatal: not a git repository ("))
            {
                return Ok(None);
            }
            bail!(
                "locating Git common directory at {cwd}: {}",
                output.stderr.trim_end()
            );
        }
        let path = Utf8Path::new(output.stdout.trim_end_matches(['\r', '\n']));
        path.canonicalize_utf8()
            .map(Some)
            .with_context(|| format!("canonicalizing git common dir {path}"))
    }

    pub fn ensure_forgra_excluded(&self) -> Result<()> {
        let path_text = self.git_stdout(["rev-parse", "--git-path", "info/exclude"])?;
        let mut exclude = Utf8PathBuf::from(path_text.trim());
        if exclude.is_relative() {
            exclude = self.root.join(exclude);
        }
        ensure_parent_dir(&exclude)?;

        let current = fs::read_to_string(&exclude).unwrap_or_default();
        if current.lines().any(|line| line.trim() == ".forgra/") {
            return Ok(());
        }

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&exclude)?;
        if !current.ends_with('\n') && !current.is_empty() {
            writeln!(file)?;
        }
        writeln!(file, ".forgra/")?;
        Ok(())
    }
}

impl GitRepo {
    pub fn is_clean(&self) -> Result<bool> {
        Ok(self
            .git_stdout(["status", "--porcelain"])?
            .trim()
            .is_empty())
    }

    pub fn status_porcelain(&self) -> Result<String> {
        self.git_stdout(["status", "--porcelain=v1"])
    }

    pub fn ensure_clean(&self) -> Result<()> {
        if !self.is_clean()? {
            bail!(
                "target repository '{}' has uncommitted changes; refusing to apply patch",
                self.root
            );
        }
        Ok(())
    }

    pub fn stage_all(&self) -> Result<()> {
        self.ensure_forgra_excluded()?;
        run_git_checked_at(&self.root, ["add", "-A"]).map(|_| ())
    }

    pub fn stage_paths(&self, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            bail!("no paths were selected for staging");
        }
        let mut args = vec!["--literal-pathspecs", "add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        run_git_checked_at(&self.root, &args).map(|_| ())
    }

    pub(crate) fn commit(&self, subject: &str, body: Option<&str>) -> Result<GitCommandOutput> {
        let mut args = vec!["commit", "-m", subject];
        if let Some(body) = body.filter(|body| !body.trim().is_empty()) {
            args.push("-m");
            args.push(body);
        }
        run_git_checked_at(&self.root, &args)
    }

    pub(in crate::git) fn git_stdout<const N: usize>(&self, args: [&str; N]) -> Result<String> {
        run_git_at(&self.root, args)
    }

    pub(in crate::git) fn git_status<const N: usize>(&self, args: [&str; N]) -> Result<()> {
        run_git_status_at(&self.root, args)
    }
}

pub(crate) fn discover_forgra_state_root(target: &Utf8Path) -> Result<Option<Utf8PathBuf>> {
    if let Some(repo) = GitRepo::discover(target)? {
        return Ok(Some(
            managed_owner_for_git_root(&repo.root)?.unwrap_or(repo.root),
        ));
    }

    if let Some(direct_ancestry) = forgra_managed_worktree_ancestry(target) {
        return managed_owner_state_root(direct_ancestry).map(Some);
    }

    Ok(None)
}

pub(crate) fn managed_owner_for_git_root(root: &Utf8Path) -> Result<Option<Utf8PathBuf>> {
    managed_slot_for_git_root(root)
        .map(managed_owner_state_root)
        .transpose()
}

fn managed_slot_for_git_root(root: &Utf8Path) -> Option<ForgraManagedWorktreeAncestry> {
    forgra_managed_worktree_ancestry(root)
        .filter(|ancestry| same_existing_path(root, &ancestry.worktree_root))
}

fn managed_owner_state_root(ancestry: ForgraManagedWorktreeAncestry) -> Result<Utf8PathBuf> {
    confirm_managed_owner(&ancestry.worktree_root, &ancestry.owner)?;
    Ok(ancestry.owner)
}

fn confirm_managed_owner(worktree_root: &Utf8Path, owner: &Utf8Path) -> Result<()> {
    let Some(common_dir) = git_common_dir(worktree_root)? else {
        return Ok(());
    };
    if git_common_dir_confirms_owner(&common_dir, owner)? {
        return Ok(());
    }
    bail!(
        "Forgra-managed worktree owner '{}' conflicts with git common-dir owner '{}'",
        owner,
        git_common_dir_owner_label(&common_dir)
    );
}

fn git_common_dir_confirms_owner(common_dir: &Utf8Path, owner: &Utf8Path) -> Result<bool> {
    if let Some(common_owner) = common_dir.parent()
        && same_existing_path(owner, common_owner)
    {
        return Ok(true);
    }

    Ok(git_common_dir(owner)?
        .as_ref()
        .is_some_and(|owner_common_dir| same_existing_path(common_dir, owner_common_dir)))
}

fn git_common_dir_owner_label(common_dir: &Utf8Path) -> Utf8PathBuf {
    common_dir
        .parent()
        .map(Utf8Path::to_path_buf)
        .unwrap_or_else(|| common_dir.to_path_buf())
}

#[derive(Debug, Clone)]
struct ForgraManagedWorktreeAncestry {
    owner: Utf8PathBuf,
    worktree_root: Utf8PathBuf,
}

fn forgra_managed_worktree_ancestry(path: &Utf8Path) -> Option<ForgraManagedWorktreeAncestry> {
    path.ancestors().find_map(|ancestor| {
        if ancestor == path || ancestor.file_name() != Some("worktrees") {
            return None;
        }
        let forgra_dir = ancestor.parent()?;
        if forgra_dir.file_name() != Some(crate::artifacts::FORGRA_DIR) {
            return None;
        }
        let mut components = path.strip_prefix(ancestor).ok()?.components();
        let first = components.next()?;
        let second = components.next()?;
        Some(ForgraManagedWorktreeAncestry {
            owner: forgra_dir.parent()?.to_path_buf(),
            worktree_root: ancestor.join(first.as_str()).join(second.as_str()),
        })
    })
}

fn git_common_dir(target: &Utf8Path) -> Result<Option<Utf8PathBuf>> {
    let output = match git_output(target, ["rev-parse", "--git-common-dir"]) {
        Ok(output) => output,
        Err(_) => return Ok(None),
    };
    if !output.status.success() {
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = stdout.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let mut common_dir = Utf8PathBuf::from(text);
    if common_dir.is_relative() {
        common_dir = target.join(common_dir);
    }
    if !common_dir.exists() {
        return Ok(None);
    }
    let common_dir = common_dir
        .canonicalize_utf8()
        .with_context(|| format!("canonicalizing git common dir {common_dir}"))?;
    if common_dir.file_name() != Some(".git") {
        return Ok(None);
    }
    Ok(Some(common_dir))
}

fn same_existing_path(left: &Utf8Path, right: &Utf8Path) -> bool {
    let left = left
        .canonicalize_utf8()
        .unwrap_or_else(|_| left.to_path_buf());
    let right = right
        .canonicalize_utf8()
        .unwrap_or_else(|_| right.to_path_buf());
    left == right
}

fn discover_from_output_result(
    _target: &Utf8Path,
    output: Result<Output>,
) -> Result<Option<GitRepo>> {
    let output = match output {
        Ok(output) => output,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            bail!("git executable was not found")
        }
        Err(error) => return Err(error),
    };

    if !output.status.success() {
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let root = Utf8PathBuf::from(stdout.trim_end_matches(['\r', '\n']));
    Ok(Some(GitRepo { root }))
}

pub(super) fn ensure_parent_dir(path: &Utf8Path) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;

    use camino::Utf8Path;

    use crate::artifacts::FORGRA_DIR;
    use crate::git::commands::run_git_status_at;
    use crate::git::test_support::{assert_same_path, temp_git_repo};
    use crate::test_support;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn forgra_state_root_resolves_normal_nested_git_directory_to_repo_root() {
        let (_temp, repo) = temp_git_repo();
        let nested = repo.root.join("crates/app");
        fs::create_dir_all(&nested).unwrap();

        let state_root = discover_forgra_state_root(&nested).unwrap().unwrap();

        assert_same_path(&state_root, &repo.root);
    }

    #[test]
    fn forgra_state_root_returns_none_for_non_git_directory() {
        let (temp, root) = test_support::temp_utf8_dir();
        let non_git = root.join("plain");
        fs::create_dir_all(&non_git).unwrap();

        assert!(discover_forgra_state_root(&non_git).unwrap().is_none());
        drop(temp);
    }

    #[test]
    fn forgra_state_root_resolves_managed_worktree_ancestry_to_owner() {
        let (_temp, repo) = temp_git_repo();
        let worktree = repo
            .acquire_pooled_worktree(Uuid::new_v4(), "implement")
            .unwrap();
        let nested = worktree.join("src/nested");
        fs::create_dir_all(&nested).unwrap();

        let state_root = discover_forgra_state_root(&nested).unwrap().unwrap();

        assert_same_path(&state_root, &repo.root);
    }

    #[test]
    fn forgra_state_root_resolves_nested_git_repo_inside_managed_worktree_to_repo_root() {
        let (_temp, repo) = temp_git_repo();
        let worktree = repo
            .acquire_pooled_worktree(Uuid::new_v4(), "implement")
            .unwrap();
        let nested_repo = worktree.join("target/probe-fixture");
        fs::create_dir_all(&nested_repo).unwrap();
        run_git_status_at(&nested_repo, ["init"]).unwrap();
        let nested_git_root = GitRepo::require(&nested_repo).unwrap().root;
        assert_same_path(&nested_git_root, &nested_repo);

        let state_root = discover_forgra_state_root(&nested_repo).unwrap().unwrap();

        assert_same_path(&state_root, &nested_repo);
    }

    #[test]
    fn forgra_state_root_accepts_linked_worktree_owner_common_dir() {
        let (_temp, container) = test_support::temp_utf8_dir();
        let main = container.join("main");
        fs::create_dir_all(&main).unwrap();
        test_support::init_git_repo(&main);
        fs::write(main.join("README.md"), "initial\n").unwrap();
        test_support::commit_all(&main, "initial");
        let linked_owner = container.join("linked-owner");
        run_git_status_at(
            &main,
            ["worktree", "add", "--detach", linked_owner.as_str(), "HEAD"],
        )
        .unwrap();
        let repo = GitRepo::require(&linked_owner).unwrap();
        let worktree = repo
            .acquire_pooled_worktree(Uuid::new_v4(), "implement")
            .unwrap();
        let slot_common_dir = git_common_dir(&worktree).unwrap().unwrap();
        assert!(
            !slot_common_dir
                .parent()
                .is_some_and(|common_owner| same_existing_path(common_owner, &linked_owner))
        );
        let owner_common_dir = git_common_dir(&linked_owner).unwrap().unwrap();
        assert_same_path(&slot_common_dir, &owner_common_dir);
        let nested = worktree.join("src/nested");
        fs::create_dir_all(&nested).unwrap();

        let state_root = discover_forgra_state_root(&nested).unwrap().unwrap();

        assert_same_path(&state_root, &linked_owner);
        assert_same_path(
            &GitRepo::verified_state_root(&nested).unwrap(),
            &linked_owner,
        );
    }

    #[test]
    fn forgra_state_root_falls_back_to_stale_managed_ancestry_without_git_metadata() {
        let (_temp, owner) = test_support::temp_utf8_dir();
        let nested = owner
            .join(FORGRA_DIR)
            .join("worktrees")
            .join("pool")
            .join("stale-slot")
            .join("src");
        fs::create_dir_all(&nested).unwrap();

        let state_root = discover_forgra_state_root(&nested).unwrap().unwrap();

        assert_same_path(&state_root, &owner);
        assert!(GitRepo::verified_state_root(&nested).is_err());
    }

    #[test]
    fn forgra_state_root_errors_when_ancestry_and_common_dir_owners_conflict() {
        let (_temp, owner) = test_support::temp_utf8_dir();
        let nested_repo = owner
            .join(FORGRA_DIR)
            .join("worktrees")
            .join("pool")
            .join("wrong-owner");
        fs::create_dir_all(&nested_repo).unwrap();
        run_git_status_at(&nested_repo, ["init"]).unwrap();

        let error = discover_forgra_state_root(&nested_repo)
            .unwrap_err()
            .to_string();

        assert!(error.contains("conflicts with git common-dir owner"));
    }

    #[test]
    fn repo_status_staging_and_discovery_helpers_are_stable() {
        let temp = tempfile::tempdir().unwrap();
        let non_git =
            crate::artifacts::utf8_path_buf(temp.path().join("plain"), "plain temp").unwrap();
        fs::create_dir_all(&non_git).unwrap();
        assert!(GitRepo::discover(&non_git).unwrap().is_none());
        assert!(
            GitRepo::require(&non_git)
                .unwrap_err()
                .to_string()
                .contains("not a git")
        );

        let (_repo_temp, repo) = temp_git_repo();
        let exclude = repo.root.join(".git").join("info").join("exclude");
        fs::write(&exclude, "keep").unwrap();
        repo.ensure_forgra_excluded().unwrap();
        assert!(
            fs::read_to_string(&exclude)
                .unwrap()
                .contains("keep\n.forgra/")
        );
        repo.ensure_forgra_excluded().unwrap();

        assert!(repo.is_clean().unwrap());
        assert_eq!(repo.status_porcelain().unwrap(), "");
        assert!(
            repo.stage_paths(&[])
                .unwrap_err()
                .to_string()
                .contains("no paths")
        );

        fs::write(repo.root.join("tracked.txt"), "tracked\n").unwrap();
        assert!(!repo.is_clean().unwrap());
        assert!(
            repo.ensure_clean()
                .unwrap_err()
                .to_string()
                .contains("uncommitted changes")
        );
        repo.stage_paths(&["tracked.txt".to_owned()]).unwrap();
        repo.commit("add tracked", Some("body")).unwrap();
        assert!(repo.is_clean().unwrap());
    }

    #[test]
    fn discover_output_error_mapping_is_stable() {
        let missing_git = discover_from_output_result(
            Utf8Path::new("."),
            Err(io::Error::new(io::ErrorKind::NotFound, "missing").into()),
        )
        .unwrap_err()
        .to_string();
        assert!(missing_git.contains("git executable was not found"));

        let other_error = discover_from_output_result(
            Utf8Path::new("."),
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "blocked").into()),
        )
        .unwrap_err()
        .to_string();
        assert!(other_error.contains("blocked"));
    }
}
