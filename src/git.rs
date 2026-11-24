mod commands;
mod patch;
pub(crate) mod recovery;
mod repo;
mod status;
mod task_cwd;
#[cfg(test)]
mod test_support;
mod worktrees;

pub(crate) use patch::UntrackedPathCaptureBudgetExceeded;

pub(crate) use commands::{
    GitCommandOutput, git_command, run_git_at, run_git_bytes_at, run_git_checked_at,
    run_git_raw_at, run_git_raw_with_env_at, run_git_status_at, with_queue_git_context,
};
pub use repo::GitRepo;
pub(crate) use repo::{discover_forgra_state_root, managed_owner_for_git_root};
#[allow(unused_imports)]
pub(crate) use status::{GitNameStatusEntry, parse_nul_terminated_paths};
pub(crate) use status::{
    GitStatusEntry, parse_git_name_status_z, parse_git_status_porcelain_z,
    status_entries_dirty_paths,
};
pub(crate) use task_cwd::{
    ensure_task_process_cwd, existing_task_process_cwd, mirrored_task_process_cwd,
};
pub(crate) use worktrees::worktree_inventory;
pub use worktrees::{
    PooledWorktreeOwner, PooledWorktreeSlotInventory, TaskWorktreeInventory, WorktreeCounts,
    WorktreeInventory, WorktreePruneFailure, WorktreePruneReport, WorktreeSlotStatus,
};

#[cfg(test)]
mod tests {
    mod commands {
        #[test]
        fn git_command_long_paths_override_is_windows_only() {
            super::super::commands::tests::git_command_long_paths_override_is_windows_only();
        }
    }

    mod repo {
        #[test]
        fn forgra_state_root_resolves_normal_nested_git_directory_to_repo_root() {
            super::super::repo::tests::forgra_state_root_resolves_normal_nested_git_directory_to_repo_root();
        }

        #[test]
        fn forgra_state_root_returns_none_for_non_git_directory() {
            super::super::repo::tests::forgra_state_root_returns_none_for_non_git_directory();
        }

        #[test]
        fn forgra_state_root_resolves_managed_worktree_ancestry_to_owner() {
            super::super::repo::tests::forgra_state_root_resolves_managed_worktree_ancestry_to_owner();
        }

        #[test]
        fn forgra_state_root_resolves_nested_git_repo_inside_managed_worktree_to_repo_root() {
            super::super::repo::tests::forgra_state_root_resolves_nested_git_repo_inside_managed_worktree_to_repo_root();
        }

        #[test]
        fn forgra_state_root_accepts_linked_worktree_owner_common_dir() {
            super::super::repo::tests::forgra_state_root_accepts_linked_worktree_owner_common_dir();
        }

        #[test]
        fn forgra_state_root_falls_back_to_stale_managed_ancestry_without_git_metadata() {
            super::super::repo::tests::forgra_state_root_falls_back_to_stale_managed_ancestry_without_git_metadata();
        }

        #[test]
        fn forgra_state_root_errors_when_ancestry_and_common_dir_owners_conflict() {
            super::super::repo::tests::forgra_state_root_errors_when_ancestry_and_common_dir_owners_conflict();
        }

        #[test]
        fn repo_status_staging_and_discovery_helpers_are_stable() {
            super::super::repo::tests::repo_status_staging_and_discovery_helpers_are_stable();
        }

        #[test]
        fn discover_output_error_mapping_is_stable() {
            super::super::repo::tests::discover_output_error_mapping_is_stable();
        }
    }

    mod status {
        #[test]
        fn parses_nul_status_and_name_status_paths() {
            super::super::status::tests::parses_nul_status_and_name_status_paths();
        }

        #[test]
        fn selected_path_normalization_rejects_unsafe_paths_and_directories() {
            super::super::status::tests::selected_path_normalization_rejects_unsafe_paths_and_directories();
        }

        #[cfg(unix)]
        #[test]
        fn literal_path_staging_handles_pathspec_looking_filenames() {
            super::super::status::tests::literal_path_staging_handles_pathspec_looking_filenames();
        }
    }

    mod patch {
        #[test]
        fn decodes_git_c_style_quoted_paths_bytewise() {
            super::super::patch::tests::decodes_git_c_style_quoted_paths_bytewise();
        }

        #[test]
        fn patch_touched_paths_decode_quoted_headers_and_preserve_backslashes() {
            super::super::patch::tests::patch_touched_paths_decode_quoted_headers_and_preserve_backslashes();
        }

        #[test]
        fn patch_touched_paths_parse_unquoted_spaces_and_b_prefix_text() {
            super::super::patch::tests::patch_touched_paths_parse_unquoted_spaces_and_b_prefix_text(
            );
        }

        #[test]
        fn patch_touched_paths_include_rename_and_copy_old_and_new_paths() {
            super::super::patch::tests::patch_touched_paths_include_rename_and_copy_old_and_new_paths();
        }

        #[test]
        fn git_path_helpers_handle_spaced_and_non_ascii_filenames() {
            super::super::patch::tests::git_path_helpers_handle_spaced_and_non_ascii_filenames();
        }

