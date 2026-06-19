#[derive(Debug, Clone)]
pub(in crate::tui) struct ExpandableCardController<K> {
    visible_indices: Vec<usize>,
    selected_key: Option<K>,
    selected_visible_index: usize,
    scroll: usize,
}

impl<K> Default for ExpandableCardController<K> {
    fn default() -> Self {
        Self {
            visible_indices: Vec::new(),
            selected_key: None,
            selected_visible_index: 0,
            scroll: 0,
        }
    }
}

impl<K: Clone + Eq> ExpandableCardController<K> {
    pub(in crate::tui) fn update_visible<T>(
        &mut self,
        items: &[T],
        key: impl Fn(&T) -> K,
        visible: impl Fn(&T) -> bool,
    ) {
        self.visible_indices = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| visible(item).then_some(index))
            .collect();

        let preserved = self.selected_key.as_ref().and_then(|selected_key| {
            self.visible_indices
                .iter()
                .position(|index| key(&items[*index]) == *selected_key)
        });
        self.selected_visible_index = preserved.unwrap_or(0);
        self.selected_key = self
            .visible_indices
            .get(self.selected_visible_index)
            .map(|index| key(&items[*index]));
        if self.visible_indices.is_empty() {
            self.scroll = 0;
        }
    }

    pub(in crate::tui) fn visible_indices(&self) -> &[usize] {
        &self.visible_indices
    }

    pub(in crate::tui) fn select_source_index<T>(
        &mut self,
        items: &[T],
        source_index: usize,
        key: impl Fn(&T) -> K,
    ) -> Option<usize> {
        let requested_key = items.get(source_index).map(&key);
        let selected_visible_index = requested_key.as_ref().and_then(|requested_key| {
            self.visible_indices
                .iter()
                .position(|index| key(&items[*index]) == *requested_key)
        });
        self.selected_visible_index = selected_visible_index.unwrap_or(0);
        let selected = self
            .visible_indices
            .get(self.selected_visible_index)
            .copied();
        self.selected_key = selected.map(|index| key(&items[index]));
        selected
    }

    pub(in crate::tui) fn move_selection<T>(
        &mut self,
        items: &[T],
        delta: isize,
        key: impl Fn(&T) -> K,
    ) -> Option<usize> {
        if self.visible_indices.is_empty() {
            self.selected_key = None;
            self.selected_visible_index = 0;
            self.scroll = 0;
            return None;
        }
        let current = self
            .selected_key
            .as_ref()
            .and_then(|selected_key| {
                self.visible_indices
                    .iter()
                    .position(|index| key(&items[*index]) == *selected_key)
            })
            .unwrap_or_else(|| {
                self.selected_visible_index
                    .min(self.visible_indices.len().saturating_sub(1))
            });
        self.selected_visible_index = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current
                .saturating_add(delta as usize)
                .min(self.visible_indices.len().saturating_sub(1))
        };
        let selected = self.visible_indices[self.selected_visible_index];
        self.selected_key = Some(key(&items[selected]));
        Some(selected)
    }

    pub(in crate::tui) fn set_scroll(&mut self, scroll: usize) {
        self.scroll = scroll;
    }

    pub(in crate::tui) fn scroll(&self) -> usize {
        self.scroll
    }

    pub(in crate::tui) fn source_index_at_row(
        ranges: &[(usize, usize, usize)],
        row: usize,
    ) -> Option<usize> {
        ranges
            .iter()
            .find_map(|(index, start, end)| (*start <= row && row < *end).then_some(*index))
    }

    pub(in crate::tui) fn keep_range_visible(
        scroll: usize,
        viewport_height: usize,
        selected_start: usize,
        selected_end: usize,
    ) -> usize {
        let viewport_height = viewport_height.max(1);
        if selected_end <= scroll {
            return selected_start;
        }
        let viewport_end = scroll.saturating_add(viewport_height);
        if selected_start >= viewport_end {
            if selected_end.saturating_sub(selected_start) >= viewport_height {
                selected_start
            } else {
                selected_end.saturating_sub(viewport_height)
            }
        } else {
            scroll
        }
    }

    #[cfg(test)]
    pub(in crate::tui) fn stack_actions(available_width: u16, inline_width: u16) -> bool {
        available_width < inline_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Card {
        key: &'static str,
        sourced: bool,
    }

    #[test]
    fn filtering_preserves_stable_selection_then_uses_first_visible_card() {
        let cards = [
            Card {
                key: "one",
                sourced: false,
            },
            Card {
                key: "two",
                sourced: true,
            },
            Card {
                key: "three",
                sourced: true,
            },
        ];
        let mut controller = ExpandableCardController::default();
        controller.update_visible(&cards, |card| card.key, |_| true);
        assert_eq!(
            controller.select_source_index(&cards, 2, |card| card.key),
            Some(2)
        );
        controller.update_visible(&cards, |card| card.key, |card| card.sourced);
        assert_eq!(controller.visible_indices(), &[1, 2]);
        assert_eq!(
            controller.move_selection(&cards, -1, |card| card.key),
            Some(1)
        );

        controller.update_visible(&cards, |card| card.key, |card| !card.sourced);
        assert_eq!(controller.visible_indices(), &[0]);
        assert_eq!(
            controller.move_selection(&cards, 0, |card| card.key),
            Some(0)
        );
    }

    #[test]
    fn selected_range_scrolling_hit_testing_and_narrow_layout_are_shared() {
        assert_eq!(
            ExpandableCardController::<usize>::source_index_at_row(&[(4, 0, 2), (9, 3, 7)], 5),
            Some(9)
        );
        assert_eq!(
            ExpandableCardController::<usize>::keep_range_visible(0, 4, 5, 7),
            3
        );
        assert_eq!(
            ExpandableCardController::<usize>::keep_range_visible(5, 4, 2, 4),
            2
        );
        assert!(ExpandableCardController::<usize>::stack_actions(20, 21));
        assert!(!ExpandableCardController::<usize>::stack_actions(21, 21));
    }
}
