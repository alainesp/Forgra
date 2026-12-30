//! Fix moves append-only artifacts before committing task metadata. The journal
//! lets the next owner undo those moves or finish the committed ref handoff.
use super::*;
use crate::git::recovery;
use anyhow::ensure;

const JOURNAL: &str = "fix-publication.json";
const PREVIOUS_PATCH: &str = "fix-publication-previous.patch";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PreviousPatch {
    Absent,
    Present { sha256: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    before: String,
    after: String,
    attempt: Option<Uuid>,
    entries: Vec<Utf8PathBuf>,
    previous_patch: Option<PreviousPatch>,
    head: Option<String>,
}

fn identity(metadata: &TaskMetadata) -> Result<String> {
    Ok(crate::hashing::sha256_hex(&serde_json::to_vec(metadata)?))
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
            match journal.previous_patch {
                Some(PreviousPatch::Absent) => {
                    self.write_final_patch(b"")?;
                }
                Some(PreviousPatch::Present { sha256 }) => {
                    let previous_path = self.root().join(PREVIOUS_PATCH);
                    let bytes = fs::read(&previous_path)
                        .with_context(|| format!("reading previous Fix patch {previous_path}"))?;
                    ensure!(
                        crate::hashing::sha256_hex(&bytes) == sha256,
                        "Previous Fix patch changed"
                    );
                    self.write_final_patch(&bytes)?;
                }
                None => {}
            }
        }
        if let Some(head) = journal.head {
            recovery::finish_fix_head(&current.target, current.id, committed.then_some(&head))?;
        }
        remove_file_if_exists(path)?;
        remove_file_if_exists(self.root().join(PREVIOUS_PATCH))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish_fix_locked(
        &self,
        stage: &ArtifactStore,
        original: &TaskMetadata,
        next: &TaskMetadata,
        patch: Option<&[u8]>,
        history: Option<Utf8PathBuf>,
        head: &str,
        check: impl Fn() -> Result<()>,
    ) -> Result<()> {
        ensure!(
            !self.fix_publication_pending()?,
            "Unfinished Fix publication"
        );
        check()?;
        let previous_patch = if patch.is_some() {
            let previous_path = self.root().join(PREVIOUS_PATCH);
            match fs::read(self.final_patch_path()) {
                Ok(bytes) => {
                    write_atomic_bytes(&previous_path, &bytes)?;
                    Some(PreviousPatch::Present {
                        sha256: crate::hashing::sha256_hex(&bytes),
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    remove_file_if_exists(&previous_path)?;
                    Some(PreviousPatch::Absent)
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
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
            previous_patch,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::GitRepo;
    use crate::test_support::temp_git_repo;

    fn publication_fixture(
        previous: Option<&[u8]>,
    ) -> Result<(
        crate::test_support::TestTempDir,
        GitRepo,
        ArtifactStore,
        ArtifactStore,
        TaskMetadata,
        TaskMetadata,
    )> {
        let (_temp, target) = temp_git_repo();
        let repo = GitRepo::require(&target)?;
        let original = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        let source = ArtifactStore::create(&target, &original)?;
        let stage = ArtifactStore::create(source.root(), &original)?;
        if let Some(previous) = previous {
            source.write_final_patch(previous)?;
        }
        let mut next = original.clone();
        next.record_step_execution_start("git", 1, OffsetDateTime::now_utc());
        next.record_step_execution_start("git_conflict_resolution", 1, OffsetDateTime::now_utc());
        for entry in &next.step_executions {
            fs::create_dir(stage.root().join(&entry.execution_dir))?;
        }
        Ok((_temp, repo, source, stage, original, next))
    }

    #[test]
    fn publication_rolls_back_non_utf8_patch_bytes_and_cleans_journal() -> Result<()> {
        let old = b"diff --git a/legacy b/legacy\n-\xa9 old\xff\n+\xab new\xbb\n";
        let new = b"diff --git a/legacy b/legacy\n-\xff\n+\xa9\xab\xbb\n";
        let (_temp, repo, source, stage, original, next) = publication_fixture(Some(old))?;
        let head = repo.head_sha()?;
        let mut invalid = next.clone();
        invalid.id = Uuid::new_v4();
        assert!(
            source
                .publish_fix_locked(&stage, &original, &invalid, Some(new), None, &head, || Ok(
                    ()
                ))
                .is_err()
        );
        assert_eq!(fs::read(source.final_patch_path())?, old);
        assert!(!source.root().join(JOURNAL).exists());
        assert!(!source.root().join(PREVIOUS_PATCH).exists());
        Ok(())
    }

    #[test]
    fn publication_restores_absent_final_patch_and_removes_backup() -> Result<()> {
        let new = b"diff --git a/legacy b/legacy\n-\xa9\n+\xff\n";
        let (_temp, repo, source, stage, original, next) = publication_fixture(None)?;
        let head = repo.head_sha()?;
        let mut invalid = next.clone();
        invalid.id = Uuid::new_v4();
        assert!(
            source
                .publish_fix_locked(&stage, &original, &invalid, Some(new), None, &head, || Ok(
                    ()
                ))
                .is_err()
        );
        assert!(!source.final_patch_path().exists());
        assert!(!source.root().join(JOURNAL).exists());
        assert!(!source.root().join(PREVIOUS_PATCH).exists());
        Ok(())
    }

    #[test]
    fn publication_commits_non_utf8_patch_and_cleans_backup() -> Result<()> {
        let old = b"diff --git a/legacy b/legacy\n-\xa9\n+\xab\n";
        let new = b"diff --git a/legacy b/legacy\n-\xbb\n+\xff\xfe\xa9\n";
        let (_temp, repo, source, stage, original, next) = publication_fixture(Some(old))?;
        let head = repo.head_sha()?;
        source.publish_fix_locked(&stage, &original, &next, Some(new), None, &head, || Ok(()))?;
        assert_eq!(fs::read(source.final_patch_path())?, new);
        assert!(!source.root().join(JOURNAL).exists());
        assert!(!source.root().join(PREVIOUS_PATCH).exists());
        assert_eq!(
            source.read_metadata()?.step_executions.len(),
            next.step_executions.len()
        );
        Ok(())
    }

    #[test]
    fn reconcile_rejects_corrupt_previous_patch_and_preserves_journal() -> Result<()> {
        let old = b"diff --git a/legacy b/legacy\n-\xa9\n+\xbb\n";
        let (_temp, _repo, source, _stage, original, next) = publication_fixture(Some(old))?;
        let sha = crate::hashing::sha256_hex(old);
        fs::write(source.root().join(PREVIOUS_PATCH), b"tampered \xff")?;
        let journal = Publication {
            before: identity(&original)?,
            after: identity(&next)?,
            attempt: None,
            entries: Vec::new(),
            previous_patch: Some(PreviousPatch::Present { sha256: sha }),
            head: None,
        };
        write_json(source.root().join(JOURNAL), &journal)?;
        let error = source.reconcile_fix_publication(&original).unwrap_err();
        assert!(
            format!("{error:#}").contains("Previous Fix patch changed"),
            "{error:#}"
        );
        assert!(source.root().join(JOURNAL).exists());
        assert!(source.root().join(PREVIOUS_PATCH).exists());

        fs::write(source.root().join(PREVIOUS_PATCH), old)?;
        source.reconcile_fix_publication(&original)?;
        assert_eq!(fs::read(source.final_patch_path())?, old);
        assert!(!source.root().join(JOURNAL).exists());
        assert!(!source.root().join(PREVIOUS_PATCH).exists());
        Ok(())
    }
}
