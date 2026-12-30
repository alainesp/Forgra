use super::*;

const MAIN_WORKSPACE_RESERVE: u16 = 80;
const MIN_PANEL_TERMINAL_WIDTH: u16 = ACTIVITY_RAIL_WIDTH + MIN_SIDE_PANEL_WIDTH + 16;

impl TuiApp {
    fn panel_fits(&self, width: u16) -> bool {
        width >= ACTIVITY_RAIL_WIDTH + self.side_panel_width + 1 + MAIN_WORKSPACE_RESERVE
    }

    pub(in crate::tui) fn reconcile_side_panel(&mut self, width: u16) {
        // Compare both sizes against the current divider position, even after a drag.
        if let Some(previous) = self.last_terminal_width
            && self.panel_fits(previous) != self.panel_fits(width)
        {
            self.side_panel_drag_reveal = false;
        }
        self.last_terminal_width = Some(width);
        self.update_side_panel_visibility();
    }

    pub(in crate::tui) fn set_side_panel_visible(&mut self, visible: bool) {
        let was_git_visible = self.git_panel_visible();
        self.side_panel_drag_reveal = false;
        self.side_panel_override = Some(visible);
        self.update_side_panel_visibility();
        self.note_git_panel_visibility(was_git_visible);
        if visible {
            self.ensure_explorer_index_hydration();
        }
    }

    pub(in crate::tui) fn side_panel_auto_hidden(&self) -> bool {
        !self.side_panel_visible && self.side_panel_override.is_none()
    }

    pub(in crate::tui) fn update_side_panel_visibility(&mut self) {
        let was_git_visible = self.git_panel_visible();
        let was_explorer_visible = self.explorer_visible();
        let width = self.last_terminal_width.unwrap_or(u16::MAX);
        self.side_panel_visible = width >= MIN_PANEL_TERMINAL_WIDTH
            && self.side_panel_override.unwrap_or_else(|| {
                self.side_panel_drag_reveal
                    || (self.panel_fits(width) && self.pane_tree.leaf_count() < 5)
            });
        if !self.side_panel_visible {
            if self.focus_pane == FocusPane::Side {
                self.focus_pane = FocusPane::Main;
            }
            self.mouse.resizing_side_panel = false;
            self.mouse.resizing_git_history = false;
            self.layout.side_panel = None;
            self.layout.side_splitter_x = None;
        }
        self.note_git_panel_visibility(was_git_visible);
        if !was_explorer_visible && self.explorer_visible() {
            self.ensure_explorer_index_hydration();
        }
    }

    pub(in crate::tui) fn effective_side_panel_width(&self, total_width: u16) -> u16 {
        if !self.side_panel_visible {
            return 0;
        }
        self.side_panel_width
            .clamp(MIN_SIDE_PANEL_WIDTH, MAX_SIDE_PANEL_WIDTH)
            .min(total_width.saturating_sub(12))
    }

    fn hide_side_panel_after_pane_created(&mut self) {
        if self.pane_tree.leaf_count() >= 5 {
            self.side_panel_drag_reveal = false;
            self.update_side_panel_visibility();
        }
    }

    pub(in crate::tui) fn restore_auto_hidden_side_panel_if_room(&mut self) {
        if self.side_panel_auto_hidden() {
            self.update_side_panel_visibility();
        }
    }

    pub(in crate::tui) fn auto_place_tab_in_new_pane(&mut self, tab_id: u64) -> bool {
        if self.pane_tree.leaf_count() >= self.max_auto_open_panes {
            return false;
        }
        let layouts = self.current_auto_open_layouts();
        let Some(target) = self.largest_auto_open_pane(&layouts) else {
            return false;
        };
        if target.tab_id.is_none() {
            return false;
        }
        let preferred = auto_open_axis(target.area);
        let alternate = alternate_pane_axis(preferred);
        for axis in [preferred, alternate] {
            if pane_can_split(target.area, axis) {
                let new_pane_id = self.next_pane_id;
                self.next_pane_id += 1;
                if let Some(split) = self.pane_tree.split_pane(
                    target.id,
                    axis,
                    new_pane_id,
                    PaneSplitSource::PlaceTab(tab_id),
                ) {
                    self.active_pane_id = split.new_pane_id;
                    self.focus_pane = FocusPane::Main;
                    self.hide_side_panel_after_pane_created();
                    return true;
                }
            }
        }
        false
    }

