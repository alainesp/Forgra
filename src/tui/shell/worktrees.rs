pub(in crate::tui) use crate::git::WorktreeCounts;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct WorktreeSnapshot {
    pub(in crate::tui) counts: WorktreeCounts,
    pub(in crate::tui) idle_reclaimable_bytes: Option<u64>,
}

impl From<crate::git::WorktreeInventory> for WorktreeSnapshot {
    fn from(inventory: crate::git::WorktreeInventory) -> Self {
        Self {
            counts: inventory.counts,
            idle_reclaimable_bytes: inventory.idle_reclaimable_bytes,
        }
    }
}
