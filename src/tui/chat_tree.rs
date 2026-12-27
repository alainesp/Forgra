use super::*;
use crate::artifacts::{ArtifactStore, read_json, write_json};
use crate::git::{
    GitRepo,
    chat::{Snapshot, transfer},
};
use crate::task_runner::{blocked_worktree, retained_worktree_owner};
use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    #[serde(skip)]
    guard: Option<Arc<crate::artifacts::TaskExecutionLock>>,
    lease: Uuid,
    original: Utf8PathBuf,
    slot: Utf8PathBuf,
    task: Option<Uuid>,
    title: String,
    initial: Snapshot,
}

#[derive(Clone, Copy)]
pub(super) enum After {
    Tab(u64),
    Pane,
    Quit,
    Delete(Uuid),
}

#[derive(Default)]
pub(super) struct Switcher {
    pub tx: Option<mpsc::UnboundedSender<TuiMessage>>,
    pub hit: Option<Rect>,
    pub anchor: Option<Rect>,
    bindings: BTreeMap<Uuid, Binding>,
    pub open: bool,
    active_transitions: usize,
    pub quit: bool,
    pub warnings: Vec<String>,
    pending: Option<Request>,
    choices: Vec<(String, Action)>,
    selected: usize,
    info: String,
    scroll: u16,
    scroll_max: std::cell::Cell<u16>,
    has_layout: std::cell::Cell<bool>,
    centered: bool,
    after: Option<After>,
}

#[derive(Clone)]
struct Request {
    root: Utf8PathBuf,
    id: Uuid,
    cwd: Utf8PathBuf,
    binding: Option<Binding>,
    tasks: Vec<(Uuid, String)>,
    preview: Option<Snapshot>,
    busy: bool,
}

#[derive(Clone)]
enum Action {
    Inspect,
    Handoff,
    Choose(Option<(Uuid, String)>),
    Enter(Option<(Uuid, String)>, bool),
    Return(bool),
    Confirm(Box<Action>),
    Cancel,
}

enum Outcome {
    Handoff(String),
    Preview(Snapshot),
    Switched(
        Option<Box<Binding>>,
        Utf8PathBuf,
        ProjectCommandEnvironment,
        String,
    ),
}
pub(super) struct Update(Box<dyn FnOnce(&mut TuiApp) + Send + Sync>);

fn binding_path(root: &Utf8Path, id: Uuid) -> Utf8PathBuf {
    root.join(format!(".forgra/chat-worktrees/{id}.json"))
}

fn recovery_path(root: &Utf8Path, id: Uuid) -> Utf8PathBuf {
    root.join(format!(".forgra/chat-worktrees/recovery/{id}.json"))
}

fn recovery_ref(id: Uuid, preview: &Snapshot) -> String {
    format!("refs/forgra/chat/{id}/{}", preview.head)
}

fn eligible(metadata: &TaskMetadata) -> bool {
    matches!(metadata.status, TaskStatus::Stopped | TaskStatus::Blocked)
        && metadata
            .steps
            .iter()
            .any(|s| s.harness.is_some() && s.mode == crate::workflows::types::StepMode::Mutating)
        && (metadata.worktree_recovery.is_some()
            || metadata.steps.iter().any(|s| s.worktree.is_some()))
}

fn verify_task(repo: &GitRepo, id: Uuid) -> Result<(ArtifactStore, TaskMetadata)> {
    let store = ArtifactStore::open(&repo.root, id)?;
    let meta = store.read_metadata()?;
    ensure!(
        eligible(&meta) && GitRepo::require(&meta.target)?.root == repo.root,
        "Task is no longer eligible"
    );
    if let Some(saved) = &meta.worktree_recovery {
        ensure!(
            !saved.restore_in_progress && saved.pending_release.is_none(),
            "Recovery in progress"
        );
        blocked_worktree::saved_directory(&store, saved)?;
    } else {
        let path = meta
            .steps
            .iter()
            .find_map(|s| s.worktree.as_ref())
            .context("Missing retained slot")?;
        retained_worktree_owner(&meta, repo, path)?;
    }
    Ok((store, meta))
}

fn check_recovery(root: &Utf8Path, id: Uuid) -> Result<()> {
    ensure!(
        !recovery_path(root, id).try_exists()?,
        "Interrupted chat transfer requires recovery"
    );
    Ok(())
}

pub(super) fn check_launch(root: &Utf8Path, id: Uuid, cwd: &Utf8Path) -> Result<()> {
    link_binding(root, id, cwd).map(|_| ())
}

pub(super) type LinkBinding = (Utf8PathBuf, Uuid, Option<Uuid>);

pub(super) fn link_binding(
    root: &Utf8Path,
    id: Uuid,
    cwd: &Utf8Path,
) -> Result<Option<LinkBinding>> {
    check_recovery(root, id)?;
    let path = binding_path(root, id);
    if path.try_exists()? {
        let binding: Binding = read_json(path)?;
        binding.verify(&GitRepo::require(root)?, id)?;
        ensure!(
            GitRepo::require(cwd)?.root == binding.slot,
            "Chat directory changed. Inspect the saved lease before continuing."
        );
        return Ok(Some((binding.slot, binding.lease, binding.task)));
    } else {
        ensure!(
            !cwd.starts_with(root.join(".forgra/worktrees/pool")),
            "Chat has no verified lease for {cwd}"
        );
    }
    Ok(None)
}

impl Binding {
    fn undo_entry(&self, repo: &GitRepo, id: Uuid, dir: &Utf8Path) -> Result<()> {
        write_json(dir.join("aborting.json"), &true)?;
        let cwd = self.slot.join(self.original.strip_prefix(&repo.root)?);
        publish(&repo.root, id, &cwd, &self.original)?;
        if self.task.is_none() {
            repo.release_saved_worktree(&self.slot, self.lease, "chat")?;
        }
        // Task checkouts remain retained by their original task.
        self.finish_return(repo, id)?;
        write_json(dir.join("aborted.json"), &true)
    }

    fn finish_return(&self, repo: &GitRepo, id: Uuid) -> Result<()> {
        if let Some(task) = self.task {
            let marker = ArtifactStore::open(&repo.root, task)?
                .root()
                .join("interactive-owner.json");
            if marker.try_exists()? {
                ensure!(read_json::<Uuid>(&marker)? == id, "Task ownership changed");
                std::fs::remove_file(marker)?;
            }
        }
        std::fs::remove_file(binding_path(&repo.root, id))?;
        Ok(())
    }

    // Snapshot publication commits the task return. Its pending release is
    // idempotent even if the slot has already been reused.
    fn finish_saved_return(&self, repo: &GitRepo, id: Uuid) -> Result<bool> {
        let Some(task) = self.task else {
            return Ok(false);
        };
        let store = ArtifactStore::open(&repo.root, task)?;
        let Some(_guard) = store.try_chat_execution_lock(Some(id))? else {
            anyhow::bail!("Task busy");
        };
        let mut meta = store.read_metadata()?;
        let Some(saved) = &meta.worktree_recovery else {
            return Ok(false);
        };
        ensure!(
            !saved.restore_in_progress
                && saved
                    .pending_release
                    .as_ref()
                    .is_none_or(|p| p == &self.slot),
            "Task recovery changed"
        );
        blocked_worktree::saved_directory(&store, saved)?;
        blocked_worktree::save_and_release(&store, &mut meta, repo)?;
        let cwd = self.slot.join(self.original.strip_prefix(&repo.root)?);
        publish(&repo.root, id, &cwd, &self.original)?;
        self.finish_return(repo, id)?;
        Ok(true)
    }

    fn verify(&self, repo: &GitRepo, id: Uuid) -> Result<()> {
        let ancestor = self
            .original
            .ancestors()
            .find(|p| p.exists())
            .context("Missing chat root")?;
        ensure!(
            self.slot.parent() == Some(repo.root.join(".forgra/worktrees/pool").as_path())
                && self.original.starts_with(&repo.root)
                && !self
                    .original
                    .components()
                    .any(|c| c == camino::Utf8Component::ParentDir)
                && GitRepo::require(ancestor)?.root == repo.root,
            "Invalid chat checkout"
        );
        if let Some(task) = self.task {
            let (store, meta) = verify_task(repo, task)?;
            let owner: Uuid = read_json(store.root().join("interactive-owner.json"))?;
            ensure!(owner == id, "Task borrowed by chat {owner}");
            retained_worktree_owner(&meta, repo, &self.slot)?;
        } else {
            ensure!(
                repo.owns_task_worktree(&self.slot, self.lease, "chat")?,
                "Lost chat lease"
            );
        }
        Ok(())
    }
}

fn publish(root: &Utf8Path, id: Uuid, old: &Utf8Path, new: &Utf8Path) -> Result<()> {
    let path = interactive_session_metadata_path(root, id);
    if path.try_exists()? {
        let mut record = read_interactive_session(&path)?;
        ensure!(
            record.cwd == old || record.cwd == new,
            "Session changed during switch"
        );
        let acp = interactive_session_dir(root, id).join("acp.json");
        let mut previous = None;
        if record.harness.is_acp() && acp.try_exists()? {
            let mut session: crate::acp::Session = read_json(&acp)?;
            ensure!(
                session.provider().harness_kind() == record.harness.harness_kind()
                    && (session.cwd == old || session.cwd == new),
                "ACP session changed during switch"
            );
            if session.cwd != new {
                previous = Some(session.clone());
                session.cwd = new.to_owned();
                write_json(&acp, &session)?;
            }
        }
        if record.cwd != new {
            record.cwd = new.to_owned();
            if let Err(error) = save_interactive_session(root, &record) {
                if let Some(previous) = previous {
                    write_json(acp, &previous)?;
                }
                return Err(error);
            }
        }
    }
    Ok(())
}

// Renaming the binding is the commit point. Until then the old chat owns the lease.
#[derive(Serialize, Deserialize)]
struct Replacement {
    old: Uuid,
    new: Uuid,
    cwd: Utf8PathBuf,
    lease: Uuid,
}

impl Replacement {
    fn rollback(&self, repo: &GitRepo) -> Result<()> {
        let root = &repo.root;
        let path = binding_path(root, self.old);
        if !path.try_exists()? {
            return Ok(());
        }
        let binding: Binding = read_json(path)?;
        ensure!(
            binding.lease == self.lease && !binding_path(root, self.new).try_exists()?,
            "Ambiguous replacement for {}",
            self.old
        );
        if let Some(task) = binding.task {
            let (store, _) = verify_task(repo, task)?;
            let marker = store.root().join("interactive-owner.json");
            let owner: Uuid = read_json(&marker)?;
            ensure!(
                owner == self.old || owner == self.new,
                "Task ownership changed"
            );
            write_json(marker, &self.old)?;
        }
        binding.verify(repo, self.old)?;
        publish(root, self.old, &binding.original, &self.cwd)
    }

    fn commit(
        &self,
        repo: &GitRepo,
        binding: &Binding,
        record: Option<&InteractiveSessionRecord>,
    ) -> Result<()> {
        let root = &repo.root;
        let dest = binding_path(root, self.new);
        ensure!(!dest.try_exists()?, "Replacement already owns a worktree");
        let journal = root.join(format!(
            ".forgra/chat-worktrees/operations/{}/replacement.json",
            Uuid::new_v4()
        ));
        write_json(&journal, self)?;
        let result = (|| -> Result<()> {
            crate::git::mirrored_task_process_cwd(root, root, &binding.original)?;
            publish(root, self.old, &self.cwd, &binding.original)?;
            if let Some(task) = binding.task {
                let (store, _) = verify_task(repo, task)?;
                write_json(store.root().join("interactive-owner.json"), &self.new)?;
            }
            std::fs::rename(binding_path(root, self.old), &dest)?;
            if let Some(record) = record
                && let Err(error) = save_interactive_session(root, record)
            {
                std::fs::rename(dest, binding_path(root, self.old))?;
                return Err(error);
            }
            Ok(())
        })();
        if result.is_err() {
            self.rollback(repo)?;
        }
        // A committed rename is also recognizable on restart.
        let _ = std::fs::remove_file(journal);
        result
    }
}

