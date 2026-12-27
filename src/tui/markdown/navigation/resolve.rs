use super::*;
use crate::git::{GitRepo, task_target_relative_path};
use crate::tui::{ask_chat::AskKey, chat_tree};
use anyhow::Context;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Owner {
    Stable,
    AskCheckout(AskKey, Utf8PathBuf),
    Chat {
        id: Uuid,
        cwd: Utf8PathBuf,
        binding: Option<chat_tree::LinkBinding>,
    },
    Task {
        id: Uuid,
        step: String,
        ask: Option<AskKey>,
        lease: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct Scope {
    workspace: Utf8PathBuf,
    checkout: Utf8PathBuf,
    pub(super) root: Utf8PathBuf,
    owner: Owner,
}

impl Scope {
    fn chat(mut self, id: Uuid, cwd: &Utf8Path) -> Result<Self> {
        let binding = chat_tree::link_binding(&self.workspace, id, cwd)?;
        if let Some((slot, ..)) = &binding {
            self.root = slot.clone();
        }
        self.owner = Owner::Chat {
            id,
            cwd: cwd.to_owned(),
            binding,
        };
        Ok(self)
    }

    fn task(mut self, id: Uuid, step: String, ask: Option<AskKey>) -> Result<(Self, Utf8PathBuf)> {
        let meta = if let Some(key) = ask {
            key.validated_task(&self.workspace)?.1
        } else {
            ArtifactStore::find_from(&self.workspace, id)?.read_metadata()?
        };
        ensure!(meta.id == id, "Invalid task identity");
        let step = ask
            .and_then(|key| meta.execution(key.sequence))
            .map_or(step, |e| e.step_id.clone());
        let record = meta
            .step(&step)
            .ok_or_else(|| anyhow::anyhow!("Unknown task step"))?;
        let tree = if let Some(tree) = record.worktree.as_ref() {
            Some(tree)
        } else {
            let mut candidates = meta.steps.iter().filter_map(|s| s.worktree.as_ref());
            let first = candidates.next();
            ensure!(
                candidates.all(|p| Some(p) == first),
                "Ambiguous task worktree"
            );
            first
        };
        let completed = matches!(
            meta.status,
            TaskStatus::Completed | TaskStatus::CompletedPendingDelivery
        );
        ensure!(completed || tree.is_some(), "Task worktree unavailable");
        let repo = GitRepo::require(&meta.target)?;
        let checkout = tasks::canonical_file_manager_dir(&repo.root)?;
        let base = tasks::canonical_file_manager_dir(&self.checkout)?;
        // A managed checkout shares task records with its owning workspace.
        // Only a verified lease may take us outside the current checkout.
        let in_checkout = checkout.starts_with(&base);
        if in_checkout {
            ordinary(checkout.strip_prefix(base)?)?;
        } else {
            ensure!(
                checkout == tasks::canonical_file_manager_dir(&self.workspace)?,
                "Task repository outside workspace"
            );
        }
        let relative = task_target_relative_path(&repo.root, &meta.target)?;
        ordinary(tasks::canonical_file_manager_dir(&meta.target)?.strip_prefix(&checkout)?)?;
        ordinary(&relative)?;
        let mut lease = None;
        self.root = repo.root.clone();
        if let Some(tree) = tree {
            ensure!(
                tree.parent() == Some(crate::artifacts::worktree_pool_root(&repo.root).as_path())
                    || tree.parent()
                        == Some(crate::artifacts::worktrees_root(&repo.root, id).as_path()),
                "Invalid worktree record"
            );
            if tree.try_exists()? {
                ensure!(
                    tasks::canonical_file_manager_dir(tree)?
                        == checkout.join(tree.strip_prefix(&repo.root)?),
                    "Redirected worktree"
                );
                match crate::task_runner::retained_worktree_owner(&meta, &repo, tree) {
                    Ok(owner) => {
                        ensure!(
                            repo.owns_task_worktree(tree, id, &owner)?,
                            "Task worktree changed"
                        );
                        lease = Some(owner);
                        self.root = tree.clone();
                    }
                    Err(_) if completed && repo.released_or_reassigned(tree, id)? => {}
                    Err(e) => return Err(e),
                }
            }
        }
        ensure!(
            lease.is_some() || (completed && in_checkout),
            "Task worktree unavailable"
        );
        let cwd = self.root.join(relative);
        ensure!(cwd.is_dir(), "Missing task working directory");
        self.owner = Owner::Task {
            id,
            step,
            ask,
            lease,
        };
        Ok((self, cwd))
    }

    pub(super) fn current(&self) -> bool {
        matches!(self.owner, Owner::Task { lease: None, .. })
    }
    pub(super) fn leased(&self) -> bool {
        matches!(
            self.owner,
            Owner::Task { lease: Some(_), .. }
                | Owner::Chat {
                    binding: Some(_),
                    ..
                }
        )
    }
    fn verify(&self) -> Result<()> {
        let mut fresh = self.clone();
        fresh.root = self.checkout.clone();
        let actual = match &self.owner {
            Owner::Stable => return Ok(()),
            Owner::AskCheckout(key, cwd) => {
                key.checkout(&self.workspace, cwd)?;
                return Ok(());
            }
            Owner::Chat { id, cwd, .. } => fresh.chat(*id, cwd)?,
            Owner::Task { id, step, ask, .. } => fresh.task(*id, step.clone(), *ask)?.0,
        };
        ensure!(*self == actual, "Link ownership changed");
        Ok(())
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(in crate::tui) fn task_id(&self) -> Option<Uuid> {
        match self.owner {
            Owner::Task { id, .. } => Some(id),
            _ => None,
        }
    }
}

pub(in crate::tui) enum ImageScope<'a> {
    Execution(Uuid, &'a str, u32),
    Chat(Uuid, Utf8PathBuf),
    Ask(AskKey, Utf8PathBuf),
}

pub(in crate::tui) fn image_path(dest: &str) -> Result<Utf8PathBuf> {
    let raw = dest.split('#').next().unwrap_or("");
    let decoded = decoded_local_path(raw)?;
    let drive = decoded.as_bytes().get(1) == Some(&b':');
    ensure!(
        !decoded.is_empty() && !decoded[if drive { 2 } else { 0 }..].contains(':'),
        "Remote or unsafe image path"
    );
    ensure!(
        !Utf8Path::new(&decoded).is_absolute()
            || Utf8Path::new(raw).is_absolute()
            || raw
                .get(..8)
                .is_some_and(|s| s.eq_ignore_ascii_case("file:///")),
        "Encoded image root"
    );
    Ok(decoded.into())
}

fn external_image(path: &Utf8Path) -> Result<Vec<u8>> {
    use crate::tui::image_history::source::{direct, read};
    ordinary(path)?;
    ensure!(
        !path
            .iter()
            .any(|part| part.eq_ignore_ascii_case("generated_images")),
        "Generated images require verified history"
    );
    let root = path.ancestors().last().context("Missing image root")?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;
        let drive: Vec<_> = root
            .as_str()
            .replace('/', "\\")
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: the drive root is NUL terminated and live for the call.
        ensure!(
            unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_REMOTE,
            "Remote image drive"
        );
    }
    direct(root, path)?;
    check_worktrees(root, path)?;
    read(root, path)
}

fn check_worktrees(root: &Utf8Path, path: &Utf8Path) -> Result<()> {
    // A linked Git worktree can live outside Forgra's own pool. Never
    // borrow another checkout's lease via the absolute-path exception.
    for dir in path.ancestors().skip(1).take_while(|dir| *dir != root) {
        match dir.join(".git").symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_dir() && !crate::path_containment::redirected(&meta),
                "Unauthorized worktree"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

// Automatic reads use the same lease checks as navigation, but never follow
// redirects or grant access to privileged task artifacts.
pub(in crate::tui) fn read_image(
    base: &Utf8Path,
    owner: ImageScope<'_>,
    dest: &str,
    current: bool,
) -> Result<(Utf8PathBuf, Vec<u8>)> {
    use crate::tui::image_history::source::{direct, read};
    let decoded = image_path(dest)?;
    let path = decoded.as_path();
    let mut initial = Scope {
        workspace: base.to_owned(),
        checkout: base.to_owned(),
        root: base.to_owned(),
        owner: Owner::Stable,
    };
    let (scope, cwd) = match owner {
        ImageScope::Chat(id, cwd) => {
            direct(base, &cwd)?;
            (initial.chat(id, &cwd)?, cwd)
        }
        // An Ask continuation runs in its target checkout. A retained tree
        // belongs to the original execution, even while its lease is valid.
        ImageScope::Ask(key, cwd) => {
            direct(base, &cwd)?;
            ordinary(cwd.strip_prefix(base)?)?;
            initial.owner = Owner::AskCheckout(key, cwd.clone());
            initial.verify()?;
            (initial, cwd)
        }
        ImageScope::Execution(id, step, sequence) => {
            let meta = ArtifactStore::open(base, id)?.read_metadata()?;
            direct(base, &meta.target)?;
            ordinary(meta.target.strip_prefix(base)?)?;
            let execution = meta
                .latest_step_execution(step)
                .context("Missing image execution")?;
            // A resolver owns the images, but borrows the invoking step's
            // worktree. Require the current parent's explicit transcript route.
            let owner = if execution.role
                == Some(crate::workflows::types::HarnessRole::ConflictResolution)
            {
                let parent = step
                    .strip_suffix("_conflict_resolution")
                    .context("Invalid resolver")?;
                let current = meta
                    .latest_step_execution(parent)
                    .context("Missing resolver owner")?;
                ensure!(
                    current
                        .transcript_routes
                        .iter()
                        .any(|&(_, dest)| dest == sequence),
                    "Unrouted resolver"
                );
                current
            } else {
                execution
            };
            ensure!(
                meta.id == id
                    && execution.sequence == sequence
                    && !crate::artifacts::task_root(base, id)
                        .join("interactive-owner.json")
                        .try_exists()?
                    && meta
                        .step(&owner.step_id)
                        .is_some_and(|s| s.attempts == owner.attempt),
                "Stale image execution"
            );
            initial.task(id, owner.step_id.clone(), None)?
        }
    };
    direct(base, &scope.root)?;
    direct(&scope.root, &cwd)?;
    // Pin the linked checkout through verification and the read. A new
    // pool owner checks the same gitfile before resetting the slot.
    let _pin = if scope.leased() {
        let gitfile = scope.root.join(".git");
        direct(base, &gitfile)?;
        ensure!(gitfile.is_file(), "Invalid worktree gitfile");
        let pin = std::fs::File::open(gitfile)?;
        pin.try_lock_shared()
            .context("Worktree is being reassigned")?;
        scope.verify()?;
        Some(pin)
    } else {
        None
    };
    // Only display-time current files may cross the workspace boundary.
    // Capture and digest recovery keep their original authorization.
    if current && path.is_absolute() && !path.starts_with(base) {
        ensure!(image_history::supported(path), "Unsupported image format");
        let bytes = external_image(path)?;
        scope.verify()?;
        return Ok((decoded, bytes));
    }
    // Explicit workspace outputs have their own root even when the owner
    // runs in a subdirectory or a leased checkout. Never grant task access.
    let path = path.strip_prefix(".").unwrap_or(path);
    let runtime = base.join(".forgra");
    let workspace_output = path.starts_with(".forgra")
        || (path.starts_with(&runtime) && !path.starts_with(runtime.join("worktrees")));
    let (root, requested) = if workspace_output {
        (base, normalize(base, &base.join(path))?)
    } else {
        ensure!(!scope.current() || !path.is_absolute(), "Released worktree");
        (
            scope.root.as_path(),
            normalize(&scope.root, &cwd.join(path))?,
        )
    };
    if workspace_output {
        output(requested.strip_prefix(&runtime)?)?;
    } else {
        ordinary(requested.strip_prefix(root)?)?;
    }
    direct(root, &requested)?;
    // A nested checkout is outside this lease for captures and digest
    // recovery too. The authorized root itself may have a Git worktree file.
    check_worktrees(root, &requested)?;
    let target_scope = if workspace_output {
        Scope {
            root: base.to_owned(),
            owner: Owner::Stable,
            ..scope.clone()
        }
    } else {
        scope.clone()
    };
    let target = Target::check(target_scope, requested, workspace_output, false)?;
    let bytes = read(&target.scope.root, &target.requested)?;
    target.verify()?;
    if workspace_output {
        scope.verify()?;
    }
    Ok((target.requested, bytes))
}

fn ordinary(relative: &Utf8Path) -> Result<()> {
    for part in relative.iter() {
        ensure!(
            !part.eq_ignore_ascii_case(".git") && !part.eq_ignore_ascii_case(".forgra"),
            "Internal workspace path"
        );
    }
    Ok(())
}

fn output(relative: &Utf8Path) -> Result<()> {
    ordinary(relative)?;
    for part in relative.iter() {
        let name = part.to_ascii_lowercase();
        ensure!(
            !(name.ends_with(".tmp")
                && (name.starts_with(".forgra-write-") || name.starts_with(".forgra-copy-"))),
            "Protected temporary file"
        );
    }
    let first = relative
        .iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("Protected runtime root"))?
        .to_ascii_lowercase();
    ensure!(
        !matches!(
            first.as_str(),
            "tasks"
                | "task-locks"
                | "worktrees"
                | "chat-worktrees"
                | "queue"
                | "automation"
                | "connectors"
                | "interactive"
                | "codex-sessions"
                | "terminal"
                | "backlog"
                | "tmp"
                | "logs"
                | "crashes"
                | "profiles"
                | "recovery"
                | "quarantine"
                | "recovered"
                | ".corrupt"
                | ".recovery"
                | ".quarantine"
        ) && !first.starts_with("recovery-")
            && !first.starts_with("quarantine-"),
        "Protected runtime directory"
    );
    let name = first.strip_suffix(".lock").unwrap_or(&first);
    let name = name.strip_suffix(".json").unwrap_or(name);
    ensure!(
        !matches!(
            name,
            "config"
                | "prompts"
                | "tui"
                | "tui-state"
                | "tui-owner"
                | "tui-model-catalog"
                | "tui-queue-order"
                | "dashboard-notifications"
                | "usage-limit-estimates"
                | "explorer-trace"
                | "delivery-gate"
        ) || name == first,
        "Protected runtime file"
    );
    Ok(())
}

fn normalize(root: &Utf8Path, candidate: &Utf8Path) -> Result<Utf8PathBuf> {
    let mut path = root.to_owned();
    for part in candidate.strip_prefix(root)?.components() {
        match part {
            camino::Utf8Component::CurDir => {}
            camino::Utf8Component::ParentDir => {
                ensure!(path != root, "Link escapes root");
                path.pop();
            }
            camino::Utf8Component::Normal(name) => {
                ensure!(
                    !name.ends_with(['.', ' '])
                        && !name.contains(':')
                        && !name.eq_ignore_ascii_case(".git"),
                    "Invalid link path"
                );
                path.push(name);
            }
            _ => bail!("Invalid path"),
        }
    }
    Ok(path)
}

#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) scope: Scope,
    pub(super) requested: Utf8PathBuf,
    pub(super) path: Utf8PathBuf,
    pub(super) directory: bool,
    pub(super) privileged: bool,
    workspace_output: bool,
    pub(super) relative: Utf8PathBuf,
}

impl Target {
    fn check(
        scope: Scope,
        requested: Utf8PathBuf,
        workspace_output: bool,
        privileged: bool,
    ) -> Result<Self> {
        let root = &scope.root;
        let rel = requested.strip_prefix(root)?;
        let policy = |p: &Utf8Path| -> Result<()> {
            if workspace_output {
                if !privileged {
                    output(p.strip_prefix(".forgra")?)?;
                }
            } else {
                ordinary(p)?;
            }
            Ok(())
        };
        policy(rel)?;
        let roots = ContainmentRoots::from_existing_dirs([(root.as_path(), "link root")])?;
        let canonical_root = tasks::canonical_file_manager_dir(root)?;
        if workspace_output {
            // Even a chain of redirects ending at the expected path is not an output.
            let mut component = root.clone();
            for name in rel.iter() {
                component.push(name);
                let meta = component.symlink_metadata()?;
                ensure!(!meta.is_symlink(), "Redirected workspace output");
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "Redirected workspace output"
                    );
                }
            }
        }
        let directory = requested.metadata()?.is_dir();
        let path = if directory {
            roots.resolve_existing_dir(&requested, "linked directory")?
        } else {
            roots.resolve_existing_file(root, &requested, "linked file")?
        };
        let relative = path.strip_prefix(&canonical_root)?.to_owned();
        policy(&relative)?;
        if workspace_output {
            ensure!(rel == relative, "Redirected workspace output");
        }
        scope.verify()?;
        Ok(Self {
            scope,
            requested,
            path,
            directory,
            privileged,
            workspace_output,
            relative,
        })
    }

    pub(super) fn verify(&self) -> Result<()> {
        let actual = Self::check(
            self.scope.clone(),
            self.requested.clone(),
            self.workspace_output,
            self.privileged,
        )?;
        ensure!(
            actual.path == self.path && actual.directory == self.directory,
            "Linked destination changed"
        );
        Ok(())
    }

    pub(super) fn parent(&self) -> Result<Utf8PathBuf> {
        let canonical = self.scope.root.join(&self.relative);
        let parent = canonical
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No containing folder"))?;
        let folder = Self::check(
            self.scope.clone(),
            parent.to_owned(),
            self.workspace_output,
            false,
        )?;
        ensure!(
            folder.directory && Some(folder.path.as_path()) == self.path.parent(),
            "Unsafe containing folder"
        );
        Ok(folder.path)
    }
}

