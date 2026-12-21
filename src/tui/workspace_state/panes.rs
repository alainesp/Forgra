use super::ids::{pane_axis_id, parse_pane_axis_id};
use super::*;

pub(super) fn workspace_pane_node(
    node: &PaneNode,
    valid_tab_ids: &BTreeSet<u64>,
) -> Option<WorkspacePaneNode> {
    match node {
        PaneNode::Leaf(leaf) => {
            let active_tab_id = leaf.active_tab_id();
            let tab_ids = leaf
                .tab_ids()
                .iter()
                .copied()
                .filter(|tab_id| valid_tab_ids.contains(tab_id))
                .collect::<Vec<_>>();
            if tab_ids.is_empty() {
                return None;
            }
            let active = active_tab_id
                .and_then(|tab_id| tab_ids.iter().position(|id| *id == tab_id))
                .unwrap_or_else(|| leaf.active_index().min(tab_ids.len() - 1));
            Some(WorkspacePaneNode::Leaf {
                id: leaf.id(),
                active,
                tab_scroll: leaf.tab_scroll().min(tab_ids.len() - 1),
                tab_ids,
            })
        }
        PaneNode::Split {
            axis,
            first,
            second,
        } => match (
            workspace_pane_node(first, valid_tab_ids),
            workspace_pane_node(second, valid_tab_ids),
        ) {
            (Some(first), Some(second)) => Some(WorkspacePaneNode::Split {
                axis: pane_axis_id(*axis).to_owned(),
                first: Box::new(first),
                second: Box::new(second),
            }),
            (Some(node), None) | (None, Some(node)) => Some(node),
            (None, None) => None,
        },
    }
}

pub(super) struct PaneRestore<'a> {
    valid_tab_ids: &'a BTreeSet<u64>,
    ui_state: &'a TuiState,
    referenced_tabs: BTreeSet<u64>,
    seen_panes: BTreeSet<u64>,
    max_pane_id: u64,
}

impl<'a> PaneRestore<'a> {
    pub(super) fn new(valid_tab_ids: &'a BTreeSet<u64>, ui_state: &'a TuiState) -> Self {
        Self {
            valid_tab_ids,
            ui_state,
            referenced_tabs: BTreeSet::new(),
            seen_panes: BTreeSet::new(),
            max_pane_id: 0,
        }
    }

    pub(super) fn restore(
        &mut self,
        node: Option<&WorkspacePaneNode>,
        tab_ids: &[u64],
    ) -> PaneNode {
        let pane_tree = node.and_then(|node| self.pane_node_from_state(node));
        let pane_tree =
            pane_tree.unwrap_or_else(|| Self::fallback_pane_tree(tab_ids, self.ui_state));
        if self.max_pane_id == 0 {
            self.max_pane_id = pane_tree.max_pane_id();
        }
        pane_tree
    }

    pub(super) fn max_pane_id(&self) -> u64 {
        self.max_pane_id
    }

    pub(super) fn fallback_pane_tree(tab_ids: &[u64], ui_state: &TuiState) -> PaneNode {
        let active = ui_state
            .active_tab_id
            .and_then(|active_id| tab_ids.iter().position(|tab_id| *tab_id == active_id))
            .unwrap_or(0)
            .min(tab_ids.len().saturating_sub(1));
        let active_tab_id = tab_ids.get(active).copied();
        let mut node = PaneNode::leaf(1);
        for tab_id in tab_ids {
            let _ = node.insert_tab(1, *tab_id, None);
        }
        if let Some(active_tab_id) = active_tab_id {
            let _ = node.set_active_tab_for_pane(1, Some(active_tab_id));
        }
        node
    }

    fn pane_node_from_state(&mut self, node: &WorkspacePaneNode) -> Option<PaneNode> {
        match node {
            WorkspacePaneNode::Leaf {
                id,
                tab_ids,
                active,
                tab_scroll,
            } => {
                if *id == 0 || !self.seen_panes.insert(*id) {
                    return None;
                }
                self.max_pane_id = self.max_pane_id.max(*id);
                let selected = tab_ids.get(*active);
                let tab_ids = tab_ids
                    .iter()
                    .copied()
                    .filter(|tab_id| self.valid_tab_ids.contains(tab_id))
                    .filter(|tab_id| self.referenced_tabs.insert(*tab_id))
                    .collect::<Vec<_>>();
                if tab_ids.is_empty() {
                    return None;
                }
                let active = selected
                    .and_then(|id| tab_ids.iter().position(|t| t == id))
                    .unwrap_or(*active);
                Some(PaneNode::leaf_from_parts(*id, tab_ids, active, *tab_scroll))
            }
            WorkspacePaneNode::Split {
                axis,
                first,
                second,
            } => {
                let axis = parse_pane_axis_id(axis)?;
                let first = self.pane_node_from_state(first);
                let second = self.pane_node_from_state(second);
                match (first, second) {
                    (Some(first), Some(second)) => Some(PaneNode::split(axis, first, second)),
                    (Some(node), None) | (None, Some(node)) => Some(node),
                    (None, None) => None,
                }
            }
        }
    }
}

pub(super) fn append_unreferenced_tabs_to_first_pane(pane_tree: &mut PaneNode, tab_ids: &[u64]) {
    let first_pane = pane_tree.first_leaf_id();
    let active_before = pane_tree.tab_id_for_pane(first_pane);
    for tab_id in tab_ids {
        if pane_tree.pane_for_tab(*tab_id).is_none() {
            let _ = pane_tree.insert_tab(first_pane, *tab_id, None);
        }
    }
    if let Some(active_tab_id) = active_before {
        let _ = pane_tree.set_active_tab_for_pane(first_pane, Some(active_tab_id));
    }
}

pub(super) fn insert_tab_first_in_first_pane(pane_tree: &mut PaneNode, tab_id: u64) {
    let first_pane = pane_tree.first_leaf_id();
    let active_before = pane_tree.tab_id_for_pane(first_pane);
    let _ = pane_tree.insert_tab(first_pane, tab_id, Some(0));
    if let Some(active_tab_id) = active_before {
        let _ = pane_tree.set_active_tab_for_pane(first_pane, Some(active_tab_id));
    }
}