impl Request {
    fn run(&mut self, action: Action) -> Result<Outcome> {
        let repo = GitRepo::require(&self.root)?;
        ensure!(repo.root == self.root, "Invalid workspace");
        check_recovery(&self.root, self.id)?;
        let path = binding_path(&self.root, self.id);
        let source = if let Some(b) = &self.binding {
            b.verify(&repo, self.id)?;
            ensure!(
                self.cwd == b.slot.join(b.original.strip_prefix(&repo.root)?),
                "Incorrect chat directory"
            );
            b.slot.clone()
        } else {
            ensure!(
                GitRepo::require(&self.cwd)?.root == repo.root && !path.try_exists()?,
                "Unresolved chat lease at {path}"
            );
            repo.root.clone()
        };
        if matches!(action, Action::Handoff) {
            let mut record =
                read_interactive_session(&interactive_session_metadata_path(&self.root, self.id))?;
            let log = record
                .transcript_path
                .as_ref()
                .context("Missing transcript")?;
            let log = self.root.join(log);
            let expected = forgra_root(&self.root).join(CODEX_SESSION_LOG_DIR);
            ensure!(
                log.parent() == Some(expected.as_path())
                    && std::fs::symlink_metadata(&log)?.is_file(),
                "Invalid chat transcript path"
            );
            let events = TuiApp::read_chat_events(&record, &log)?;
            let history = handoff(&record, &events);
            ensure!(
                !history.is_empty(),
                "No completed exchanges available for handoff"
            );
            record.pending_handoff = Some(history.clone());
            save_interactive_session(&self.root, &record)?;
            return Ok(Outcome::Handoff(history));
        }
        if matches!(action, Action::Inspect) {
            self.tasks.retain(|(id, _)| {
                verify_task(&repo, *id).is_ok_and(|(store, _)| {
                    matches!(store.try_acquire_execution_lock(), Ok(Some(_)))
                })
            });
            return Ok(Outcome::Preview(Snapshot::inspect(&source, true)?));
        }
        let _queue = crate::queue::lock_chat_transfer(&self.root)?;
        let preview = self.preview.as_ref().context("Missing preview")?;
        preview.verify(&source)?;
        let dir = self.root.join(format!(
            ".forgra/chat-worktrees/operations/{}",
            Uuid::new_v4()
        ));
        let transferring = matches!(action, Action::Enter(_, true) | Action::Return(true));
        ensure!(
            !transferring || !self.busy,
            "Another writable chat is active"
        );
        write_json(
            dir.join("intent.json"),
            &(self.id, &source, &self.binding, preview, transferring),
        )?;
        let mut note = String::new();
        let (binding, cwd) = match action {
            Action::Enter(task, moving) => {
                let lease = Uuid::new_v4();
                let mut lock = None;
                let (slot, title, task) = if let Some((id, title)) = task {
                    let (store, _) = verify_task(&repo, id)?;
                    lock = Some(store.acquire_execution_lock()?);
                    let (_, mut meta) = verify_task(&repo, id)?;
                    write_json(dir.join("borrowing.json"), &id)?;
                    let slot = blocked_worktree::borrow_chat(&store, &mut meta, &repo)?;
                    (slot, title, Some(id))
                } else {
                    write_json(dir.join("acquiring.json"), &lease)?;
                    (
                        repo.acquire_pooled_worktree(lease, "chat")?,
                        "New".into(),
                        None,
                    )
                };
                let prepare = || -> Result<_> {
                    let initial = Snapshot::inspect(&slot, true)?;
                    let cwd = crate::git::mirrored_task_process_cwd(&self.root, &slot, &self.cwd)?;
                    let b = Binding {
                        guard: lock.map(Arc::new),
                        lease,
                        original: self.cwd.clone(),
                        slot: slot.clone(),
                        task,
                        title,
                        initial,
                    };
                    write_json(dir.join("entry.json"), &b)?;
                    write_json(&path, &b)?;
                    if let Some(id) = task {
                        let marker = ArtifactStore::open(&repo.root, id)?
                            .root()
                            .join("interactive-owner.json");
                        write_json(marker, &self.id)?;
                    }
                    Ok((b, cwd))
                };
                let (b, cwd) = match prepare() {
                    Ok(entry) => entry,
                    Err(error) => {
                        if task.is_none() {
                            repo.release_saved_worktree(&slot, lease, "chat")?;
                        }
                        crate::artifacts::remove_file_if_exists(&path)?;
                        write_json(dir.join("aborted.json"), &true)?;
                        return Err(error);
                    }
                };
                let publish_location = || publish(&self.root, self.id, &self.cwd, &cwd);
                let switched = if moving {
                    transfer(
                        &source,
                        preview,
                        &slot,
                        &b.initial,
                        true,
                        &dir,
                        publish_location,
                    )
                } else {
                    publish_location()
                };
                if let Err(error) = switched {
                    // A root edit during rehearsal belongs to the user. Only the
                    // destination must be unchanged to relinquish this entry.
                    if b.initial.verify(&slot).is_ok() {
                        b.undo_entry(&repo, self.id, &dir)?;
                    } else {
                        write_json(recovery_path(&self.root, self.id), &dir)?;
                    }
                    return Err(error);
                }

                (Some(b), cwd)
            }
            Action::Return(copy) => {
                let b = self.binding.as_ref().context("Missing binding")?;
                let mut task = b.task.map(|id| verify_task(&repo, id)).transpose()?;
                ensure!(
                    task.is_none() || b.guard.is_some(),
                    "Missing task execution ownership"
                );
                preview.verify(&source)?;
                if preview.head != b.initial.head {
                    let name = recovery_ref(self.id, preview);
                    write_json(dir.join("recovery-ref.json"), &name)?;
                    crate::git::run_git_at(&self.root, ["update-ref", &name, &preview.head])?;
                    note = format!("Saved HEAD as {name}");
                }
                crate::git::mirrored_task_process_cwd(&self.root, &self.root, &b.original)?;
                let destination = copy.then(|| Snapshot::read(&self.root)).transpose()?;
                let recovery = recovery_path(&self.root, self.id);
                write_json(&recovery, &dir)?;
                let mut published = false;
                let mut save = || -> Result<()> {
                    publish(&self.root, self.id, &self.cwd, &b.original)?;
                    published = true;
                    preview.verify(&source)?;
                    if let Some((store, meta)) = &mut task {
                        let patch = if &b.initial != preview {
                            let strict = meta.runtime_graph().is_some_and(|graph| {
                                crate::task_runner::latest_execution_was_strict_read_only(
                                    meta, &graph,
                                )
                            });
                            let patch = preview.task_patch(
                                &source,
                                &b.initial,
                                strict.then(|| store.final_patch_path()).as_deref(),
                            )?;
                            crate::task_runner::archive_previous_delivery(store, meta)?;
                            Some(patch)
                        } else {
                            None
                        };
                        blocked_worktree::save_snapshot(
                            store,
                            meta,
                            &repo,
                            Some(preview),
                            patch.as_deref().map(|text| (b.initial.head.as_str(), text)),
                        )?;
                    }
                    Ok(())
                };
                let result = if let Some(to) = destination {
                    transfer(&source, preview, &self.root, &to, false, &dir, save)
                } else {
                    save()
                };
                if let Err(error) = result {
                    if dir.join("applying.json").try_exists()?
                        && !dir.join("rolled-back.json").try_exists()?
                    {
                        return Err(error)
                            .context(format!("Copy requires recovery. Inspect {dir}"));
                    }
                    if published {
                        publish(&self.root, self.id, &b.original, &self.cwd)?;
                    }
                    std::fs::remove_file(&recovery)?;
                    write_json(dir.join("aborted.json"), &true)?;
                    return Err(error);
                }
                // Release can partially succeed. Never roll back a verified copy once
                // the source might be idle or the task snapshot has been published.
                let release = if let Some((store, mut meta)) = task {
                    blocked_worktree::finish_release(&store, &mut meta, &repo)
                } else {
                    repo.release_pooled_worktree(&source, b.lease, "chat")
                        .and_then(|released| {
                            ensure!(released, "Lease retained");
                            Ok(())
                        })
                };
                release.with_context(|| format!("Release interrupted. Inspect {dir}"))?;
                write_json(dir.join("released.json"), &true)?;
                b.finish_return(&repo, self.id)
                    .with_context(|| format!("Binding cleanup requires recovery. Inspect {dir}"))?;
                std::fs::remove_file(recovery)?;
                (None, b.original.clone())
            }
            _ => anyhow::bail!("Invalid choice"),
        };
        let (config, _) = load_forgra_config(&self.root);
        let env = resolve_project_environment(&cwd, &config.project_environment).environment;
        if let Err(e) = write_json(dir.join("complete.json"), &cwd) {
            note.push_str(&format!(" Cannot finalize journal at {dir}: {e:#}"));
        } else if transferring {
            // Two layers per checkout. Keep the journal, remove temporary file contents.
            for number in 0..4 {
                let patch = dir.join(format!("{number}.patch"));
                if let Err(e) = std::fs::remove_file(&patch)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    note.push_str(&format!(" Cannot remove recovery patch {patch}: {e}"));
                }
            }
        }
        Ok(Outcome::Switched(binding.map(Box::new), cwd, env, note))
    }

    fn spawn(mut self, action: Action, tx: mpsc::UnboundedSender<TuiMessage>) {
        std::thread::spawn(move || {
            let result = self.run(action);
            let update = Update(Box::new(move |app| app.finish_tree_switch(self, result)));
            let _ = tx.send(TuiMessage::ChatTree(Box::new(update)));
        });
    }
}

pub(super) fn handoff(
    record: &InteractiveSessionRecord,
    events: &[crate::artifacts::TranscriptEvent],
) -> String {
    let mut history = Vec::new();
    let mut remaining = 64 * 1024;
    let mut end = events.len();
    for (i, event) in events.iter().enumerate().rev() {
        let Some(prompt) = transcript::native_prompt_text(event) else {
            continue;
        };
        let body = &events[i + 1..end];
        end = i;
        let Some(generation) = event
            .item_id()
            .and_then(|s| s.strip_prefix("codex-turn:"))
            .and_then(|v| v.parse::<u64>().ok())
        else {
            continue;
        };
        let Some(turn) = record.turns.iter().find(|t| {
            t.turn_generation == Some(generation)
                && t.status == InteractiveSessionTurnStatus::Completed
        }) else {
            continue;
        };
        let reply = ask_chat::conversation_reply(turn, body, record.harness);
        if reply.trim().is_empty() {
            continue;
        }
        let exchange = format!("\n\nUser:\n{prompt}\n\nAssistant:\n{reply}");
        if exchange.len() > remaining {
            if history.is_empty() {
                // Keep both speakers even when the newest exchange alone exceeds the budget.
                let labels = "\n\nUser:\n\n\nAssistant:\n";
                let omitted = "\n[… earlier text omitted …]\n";
                let budget = remaining - labels.len() - 2 * omitted.len();
                let user = prompt
                    .len()
                    .min((budget / 2).max(budget.saturating_sub(reply.len())));
                let tail = |text: &str, limit: usize| {
                    if text.len() <= limit {
                        text.to_owned()
                    } else {
                        let start = text.ceil_char_boundary(text.len() - limit);
                        format!("{omitted}{}", &text[start..])
                    }
                };
                history.push(format!(
                    "\n\nUser:\n{}\n\nAssistant:\n{}",
                    tail(prompt, user),
                    tail(&reply, budget - user)
                ));
            }
            break;
        }
        remaining -= exchange.len();
        history.push(exchange);
    }
    history.into_iter().rev().collect()
}