    pub(in crate::tui) fn current_auto_open_layouts(&self) -> Vec<PaneLayout> {
        self.layout
            .main_content
            .map(|area| pane_layouts(&self.pane_tree, area))
            .unwrap_or_default()
    }

    pub(in crate::tui) fn largest_auto_open_pane(
        &self,
        layouts: &[PaneLayout],
    ) -> Option<PaneLayout> {
        let mut best: Option<(u32, bool, PaneLayout)> = None;
        for pane in layouts.iter().copied() {
            let area = u32::from(pane.area.width) * u32::from(pane.area.height);
            let active = pane.id == self.active_pane_id;
            if best.is_none_or(|(best_area, best_active, _)| {
                area > best_area || (area == best_area && active && !best_active)
            }) {
                best = Some((area, active, pane));
            }
        }
        best.map(|(_, _, pane)| pane)
    }

    pub(in crate::tui) fn split_active_pane_right(&mut self) {
        self.split_active_pane(PaneAxis::Horizontal);
    }

    pub(in crate::tui) fn split_active_pane_down(&mut self) {
        self.split_active_pane(PaneAxis::Vertical);
    }

    pub(in crate::tui) fn split_active_pane(&mut self, axis: PaneAxis) {
        if self.active_pane_tab_id().is_none() {
            self.error_message = Some("no tab to split".to_owned());
            return;
        }
        let Some(area) = self.active_pane_area() else {
            self.error_message = Some("pane layout is not available yet".to_owned());
            return;
        };
        if !pane_can_split(area, axis) {
            self.error_message = Some("pane is too small to split".to_owned());
            return;
        }
        let new_pane_id = self.next_pane_id;
        self.next_pane_id += 1;
        if let Some(split) = self.pane_tree.split_pane(
            self.active_pane_id,
            axis,
            new_pane_id,
            PaneSplitSource::MoveActiveTab,
        ) {
            self.active_pane_id = split.new_pane_id;
            if let Some(id) = self.active_pane_tab_id() {
                self.keep_tab(id);
            }
            self.focus_pane = FocusPane::Main;
            self.hide_side_panel_after_pane_created();
            self.sync_context_from_active_tab();
        }
    }

    pub(in crate::tui) fn close_active_pane(&mut self) {
        if self.return_before(chat_tree::After::Pane) {
            return;
        }
        if self.request_prompt_settings_continuation(PromptSettingsContinuation::ClosePane(
            self.active_pane_id,
        )) {
            return;
        }
        let tab_ids = self
            .pane_tree
            .tab_ids_for_pane(self.active_pane_id)
            .map(|tab_ids| tab_ids.to_vec())
            .unwrap_or_default();
        if tab_ids.is_empty() && self.pane_tree.leaf_count() <= 1 {
            return;
        }
        if let Some(message) = self.close_pane_confirmation_message(&tab_ids) {
            self.confirmation = Some((
                message,
                ConfirmAction::ClosePane {
                    pane_id: self.active_pane_id,
                },
            ));
            return;
        }
        self.force_close_pane(self.active_pane_id);
    }

    pub(in crate::tui) fn remove_tab_from_panes(&mut self, tab_id: u64) {
        let Some(pane_id) = self.pane_tree.pane_for_tab(tab_id) else {
            return;
        };
        let _ = self.pane_tree.remove_tab(tab_id);
        self.collapse_empty_pane(pane_id);
        self.restore_auto_hidden_side_panel_if_room();
    }

