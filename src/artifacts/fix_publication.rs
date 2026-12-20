//! Fix moves append-only artifacts before committing task metadata. The journal
//! lets the next owner undo those moves or finish the committed ref handoff.
use super::*;
use crate::git::recovery;
use anyhow::ensure;

const JOURNAL: &str = "fix-publication.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    before: String,
    after: String,
    attempt: Option<Uuid>,
    entries: Vec<Utf8PathBuf>,
    previous_patch: Option<String>,
    head: Option<String>,
}

fn identity(metadata: &TaskMetadata) -> Result<String> {
    Ok(crate::trust_store::sha256_hex(&serde_json::to_vec(
        metadata,
    )?))
}

impl ArtifactStore {
    pub(crate) fn fix_publication_pending(&self) -> Result<bool> {
        Ok(self.root().join(JOURNAL).try_exists()?)
    }

    // Called with the metadata lock. The metadata rename is the commit point.
    pub(super) fn reconcile_fix_publication(&self, current: &TaskMetadata) -> Result<()> {
        let path = self.root().join(JOURNAL);
        let journal: Publication = read_json(&path)?;
        let version = identity(current)?;
        let committed = version == journal.after;
        if !committed {
            ensure!(
                version == journal.before,
                "Task changed during Fix publication"
            );
            if let Some(attempt) = journal.attempt {
                let ask = task_root(&self.storage_base()?, attempt);
                let stage = task_root(&ask, current.id);
                for entry in journal.entries.iter().rev() {
                    let name = entry.file_name().context("Invalid Fix destination")?;
                    let parent = entry.parent().context("Invalid Fix entry")?;
                    ensure!(
                        (parent.as_str().is_empty()
                            && paths::is_execution_directory(name)
                            && !current
                                .step_executions
                                .iter()
                                .any(|e| e.execution_dir == name))
                            || (current
                                .step_executions
                                .iter()
                                .any(|e| e.execution_dir == parent.as_str())
                                && records::numbered_json_name(name)
                                    .is_some_and(|(prefix, _)| prefix == TestRework::PREFIX)),
                        "Invalid Fix transfer {entry}"
                    );
                    let from = self.root().join(entry);
                    let to = stage.join(entry);
                    if !to.try_exists()? {
                        fs::rename(&from, &to).with_context(|| format!("restoring {from}"))?;
                    }
                }
            }
            if let Some(previous) = journal.previous_patch {
                self.write_final_patch(&previous)?;
            }
        }
        if let Some(head) = journal.head {
            recovery::finish_fix_head(&current.target, current.id, committed.then_some(&head))?;
        }
        remove_file_if_exists(path)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish_fix_locked(
        &self,
        stage: &ArtifactStore,
        original: &TaskMetadata,
        next: &TaskMetadata,
        patch: Option<&str>,
        history: Option<Utf8PathBuf>,
        head: &str,
        check: impl Fn() -> Result<()>,
    ) -> Result<()> {
        let mut entries = next
            .step_executions
            .get(original.step_executions.len()..)
            .context("Missing staged history")?
            .iter()
            .map(|e| Utf8PathBuf::from(&e.execution_dir))
            .collect::<Vec<_>>();
        entries.extend(history);
        for entry in &entries {
            ensure!(
                !self.root().join(entry).try_exists()?,
                "Repair destination already exists: {entry}"
            );
        }
        let attempt = if entries.is_empty() {
            None
        } else {
            let root = stage.storage_base()?;
            let id = root.file_name().context("Missing Fix attempt")?.parse()?;
            ensure!(
                root == task_root(&self.storage_base()?, id),
                "Invalid Fix store"
            );
            Some(id)
        };
        let mut saved = next.clone();
        saved.sync_acp_backed_marker();
        let journal = Publication {
            before: identity(original)?,
            after: identity(&saved)?,
            attempt,
            entries,
            previous_patch: if patch.is_some() {
                Some(match fs::read_to_string(self.final_patch_path()) {
                    Ok(text) => text,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(e) => return Err(e.into()),
                })
            } else {
                None
            },
            head: (next.worktree_recovery.as_ref().map(|s| &s.folder)
                != original.worktree_recovery.as_ref().map(|s| &s.folder))
            .then(|| head.to_owned()),
        };
        check()?;
        ensure!(
            write_json_noclobber(self.root().join(JOURNAL), &journal)?,
            "Unfinished Fix publication"
        );
        let result = (|| {
            if journal.head.is_some() {
                recovery::stage_fix_head(&original.target, original.id, head)?;
            }
            for entry in &journal.entries {
                fs::rename(stage.root().join(entry), self.root().join(entry))?;
            }
            if let Some(patch) = patch {
                self.write_final_patch(patch)?;
            }
            check()?;
            self.persist_metadata(next)
        })();
        // Even an uncertain write is resolved by reading the committed record.
        self.reconcile_fix_publication(&self.read_metadata()?)?;
        result
    }
}