fn detach_chat_worker(chat: &mut CodexSessionTab) {
    if let Some(owner) = chat.codex_process_owner.take() {
        owner.release_detached();
    }
    chat.acp_settings_live = false;
}

fn enabled(chat: &CodexSessionTab) -> bool {
    !chat.status.is_running()
        && chat.pending_question.is_none()
        && chat.pending_first_send.is_none()
        && chat.queued_turns.is_empty()
        && !chat.restoring_history
        && !chat.awaiting_validation()
        && chat.ask.is_none()
}

impl TuiApp {
    pub(super) fn replace_chat_lease(
        &mut self,
        old: Uuid,
        new: Uuid,
        cwd: Utf8PathBuf,
        record: Option<InteractiveSessionRecord>,
        done: impl FnOnce(&mut TuiApp, bool) + Send + Sync + 'static,
    ) {
        let Some(binding) = self.tree.bindings.get(&old).cloned() else {
            done(self, true);
            return;
        };
        let Some(tx) = self.tree.tx.clone() else {
            self.error_message = Some("Missing chat worktree worker channel".into());
            done(self, false);
            return;
        };
        self.tree.begin_transition();
        let root = self.state_dir.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<_> {
                let repo = GitRepo::require(&root)?;
                check_recovery(&root, old)?;
                binding.verify(&repo, old)?;
                let (config, _) = load_forgra_config(&root);
                let env =
                    resolve_project_environment(&binding.original, &config.project_environment)
                        .environment;
                Replacement {
                    old,
                    new,
                    cwd,
                    lease: binding.lease,
                }
                .commit(&repo, &binding, record.as_ref())?;
                Ok(env)
            })();
            let update = Update(Box::new(move |app| {
                app.tree.finish_transition();
                match result {
                    Ok(env) => {
                        app.finish_lease_replacement(old, new, binding, env);
                        if let Some(record) = record {
                            app.publish_new_interactive_session(record);
                        }
                        done(app, true);
                    }
                    Err(error) => {
                        app.error_message = Some(format!("Cannot transfer chat lease: {error:#}"));
                        done(app, false);
                    }
                }
            }));
            let _ = tx.send(TuiMessage::ChatTree(Box::new(update)));
        });
    }

    fn finish_lease_replacement(
        &mut self,
        old: Uuid,
        new: Uuid,
        binding: Binding,
        env: ProjectCommandEnvironment,
    ) {
        if let Some(record) = self.interactive_sessions.iter_mut().find(|r| r.id == old) {
            record.cwd = binding.original.clone();
        }

        for tab in &mut self.tabs {
            if let MainTabKind::CodexSession(c) = &mut tab.kind
                && c.session_id == old
            {
                c.cwd = binding.original.clone();
                detach_chat_worker(c);
                if let Some(session) = &mut c.acp_settings {
                    session.cwd = c.cwd.clone();
                }
                c.project_environment = env.clone();
            }
        }
        self.tree.bindings.remove(&old);
        self.tree.bindings.insert(new, binding);
        self.invalidate_task_dashboard_projection(None);
    }

    pub(super) fn tree_available(&self) -> bool {
        self.workspace_owner.is_some()
            && self.git_dir.is_some()
            && self.focused_chat().is_some_and(|c| {
                c.ask.is_none() && (!c.transcript_only || self.in_chat_tree(c.session_id))
            })
    }
    pub(super) fn original_chat_directory(&self, id: Uuid) -> Option<&Utf8Path> {
        self.tree.bindings.get(&id).map(|b| b.original.as_path())
    }

    pub(super) fn mention_worktree(&self) -> Option<(&Utf8Path, &Utf8Path)> {
        let chat = self.focused_chat()?;
        let binding = self.tree.bindings.get(&chat.session_id)?;
        Some((&chat.cwd, &binding.slot))
    }

    pub(super) fn in_chat_tree(&self, id: Uuid) -> bool {
        self.tree.bindings.contains_key(&id)
    }

    pub(super) fn tree_header(&mut self, area: Rect, y: u16) -> Option<(Rect, Span<'static>)> {
        if !self.tree_available() || area.width == 0 {
            return None;
        }
        let chat = self.focused_chat()?;
        let icon = match self.icon_mode {
            IconMode::Nerd => "\u{f126}",
            IconMode::Unicode => "\u{2442}",
            IconMode::Ascii => "@",
        };
        let mut label = icon.to_owned();
        if let Some(b) = self.tree.bindings.get(&chat.session_id) {
            let budget = usize::from(area.width.saturating_sub(45)).min(22);
            if budget >= 3 {
                label.push(' ');
                label.push_str(&truncate_display_width(&b.title, budget));
            }
        }
        let width = display_width(&label) as u16;
        let active = enabled(chat) && !self.tree.open && self.pending_plan_choice.is_none();
        let button = Rect::new(area.right().saturating_sub(width), y, width, 1);
        self.tree.anchor = Some(button);
        self.tree.hit = active.then_some(button);
        let color = if active {
            self.palette.accent
        } else {
            self.palette.muted
        };
        Some((
            Rect {
                width: area.width.saturating_sub(width + 2),
                ..area
            },
            Span::styled(label, Style::default().fg(color)),
        ))
    }

    pub(super) fn can_handoff(&self) -> bool {
        self.tree_available()
            && self.pending_plan_choice.is_none()
            && self.focused_chat().is_some_and(|c| {
                enabled(c)
                    && !c.transcript_only
                    && !c.is_draft
                    && !self
                        .interactive_sessions
                        .iter()
                        .any(|r| r.id == c.session_id && r.pending_handoff.is_some())
                    && (matches!(c.status, CodexSessionStatus::Failed(_))
                        || self.interactive_sessions.iter().any(|r| {
                            r.id == c.session_id && r.status == InteractiveSessionStatus::Failed
                        }))
            })
    }

    pub(super) fn offer_handoff(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.can_handoff() {
            return;
        }
        let Some(chat) = self.focused_chat() else {
            return;
        };
        self.tree.pending = Some(Request {
            root: self.state_dir.clone(),
            id: chat.session_id,
            cwd: chat.cwd.clone(),
            binding: self.tree.bindings.get(&chat.session_id).cloned(),
            tasks: Vec::new(),
            preview: None,
            busy: false,
        });
        self.tree.tx = Some(tx.clone());
        self.tree.begin_transition();
        self.tree.info="Continue in this tab with up to 64 KiB of recent completed exchanges. Older text, files and incomplete turns may be omitted. No prompt will be sent.".into();
        self.tree.menu(vec![(
            "Use saved context in a new provider session".into(),
            Action::Handoff,
        )]);
        self.tree.selected = 1;
        self.tree.centered = true;
    }

    pub(super) fn open_tree(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        self.tree.tx = Some(tx.clone());
        if self.tree_available()
            && let Some(id) = self.active_pane_tab_id()
        {
            self.inspect_tree(id, None);
        }
    }

    pub(super) fn return_before(&mut self, after: After) -> bool {
        let id = self.tabs.iter().find_map(|tab| {
            let MainTabKind::CodexSession(chat) = &tab.kind else {
                return None;
            };
            let affected = match after {
                After::Tab(id) => tab.id == id,
                After::Quit => true,
                After::Delete(id) => chat.session_id == id,
                After::Pane => self
                    .pane_tree
                    .tab_ids_for_pane(self.active_pane_id)
                    .is_some_and(|ids| ids.contains(&tab.id)),
            };
            (affected && self.in_chat_tree(chat.session_id)).then_some(tab.id)
        });
        if let Some(id) = id {
            self.inspect_tree(id, Some(after));
            true
        } else if let Some((&session, binding)) =
            self.tree.bindings.iter().find(|(key, _)| match after {
                After::Quit => true,
                After::Delete(requested) => requested == **key,
                _ => false,
            })
        {
            // An interrupted draft or a saved chat may have no open tab.
            let binding = binding.clone();
            let Some(tx) = self.tree.tx.clone() else {
                return true;
            };
            self.tree.after = Some(after);
            self.tree.centered = true;
            self.tree.begin_transition();
            self.tree.info = format!("Checking saved chat {session}");
            Request {
                id: session,
                root: self.state_dir.clone(),
                cwd: binding.slot.join(
                    binding
                        .original
                        .strip_prefix(&self.state_dir)
                        .unwrap_or(Utf8Path::new("")),
                ),
                binding: Some(binding),
                tasks: Vec::new(),
                preview: None,
                busy: self.other_root_writer(session),
            }
            .spawn(Action::Inspect, tx);
            true
        } else {
            false
        }
    }

    fn other_root_writer(&self, session: Uuid) -> bool {
        self.tabs.iter().any(|tab| {
            let MainTabKind::CodexSession(other) = &tab.kind else {
                return false;
            };
            other.session_id != session
                && other.ask.is_none()
                && other.status.is_running()
                && (other
                    .active_options
                    .as_ref()
                    .is_none_or(|options| !options.restricted_read_only())
                    || (0..other.queued_turns.len())
                        .any(|i| !other.queued_turns[i].restricted_read_only()))
                && other.cwd.starts_with(&self.state_dir)
                && !self.in_chat_tree(other.session_id)
        })
    }

    pub(super) fn tree_key(&mut self, code: KeyCode) {
        if code == KeyCode::Enter
            && let Some(req) = &self.tree.pending
        {
            let busy = self.other_root_writer(req.id);
            self.tree.pending.as_mut().unwrap().busy = busy;
        }
        self.tree.key(code);
    }

    fn inspect_tree(&mut self, id: u64, after: Option<After>) {
        let Some(chat) = self.codex_session_tab_ref_by_id(id) else {
            return;
        };
        if !enabled(chat)
            || self.pending_plan_choice.is_some()
            || (chat.transcript_only && !self.in_chat_tree(chat.session_id))
            || self.tree.open
        {
            self.error_message = Some("Finish pending chat work before switching".into());
            return;
        }
        let Some(tx) = self.tree.tx.clone() else {
            return;
        };
        let binding = self.tree.bindings.get(&chat.session_id).cloned();
        let mut tasks = self
            .recent_tasks
            .iter()
            .filter(|t| binding.is_none() && eligible(&t.metadata))
            .collect::<Vec<_>>();
        tasks.sort_by_key(|t| std::cmp::Reverse(t.metadata.updated_at));
        let busy = self.other_root_writer(chat.session_id);
        let request = Request {
            root: self.state_dir.clone(),
            cwd: chat.cwd.clone(),
            id: chat.session_id,
            binding,
            tasks: tasks
                .iter()
                .map(|t| (t.metadata.id, self.projected_task_display_name(t)))
                .collect(),
            preview: None,
            busy,
        };
        self.tree.after = after;
        self.tree.centered = after.is_some();
        self.tree.begin_transition();
        self.tree.info = "Inspecting worktree...".into();
        request.spawn(Action::Inspect, tx);
    }

    pub(super) fn tree_update(&mut self, update: Update) {
        (update.0)(self);
    }

    fn finish_tree_switch(&mut self, mut req: Request, result: Result<Outcome>) {
        match result {
            Err(e) => {
                self.error_message = Some(format!("{e:#}"));
                self.tree.dismiss();
            }
            Ok(Outcome::Handoff(history)) => {
                for tab in &mut self.tabs {
                    if let MainTabKind::CodexSession(chat) = &mut tab.kind
                        && chat.session_id == req.id
                    {
                        chat.thread_id = None;
                        detach_chat_worker(chat);
                        chat.status = CodexSessionStatus::Idle;
                    }
                }
                if let Some(record) = self
                    .interactive_sessions
                    .iter_mut()
                    .find(|r| r.id == req.id)
                {
                    record.pending_handoff = Some(history);
                }
                self.invalidate_task_dashboard_projection(None);
                self.status_message=Some("Next message will use up to 64 KiB of recent completed exchanges. Older text, files and incomplete turns may be omitted.".into());
                self.tree.dismiss();
            }
            Ok(Outcome::Preview(snapshot)) => {
                let clean = snapshot.paths.is_empty();
                let mut choices = Vec::new();
                let mut info_lines = Vec::new();
                if let Some(b) = &req.binding {
                    let changed_head = snapshot.head != b.initial.head;
                    if changed_head {
                        info_lines.push(format!(
                            "Return will save HEAD as {}",
                            recovery_ref(req.id, &snapshot)
                        ));
                    }
                    let mut identity = b.title.clone();
                    if let Some(task) = b.task {
                        identity.push(' ');
                        identity.push_str(&task.to_string());
                    }
                    info_lines.push(identity);
                    if !clean {
                        info_lines.push(format!("{} changed paths", snapshot.paths.len()));
                        info_lines.extend(snapshot.paths.iter().cloned());
                    }
                    if clean && !changed_head {
                        req.preview = Some(snapshot);
                        self.tree.info = "Switching worktree...".into();
                        self.tree.choices.clear();
                        self.tree.scroll = 0;
                        self.tree.scroll_max.set(0);
                        self.tree.has_layout.set(false);
                        req.spawn(Action::Return(false), self.tree.tx.clone().unwrap());
                        return;
                    }
                    if clean {
                        choices.push(("Save HEAD and return".into(), Action::Return(false)));
                    } else if snapshot.unmerged() {
                        info_lines.push("Resolve merge conflicts to copy changes.".into());
                    } else {
                        choices.push((
                            "Copy changes to root and return".into(),
                            Action::Return(true),
                        ));
                    }
                    if !clean {
                        choices.push(if b.task.is_some() {
                            (
                                "Save task and return without copying".into(),
                                Action::Return(false),
                            )
                        } else {
                            (
                                "Return without copying".into(),
                                Action::Confirm(Box::new(Action::Return(false))),
                            )
                        });
                    }
                } else {
                    if snapshot.unmerged() {
                        info_lines.push("Resolve merge conflicts before moving changes.".into());
                    }
                    if !clean {
                        info_lines.push(format!("{} changed paths", snapshot.paths.len()));
                        info_lines.extend(snapshot.paths.iter().cloned());
                    }
                    choices.push(("New worktree".into(), Action::Choose(None)));
                    for (id, title) in &req.tasks {
                        if let Some(t) = self.recent_tasks.iter().find(|t| t.metadata.id == *id) {
                            choices.push((
                                format!("{:.8}  {:?}  {title}", id.to_string(), t.metadata.status),
                                Action::Choose(Some((*id, title.clone()))),
                            ));
                        }
                    }
                }
                req.preview = Some(snapshot);
                self.tree.info = info_lines.join("\n");
                self.tree.pending = Some(req);
                self.tree.menu(choices);
            }
            Ok(Outcome::Switched(binding, cwd, env, note)) => {
                if let Some(b) = binding {
                    self.tree.bindings.insert(req.id, *b);
                } else {
                    self.tree.bindings.remove(&req.id);
                }
                for tab in &mut self.tabs {
                    if let MainTabKind::CodexSession(chat) = &mut tab.kind
                        && chat.session_id == req.id
                    {
                        chat.cwd = cwd.clone();
                        chat.project_environment = env.clone();
                        detach_chat_worker(chat);
                        if let Some(session) = &mut chat.acp_settings {
                            session.cwd = cwd.clone();
                        }
                        chat.render_cache = None;
                    }
                }
                if let Some(record) = self
                    .interactive_sessions
                    .iter_mut()
                    .find(|r| r.id == req.id)
                {
                    record.cwd = cwd.clone();
                }
                self.invalidate_task_dashboard_projection(None);
                if self
                    .focused_chat()
                    .is_some_and(|chat| chat.session_id == req.id)
                {
                    self.review_picker = None;
                    self.reset_file_mention_candidate_refresh_session();
                    self.composer.file_completion = None;
                    self.file_mention_candidates.clear();
                    let tx = self.tree.tx.clone();
                    self.invalidate_repository_index_projection(tx.as_ref());
                }
                self.status_message = Some(format!("Chat directory {cwd} {note}"));
                let after = self.tree.after.take();
                self.tree.dismiss();
                match after {
                    Some(After::Tab(id)) => self.close_tab_by_id(id),
                    Some(After::Pane) => self.close_active_pane(),
                    Some(After::Delete(id)) => self.cleanup_interactive_session_card(id),
                    Some(After::Quit) => self.tree.quit = self.request_quit(),
                    None => {}
                }
            }
        }
    }
}

