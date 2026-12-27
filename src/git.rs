pub(crate) mod chat;
mod commands;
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
    decode_git_c_style_quoted_path, implementation_file_line_stats_from_lines,
};

pub(crate) use commands::{
    GitCommandOutput, git_command, run_git_at, run_git_bytes_at, run_git_checked_at,
    run_git_raw_at, run_git_raw_with_env_at, run_git_status_at, with_queue_git_context,
};
pub use repo::GitRepo;
pub(crate) use repo::{discover_forgra_state_root, managed_owner_for_git_root};
pub(crate) use review::ReviewComparison;
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) use status::parse_nul_terminated_paths;
pub(crate) use status::{
    GitStatusEntry, conflict_status, parse_git_conflict_status_row, parse_git_name_status_z,
    parse_git_status_porcelain_z, status_entries_dirty_paths,
};
pub(crate) use task_cwd::{
    ensure_task_process_cwd, existing_task_process_cwd, mirrored_task_process_cwd,
    task_target_relative_path,
};
pub(crate) use worktrees::worktree_inventory;
pub use worktrees::{
    PooledWorktreeOwner, PooledWorktreeSlotInventory, TaskWorktreeInventory, WorktreeCounts,
    WorktreeInventory, WorktreePruneFailure, WorktreePruneReport, WorktreeSlotStatus,
};
