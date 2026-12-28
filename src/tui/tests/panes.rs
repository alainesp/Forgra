use super::*;

#[test]
fn pane_layouts_size_by_leaf_count_and_give_remainder_to_second_branch() {
    let mut tree = PaneNode::leaf(1);
    assert!(
        tree.split_pane(1, PaneAxis::Horizontal, 2, PaneSplitSource::PlaceTab(20))
            .is_some()
    );
    assert!(
        tree.split_pane(2, PaneAxis::Horizontal, 3, PaneSplitSource::PlaceTab(30))
            .is_some()
    );

    let layouts = pane_layouts(
        &tree,
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        },
    );

    assert_eq!(layouts.len(), 3);
    assert_eq!(layouts[0].id, 1);
    assert_eq!(layouts[0].area.x, 0);
    assert_eq!(layouts[0].area.width, 33);
    assert_eq!(layouts[1].id, 2);
    assert_eq!(layouts[1].area.x, 33);
    assert_eq!(layouts[1].area.width, 33);
    assert_eq!(layouts[2].id, 3);
    assert_eq!(layouts[2].area.x, 66);
    assert_eq!(layouts[2].area.width, 34);
    assert_eq!(layouts[2].tab_strip.y, layouts[2].area.y.saturating_add(1));
    assert_eq!(layouts[2].tab_strip.x, layouts[2].area.x.saturating_add(1));
    assert_eq!(
        layouts[2].content.y,
        layouts[2]
            .tab_strip
            .y
            .saturating_add(layouts[2].tab_strip.height)
    );
}

#[test]
fn pane_tab_removal_keeps_selection_rule_shared() {
    let mut tree = PaneNode::leaf(1);
    tree.set_active_tab_for_pane(1, Some(10));
    tree.set_active_tab_for_pane(1, Some(20));
    tree.set_active_tab_for_pane(1, Some(30));
    assert_eq!(tree.tab_id_for_pane(1), Some(30));

    assert_eq!(
        tree.remove_tab(20),
        Some(PaneTabRemoval {
            pane_id: 1,
            tab_id: 20,
            was_active: false,
        })
    );
    assert_eq!(tree.tab_ids_for_pane(1).unwrap(), &[10, 30]);
    assert_eq!(tree.tab_id_for_pane(1), Some(30));

    assert_eq!(
        tree.split_pane(1, PaneAxis::Horizontal, 2, PaneSplitSource::MoveActiveTab),
        Some(PaneSplitResult {
            source_pane_id: 1,
            new_pane_id: 2,
            tab_id: 30,
        })
    );
    assert_eq!(tree.tab_ids_for_pane(1).unwrap(), &[10]);
    assert_eq!(tree.tab_id_for_pane(1), Some(10));
    assert_eq!(tree.tab_id_for_pane(2), Some(30));
}