fn reconcile_transfer(
    repo: &GitRepo,
    op: &Utf8Path,
    id: Uuid,
    returning: Option<Binding>,
    transferring: bool,
) -> Result<()> {
    let root = &repo.root;
    let _queue = crate::queue::lock_chat_transfer(root)?;
    let path = binding_path(root, id);
    let applying = op.join("applying.json").try_exists()?;
    let rolled_back = op.join("rolled-back.json").try_exists()?;
    let verified = op.join("verified.json").try_exists()?;
    let aborted = || write_json(op.join("aborted.json"), &true);
    if let Some(saved) = returning {
        let released = op.join("released.json").try_exists()?;
        if !path.try_exists()? {
            ensure!(
                !applying || rolled_back || released,
                "Missing binding during copy to root"
            );
            return write_json(op.join("complete.json"), root);
        }
        let b: Binding = read_json(&path)?;
        if b.lease != saved.lease || b.slot != saved.slot || b.task != saved.task {
            ensure!(
                !applying || rolled_back || released,
                "Chat ownership changed during copy to root"
            );
            return aborted();
        }
        if released {
            b.finish_return(repo, id)?;
            return write_json(op.join("complete.json"), root);
        }
        if rolled_back && verified && b.task.is_none() {
            repo.restore_chat_lease(&b.slot, b.lease)?;
        }
        if (!transferring || verified) && !rolled_back {
            if b.finish_saved_return(repo, id)? {
                return write_json(op.join("complete.json"), root);
            }
            if b.task.is_none() && !repo.owns_task_worktree(&b.slot, b.lease, "chat")? {
                repo.release_saved_worktree(&b.slot, b.lease, "chat")?;
                b.finish_return(repo, id)?;
                return write_json(op.join("complete.json"), root);
            }
        }
        if applying && !rolled_back {
            b.verify(repo, id)?;
            crate::git::chat::recover_transfer(root, &b.slot, op)?;
        }
        return aborted();
    }

    // Acquisition is journaled before the pool claim. Only this attempt's
    // unique lease can be retired if no binding made it to disk.
    let acquiring = op.join("acquiring.json");
    let entry = op.join("entry.json");
    if !path.try_exists()? && applying && !rolled_back && !op.join("aborting.json").try_exists()? {
        anyhow::bail!("Missing binding during move");
    }
    if (!entry.try_exists()? && !applying) || !path.try_exists()? {
        let borrowing = op.join("borrowing.json");
        if !entry.try_exists()? && borrowing.try_exists()? {
            let store = ArtifactStore::open(root, read_json(borrowing)?)?;
            let _guard = store.acquire_execution_lock()?;
            let mut meta = store.read_metadata()?;
            if eligible(&meta)
                && let Some(saved) = &meta.worktree_recovery
                && (saved.restore_in_progress || saved.pending_release.is_some())
            {
                ensure!(
                    GitRepo::require(&meta.target)?.root == *root,
                    "Task target changed"
                );
                blocked_worktree::saved_directory(&store, saved)?;
                blocked_worktree::reconcile_verified_snapshot(&store, &mut meta, repo)?;
            }
        }
        if acquiring.try_exists()? {
            let lease = read_json(acquiring)?;
            if let Some(slot) = repo.restoring_worktree(lease, "chat")? {
                repo.release_saved_worktree(&slot, lease, "chat")?;
            }
        }
        return aborted();
    }
    let b: Binding = read_json(&path)?;
    if entry.try_exists()? && read_json::<Binding>(entry)?.lease != b.lease {
        return aborted();
    }
    if op.join("aborting.json").try_exists()? {
        return b.undo_entry(repo, id, op);
    }
    if let Some(task) = b.task {
        let store = ArtifactStore::open(root, task)?;
        if !store.root().join("interactive-owner.json").try_exists()? && !applying {
            return b.undo_entry(repo, id, op);
        }
    }
    b.verify(repo, id)?;
    if !transferring {
        return write_json(op.join("complete.json"), &b.slot);
    }
    if applying && !rolled_back {
        crate::git::chat::recover_transfer(root, &b.slot, op)?;
        if op.join("complete.json").try_exists()? {
            return Ok(());
        }
    }
    b.initial.verify(&b.slot)?;
    b.undo_entry(repo, id, op)
}

