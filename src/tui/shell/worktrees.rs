#[cfg(all(test, feature = "tui-harness-tests"))]
use super::*;

pub(in crate::tui) use crate::git::WorktreeCounts;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct WorktreeSnapshot {
    pub(in crate::tui) counts: WorktreeCounts,
    pub(in crate::tui) idle_reclaimable_bytes: Option<u64>,
}

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(in crate::tui) fn forgra_worktree_counts(base: &Utf8Path) -> WorktreeCounts {
    forgra_worktree_snapshot(base, false).counts
}

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(in crate::tui) fn forgra_worktree_snapshot(
    base: &Utf8Path,
    include_sizes: bool,
) -> WorktreeSnapshot {
    crate::git::worktree_inventory(base, include_sizes)
        .map(WorktreeSnapshot::from)
        .unwrap_or_default()
}

impl From<crate::git::WorktreeInventory> for WorktreeSnapshot {
    fn from(inventory: crate::git::WorktreeInventory) -> Self {
        Self {
            counts: inventory.counts,
            idle_reclaimable_bytes: inventory.idle_reclaimable_bytes,
        }
    }
}