        #[test]
        fn creates_worktree_generates_patch_and_applies_explicitly() {
            super::super::patch::tests::creates_worktree_generates_patch_and_applies_explicitly();
        }

        #[test]
        fn patch_capture_includes_untracked_nonignored_files() {
            super::super::patch::tests::patch_capture_includes_untracked_nonignored_files();
        }

        #[test]
        fn non_mutating_patch_capture_includes_untracked_without_changing_index() {
            super::super::patch::tests::non_mutating_patch_capture_includes_untracked_without_changing_index();
        }

        #[test]
        fn untracked_path_capture_budget_accepts_limit_and_rejects_one_above() {
            super::super::patch::tests::untracked_path_capture_budget_accepts_limit_and_rejects_one_above();
        }

        #[test]
        fn apply_rejects_dirty_target_before_conflict() {
            super::super::patch::tests::apply_rejects_dirty_target_before_conflict();
        }

        #[test]
        fn patch_helpers_report_missing_files_and_clean_conflicts() {
            super::super::patch::tests::patch_helpers_report_missing_files_and_clean_conflicts();
        }

        #[cfg(windows)]
        #[test]
        fn reset_worktree_removes_long_windows_paths_without_persisting_config() {
            super::super::patch::tests::reset_worktree_removes_long_windows_paths_without_persisting_config();
        }
    }

    mod worktrees {
        #[test]
        fn worktree_step_ids_are_validated_before_path_use() {
            super::super::worktrees::tests::worktree_step_ids_are_validated_before_path_use();
        }

        #[test]
        fn pooled_worktree_reuse_resets_to_head_and_preserves_ignored_files() {
            super::super::worktrees::tests::pooled_worktree_reuse_resets_to_head_and_preserves_ignored_files();
        }

        #[test]
        fn pooled_worktree_acquire_prefers_newest_idle_slot_and_preserves_ignored_files() {
            super::super::worktrees::tests::pooled_worktree_acquire_prefers_newest_idle_slot_and_preserves_ignored_files();
        }

        #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
        #[test]
        fn pooled_worktree_creates_new_slots_for_leases_and_retains_idle_slots() {
            super::super::worktrees::tests::pooled_worktree_creates_new_slots_for_leases_and_retains_idle_slots();
        }

        #[test]
        fn release_pooled_worktree_by_owner_scans_metadata_and_orphan_leases() {
            super::super::worktrees::tests::release_pooled_worktree_by_owner_scans_metadata_and_orphan_leases();
        }

        #[test]
        fn malformed_idle_lease_quarantines_and_allows_slot_reuse() {
            super::super::worktrees::tests::malformed_idle_lease_quarantines_and_allows_slot_reuse(
            );
        }

        #[test]
        fn worktree_inventory_quarantines_bad_lease_and_reports_idle_metadata_slot() {
            super::super::worktrees::tests::worktree_inventory_quarantines_bad_lease_and_reports_idle_metadata_slot();
        }

        #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
        #[test]
        fn worktree_inventory_classifies_pooled_slots_and_sizes_idle_slots() {
            super::super::worktrees::tests::worktree_inventory_classifies_pooled_slots_and_sizes_idle_slots();
        }

        #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
        #[test]
        fn prune_idle_pooled_worktrees_removes_only_idle_slots() {
            super::super::worktrees::tests::prune_idle_pooled_worktrees_removes_only_idle_slots();
        }

        #[test]
        fn prune_quarantines_bad_lease_then_prunes_recovered_idle_slot() {
            super::super::worktrees::tests::prune_quarantines_bad_lease_then_prunes_recovered_idle_slot();
        }

        #[test]
        fn release_by_owner_quarantines_unreadable_orphan_lease_and_returns_true() {
            super::super::worktrees::tests::release_by_owner_quarantines_unreadable_orphan_lease_and_returns_true();
        }

        #[test]
        fn prune_idle_pooled_worktrees_reports_failures_and_continues() {
            super::super::worktrees::tests::prune_idle_pooled_worktrees_reports_failures_and_continues();
        }

        #[test]
        fn prune_idle_pooled_slot_skips_stale_candidate_after_concurrent_acquire() {
            super::super::worktrees::tests::prune_idle_pooled_slot_skips_stale_candidate_after_concurrent_acquire();
        }

        #[test]
        fn worktree_cleanup_and_pool_helpers_cover_edge_cases() {
            super::super::worktrees::tests::worktree_cleanup_and_pool_helpers_cover_edge_cases();
        }

        #[test]
        fn lease_fault_before_persist_leaves_no_final_lease_and_allows_later_claim() {
            super::super::worktrees::tests::lease_fault_before_persist_leaves_no_final_lease_and_allows_later_claim();
        }

        #[test]
        fn corrupt_quarantine_directory_is_not_counted_as_pooled_slot() {
            super::super::worktrees::tests::corrupt_quarantine_directory_is_not_counted_as_pooled_slot();
        }

        #[test]
        fn pool_helpers_cover_absent_root_wrong_owner_and_lease_errors() {
            super::super::worktrees::tests::pool_helpers_cover_absent_root_wrong_owner_and_lease_errors();
        }
    }
}