fn authorize_artifact(
    scope: &Scope,
    document: Option<&Utf8Path>,
    task: &Utf8Path,
    normalized: &Utf8Path,
) -> Result<()> {
    let workspace = &scope.workspace;
    let runtime = workspace.join(".forgra");
    let report = document
        .filter(|p| p.starts_with(runtime.join("reports")) && is_markdown_path(p))
        .ok_or_else(|| anyhow::anyhow!("Task files require a report"))?;
    let checked = |p: &Utf8Path| -> Result<()> {
        let t = Target::check(scope.clone(), p.to_owned(), true, true)?;
        ensure!(!t.directory, "Expected file");
        Ok(())
    };
    output(report.strip_prefix(&runtime)?)?;
    checked(report)?;
    checked(normalized)?;
    let parts = task.iter().collect::<Vec<_>>();
    let Some((id, tail)) = parts.split_first() else {
        bail!("Missing task ID")
    };
    let uuid = Uuid::parse_str(id)?;
    ensure!(uuid.to_string() == *id, "Invalid task ID");
    checked(&crate::artifacts::task_root(workspace, uuid).join("task.json"))?;
    let metadata = ArtifactStore::open(workspace, uuid)?.read_metadata()?;
    ensure!(metadata.id == uuid, "Task identity changed");
    let allowed = match tail {
        ["task.json"] => true,
        [dir, file] => metadata.step_executions.iter().any(|record| {
            record.execution_dir == *dir
                && metadata.step(&record.step_id).is_some()
                && matches!(
                    (crate::artifacts::configuration_id(&record.step_id), *file),
                    ("plan", "plan.md" | "transcript.md")
                        | ("replan", "replan.md" | "transcript.md")
                        | ("implement", "transcript.md")
                        | ("review" | "tests", "output.json")
                )
        }),
        _ => false,
    };
    ensure!(allowed, "Unsupported task file or execution: {task}");
    Ok(())
}