impl Switcher {
    pub fn restore(root: &Utf8Path) -> Result<Self> {
        let dir = root.join(".forgra/chat-worktrees");
        let mut state = Self::default();
        if !dir.try_exists()? {
            return Ok(state);
        }
        let repo = GitRepo::require(root)?;
        let operations = dir.join("operations");
        if operations.try_exists()? {
            for entry in std::fs::read_dir(operations)? {
                let op = entry?.path();
                let replacement = op.join("replacement.json");
                if replacement.try_exists()? {
                    read_json::<Replacement>(&replacement)?.rollback(&repo)?;
                    std::fs::remove_file(replacement)?;
                }
                if op.join("intent.json").try_exists()?
                    && !op.join("complete.json").try_exists()?
                    && !op.join("aborted.json").try_exists()?
                {
                    let (id, _, binding, _, transferring): (
                        Uuid,
                        Utf8PathBuf,
                        Option<Binding>,
                        Snapshot,
                        bool,
                    ) = read_json(op.join("intent.json"))?;
                    let op = crate::artifacts::utf8_path_buf(op, "transfer journal")?;
                    let recovery = recovery_path(root, id);
                    match reconcile_transfer(&repo, &op, id, binding, transferring) {
                        Ok(()) => {
                            if recovery.try_exists()? && read_json::<Utf8PathBuf>(&recovery)? == op
                            {
                                std::fs::remove_file(recovery)?;
                            }
                            state.warnings.push(format!("Recovered interrupted chat transfer for {id}. Inspect both checkouts."));
                        }
                        Err(error) => {
                            write_json(recovery, &op)?;
                            state
                                .warnings
                                .push(format!("Cannot recover chat {id}: {error:#}. Inspect {op}"));
                        }
                    }
                }
            }
        }
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let id = Uuid::parse_str(
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .context("Invalid chat lease")?,
            )?;
            if recovery_path(root, id).try_exists()? {
                continue;
            }
            let mut b: Binding = match read_json::<Binding>(&path).and_then(|binding| {
                if binding.finish_saved_return(&repo, id)? {
                    return Ok(None);
                }
                binding.verify(&repo, id)?;
                Ok(Some(binding))
            }) {
                Ok(Some(b)) => b,
                Ok(None) => continue,
                Err(error) => {
                    state.warnings.push(format!(
                        "Cannot restore chat {id}: {error:#}. Inspect {}",
                        path.display()
                    ));
                    continue;
                }
            };
            let session = interactive_session_metadata_path(root, id);
            if session.try_exists()? {
                let record = read_interactive_session(&session)?;
                let cwd = crate::git::mirrored_task_process_cwd(root, &b.slot, &b.original)?;
                publish(root, id, &b.original, &cwd)?;
                if record.cwd == b.original {
                    // Ownership is still verified. Keep the chat with its files until an explicit return.
                    state.warnings.push(format!(
                        "Recovered chat {id} at {cwd}. Verify changes before returning."
                    ));
                }
            }
            if let Some(task) = b.task {
                let store = ArtifactStore::open(root, task)?;
                b.guard = Some(Arc::new(
                    store
                        .try_chat_execution_lock(Some(id))?
                        .context("Task busy")?,
                ));
            }
            state.bindings.insert(id, b);
        }
        Ok(state)
    }

    // A failed first send in a background tab may need to give its draft
    // the lease back while a different chat has a switch dialog open.
    fn begin_transition(&mut self) {
        self.active_transitions += 1;
        self.open = true;
        self.hit = None;
    }

    fn finish_transition(&mut self) {
        self.active_transitions = self.active_transitions.saturating_sub(1);
        self.open = self.active_transitions != 0;
    }

    fn dismiss(&mut self) {
        self.finish_transition();
        self.info.clear();
        self.pending = None;
        self.after = None;
        self.centered = false;
        self.choices.clear();
        self.selected = 0;
        self.scroll = 0;
        self.scroll_max.set(0);
        self.has_layout.set(false);
    }
    fn menu(&mut self, mut choices: Vec<(String, Action)>) {
        choices.push(("Cancel".into(), Action::Cancel));
        self.scroll = 0;
        self.scroll_max.set(0);
        self.has_layout.set(false);
        self.choices = choices;
        self.selected = 0;
    }
    pub fn key(&mut self, code: KeyCode) {
        if self.pending.is_none() {
            return;
        }
        let len = self.choices.len();
        match code {
            KeyCode::Esc => self.dismiss(),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(5),
            KeyCode::PageDown => {
                let next = self.scroll.saturating_add(5);
                self.scroll = if self.has_layout.get() {
                    next.min(self.scroll_max.get())
                } else {
                    next
                };
            }
            KeyCode::Down | KeyCode::Tab => self.selected = (self.selected + 1) % len,
            KeyCode::Up | KeyCode::BackTab => self.selected = (self.selected + len - 1) % len,
            KeyCode::Enter => {
                let action = self.choices[self.selected].1.clone();
                match action {
                    Action::Cancel => self.dismiss(),
                    Action::Choose(task)
                        if self
                            .pending
                            .as_ref()
                            .unwrap()
                            .preview
                            .as_ref()
                            .is_some_and(|p| !p.paths.is_empty()) =>
                    {
                        let mut choices = vec![(
                            "Switch without moving changes".into(),
                            Action::Enter(task.clone(), false),
                        )];
                        if !self
                            .pending
                            .as_ref()
                            .unwrap()
                            .preview
                            .as_ref()
                            .unwrap()
                            .unmerged()
                        {
                            choices.push((
                                "Move changes to worktree".into(),
                                Action::Confirm(Box::new(Action::Enter(task, true))),
                            ));
                        }
                        self.menu(choices);
                    }
                    Action::Confirm(action) => {
                        let title = if matches!(*action, Action::Return(_)) {
                            "Discard fresh worktree edits"
                        } else {
                            "Move and clean root including untracked files"
                        };
                        self.menu(vec![(title.into(), *action)]);
                        self.selected = 1;
                    }
                    action => {
                        let action = if let Action::Choose(t) = action {
                            Action::Enter(t, false)
                        } else {
                            action
                        };
                        self.pending
                            .take()
                            .unwrap()
                            .spawn(action, self.tx.clone().unwrap());
                        self.choices.clear();
                        self.scroll = 0;
                        self.scroll_max.set(0);
                        self.has_layout.set(false);
                        self.info = "Switching worktree...".into();
                    }
                }
            }
            _ => {}
        }
    }
    pub fn render(&self, frame: &mut Frame<'_>, palette: ThemePalette) {
        use ratatui::widgets::{Block, Clear, Paragraph};
        let area = frame.area();
        if area.width == 0 || area.height == 0 {
            return;
        }
        // An empty notice with choices is a clean preview. The ownership
        // placeholder is only for active transfers, which have no menu.
        let info_text = if !self.info.is_empty() {
            Some(self.info.as_str())
        } else if self.choices.is_empty() {
            Some(TREE_DIALOG_TRANSFER)
        } else {
            None
        };
        let title_width = display_width(TREE_DIALOG_TITLE);
        let choice_width = self
            .choices
            .iter()
            .map(|(label, _)| display_width(label).saturating_add(2))
            .max()
            .unwrap_or(0);
        let info_width = info_text
            .map(|text| text.lines().map(display_width).max().unwrap_or(0))
            .unwrap_or(0);
        let natural_inner = title_width.max(choice_width).max(info_width);
        let placement_anchor = if self.after.is_some() || self.centered {
            None
        } else {
            tree_dialog_anchor(area, self.anchor)
        };
        let available_width = placement_anchor.map_or(area.width, |anchor| {
            anchor.right().min(area.right()).saturating_sub(area.x)
        });
        let width = natural_inner
            .saturating_add(2)
            .min(usize::from(TREE_DIALOG_MAX_WIDTH))
            .min(usize::from(available_width)) as u16;
        let inner_width = width.saturating_sub(2);
        let wrapped_preview = info_text
            .map(|text| wrap_tree_info(text, inner_width))
            .unwrap_or_default();
        let max_height = TREE_DIALOG_MAX_HEIGHT.min(area.height);
        let max_inner = usize::from(max_height.saturating_sub(2));
        let choices_count = self.choices.len();
        let separator_natural = usize::from(choices_count > 0 && !wrapped_preview.is_empty());
        let natural_content = choices_count + separator_natural + wrapped_preview.len();
        let overflow = natural_content > max_inner;
        let (preview_rows, choices_budget, separator) = if overflow {
            if choices_count == 0 {
                (wrapped_preview.len().min(max_inner), 0, 0)
            } else {
                let preview_rows = wrapped_preview
                    .len()
                    .min(TREE_DIALOG_PREVIEW_ROWS)
                    .min(max_inner.saturating_sub(2));
                let separator = usize::from(preview_rows > 0);
                let choices_budget = max_inner.saturating_sub(preview_rows + separator);
                (preview_rows, choices_budget, separator)
            }
        } else {
            (wrapped_preview.len(), choices_count, separator_natural)
        };
        let visible_choices = choices_budget.min(choices_count);
        let content_rows = visible_choices + separator + preview_rows;
        let height = content_rows
            .saturating_add(2)
            .min(usize::from(max_height))
            .min(usize::from(area.height)) as u16;
        let max_scroll = if preview_rows > 0 {
            wrapped_preview.len().saturating_sub(preview_rows)
        } else {
            0
        };
        let scroll = usize::from(self.scroll).min(max_scroll);
        self.scroll_max
            .set(max_scroll.min(usize::from(u16::MAX)) as u16);
        self.has_layout.set(true);
        let selected = self.selected.min(choices_count.saturating_sub(1));
        let skip = if choices_count == 0 || visible_choices == 0 || selected < visible_choices {
            0
        } else {
            (selected + 1 - visible_choices).min(choices_count - visible_choices)
        };
        let mut lines = Vec::new();
        for (index, (label, _)) in self
            .choices
            .iter()
            .enumerate()
            .skip(skip)
            .take(visible_choices)
        {
            let selected = index == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let label = truncate_display_width(label, usize::from(inner_width.saturating_sub(2)));
            lines.push(Line::styled(
                format!("{prefix}{label}"),
                Style::default().fg(if selected {
                    palette.accent
                } else {
                    palette.text
                }),
            ));
        }
        if visible_choices > 0 && preview_rows > 0 {
            lines.push(Line::default());
        }
        if preview_rows > 0 {
            lines.extend(
                wrapped_preview
                    .iter()
                    .skip(scroll)
                    .take(preview_rows)
                    .cloned(),
            );
        }
        let rect = tree_dialog_rect(area, placement_anchor, width, height);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines)
                .block(Block::bordered().title(TREE_DIALOG_TITLE))
                .style(Style::default().fg(palette.text).bg(palette.composer_bg)),
            rect,
        );
    }
}

const TREE_DIALOG_TITLE: &str = " Chat worktree ";
const TREE_DIALOG_MAX_WIDTH: u16 = 90;
const TREE_DIALOG_MAX_HEIGHT: u16 = 24;
const TREE_DIALOG_PREVIEW_ROWS: usize = 3;
const TREE_DIALOG_TRANSFER: &str = "Transferring worktree ownership...";

fn wrap_tree_info(text: &str, width: u16) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let source = Line::raw(line.to_owned());
        rows.extend(soft_wrap_line(&source, width));
    }
    rows
}

fn tree_dialog_anchor(area: Rect, anchor: Option<Rect>) -> Option<Rect> {
    anchor.filter(|anchor| {
        anchor.width > 0
            && anchor.height > 0
            && anchor.x < area.right()
            && anchor.y < area.bottom()
            && anchor.x.saturating_add(anchor.width) > area.x
            && anchor.y.saturating_add(anchor.height) > area.y
    })
}