    pub(in crate::tui) fn force_close_pane(&mut self, pane_id: u64) {
        let tab_ids = if self.pane_tree.leaf_count() > 1 {
            let Some(removal) = self.pane_tree.remove_pane(pane_id) else {
                return;
            };
            if self.active_pane_id == pane_id || !self.pane_tree.contains_pane(self.active_pane_id)
            {
                self.active_pane_id = removal.next_focus_pane_id;
            }
            removal.removed_tab_ids
        } else {
            let tab_ids = self
                .pane_tree
                .tab_ids_for_pane(pane_id)
                .map(|tab_ids| tab_ids.to_vec())
                .unwrap_or_default();
            self.pane_tree.set_active_tab_for_pane(pane_id, None);
            tab_ids
        };
        for tab_id in tab_ids {
            if self
                .tab_by_id(tab_id)
                .is_some_and(super::close::is_detachable_running_acp_tab)
            {
                continue;
            }
            self.force_remove_tab_by_id(tab_id);
        }
        self.focus_pane = FocusPane::Main;
        self.ensure_active_pane_valid();
        self.restore_auto_hidden_side_panel_if_room();
        self.sync_context_from_active_tab();
    }

    pub(in crate::tui) fn move_tab_to_pane(
        &mut self,
        tab_id: u64,
        target_pane_id: u64,
        insert_at: Option<usize>,
    ) {
        let Some(source_pane_id) = self.pane_tree.pane_for_tab(tab_id) else {
            return;
        };
        let before = self.pane_tree.tab_index_in_pane(source_pane_id, tab_id);
        let adjusted_insert = if source_pane_id == target_pane_id {
            if let (Some(from), Some(to)) = (
                self.pane_tree.tab_index_in_pane(source_pane_id, tab_id),
                insert_at,
            ) {
                Some(if from < to { to.saturating_sub(1) } else { to })
            } else {
                insert_at
            }
        } else {
            insert_at
        };
        if self
            .pane_tree
            .move_tab_to_pane(tab_id, target_pane_id, adjusted_insert)
            .is_none()
        {
            return;
        }
        if source_pane_id != target_pane_id
            || before != self.pane_tree.tab_index_in_pane(target_pane_id, tab_id)
        {
            self.keep_tab(tab_id);
        }
        self.collapse_empty_pane(source_pane_id);
        if self.pane_tree.contains_pane(target_pane_id) {
            self.active_pane_id = target_pane_id;
        }
        self.focus_pane = FocusPane::Main;
        self.restore_auto_hidden_side_panel_if_room();
        self.sync_context_from_active_tab();
    }

    pub(in crate::tui) fn active_pane_area(&self) -> Option<Rect> {
        self.layout
            .pane_hits
            .iter()
            .find(|pane| pane.id == self.active_pane_id)
            .map(|pane| pane.area)
            .or(self.layout.main_content)
    }

    pub(in crate::tui) fn focus_pane(&mut self, pane_id: u64) {
        if self.pane_tree.contains_pane(pane_id) {
            self.active_pane_id = pane_id;
            self.focus_pane = FocusPane::Main;
            self.sync_context_from_active_tab();
        }
    }

    pub(in crate::tui) fn focus_neighbor_pane(&mut self, direction: PaneFocusDirection) {
        let Some(active) = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.id == self.active_pane_id)
            .cloned()
        else {
            return;
        };
        let mut best: Option<(u16, u16, u64)> = None;
        for pane in &self.layout.pane_hits {
            if pane.id == active.id {
                continue;
            }
            let Some((distance, secondary)) =
                pane_direction_score(active.area, pane.area, direction)
            else {
                continue;
            };
            if best.is_none_or(|(best_distance, best_secondary, _)| {
                (distance, secondary) < (best_distance, best_secondary)
            }) {
                best = Some((distance, secondary, pane.id));
            }
        }
        if let Some((_, _, pane_id)) = best {
            self.focus_pane(pane_id);
        }
    }
}
