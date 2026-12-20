use super::*;

pub(super) const MIN_PANE_WIDTH: u16 = 32;
pub(super) const MIN_PANE_HEIGHT: u16 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneAxis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneFocusDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone)]
pub(super) struct PaneLeaf {
    id: u64,
    tab_ids: Vec<u64>,
    active: usize,
    tab_scroll: usize,
}

#[derive(Debug, Clone)]
pub(super) enum PaneNode {
    Leaf(PaneLeaf),
    Split {
        axis: PaneAxis,
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneSplitSource {
    MoveActiveTab,
    PlaceTab(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaneSplitResult {
    pub(super) source_pane_id: u64,
    pub(super) new_pane_id: u64,
    pub(super) tab_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaneRemoval {
    pub(super) next_focus_pane_id: u64,
    pub(super) removed_tab_ids: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PaneTabRemoval {
    pub(super) pane_id: u64,
    pub(super) tab_id: u64,
    pub(super) was_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PaneTabMove {
    pub(super) tab_id: u64,
    pub(super) source_pane_id: u64,
    pub(super) target_pane_id: u64,
    pub(super) insert_index: usize,
}

#[derive(Debug, Clone)]
pub(super) struct PaneHit {
    pub(super) id: u64,
    pub(super) area: Rect,
    pub(super) tab_strip: Rect,
    pub(super) content: Rect,
    pub(super) tab_id: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PaneLayout {
    pub(super) id: u64,
    pub(super) area: Rect,
    pub(super) tab_strip: Rect,
    pub(super) content: Rect,
    pub(super) tab_id: Option<u64>,
    pub(super) tab_scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LeafTabRemoval {
    tab_id: u64,
    was_active: bool,
}

impl PaneLeaf {
    pub(super) fn new(id: u64) -> Self {
        Self {
            id,
            tab_ids: Vec::new(),
            active: 0,
            tab_scroll: 0,
        }
    }

    pub(super) fn with_tab(id: u64, tab_id: u64) -> Self {
        Self {
            id,
            tab_ids: vec![tab_id],
            active: 0,
            tab_scroll: 0,
        }
    }

    pub(super) fn from_parts(id: u64, tab_ids: Vec<u64>, active: usize, tab_scroll: usize) -> Self {
        let mut leaf = Self {
            id,
            tab_ids,
            active,
            tab_scroll,
        };
        leaf.clamp();
        leaf
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn tab_ids(&self) -> &[u64] {
        &self.tab_ids
    }

    pub(super) fn active_index(&self) -> usize {
        self.active
    }

    pub(super) fn tab_scroll(&self) -> usize {
        self.tab_scroll
    }

    pub(super) fn active_tab_id(&self) -> Option<u64> {
        self.tab_ids.get(self.active).copied()
    }

    pub(super) fn contains_tab(&self, tab_id: u64) -> bool {
        self.tab_ids.contains(&tab_id)
    }

    pub(super) fn tab_index(&self, tab_id: u64) -> Option<usize> {
        self.tab_ids.iter().position(|id| *id == tab_id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tab_ids.is_empty()
    }

    pub(super) fn clear_tabs(&mut self) -> Vec<u64> {
        let removed = std::mem::take(&mut self.tab_ids);
        self.active = 0;
        self.tab_scroll = 0;
        removed
    }

    pub(super) fn set_active_tab(&mut self, next_tab_id: Option<u64>) {
        match next_tab_id {
            Some(tab_id) => {
                if let Some(index) = self.tab_index(tab_id) {
                    self.active = index;
                } else {
                    self.tab_ids.push(tab_id);
                    self.active = self.tab_ids.len() - 1;
                }
            }
            None => {
                self.clear_tabs();
            }
        }
        self.clamp();
    }

    pub(super) fn insert_tab(&mut self, tab_id: u64, insert_at: Option<usize>) -> usize {
        if let Some(existing) = self.tab_index(tab_id) {
            self.tab_ids.remove(existing);
            if self.active > existing {
                self.active -= 1;
            }
        }
        let index = insert_at
            .unwrap_or(self.tab_ids.len())
            .min(self.tab_ids.len());
        self.tab_ids.insert(index, tab_id);
        self.active = index;
        self.clamp();
        index
    }

    pub(super) fn insert_tab_background(&mut self, tab_id: u64) -> usize {
        if let Some(existing) = self.tab_index(tab_id) {
            self.tab_ids.remove(existing);
            if self.active > existing {
                self.active -= 1;
            }
        }
        let index = self.tab_ids.len();
        self.tab_ids.push(tab_id);
        self.clamp();
        index
    }

    pub(super) fn replace_tab(&mut self, old_tab_id: u64, new_tab_id: u64) -> bool {
        let Some(index) = self.tab_index(old_tab_id) else {
            return false;
        };
        self.tab_ids[index] = new_tab_id;
        true
    }

    pub(super) fn remove_tab(&mut self, tab_id: u64) -> Option<LeafTabRemoval> {
        let index = self.tab_index(tab_id)?;
        self.remove_tab_at(index)
    }

    pub(super) fn remove_active_tab(&mut self) -> Option<u64> {
        if self.tab_ids.is_empty() {
            self.clamp();
            return None;
        }
        self.active = self.active.min(self.tab_ids.len() - 1);
        self.remove_tab_at(self.active)
            .map(|removed| removed.tab_id)
    }

    pub(super) fn switch_tab(&mut self, delta: isize) -> Option<u64> {
        if self.tab_ids.is_empty() {
            self.clamp();
            return None;
        }
        let len = self.tab_ids.len();
        if delta > 0 {
            self.active = (self.active + 1) % len;
        } else {
            self.active = if self.active == 0 {
                len - 1
            } else {
                self.active - 1
            };
        }
        self.clamp();
        self.active_tab_id()
    }

    pub(super) fn scroll_tab_strip(&mut self, delta: isize) {
        self.tab_scroll = move_index(self.tab_scroll, self.tab_ids.len(), delta);
        self.clamp();
    }

    pub(super) fn set_tab_scroll(&mut self, scroll: usize) {
        self.tab_scroll = scroll;
        self.clamp();
    }

    pub(super) fn clear_missing_tabs(&mut self, valid_ids: &[u64]) {
        self.tab_ids.retain(|tab_id| valid_ids.contains(tab_id));
        self.clamp();
    }

    pub(super) fn clamp(&mut self) {
        if self.tab_ids.is_empty() {
            self.active = 0;
            self.tab_scroll = 0;
            return;
        }
        self.active = self.active.min(self.tab_ids.len() - 1);
        self.tab_scroll = self.tab_scroll.min(self.tab_ids.len() - 1);
        if self.active < self.tab_scroll {
            self.tab_scroll = self.active;
        }
    }

    fn remove_tab_at(&mut self, index: usize) -> Option<LeafTabRemoval> {
        if self.tab_ids.is_empty() || index >= self.tab_ids.len() {
            self.clamp();
            return None;
        }
        self.active = self.active.min(self.tab_ids.len() - 1);
        let was_active = self.active == index;
        let tab_id = self.tab_ids.remove(index);
        if was_active && index > 0 {
            self.active = index - 1;
        } else if self.active > index {
            self.active -= 1;
        }
        self.clamp();
        Some(LeafTabRemoval { tab_id, was_active })
    }
}

impl PaneNode {
    pub(super) fn leaf(id: u64) -> Self {
        Self::Leaf(PaneLeaf::new(id))
    }

    pub(super) fn leaf_from_parts(
        id: u64,
        tab_ids: Vec<u64>,
        active: usize,
        tab_scroll: usize,
    ) -> Self {
        Self::Leaf(PaneLeaf::from_parts(id, tab_ids, active, tab_scroll))
    }

    pub(super) fn split(axis: PaneAxis, first: PaneNode, second: PaneNode) -> Self {
        Self::Split {
            axis,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    pub(super) fn leaf_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.leaf_count() + second.leaf_count(),
        }
    }

    pub(super) fn first_leaf_id(&self) -> u64 {
        match self {
            Self::Leaf(leaf) => leaf.id(),
            Self::Split { first, .. } => first.first_leaf_id(),
        }
    }

    pub(super) fn max_pane_id(&self) -> u64 {
        match self {
            Self::Leaf(leaf) => leaf.id(),
            Self::Split { first, second, .. } => first.max_pane_id().max(second.max_pane_id()),
        }
    }

    pub(super) fn contains_pane(&self, pane_id: u64) -> bool {
        self.leaf_ref(pane_id).is_some()
    }

    pub(super) fn tab_id_for_pane(&self, pane_id: u64) -> Option<u64> {
        self.leaf_ref(pane_id)?.active_tab_id()
    }

    pub(super) fn tab_ids_for_pane(&self, pane_id: u64) -> Option<&[u64]> {
        Some(self.leaf_ref(pane_id)?.tab_ids())
    }

    pub(super) fn replace_active_tab(&mut self, pane_id: u64, id: u64) {
        let leaf = self.leaf_mut(pane_id).expect("active chat pane");
        leaf.tab_ids[leaf.active] = id;
    }

    pub(super) fn insert_tab_background(&mut self, pane_id: u64, tab_id: u64) -> Option<usize> {
        Some(self.leaf_mut(pane_id)?.insert_tab_background(tab_id))
    }

    pub(super) fn replace_tab(&mut self, pane_id: u64, old_tab_id: u64, new_tab_id: u64) -> bool {
        self.leaf_mut(pane_id)
            .is_some_and(|leaf| leaf.replace_tab(old_tab_id, new_tab_id))
    }

    pub(super) fn set_active_tab_for_pane(
        &mut self,
        pane_id: u64,
        next_tab_id: Option<u64>,
    ) -> bool {
        let Some(leaf) = self.leaf_mut(pane_id) else {
            return false;
        };
        leaf.set_active_tab(next_tab_id);
        true
    }

    pub(super) fn pane_for_tab(&self, needle_tab_id: u64) -> Option<u64> {
        match self {
            Self::Leaf(leaf) if leaf.contains_tab(needle_tab_id) => Some(leaf.id()),
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => first
                .pane_for_tab(needle_tab_id)
                .or_else(|| second.pane_for_tab(needle_tab_id)),
        }
    }

    pub(super) fn tab_index_in_pane(&self, pane_id: u64, needle_tab_id: u64) -> Option<usize> {
        self.leaf_ref(pane_id)?.tab_index(needle_tab_id)
    }

    pub(super) fn clear_missing_tabs(&mut self, valid_ids: &[u64]) {
        self.for_each_leaf_mut(&mut |leaf| leaf.clear_missing_tabs(valid_ids));
    }

    pub(super) fn active_tab_ids(&self) -> Vec<u64> {
        let mut tab_ids = Vec::new();
        self.collect_active_tab_ids(&mut tab_ids);
        tab_ids
    }

    pub(super) fn split_pane(
        &mut self,
        pane_id: u64,
        axis: PaneAxis,
        new_pane_id: u64,
        source: PaneSplitSource,
    ) -> Option<PaneSplitResult> {
        match self {
            Self::Leaf(leaf) if leaf.id() == pane_id => {
                let tab_id = match source {
                    PaneSplitSource::MoveActiveTab => leaf.remove_active_tab()?,
                    PaneSplitSource::PlaceTab(tab_id) => tab_id,
                };
                let first = Self::Leaf(leaf.clone());
                let second = Self::Leaf(PaneLeaf::with_tab(new_pane_id, tab_id));
                *self = Self::split(axis, first, second);
                Some(PaneSplitResult {
                    source_pane_id: pane_id,
                    new_pane_id,
                    tab_id,
                })
            }
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => first
                .split_pane(pane_id, axis, new_pane_id, source)
                .or_else(|| second.split_pane(pane_id, axis, new_pane_id, source)),
        }
    }

    pub(super) fn remove_pane(&mut self, pane_id: u64) -> Option<PaneRemoval> {
        match self {
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => {
                if first.is_leaf(pane_id) {
                    let removed_tab_ids = first.leaf_tab_ids().to_vec();
                    let replacement = (**second).clone();
                    let next_focus_pane_id = replacement.first_leaf_id();
                    *self = replacement;
                    return Some(PaneRemoval {
                        next_focus_pane_id,
                        removed_tab_ids,
                    });
                }
                if second.is_leaf(pane_id) {
                    let removed_tab_ids = second.leaf_tab_ids().to_vec();
                    let replacement = (**first).clone();
                    let next_focus_pane_id = replacement.first_leaf_id();
                    *self = replacement;
                    return Some(PaneRemoval {
                        next_focus_pane_id,
                        removed_tab_ids,
                    });
                }
                first
                    .remove_pane(pane_id)
                    .or_else(|| second.remove_pane(pane_id))
            }
        }
    }

    pub(super) fn remove_tab(&mut self, tab_id: u64) -> Option<PaneTabRemoval> {
        match self {
            Self::Leaf(leaf) => {
                let removed = leaf.remove_tab(tab_id)?;
                Some(PaneTabRemoval {
                    pane_id: leaf.id(),
                    tab_id: removed.tab_id,
                    was_active: removed.was_active,
                })
            }
            Self::Split { first, second, .. } => first
                .remove_tab(tab_id)
                .or_else(|| second.remove_tab(tab_id)),
        }
    }

    pub(super) fn pane_is_empty(&self, pane_id: u64) -> bool {
        self.leaf_ref(pane_id).is_some_and(PaneLeaf::is_empty)
    }

    pub(super) fn move_tab_to_pane(
        &mut self,
        tab_id: u64,
        target_pane_id: u64,
        insert_at: Option<usize>,
    ) -> Option<PaneTabMove> {
        let source_pane_id = self.pane_for_tab(tab_id)?;
        self.remove_tab(tab_id)?;
        let insert_index = self.insert_tab(target_pane_id, tab_id, insert_at)?;
        Some(PaneTabMove {
            tab_id,
            source_pane_id,
            target_pane_id,
            insert_index,
        })
    }

    pub(super) fn insert_tab(
        &mut self,
        pane_id: u64,
        tab_id: u64,
        insert_at: Option<usize>,
    ) -> Option<usize> {
        Some(self.leaf_mut(pane_id)?.insert_tab(tab_id, insert_at))
    }

    pub(super) fn switch_tab(&mut self, pane_id: u64, delta: isize) -> Option<u64> {
        self.leaf_mut(pane_id)?.switch_tab(delta)
    }

    pub(super) fn scroll_tab_strip(&mut self, pane_id: u64, delta: isize) -> bool {
        let Some(leaf) = self.leaf_mut(pane_id) else {
            return false;
        };
        leaf.scroll_tab_strip(delta);
        true
    }

    pub(super) fn set_tab_scroll_for_pane(&mut self, pane_id: u64, scroll: usize) -> bool {
        let Some(leaf) = self.leaf_mut(pane_id) else {
            return false;
        };
        leaf.set_tab_scroll(scroll);
        true
    }

    fn is_leaf(&self, pane_id: u64) -> bool {
        matches!(self, Self::Leaf(leaf) if leaf.id() == pane_id)
    }

    fn leaf_tab_ids(&self) -> &[u64] {
        match self {
            Self::Leaf(leaf) => leaf.tab_ids(),
            Self::Split { .. } => &[],
        }
    }

    fn leaf_ref(&self, pane_id: u64) -> Option<&PaneLeaf> {
        match self {
            Self::Leaf(leaf) if leaf.id() == pane_id => Some(leaf),
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => {
                first.leaf_ref(pane_id).or_else(|| second.leaf_ref(pane_id))
            }
        }
    }

    fn leaf_mut(&mut self, pane_id: u64) -> Option<&mut PaneLeaf> {
        match self {
            Self::Leaf(leaf) if leaf.id() == pane_id => Some(leaf),
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => {
                first.leaf_mut(pane_id).or_else(|| second.leaf_mut(pane_id))
            }
        }
    }

    fn for_each_leaf_mut(&mut self, visitor: &mut impl FnMut(&mut PaneLeaf)) {
        match self {
            Self::Leaf(leaf) => visitor(leaf),
            Self::Split { first, second, .. } => {
                first.for_each_leaf_mut(visitor);
                second.for_each_leaf_mut(visitor);
            }
        }
    }

    fn collect_active_tab_ids(&self, tab_ids_out: &mut Vec<u64>) {
        match self {
            Self::Leaf(leaf) => {
                if let Some(tab_id) = leaf.active_tab_id() {
                    tab_ids_out.push(tab_id);
                }
            }
            Self::Split { first, second, .. } => {
                first.collect_active_tab_ids(tab_ids_out);
                second.collect_active_tab_ids(tab_ids_out);
            }
        }
    }
}

pub(super) fn pane_layouts(node: &PaneNode, area: Rect) -> Vec<PaneLayout> {
    let mut layouts = Vec::new();
    collect_pane_layouts(node, area, &mut layouts);
    layouts
}

fn collect_pane_layouts(node: &PaneNode, area: Rect, layouts: &mut Vec<PaneLayout>) {
    match node {
        PaneNode::Leaf(leaf) => {
            let inner = pane_inner_area(area);
            let tab_strip = Rect {
                x: inner.x,
                y: inner.y,
                width: inner.width,
                height: inner.height.min(1),
            };
            let content = Rect {
                x: inner.x,
                y: inner.y.saturating_add(tab_strip.height),
                width: inner.width,
                height: inner.height.saturating_sub(tab_strip.height),
            };
            layouts.push(PaneLayout {
                id: leaf.id(),
                area,
                tab_strip,
                content,
                tab_id: leaf.active_tab_id(),
                tab_scroll: leaf.tab_scroll(),
            });
        }
        PaneNode::Split {
            axis,
            first,
            second,
        } => {
            let (first_area, second_area) = split_area_by_leaf_count(area, *axis, first, second);
            collect_pane_layouts(first, first_area, layouts);
            collect_pane_layouts(second, second_area, layouts);
        }
    }
}

fn pane_inner_area(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

fn split_area_by_leaf_count(
    area: Rect,
    axis: PaneAxis,
    first: &PaneNode,
    second: &PaneNode,
) -> (Rect, Rect) {
    let first_leaves = first.leaf_count();
    let total_leaves = first_leaves + second.leaf_count();
    let total_cells = match axis {
        PaneAxis::Horizontal => area.width,
        PaneAxis::Vertical => area.height,
    };
    let first_cells = ((usize::from(total_cells) * first_leaves) / total_leaves) as u16;
    let second_cells = total_cells.saturating_sub(first_cells);

    match axis {
        PaneAxis::Horizontal => {
            let first_area = Rect {
                width: first_cells,
                ..area
            };
            let second_area = Rect {
                x: area.x.saturating_add(first_cells),
                width: second_cells,
                ..area
            };
            (first_area, second_area)
        }
        PaneAxis::Vertical => {
            let first_area = Rect {
                height: first_cells,
                ..area
            };
            let second_area = Rect {
                y: area.y.saturating_add(first_cells),
                height: second_cells,
                ..area
            };
            (first_area, second_area)
        }
    }
}

pub(super) fn pane_can_split(area: Rect, axis: PaneAxis) -> bool {
    match axis {
        PaneAxis::Horizontal => area.width / 2 >= MIN_PANE_WIDTH && area.height >= MIN_PANE_HEIGHT,
        PaneAxis::Vertical => area.width >= MIN_PANE_WIDTH && area.height / 2 >= MIN_PANE_HEIGHT,
    }
}

pub(super) fn pane_direction_score(
    from: Rect,
    to: Rect,
    direction: PaneFocusDirection,
) -> Option<(u16, u16)> {
    let from_right = from.x.saturating_add(from.width);
    let from_bottom = from.y.saturating_add(from.height);
    let to_right = to.x.saturating_add(to.width);
    let to_bottom = to.y.saturating_add(to.height);
    match direction {
        PaneFocusDirection::Left => {
            if to_right > from.x || !ranges_overlap(from.y, from_bottom, to.y, to_bottom) {
                return None;
            }
            Some((from.x.saturating_sub(to_right), center_distance_y(from, to)))
        }
        PaneFocusDirection::Right => {
            if to.x < from_right || !ranges_overlap(from.y, from_bottom, to.y, to_bottom) {
                return None;
            }
            Some((to.x.saturating_sub(from_right), center_distance_y(from, to)))
        }
        PaneFocusDirection::Up => {
            if to_bottom > from.y || !ranges_overlap(from.x, from_right, to.x, to_right) {
                return None;
            }
            Some((
                from.y.saturating_sub(to_bottom),
                center_distance_x(from, to),
            ))
        }
        PaneFocusDirection::Down => {
            if to.y < from_bottom || !ranges_overlap(from.x, from_right, to.x, to_right) {
                return None;
            }
            Some((
                to.y.saturating_sub(from_bottom),
                center_distance_x(from, to),
            ))
        }
    }
}

fn ranges_overlap(first_start: u16, first_end: u16, second_start: u16, second_end: u16) -> bool {
    first_start < second_end && second_start < first_end
}

fn center_distance_x(first: Rect, second: Rect) -> u16 {
    let first_center = first.x.saturating_add(first.width / 2);
    let second_center = second.x.saturating_add(second.width / 2);
    first_center.abs_diff(second_center)
}

fn center_distance_y(first: Rect, second: Rect) -> u16 {
    let first_center = first.y.saturating_add(first.height / 2);
    let second_center = second.y.saturating_add(second.height / 2);
    first_center.abs_diff(second_center)
}
