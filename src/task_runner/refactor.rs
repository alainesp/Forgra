use super::*;
use crate::artifacts::{write_atomic_bytes, write_atomic_text};

// Refactor retries share a baseline until a new Implement execution is accepted.
fn baseline_dir(store: &ArtifactStore, meta: &TaskMetadata) -> Result<Utf8PathBuf> {
    Ok(store.latest_execution(meta.active_implementation())?.root())
}

pub(super) fn prepare(store: &ArtifactStore, meta: &TaskMetadata, cwd: &Utf8Path) -> Result<()> {
    let dir = baseline_dir(store, meta)?;
    let baseline = dir.join("accepted.patch");
    if !baseline.try_exists()? {
        let patch = read_durable_task_patch(store)?;
        anyhow::ensure!(
            !crate::git::is_blank_patch(&patch)
                && patch == GitRepo::diff_binary_without_index_mutation(cwd)?,
            "Accepted implementation changed before Refactor"
        );
        write_atomic_text(dir.join("accepted.head"), &GitRepo::head_sha_at(cwd)?)?;
        write_atomic_bytes(baseline, &patch)?;
    }
    GitRepo::ensure_head_at(
        cwd,
        &fs::read_to_string(dir.join("accepted.head"))?,
        "Refactor",
    )
}

fn save_cumulative_patch(store: &ArtifactStore, dir: &Utf8Path, patch: &[u8]) -> Result<()> {
    write_atomic_bytes(dir.join("refactor-current.patch"), patch)?;
    store.write_execution_patch_file("refactor", "cumulative.patch", patch)?;
    Ok(())
}

pub(super) fn capture(
    store: &ArtifactStore,
    meta: &TaskMetadata,
    cwd: &Utf8Path,
    patch: &[u8],
) -> Result<(Vec<u8>, Option<Vec<ImplementationFileLineStats>>)> {
    let dir = baseline_dir(store, meta)?;
    let capture = GitRepo::refactor_capture(cwd, &dir.join("accepted.patch"))?;
    save_cumulative_patch(store, &dir, patch)?;
    Ok(capture)
}

pub(super) fn freeze_failure(store: &ArtifactStore, meta: &TaskMetadata) -> Result<()> {
    let cwd = single_retained_worktree(meta).context("missing Refactor worktree")?;
    let patch = GitRepo::diff_binary_without_index_mutation(&cwd)?;
    let dir = baseline_dir(store, meta)?;
    GitRepo::refactor_delta(&cwd, &dir.join("accepted.patch"))?;
    save_cumulative_patch(store, &dir, &patch)
}

pub(super) fn restore(
    base: &Utf8Path,
    store: &ArtifactStore,
    meta: &mut TaskMetadata,
) -> Result<()> {
    let cwd = checkpoint_worktree(base, store, meta)?;
    let dir = baseline_dir(store, meta)?;
    GitRepo::ensure_head_at(
        &cwd,
        &fs::read_to_string(dir.join("accepted.head"))?,
        "Refactor",
    )?;
    let baseline = dir.join("accepted.patch");
    let before = fs::read(&baseline)?;
    let current = GitRepo::diff_binary_without_index_mutation(&cwd)?;
    // Reversal may have succeeded before publication of final.patch or the decision.
    if current == before {
        store.write_final_patch(&before)?;
        return Ok(());
    }
    anyhow::ensure!(
        current == fs::read(dir.join("refactor-current.patch"))?,
        "Refactor worktree changed. Edits preserved."
    );
    let delta = GitRepo::refactor_delta(&cwd, &baseline)?;
    if !crate::git::is_blank_patch(&delta) {
        let path = store.root().join("restore-refactor.patch");
        write_atomic_bytes(&path, &delta)?;
        GitRepo::reverse_refactor(&cwd, &path)?;
    }
    anyhow::ensure!(
        GitRepo::diff_binary_without_index_mutation(&cwd)? == before,
        "Could not verify restored implementation"
    );
    store.write_final_patch(&before)?;
    Ok(())
}
