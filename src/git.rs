pub(crate) mod chat;
mod commands;
pub(crate) mod context;
mod patch;
pub(crate) mod recovery;
mod repo;
mod review;
mod status;
mod task_cwd;
#[cfg(test)]
mod test_support;
mod worktrees;

pub(crate) use patch::{
    ReplayPatch, UntrackedPathCaptureBudgetExceeded, bytes_to_text_lines,
    decode_git_c_style_quoted_path, implementation_file_line_stats_from_lines, is_blank_patch,
};

pub(crate) use commands::{
    GitCommandOutput, git_command, run_git_at, run_git_bytes_at, run_git_checked_at,
    run_git_raw_at, run_git_raw_with_env_at, run_git_status_at, with_queue_git_context,
};
#[cfg(test)]
pub(crate) use context::SpawnObserverGuard;
pub(crate) use context::note_git_spawn_args;
#[allow(unused_imports)]
pub(crate) use context::{
    BatchObject, GitInvocationIntent, RepoContext, VerifiedRepoHandle, cat_file_batch_at,
    cat_file_batch_at_with_index, run_git_diff_paths_at, with_git_intent_sync,
};
pub use repo::GitRepo;
pub(crate) use repo::{
    discover_forgra_state_root, discover_forgra_state_root_with_repo, managed_owner_for_git_root,
};
pub(crate) use review::ReviewComparison;
#[cfg(all(test, unix))]
pub(crate) use status::parse_nul_terminated_paths;
#[allow(unused_imports)]
pub(crate) use status::{
    GitStatusEntry, RawDiffEntry, conflict_status, parse_git_conflict_status_row,
    parse_git_name_status_z, parse_git_status_porcelain_z, parse_raw_diff_entries,
    status_entries_dirty_paths,
};
pub(crate) use task_cwd::{
    ensure_task_process_cwd, existing_task_process_cwd, mirrored_task_process_cwd,
    task_target_relative_path,
};
pub use worktrees::{
    PooledWorktreeOwner, PooledWorktreeSlotInventory, TaskWorktreeInventory, WorktreeCounts,
    WorktreeInventory, WorktreePruneFailure, WorktreePruneReport, WorktreeSlotStatus,
};
pub(crate) use worktrees::{worktree_inventory, worktree_pool_has_any_lease};