impl TuiApp {
    pub(super) fn resolve_link(&self, hit: &Hit, path: &Utf8Path) -> Result<Target> {
        let workspace = &self.state_dir;
        let runtime = workspace.join(".forgra");
        let mut scope = Scope {
            workspace: workspace.clone(),
            checkout: self.git_base_dir().to_owned(),
            root: self.git_base_dir().to_owned(),
            owner: Owner::Stable,
        };
        let kind = self.tab_by_id(hit.id).map(|t| &t.kind);
        let file = match kind {
            Some(MainTabKind::File(f)) if matches!(hit.surface, Surface::Document) => Some(f),
            _ => None,
        };
        let document = file.map(|f| f.path.as_path());
        let chat = match kind {
            Some(MainTabKind::CodexSession(t)) if matches!(hit.surface, Surface::Chat) => {
                Some((t.session_id, t.cwd.as_path(), t.ask))
            }
            Some(MainTabKind::File(f)) if matches!(hit.surface, Surface::Chat) => self
                .interactive_sessions
                .iter()
                .find(|r| r.transcript_path.as_ref() == Some(&f.path))
                .map(|r| (r.id, r.cwd.as_path(), r.ask.as_ref().map(|a| a.key))),
            _ => None,
        };
        let ask = chat.and_then(|(_, _, a)| a);
        let path = path
            .strip_prefix(".")
            .ok()
            .filter(|p| !p.as_str().is_empty())
            .unwrap_or(path);
        let explicit = path.starts_with(".forgra");
        let managed = path.starts_with(runtime.join("worktrees"));
        let from_output = document
            .is_some_and(|d| d.starts_with(&runtime) && !d.starts_with(runtime.join("worktrees")));
        if explicit
            || (path.starts_with(&runtime) && !managed)
            || (from_output && path.is_relative())
        {
            scope.root = workspace.clone();
            let candidate = if explicit {
                workspace.join(path)
            } else if path.is_absolute() {
                path.to_owned()
            } else {
                let doc = document.unwrap();
                doc.parent().unwrap().join(path)
            };
            let normalized = normalize(workspace, &candidate)?;
            let task = normalized.strip_prefix(runtime.join("tasks")).ok();
            let privileged = task.is_some();
            if let Some(task) = task {
                authorize_artifact(&scope, document, task, &normalized)?;
            }
            return Target::check(scope, normalized, true, privileged);
        }
        let mut cwd = self.base_dir.clone();
        if let Some((previous, relative)) = file.and_then(|f| f.link_scope.as_deref()) {
            previous.verify()?;
            scope = previous.clone();
            cwd = scope
                .root
                .join(relative.parent().unwrap_or(Utf8Path::new("")));
        } else if let Some((id, step)) = &hit.task {
            (scope, cwd) = scope.task(*id, step.clone(), ask)?;
        } else if let Some((id, dir, _)) = chat {
            scope = scope.chat(id, dir)?;
            cwd = dir.to_owned();
        } else if let Some(doc) = document {
            cwd = doc.parent().unwrap().to_owned();
        }
        ensure!(
            !(scope.current() && path.is_absolute()),
            "Task worktree unavailable"
        );
        let normalized = normalize(&scope.root, &cwd.join(path))?;
        Target::check(scope, normalized, false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_worker_rechecks_destination_before_launch() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let scope = Scope {
            workspace: root.clone(),
            checkout: root.clone(),
            root: root.clone(),
            owner: Owner::Stable,
        };
        let path = root.join("media.zip");
        std::fs::write(&path, b"PK\0").unwrap();
        let target = Target::check(scope, path.clone(), false, false).unwrap();
        let Action::External(request) = launch::select(&target, None, "").unwrap() else {
            panic!()
        };
        let (send, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            wait.recv().unwrap();
            launch::execute(request, Some(target), |_| panic!("launched replacement"))
        });
        std::fs::rename(&path, root.join("previous.zip")).unwrap();
        std::fs::create_dir(path).unwrap();
        send.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
    }