fn tree_dialog_rect(area: Rect, anchor: Option<Rect>, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let Some(anchor) = tree_dialog_anchor(area, anchor) else {
        return centered_rect(width, height, area);
    };
    let width = width.min(anchor.right().min(area.right()).saturating_sub(area.x));
    let max_x = area.x.saturating_add(area.width.saturating_sub(width));
    let anchor_right = anchor.x.saturating_add(anchor.width);
    let x = anchor_right.saturating_sub(width).min(max_x).max(area.x);
    let area_bottom = area.y.saturating_add(area.height);
    let max_y = area.y.saturating_add(area.height.saturating_sub(height));
    let anchor_bottom = anchor.y.saturating_add(anchor.height);
    let above = anchor.y.saturating_sub(area.y);
    let below = area_bottom.saturating_sub(anchor_bottom);
    let y = if above >= height {
        anchor.y.saturating_sub(height).min(max_y).max(area.y)
    } else if below > above {
        anchor_bottom.min(max_y).max(area.y)
    } else {
        anchor.y.saturating_sub(height).max(area.y).min(max_y)
    };
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(root: Utf8PathBuf) -> Request {
        Request {
            cwd: root.clone(),
            root,
            id: Uuid::new_v4(),
            binding: None,
            tasks: vec![],
            preview: None,
            busy: false,
        }
    }

    #[test]
    fn chat_worktree_handoff_keeps_only_recent_completed_exchanges() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let root = GitRepo::require(&root)?.root;
        for harness in InteractiveHarness::all() {
            let paths = codex_session_log_paths(&root)?;
            let mut record = InteractiveSessionRecord::new(
                harness,
                "chat".into(),
                root.clone(),
                Some(paths.markdown.clone()),
                vec![paths.jsonl],
                vec![],
                1,
            );
            let mut events = Vec::new();
            for generation in 1..=3 {
                record.push_pending_turn(None, None);
                let turn = record.turns.last_mut().unwrap();
                turn.turn_generation = Some(generation);
                if generation < 3 {
                    turn.status = InteractiveSessionTurnStatus::Completed;
                }
                events.push(
                    transcript::codex_session_prompt_marker_event(
                        generation,
                        &format!("prompt {generation}"),
                    )
                    .unwrap(),
                );
                events.push(crate::artifacts::TranscriptEvent::Agent {
                    body: if generation == 1 {
                        "a".repeat(65536)
                    } else {
                        "reply".into()
                    },
                });
            }
            let context = handoff(&record, &events);
            assert!(context.contains("prompt 2") && context.contains("reply"));
            assert!(!context.contains("prompt 3") && !context.contains("prompt 1"));
            assert!(context.len() <= 65536);
            events[3] = crate::artifacts::TranscriptEvent::Agent {
                body: format!("{}reply tail", "語".repeat(25000)),
            };
            let context = handoff(&record, &events);
            assert!(context.contains("prompt 2") && context.ends_with("reply tail"));
            assert!(context.contains("omitted") && context.len() <= 65536);
            assert!(!context.contains("prompt 3") && !context.contains("prompt 1"));
            let mut log = String::new();
            for event in &events {
                log.push_str(&crate::artifacts::encode_transcript_event(event)?);
            }
            std::fs::write(&paths.markdown, log)?;
            record.status = InteractiveSessionStatus::Failed;
            save_interactive_session(&root, &record)?;
            let acp = interactive_session_dir(&root, record.id).join("acp.json");
            if harness.is_acp() {
                let mut session = serde_json::json!({
                    "session_id": "native", "provider": harness.harness_kind(), "cwd": root
                });
                if harness == InteractiveHarness::Copilot {
                    write_json(&acp, &session)?;
                    let metadata = interactive_session_metadata_path(&root, record.id);
                    let error = read_interactive_session(&metadata).unwrap_err();
                    assert!(
                        error
                            .to_string()
                            .contains("inconsistent ACP provider or posture")
                    );
                    session["copilot"] = serde_json::json!({
                        "read_only": true, "full_access": false, "pending": false
                    });
                }
                write_json(&acp, &session)?;
            }
            let mut request = draft(root.clone());
            request.id = record.id;
            request.run(Action::Handoff)?;
            let saved =
                read_interactive_session(&interactive_session_metadata_path(&root, record.id))?;
            assert_eq!(saved.pending_handoff.as_deref(), Some(context.as_str()));
            if harness.is_acp() {
                assert_eq!(read_json::<crate::acp::Session>(&acp)?.session_id, "native");
            }
        }
        Ok(())
    }

    fn conflict(root: &Utf8Path, slot: &Utf8Path) -> Result<()> {
        for (dir, text) in [(root, "theirs"), (slot, "ours")] {
            std::fs::write(dir.join("both"), text)?;
            crate::git::run_git_at(dir, ["add", "both"])?;
            crate::git::run_git_at(dir, ["commit", "-m", text])?;
        }
        let theirs = GitRepo::head_sha_at(root)?;
        assert!(!crate::git::run_git_raw_at(slot, ["merge", &theirs])?.success);
        Ok(())
    }

    #[test]
    fn chat_worktree_task_checkout_roundtrip() -> Result<()> {
        use crate::artifacts::{StepStatus, StepTaskMetadata};
        use crate::workflows::{built_in_registry, types::WorkflowInput};
        for (dedicated, saved, status) in [
            (false, false, TaskStatus::Stopped),
            (true, false, TaskStatus::Stopped),
            (false, true, TaskStatus::Blocked),
        ] {
            let (_tmp, root) = crate::test_support::temp_git_repo();
            let repo = GitRepo::require(&root)?;
            let mut task = TaskMetadata::new(
                "plan_implement_review",
                repo.root.clone(),
                None,
                TaskKind::Workflow,
                1,
            );
            let graph = built_in_registry()?
                .require("plan_implement_review")?
                .graph(&WorkflowInput {
                    target: repo.root.clone(),
                    user_prompt: "edit".into(),
                    input: None,
                    image_attachments: vec![],
                })?;
            task.steps = graph
                .steps()
                .iter()
                .map(StepTaskMetadata::pending)
                .collect();
            task.set_test_graph(graph);
            task.status = status;
            let slot = if dedicated {
                repo.create_worktree(task.id, "run")?
            } else {
                repo.acquire_pooled_worktree(task.id, "run")?
            };
            let implement = task.step_mut("implement")?;
            implement.worktree = Some(slot.clone());
            implement.status = StepStatus::Completed;
            task.step_mut("tests")?.status = StepStatus::Completed;
            if saved {
                task.step_mut("review")?.status = StepStatus::Blocked;
                task.record_step_execution_start("review", 1, task.updated_at);
            }
            let store = ArtifactStore::create(&repo.root, &task)?;
            let task_id = task.id;
            let checkpoint = |id: &str| {
                store.write_question(id, &serde_json::json!({
                    "task_id": task_id,
                    "step_id": id,
                    "question": "Superseded checkpoint",
                    "presentation": crate::workflows::types::UserQuestionPresentation::Checkpoint { step: id.into() },
                    "output_schema": {"type": "object"}
                }))
            };
            if dedicated {
                checkpoint("implement")?;
                let mut meta = store.read_metadata()?;
                let sequence = meta.latest_step_execution("implement").unwrap().sequence;
                let step = meta.step_mut("implement")?;
                step.status = StepStatus::WaitingForUser;
                step.retry_state.no_change = Some(crate::artifacts::NoChange {
                    sequence,
                    head: GitRepo::head_sha_at(&slot)?,
                    awaiting_approval: true,
                });
                store.write_runtime_metadata_preserving_user_fields(&mut meta)?;
                assert!(store.read_metadata()?.no_change().is_some());
                // The dedicated checkout is saved first. Interrupt acquisition
                // after the stopped task has published its restore intent.
                let mut interrupted = draft(repo.root.clone());
                interrupted.preview = Some(Snapshot::read(&repo.root)?);
                {
                    let _fault = crate::artifacts::set_before_persist_fault_hook(|path| {
                        ensure!(
                            path.extension().is_none_or(|ext| ext != "lease"),
                            "interrupted slot claim"
                        );
                        Ok(())
                    });
                    assert!(
                        interrupted
                            .run(Action::Enter(Some((task.id, "Fix".into())), false))
                            .is_err()
                    );
                }
                assert!(
                    store
                        .read_metadata()?
                        .worktree_recovery
                        .unwrap()
                        .restore_in_progress
                );
                assert!(Switcher::restore(&repo.root)?.bindings.is_empty());
                assert_eq!(verify_task(&repo, task.id)?.1.status, status);
            }
            if !saved && !dedicated {
                conflict(&repo.root, &slot)?;
                let mut borrower = draft(repo.root.clone());
                borrower.preview = Some(Snapshot::read(&repo.root)?);
                let Outcome::Switched(Some(b), cwd, _, _) =
                    borrower.run(Action::Enter(Some((task.id, "Fix".into())), false))?
                else {
                    panic!()
                };
                assert!(b.initial.unmerged());
                borrower.binding = Some(*b);
                borrower.cwd = cwd;
                let Outcome::Preview(snapshot) = borrower.run(Action::Inspect)? else {
                    panic!()
                };
                assert!(snapshot.unmerged());
                borrower.preview = Some(snapshot);
                assert!(borrower.run(Action::Return(true)).is_err());
                assert!(store.try_acquire_execution_lock()?.is_none());
                crate::git::run_git_at(&slot, ["merge", "--abort"])?;
                borrower.preview = Some(Snapshot::read(&slot)?);
                borrower.run(Action::Return(false))?;
                drop(borrower);
                let mut restored = store.read_metadata()?;
                assert_eq!(
                    blocked_worktree::borrow_chat(&store, &mut restored, &repo)?,
                    slot
                );
            }
            if !dedicated {
                std::fs::write(slot.join("before"), "task")?;
                store.write_final_patch(&GitRepo::diff_binary_without_index_mutation(&slot)?)?;
                checkpoint("tests")?;
            }
            if saved {
                checkpoint("review")?;
                task = store.read_metadata()?;
                std::fs::write(slot.join("readonly-dirt"), "excluded")?;
                blocked_worktree::save_and_release(&store, &mut task, &repo)?;
            }
            let mut req = draft(repo.root.clone());
            req.preview = Some(Snapshot::read(&repo.root)?);
            let Outcome::Switched(Some(binding), cwd, _, _) =
                req.run(Action::Enter(Some((task.id, "Fix".into())), false))?
            else {
                panic!()
            };
            assert!(cwd.starts_with(repo.root.join(".forgra/worktrees/pool")));
            if !saved && !dedicated {
                assert_eq!(cwd, slot);
            }
            if !dedicated {
                assert_eq!(std::fs::read_to_string(cwd.join("before"))?, "task");
            }
            assert_eq!(store.read_metadata()?.status, status);
            assert!(store.acquire_execution_lock().is_err());
            assert!(store.try_acquire_execution_lock()?.is_none());
            // Fail after capture. Reverting the edit must leave the old patch intact.
            let previous = std::fs::read(store.final_patch_path()).ok();
            std::fs::write(cwd.join("stale"), "never replay")?;
            req.preview = Some(Snapshot::read(&cwd)?);
            req.cwd = cwd;
            req.binding = Some(*binding);
            {
                let path = store.metadata_path();
                let _fault = crate::artifacts::set_before_persist_fault_hook(move |p| {
                    ensure!(p != path.as_std_path(), "injected task publication failure");
                    Ok(())
                });
                let error = req.run(Action::Return(false)).err().unwrap();
                assert!(
                    format!("{error:#}").contains("injected task publication"),
                    "{error:#}"
                );
            }
            assert_eq!(std::fs::read(store.final_patch_path()).ok(), previous);
            if saved {
                let edited = req.cwd.join("stale");
                let _fault = crate::artifacts::set_before_persist_fault_hook(move |p| {
                    if p.ends_with("absent.json") {
                        std::fs::write(&edited, "during capture")?;
                    }
                    Ok(())
                });
                let error = req.run(Action::Return(false)).err().unwrap();
                assert!(format!("{error:#}").contains("since preview"), "{error:#}");
                assert_eq!(
                    std::fs::read_to_string(req.cwd.join("stale"))?,
                    "during capture"
                );
                assert_eq!(std::fs::read(store.final_patch_path()).ok(), previous);
                assert!(store.read_metadata()?.worktree_recovery.is_none());
                check_launch(&req.root, req.id, &req.cwd)?;
            }
            std::fs::remove_file(req.cwd.join("stale"))?;
            req.binding.as_ref().unwrap().initial.verify(&req.cwd)?;
            if !dedicated {
                crate::git::run_git_at(&req.cwd, ["add", "before"])?;
                crate::git::run_git_at(&req.cwd, ["commit", "-m", "local implementation"])?;
            }
            std::fs::write(req.cwd.join("after"), "chat")?;
            if dedicated {
                crate::git::run_git_at(&req.cwd, ["add", "after"])?;
                crate::git::run_git_at(&req.cwd, ["commit", "-m", "replace no-change result"])?;
            }
            req.preview = Some(Snapshot::read(&req.cwd)?);
            if saved {
                let original = std::fs::read_to_string(store.final_patch_path())?;
                store.write_final_patch("invalid patch")?;
                let before = Snapshot::read(&req.root)?;
                assert!(req.run(Action::Return(true)).is_err());
                before.verify(&req.root)?;
                check_launch(&req.root, req.id, &req.cwd)?;
                store.write_final_patch(&original)?;
            }
            req.run(Action::Return(false))?;
            if dedicated {
                // Interrupted after snapshot publication but before marker removal.
                write_json(
                    binding_path(&repo.root, req.id),
                    req.binding.as_ref().unwrap(),
                )?;
                write_json(store.root().join("interactive-owner.json"), &req.id)?;
            }
            drop(req);
            if dedicated {
                assert!(Switcher::restore(&repo.root)?.bindings.is_empty());
            }
            let _lock = store.acquire_execution_lock()?;
            let mut metadata = store.read_metadata()?;
            assert_eq!(metadata.status, status);
            assert!(metadata.no_change().is_none());
            for id in ["implement", "tests", "review"] {
                assert!(metadata.step(id).unwrap().pending_question.is_none());
            }
            let patch = std::fs::read_to_string(store.final_patch_path())?;
            assert!(patch.contains("after") && !patch.contains("stale"));
            if !dedicated {
                assert!(patch.contains("before"));
            }
            if saved {
                assert!(actionable_blocked_task_recovery(&store, &metadata).is_some());
                assert!(!patch.contains("readonly-dirt"), "{patch}");
            }
            assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Pending);
            assert_eq!(
                metadata.step("implement").unwrap().status,
                StepStatus::Completed
            );
            let restored = blocked_worktree::borrow_chat(&store, &mut metadata, &repo)?;
            assert_eq!(std::fs::read_to_string(restored.join("after"))?, "chat");
            if !dedicated {
                assert!(GitRepo::diff_binary_without_index_mutation(&restored)?.contains("before"));
            }
        }
        Ok(())
    }

    #[test]
    fn chat_worktree_acp_location_and_restart() -> Result<()> {
        for harness in [
            InteractiveHarness::Antigravity,
            InteractiveHarness::OpenCode,
        ] {
            let (_tmp, root) = crate::test_support::temp_git_repo();
            let repo = GitRepo::require(&root)?;
            let mut req = draft(repo.root.clone());
            let record = InteractiveSessionRecord::new(
                harness,
                "chat".into(),
                req.cwd.clone(),
                None,
                vec![],
                vec![],
                1,
            );
            req.id = record.id;
            save_interactive_session(&req.root, &record)?;
            let path = interactive_session_dir(&req.root, req.id).join("acp.json");
            let state = serde_json::json!({"session_id":"native", "provider":harness.harness_kind(), "cwd":req.root});
            write_json(&path, &state)?;
            req.preview = Some(Snapshot::read(&req.root)?);
            let Outcome::Switched(Some(_), cwd, _, _) = req.run(Action::Enter(None, false))? else {
                panic!()
            };
            let session: crate::acp::Session = read_json(&path)?;
            assert_eq!(session.cwd, cwd);
            assert_eq!(session.session_id, "native");
            write_json(&path, &state)?;
            req.binding = Switcher::restore(&req.root)?.bindings.remove(&req.id);
            assert_eq!(read_json::<crate::acp::Session>(&path)?.cwd, cwd);
            let replacement = Replacement {
                old: req.id,
                new: Uuid::new_v4(),
                cwd: cwd.clone(),
                lease: req.binding.as_ref().unwrap().lease,
            };
            let journal = req
                .root
                .join(".forgra/chat-worktrees/operations/test/replacement.json");
            write_json(&journal, &replacement)?;
            publish(&req.root, req.id, &cwd, &req.root)?;
            let restored = Switcher::restore(&req.root)?;
            assert_eq!(restored.bindings.len(), 1);
            assert!(restored.bindings.contains_key(&req.id));
            assert_eq!(read_json::<crate::acp::Session>(&path)?.cwd, cwd);
            req.cwd = cwd;
            req.preview = Some(Snapshot::read(&req.cwd)?);
            req.run(Action::Return(false))?;
            assert_eq!(read_json::<crate::acp::Session>(&path)?.cwd, req.root);
        }
        Ok(())
    }

    #[test]
    fn chat_worktree_failed_entry_releases_only_its_lease() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        repo.ensure_forgra_excluded()?;
        let mut req = draft(repo.root.clone());
        std::fs::write(root.join("move"), "original")?;
        for before in ["entry.json", "before.json"] {
            req.preview = Some(Snapshot::read(&root)?);
            let edited = root.join("move");
            let _fault = crate::artifacts::set_before_persist_fault_hook(move |path| {
                if path.ends_with(before) {
                    ensure!(before != "entry.json", "injected binding failure");
                    std::fs::write(&edited, "concurrent")?;
                }
                Ok(())
            });
            assert!(req.run(Action::Enter(None, true)).is_err());
            assert!(!binding_path(&root, req.id).exists());
            assert_eq!(repo.worktree_inventory(false)?.counts.idle, 1);
        }
        assert_eq!(std::fs::read_to_string(root.join("move"))?, "concurrent");
        assert!(Switcher::restore(&repo.root)?.bindings.is_empty());
        check_launch(&repo.root, req.id, &repo.root)
    }

    #[test]
    fn chat_worktree_restart_undoes_entry_and_finishes_no_copy_release() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        repo.ensure_forgra_excluded()?;
        let mut req = draft(repo.root.clone());
        std::fs::write(root.join("move"), "original")?;
        req.preview = Some(Snapshot::read(&root)?);
        {
            let _fault = crate::artifacts::set_before_persist_fault_hook(|path| {
                assert!(!path.ends_with("verified.json"), "interrupt move");
                Ok(())
            });
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                req.run(Action::Enter(None, true))
            }));
            assert!(result.is_err());
        }
        assert!(!root.join("move").exists());
        assert!(Switcher::restore(&repo.root)?.bindings.is_empty());
        assert_eq!(std::fs::read_to_string(root.join("move"))?, "original");
        check_launch(&repo.root, req.id, &repo.root)?;
        let Outcome::Switched(Some(b), slot, _, _) = req.run(Action::Enter(None, false))? else {
            panic!()
        };
        // A prior version could roll back the copy while leaving idle
        // metadata alongside the original lease. Keep that checkout usable.
        let legacy = root.join(".forgra/chat-worktrees/operations/legacy");
        write_json(
            legacy.join("intent.json"),
            &(req.id, &slot, Some(&b), &b.initial, true),
        )?;
        write_json(legacy.join("verified.json"), &true)?;
        write_json(legacy.join("rolled-back.json"), &true)?;
        let metadata = slot.with_extension("json");
        let mut idle: serde_json::Value = read_json(&metadata)?;
        idle["owner"] = serde_json::Value::Null;
        write_json(metadata, &idle)?;
        assert!(
            Switcher::restore(&repo.root)?
                .bindings
                .contains_key(&req.id)
        );
        check_launch(&repo.root, req.id, &slot)?;
        let dir = root.join(".forgra/chat-worktrees/operations/no-copy");
        write_json(
            dir.join("intent.json"),
            &(req.id, &slot, Some(&b), &b.initial, false),
        )?;
        repo.release_saved_worktree(&slot, b.lease, "chat")?;
        let next = Uuid::new_v4();
        assert_eq!(repo.acquire_pooled_worktree(next, "chat")?, slot);
        assert!(Switcher::restore(&repo.root)?.bindings.is_empty());
        assert!(repo.owns_task_worktree(&slot, next, "chat")?);
        check_launch(&repo.root, req.id, &repo.root)
    }

    #[test]
    fn chat_worktree_unmerged_root_and_missing_mirrored_directory() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        let other = repo.acquire_pooled_worktree(Uuid::new_v4(), "run")?;
        conflict(&other, &repo.root)?;
        let mut req = draft(repo.root.clone());
        req.cwd = repo.root.join("nested");
        std::fs::create_dir(&req.cwd)?;
        let Outcome::Preview(snapshot) = req.run(Action::Inspect)? else {
            panic!()
        };
        assert!(snapshot.unmerged());
        req.preview = Some(snapshot.clone());
        assert!(req.run(Action::Enter(None, true)).is_err());
        let Outcome::Switched(Some(b), cwd, _, _) = req.run(Action::Enter(None, false))? else {
            panic!()
        };
        std::fs::remove_dir(&cwd)?;
        req.binding = Some(*b);
        req.cwd = cwd;
        let Outcome::Preview(clean) = req.run(Action::Inspect)? else {
            panic!()
        };
        req.preview = Some(clean);
        req.run(Action::Return(false))?;
        snapshot.verify(&repo.root)
    }

    #[test]
    fn chat_worktree_failed_copy_blocks_retry_until_rollback() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        repo.ensure_forgra_excluded()?;
        let mut req = draft(repo.root.clone());
        req.preview = Some(Snapshot::read(&req.root)?);
        let Outcome::Switched(Some(b), slot, _, _) = req.run(Action::Enter(None, false))? else {
            panic!()
        };
        std::fs::write(slot.join("copied"), "edit")?;
        req.cwd = slot.clone();
        req.preview = Some(Snapshot::read(&slot)?);
        req.binding = Some(*b);
        let copied = req.root.join("copied");
        {
            let path = copied.clone();
            let _fault = crate::artifacts::set_before_persist_fault_hook(move |p| {
                if p.ends_with("verified.json") {
                    std::fs::write(&path, "concurrent")?;
                    anyhow::bail!("failed publication");
                }
                Ok(())
            });
            assert!(req.run(Action::Return(true)).is_err());
        }
        assert!(req.run(Action::Return(false)).is_err());
        assert!(check_launch(&req.root, req.id, &slot).is_err());
        assert_eq!(std::fs::read_to_string(&copied)?, "concurrent");
        let binding = binding_path(&req.root, req.id);
        std::fs::remove_file(&binding)?;
        assert!(Switcher::restore(&req.root)?.bindings.is_empty());
        assert!(recovery_path(&req.root, req.id).exists());
        write_json(binding, req.binding.as_ref().unwrap())?;
        std::fs::write(&copied, "edit")?;
        assert!(Switcher::restore(&req.root)?.bindings.contains_key(&req.id));
        assert!(!copied.exists());
        check_launch(&req.root, req.id, &slot)
    }

    #[test]
    fn chat_worktree_copy_survives_partial_release_and_binding_cleanup_failure() -> Result<()> {
        for fail_lease in [true, false] {
            let (_tmp, root) = crate::test_support::temp_git_repo();
            let repo = GitRepo::require(&root)?;
            repo.ensure_forgra_excluded()?;
            let mut req = draft(repo.root.clone());
            req.preview = Some(Snapshot::read(&req.root)?);
            let Outcome::Switched(Some(b), slot, _, _) = req.run(Action::Enter(None, false))?
            else {
                panic!()
            };
            std::fs::write(slot.join("copied"), "edit")?;
            req.cwd = slot.clone();
            req.preview = Some(Snapshot::read(&slot)?);
            req.binding = Some(*b);
            let binding = binding_path(&req.root, req.id);
            let lease = slot.with_extension("lease");
            let blocked = if fail_lease { &lease } else { &binding };
            {
                let metadata = slot.with_extension("json");
                let path = blocked.clone();
                let _fault = crate::artifacts::set_before_persist_fault_hook(move |p| {
                    if (fail_lease && p == metadata.as_std_path())
                        || (!fail_lease && p.ends_with("released.json"))
                    {
                        std::fs::rename(&path, path.with_extension("backup"))?;
                        std::fs::create_dir(&path)?;
                    }
                    Ok(())
                });
                assert!(req.run(Action::Return(true)).is_err());
            }
            assert!(check_launch(&req.root, req.id, &slot).is_err());
            std::fs::remove_dir(blocked)?;
            std::fs::rename(blocked.with_extension("backup"), blocked)?;
            assert_eq!(std::fs::read_to_string(req.root.join("copied"))?, "edit");
            assert!(Switcher::restore(&req.root)?.bindings.is_empty());
            assert!(!binding.exists() && !lease.exists());
            check_launch(&req.root, req.id, &req.root)?;
            assert_eq!(repo.acquire_pooled_worktree(Uuid::new_v4(), "chat")?, slot);
        }
        Ok(())
    }

    #[test]
    fn chat_worktree_interrupted_copy_waits_for_concurrent_changes() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        repo.ensure_forgra_excluded()?;
        let mut req = draft(repo.root.clone());
        req.preview = Some(Snapshot::read(&req.root)?);
        let Outcome::Switched(Some(b), slot, _, _) = req.run(Action::Enter(None, false))? else {
            panic!()
        };
        std::fs::write(slot.join("copied"), "edit")?;
        let preview = Snapshot::read(&slot)?;
        let before = Snapshot::read(&req.root)?;
        let dir = req.root.join(".forgra/chat-worktrees/operations/test");
        write_json(
            dir.join("intent.json"),
            &(req.id, &slot, Some(&b), &preview, true),
        )?;
        let result = std::panic::catch_unwind(|| {
            transfer(&slot, &preview, &req.root, &before, false, &dir, || {
                panic!("interrupted before release")
            })
        });
        assert!(result.is_err());
        std::fs::write(req.root.join("copied"), "concurrent")?;
        assert!(Switcher::restore(&req.root)?.bindings.is_empty());
        assert!(check_launch(&req.root, req.id, &slot).is_err());
        assert_eq!(
            std::fs::read_to_string(req.root.join("copied"))?,
            "concurrent"
        );
        std::fs::write(req.root.join("copied"), "edit")?;
        assert!(Switcher::restore(&req.root)?.bindings.contains_key(&req.id));
        check_launch(&req.root, req.id, &slot)?;
        before.verify(&req.root)?;
        preview.verify(&slot)
    }

    #[test]
    fn chat_worktree_conflict_allows_only_explicit_discard() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        let mut req = draft(repo.root.clone());
        req.preview = Some(Snapshot::read(&req.root)?);
        let Outcome::Switched(Some(b), cwd, _, _) = req.run(Action::Enter(None, false))? else {
            panic!()
        };
        conflict(&req.root, &cwd)?;
        assert!(Snapshot::read(&cwd).is_err());
        req.cwd = cwd;
        req.binding = Some(*b);
        let Outcome::Preview(preview) = req.run(Action::Inspect)? else {
            panic!()
        };
        assert!(preview.unmerged() && preview.paths.iter().any(|p| p == "both"));
        req.preview = Some(preview);
        assert!(req.run(Action::Return(true)).is_err());
        req.run(Action::Return(false))?;
        assert!(!binding_path(&req.root, req.id).exists());
        Ok(())
    }

    #[test]
    fn chat_worktree_menu_defaults_to_preserve_and_confirm_cancel() {
        let mut request = draft("example".into());
        request.preview = Some(
            serde_json::from_value(
                serde_json::json!({"head":"a","index":"b","files":"c","paths":["notes"]}),
            )
            .unwrap(),
        );
        let mut state = Switcher {
            pending: Some(request),
            open: true,
            ..Default::default()
        };
        state.menu(vec![("New worktree".into(), Action::Choose(None))]);
        state.key(KeyCode::Enter);
        assert!(matches!(
            state.choices[state.selected].1,
            Action::Enter(None, false)
        ));
        state.key(KeyCode::Down);
        state.key(KeyCode::Enter);
        assert!(matches!(state.choices[state.selected].1, Action::Cancel));
        state.key(KeyCode::Enter);
        assert!(!state.open);
    }

    #[test]
    fn chat_worktree_restart_subdirectory_and_detached_commit() -> Result<()> {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root)?;
        repo.ensure_forgra_excluded()?;
        let mut req = draft(repo.root.clone());
        req.cwd = repo.root.join("nested");
        std::fs::create_dir_all(&req.cwd)?;
        let original = req.cwd.clone();
        std::fs::write(original.join("last"), "last")?;
        req.preview = Some(Snapshot::read(&repo.root)?);
        let Outcome::Switched(Some(b), cwd, _, _) = req.run(Action::Enter(None, true))? else {
            panic!()
        };
        assert_eq!(cwd, b.slot.join("nested"));
        assert!(!original.join("last").exists());
        assert!(cwd.join("last").exists());
        assert!(
            crate::git::run_git_at(&cwd, ["branch", "--show-current"])?
                .trim()
                .is_empty()
        );
        assert_eq!(
            link_binding(&repo.root, req.id, &cwd)?,
            Some((b.slot.clone(), b.lease, b.task))
        );
        assert!(check_launch(&repo.root, Uuid::new_v4(), &cwd).is_err());
        let mut saved = Switcher::restore(&repo.root)?;
        req.binding = saved.bindings.remove(&req.id);
        req.cwd = cwd;
        std::fs::write(b.slot.join("committed"), "local")?;
        crate::git::run_git_at(&b.slot, ["add", "committed"])?;
        crate::git::run_git_at(&b.slot, ["commit", "-m", "local progress"])?;
        std::fs::write(b.slot.join("untracked"), "edit")?;
        req.preview = Some(Snapshot::read(&b.slot)?);
        let Outcome::Switched(None, returned, _, note) = req.run(Action::Return(true))? else {
            panic!()
        };
        assert_eq!(returned, original);
        assert!(original.join("last").exists());
        assert!(note.contains("refs/forgra/chat/"));
        assert!(!repo.root.join("committed").exists());
        assert_eq!(
            std::fs::read_to_string(repo.root.join("untracked"))?,
            "edit"
        );
        assert!(!binding_path(&repo.root, req.id).exists());
        assert_eq!(
            repo.acquire_pooled_worktree(Uuid::new_v4(), "chat")?,
            b.slot
        );
        Ok(())
    }

    fn render_switcher(state: &mut Switcher, width: u16, height: u16) -> ratatui::buffer::Buffer {
        use ratatui::backend::TestBackend;
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| state.render(frame, ThemePalette::default()))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn buffer_row_text(buffer: &ratatui::buffer::Buffer, y: u16, x: u16, width: u16) -> String {
        (x..x.saturating_add(width))
            .map(|column| buffer[(column, y)].symbol())
            .collect::<String>()
    }

    fn dialog_rect(buffer: &ratatui::buffer::Buffer) -> Rect {
        let width = buffer.area.width;
        let height = buffer.area.height;
        let title_width = display_width(TREE_DIALOG_TITLE) as u16;
        let (title_col, top) = (0..height)
            .find_map(|y| {
                (0..width).find_map(|x| {
                    if x + title_width > width {
                        return None;
                    }
                    let text: String = (x..x + title_width)
                        .map(|column| buffer[(column, y)].symbol())
                        .collect();
                    (text == TREE_DIALOG_TITLE).then_some((x, y))
                })
            })
            .expect("dialog title");
        let left = title_col.saturating_sub(1);
        let right = (title_col..width)
            .find(|x| buffer[(*x, top)].symbol() == "┐")
            .expect("dialog right border");
        let bottom = (top..height)
            .find(|y| buffer[(left, *y)].symbol() == "└")
            .expect("dialog bottom border");
        Rect::new(
            left,
            top,
            right.saturating_sub(left) + 1,
            bottom.saturating_sub(top) + 1,
        )
    }

    #[test]
    fn chat_worktree_dialog_placement_anchors_above_below_clamps_and_centers() {
        let area = Rect::new(0, 0, 100, 30);
        let anchor = Rect::new(80, 20, 10, 1);
        assert_eq!(
            tree_dialog_rect(area, Some(anchor), 30, 8),
            Rect::new(60, 12, 30, 8)
        );
        let upper = Rect::new(80, 2, 10, 1);
        assert_eq!(
            tree_dialog_rect(area, Some(upper), 30, 8),
            Rect::new(60, 3, 30, 8),
            "open below when above does not fit and below has more room"
        );
        let left = Rect::new(1, 2, 4, 1);
        assert_eq!(
            tree_dialog_rect(area, Some(left), 30, 8),
            Rect::new(0, 3, 5, 8),
            "clamp to the left terminal boundary while keeping right alignment"
        );
        assert_eq!(
            tree_dialog_rect(area, None, 30, 8),
            Rect::new(35, 11, 30, 8)
        );
        assert_eq!(
            tree_dialog_rect(area, Some(Rect::new(0, 0, 0, 0)), 30, 8),
            Rect::new(35, 11, 30, 8)
        );
        let small = Rect::new(5, 5, 20, 6);
        assert_eq!(
            tree_dialog_rect(small, Some(Rect::new(10, 5, 5, 1)), 30, 10),
            Rect::new(5, 5, 10, 6)
        );
    }

    #[test]
    fn chat_worktree_automatic_returns_ignore_the_header_anchor() {
        let area = Rect::new(0, 0, 100, 30);
        for after in [
            After::Quit,
            After::Pane,
            After::Tab(1),
            After::Delete(Uuid::new_v4()),
        ] {
            let mut state = Switcher {
                open: true,
                anchor: Some(Rect::new(80, 20, 10, 1)),
                after: Some(after),
                ..Default::default()
            };
            state.menu(vec![("New worktree".into(), Action::Choose(None))]);
            state.info.clear();
            let buffer = render_switcher(&mut state, area.width, area.height);
            let rect = dialog_rect(&buffer);
            assert_eq!(rect.x, (area.width - rect.width) / 2);
            assert_eq!(rect.y, (area.height - rect.height) / 2);
        }
    }

    #[test]
    fn chat_worktree_clean_preview_is_compact_and_separates_transfer_progress() {
        let mut state = Switcher {
            open: true,
            ..Default::default()
        };
        state.menu(vec![("New worktree".into(), Action::Choose(None))]);
        state.info.clear();
        let buffer = render_switcher(&mut state, 80, 20);
        let rect = dialog_rect(&buffer);
        assert_eq!(rect, Rect::new(31, 8, 17, 4));
        assert_eq!(buffer_row_text(&buffer, 8, 31, 17), "┌ Chat worktree ┐");
        assert_eq!(buffer_row_text(&buffer, 9, 31, 17), "│> New worktree │");
        assert_eq!(buffer_row_text(&buffer, 10, 31, 17), "│  Cancel       │");
        assert_eq!(buffer_row_text(&buffer, 11, 31, 17), "└───────────────┘");
        let text = buffer_text(&buffer);
        assert!(!text.contains("changed paths"), "{text}");
        assert!(!text.contains(TREE_DIALOG_TRANSFER), "{text}");

        let mut transfer = Switcher {
            open: true,
            ..Default::default()
        };
        let buffer = render_switcher(&mut transfer, 80, 20);
        let text = buffer_text(&buffer);
        assert!(text.contains(TREE_DIALOG_TRANSFER), "{text}");
        let rect = dialog_rect(&buffer);
        assert_eq!(rect.width, display_width(TREE_DIALOG_TRANSFER) as u16 + 2);
        assert_eq!(rect.height, 3);
    }

    #[test]
    fn chat_worktree_wrapped_preview_rows_size_the_dialog_and_overflow_prioritizes_choices() {
        let mut wrapped = Switcher {
            pending: Some(draft("example".into())),
            open: true,
            ..Default::default()
        };
        wrapped.menu(vec![("New worktree".into(), Action::Choose(None))]);
        wrapped.info = "p".repeat(200);
        let buffer = render_switcher(&mut wrapped, 120, 30);
        let rect = dialog_rect(&buffer);
        assert_eq!(rect, Rect::new(15, 11, 90, 8));
        assert_eq!(wrapped.scroll_max.get(), 0);

        let mut state = Switcher {
            pending: Some(draft("example".into())),
            open: true,
            ..Default::default()
        };
        let choices = (0..30)
            .map(|i| {
                (
                    format!(
                        "Task {i} with a very long title that should be truncated {}",
                        "x".repeat(120)
                    ),
                    Action::Cancel,
                )
            })
            .collect::<Vec<_>>();
        state.menu(choices);
        state.selected = state.choices.len() - 2;
        state.info = (0..40)
            .map(|i| format!("path/{i}/{}", "y".repeat(90)))
            .collect::<Vec<_>>()
            .join("\n");
        let buffer = render_switcher(&mut state, 50, 12);
        let rect = dialog_rect(&buffer);
        assert_eq!(rect, Rect::new(0, 0, 50, 12));
        let text = buffer_text(&buffer);
        assert!(
            text.contains("> Task 29 with a very long title"),
            "selected choice must stay visible: {text}"
        );
        assert!(text.contains('…'), "long choice labels truncate: {text}");
        assert!(
            !text.contains("Task 0 with a very long title"),
            "overflow window keeps the selected choice: {text}"
        );
        assert!(
            text.contains("path/0/"),
            "overflow reserves preview rows: {text}"
        );
        assert!(!text.contains("path/1/"), "{text}");
        assert_eq!(state.scroll, 0);
        assert!(state.scroll_max.get() > 0);

        state.key(KeyCode::PageDown);
        let buffer = render_switcher(&mut state, 50, 12);
        let text = buffer_text(&buffer);
        assert!(text.contains("path/2/"), "{text}");
        assert!(!text.contains("path/0/"), "{text}");
        assert_eq!(state.scroll, 5);

        for _ in 0..40 {
            state.key(KeyCode::PageDown);
        }
        let buffer = render_switcher(&mut state, 50, 12);
        let text = buffer_text(&buffer);
        assert_eq!(state.scroll, state.scroll_max.get());
        assert!(text.contains("path/39/"), "{text}");

        for _ in 0..100 {
            state.key(KeyCode::PageUp);
        }
        let buffer = render_switcher(&mut state, 50, 12);
        let text = buffer_text(&buffer);
        assert_eq!(state.scroll, 0);
        assert!(text.contains("path/0/"), "{text}");
    }
}