    #[test]
    fn markdown_workspace_protected_components() {
        for name in [
            "tasks",
            "task-locks",
            "worktrees",
            "chat-worktrees",
            "queue",
            "automation",
            "connectors",
            "interactive",
            "codex-sessions",
            "terminal",
            "backlog",
            "tmp",
            "logs",
            "crashes",
            "profiles",
            "recovery",
            "quarantine",
            ".corrupt",
            "sub/.forgra",
            "sub/.git",
        ] {
            assert!(
                output(&Utf8Path::new(&name.to_uppercase()).join("safe.zip")).is_err(),
                "{name}"
            );
        }
        for stem in [
            "config",
            "prompts",
            "tui",
            "tui-state",
            "tui-owner",
            "tui-model-catalog",
            "tui-queue-order",
            "dashboard-notifications",
            "usage-limit-estimates",
            "explorer-trace",
            "delivery-gate",
        ] {
            for suffix in [".json", ".lock", ".json.lock"] {
                assert!(output(Utf8Path::new(&format!("{stem}{suffix}").to_uppercase())).is_err());
            }
        }
        for name in ["", ".forgra-write-abc.tmp", "reports/.forgra-copy-123.tmp"] {
            assert!(output(Utf8Path::new(name)).is_err());
        }
        for name in [
            "tasks-extra",
            "interactive-results",
            "reports/tui.json",
            "replan-comparison",
            "other/data.zip",
        ] {
            output(Utf8Path::new(name)).unwrap();
        }
    }
}
