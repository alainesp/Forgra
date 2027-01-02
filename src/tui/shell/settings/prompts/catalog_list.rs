use super::*;

pub(super) const PROMPT_GROUP_ORDER: &[&str] = &[
    "Plan & Build",
    "Ask & Interactive",
    "Codebase & Batch",
    "Automation",
    "Rework & Recovery",
    "System & Transport",
];

pub(super) const PLAN_AND_BUILD_ORDER: &[&str] = &[
    "shared.plan",
    "workflow.plan_implement_review.difficulty_numeric",
    "workflow.plan_implement_review.labeling",
    "workflow.plan_implement_review.replan",
    "workflow.plan_implement_review.implement",
    "workflow.plan_implement_review.refactor",
    "workflow.plan_implement_review.review_v3",
    "workflow.plan_implement_review.integration",
    "shared.commit_message",
];

pub(super) const ASK_AND_INTERACTIVE_ORDER: &[&str] = &[
    "workflow.ask.ask",
    "tui.interactive.review",
    "tui.question.explain",
    "tui.task.why",
    "tui.ui_preview",
    "tui.plan_visual_summary",
];

pub(super) const CODEBASE_AND_BATCH_ORDER: &[&str] = &[
    "workflow.__suggest_features.suggest_features",
    "workflow.__audit_codebase_modules.audit_codebase_modules",
    "workflow.__audit_codebase_prompt.audit_codebase_prompt",
    "workflow.__audit_codebase_summary.audit_codebase_summary",
    "workflow.__for_each_items.extract_items",
    "tui.for_each.item",
];

pub(super) const REWORK_AND_RECOVERY_ORDER: &[&str] = &[
    "callsite.task.plan_revision",
    "callsite.task.question_answers",
    "callsite.task.tests_rework",
    "callsite.task.review_rework",
    "callsite.task.retry_feedback",
    "callsite.task.implementation_retry",
    "shared.validation_repair",
    "shared.conflict_resolution",
];

pub(super) const SYSTEM_AND_TRANSPORT_ORDER: &[&str] = &[
    "context.remote_tracker",
    "tui.onboarding.project_detection",
    "tui.onboarding.test_command_repair",
    "transport.skill",
    "transport.image_attachments",
    "tui.image_only_fallback",
    "transport.idle_recovery",
];

pub(super) fn prompt_group_description(category: &str) -> &'static str {
    match category {
        "Plan & Build" => {
            "Core workflow prompts from planning and difficulty scoring through implementation, refactoring, review, subtask integration, and commit messages."
        }
        "Ask & Interactive" => {
            "Read-only answers, interactive /review chats, question explanations, failure investigations, and visual UI previews."
        }
        "Codebase & Batch" => {
            "Multi-step repository analysis and batch helpers powering /suggest-features, /audit-codebase, and /for-each."
        }
        "Automation" => {
            "Action prompts for configured automation rules stored in .forgra/config.json."
        }
        "Rework & Recovery" => {
            "Retry, rework, output-repair, and conflict-resolution prompts used when a step or delivery needs another pass."
        }
        "System & Transport" => {
            "Low-level framing, onboarding detection, and harness transport envelopes. Many enforce critical security or protocol invariants."
        }
        "Orphaned" => {
            "Preserved overrides in .forgra/prompts.json whose IDs no longer match any compiled definition. Displayed read-only."
        }
        _ => "Custom prompt category.",
    }
}

pub(super) fn prompt_runtime_order(category: &str) -> &'static [&'static str] {
    match category {
        "Plan & Build" => PLAN_AND_BUILD_ORDER,
        "Ask & Interactive" => ASK_AND_INTERACTIVE_ORDER,
        "Codebase & Batch" => CODEBASE_AND_BATCH_ORDER,
        "Rework & Recovery" => REWORK_AND_RECOVERY_ORDER,
        "System & Transport" => SYSTEM_AND_TRANSPORT_ORDER,
        _ => &[],
    }
}

pub(super) fn prompt_entry_is_customized(entry: &PromptFamilyEntry) -> bool {
    entry.mixed
        || matches!(
            entry.status,
            PromptEntryStatus::Modified
                | PromptEntryStatus::Drifted
                | PromptEntryStatus::InvalidFallback
                | PromptEntryStatus::Orphaned
        )
}

pub(super) fn prompt_entry_is_resettable_override(entry: &PromptFamilyEntry) -> bool {
    let Some(definition) = entry.definition.as_ref() else {
        return false;
    };
    if definition.configured {
        return false;
    }
    entry.mixed
        || matches!(
            entry.status,
            PromptEntryStatus::Modified
                | PromptEntryStatus::Drifted
                | PromptEntryStatus::InvalidFallback
        )
        || entry
            .members
            .iter()
            .any(|member| member.entry.override_value.is_some())
}

pub(super) fn prompt_entry_needs_attention(entry: &PromptFamilyEntry) -> bool {
    entry.mixed
        || matches!(
            entry.status,
            PromptEntryStatus::Drifted
                | PromptEntryStatus::InvalidFallback
                | PromptEntryStatus::Orphaned
        )
}

#[derive(Debug, Clone)]
pub(super) struct PromptPresentationGroup {
    pub(super) category: String,
    pub(super) entries: Vec<(PromptFamilyRowId, PromptFamilyEntry)>,
    pub(super) customized: usize,
    pub(super) resettable: usize,
    pub(super) attention: usize,
}

#[derive(Debug, Clone)]
pub(super) enum PromptVisibleRow {
    Group {
        group_index: usize,
        category: String,
        expanded: bool,
    },
    Entry {
        group_index: usize,
        entry_index: usize,
        row_id: PromptFamilyRowId,
    },
}

impl PromptVisibleRow {
    pub(super) fn to_list_item(&self) -> PromptListItem {
        match self {
            Self::Group { category, .. } => PromptListItem::Group(category.clone()),
            Self::Entry { row_id, .. } => PromptListItem::Entry(row_id.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct PromptPresentation {
    pub(super) groups: Vec<PromptPresentationGroup>,
    pub(super) visible_rows: Vec<PromptVisibleRow>,
    pub(super) total_catalog_entries: usize,
    pub(super) total_customized_entries: usize,
}

impl PromptPresentation {
    pub(super) fn build(
        all_entries: Vec<(PromptFamilyRowId, PromptFamilyEntry)>,
        filter: &str,
        filter_mode: PromptFilterMode,
        collapsed_groups: &BTreeSet<String>,
        unsaved_row_id: Option<&PromptFamilyRowId>,
    ) -> Self {
        let query = filter.trim().to_lowercase();
        let auto_expand = !query.is_empty() || filter_mode == PromptFilterMode::Customized;

        let total_catalog_entries = all_entries.len();
        let total_customized_entries = all_entries
            .iter()
            .filter(|(id, entry)| {
                prompt_entry_is_customized(entry) || unsaved_row_id.is_some_and(|u| u == id)
            })
            .count();

        let filtered = all_entries
            .into_iter()
            .filter(|(id, entry)| {
                if filter_mode == PromptFilterMode::Customized
                    && !prompt_entry_is_customized(entry)
                    && unsaved_row_id != Some(id)
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                entry_matches_query(id, entry, &query)
            })
            .collect::<Vec<_>>();

        let mut groups: Vec<PromptPresentationGroup> = Vec::new();
        for (id, entry) in filtered {
            let category = entry
                .definition
                .as_ref()
                .map(|definition| definition.category.clone())
                .unwrap_or_else(|| "Orphaned".to_owned());
            if let Some(group) = groups.iter_mut().find(|group| group.category == category) {
                group.entries.push((id, entry));
            } else {
                groups.push(PromptPresentationGroup {
                    category,
                    entries: vec![(id, entry)],
                    customized: 0,
                    resettable: 0,
                    attention: 0,
                });
            }
        }
        groups.sort_by(|left, right| prompt_category_cmp(&left.category, &right.category));
        for group in &mut groups {
            group.entries.sort_by(|(left_id, left), (right_id, right)| {
                prompt_entry_cmp(&group.category, left_id, left, right_id, right)
            });
            group.customized = group
                .entries
                .iter()
                .filter(|(id, entry)| {
                    prompt_entry_is_customized(entry) || unsaved_row_id.is_some_and(|u| u == id)
                })
                .count();
            group.resettable = group
                .entries
                .iter()
                .filter(|(_, entry)| prompt_entry_is_resettable_override(entry))
                .count();
            group.attention = group
                .entries
                .iter()
                .filter(|(_, entry)| prompt_entry_needs_attention(entry))
                .count();
        }

        let mut visible_rows = Vec::new();
        for (group_index, group) in groups.iter().enumerate() {
            let expanded = auto_expand || !collapsed_groups.contains(&group.category);
            visible_rows.push(PromptVisibleRow::Group {
                group_index,
                category: group.category.clone(),
                expanded,
            });
            if expanded {
                for (entry_index, (row_id, _)) in group.entries.iter().enumerate() {
                    visible_rows.push(PromptVisibleRow::Entry {
                        group_index,
                        entry_index,
                        row_id: row_id.clone(),
                    });
                }
            }
        }

        Self {
            groups,
            visible_rows,
            total_catalog_entries,
            total_customized_entries,
        }
    }

    pub(super) fn entry(&self, row_id: &PromptFamilyRowId) -> Option<&PromptFamilyEntry> {
        self.groups
            .iter()
            .flat_map(|group| group.entries.iter())
            .find_map(|(id, entry)| (id == row_id).then_some(entry))
    }

    pub(super) fn group(&self, category: &str) -> Option<&PromptPresentationGroup> {
        self.groups.iter().find(|group| group.category == category)
    }

    pub(super) fn group_for_entry(&self, row_id: &PromptFamilyRowId) -> Option<&str> {
        self.groups.iter().find_map(|group| {
            group
                .entries
                .iter()
                .any(|(id, _)| id == row_id)
                .then_some(group.category.as_str())
        })
    }

    pub(super) fn first_visible_entry_row_id(&self) -> Option<PromptFamilyRowId> {
        self.visible_rows.iter().find_map(|row| match row {
            PromptVisibleRow::Entry { row_id, .. } => Some(row_id.clone()),
            PromptVisibleRow::Group { .. } => None,
        })
    }

    pub(super) fn visible_index_for_item(&self, item: Option<&PromptListItem>) -> Option<usize> {
        let item = item?;
        self.visible_rows
            .iter()
            .position(|row| &row.to_list_item() == item)
    }

    pub(super) fn max_scroll(&self, height: u16) -> usize {
        self.visible_rows.len().saturating_sub(usize::from(height))
    }
}

fn entry_matches_query(id: &PromptFamilyRowId, entry: &PromptFamilyEntry, query: &str) -> bool {
    if id.persisted_id().to_lowercase().contains(query) {
        return true;
    }
    let Some(definition) = entry.definition.as_ref() else {
        return "orphaned".contains(query);
    };
    definition.title.to_lowercase().contains(query)
        || definition.category.to_lowercase().contains(query)
        || definition.description.to_lowercase().contains(query)
        || definition
            .call_sites
            .iter()
            .any(|site| site.to_lowercase().contains(query))
        || entry.members.iter().any(|member| {
            member.definition.id.to_lowercase().contains(query)
                || member.definition.title.to_lowercase().contains(query)
                || member.definition.category.to_lowercase().contains(query)
                || member.definition.description.to_lowercase().contains(query)
                || member
                    .definition
                    .call_sites
                    .iter()
                    .any(|site| site.to_lowercase().contains(query))
        })
}

pub(super) fn prompt_category_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let key = |category: &str| {
        if category == "Orphaned" {
            (2_usize, usize::MAX)
        } else if let Some(rank) = PROMPT_GROUP_ORDER
            .iter()
            .position(|known| *known == category)
        {
            (0, rank)
        } else {
            (1, 0)
        }
    };
    key(left).cmp(&key(right)).then_with(|| {
        left.to_lowercase()
            .cmp(&right.to_lowercase())
            .then_with(|| left.cmp(right))
    })
}

pub(super) fn prompt_entry_cmp(
    category: &str,
    left_id: &PromptFamilyRowId,
    left: &PromptFamilyEntry,
    right_id: &PromptFamilyRowId,
    right: &PromptFamilyEntry,
) -> std::cmp::Ordering {
    let order = prompt_runtime_order(category);
    let rank = |id: &PromptFamilyRowId| {
        order
            .iter()
            .position(|ranked_id| *ranked_id == id.persisted_id())
    };
    match (rank(left_id), rank(right_id)) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => prompt_entry_title(left)
            .to_lowercase()
            .cmp(&prompt_entry_title(right).to_lowercase())
            .then_with(|| prompt_entry_title(left).cmp(prompt_entry_title(right)))
            .then_with(|| left_id.persisted_id().cmp(right_id.persisted_id())),
    }
}

pub(super) fn prompt_entry_title(entry: &PromptFamilyEntry) -> &str {
    entry
        .definition
        .as_ref()
        .map(|definition| definition.title.as_str())
        .unwrap_or("Orphaned override")
}

impl TuiApp {
    pub(super) fn render_prompt_catalog_list(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
        presentation: &PromptPresentation,
    ) {
        let list_focused =
            pane_focused && self.settings.prompts.region == PromptSettingsRegion::List;
        let block = focused_panel_block("Catalog", list_focused, self.palette);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let search_row = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        };
        self.render_prompt_search_bar(frame, search_row, pane_id, tab_id);

        if inner.height < 2 {
            return;
        }
        let chips_row = Rect {
            x: inner.x,
            y: inner.y.saturating_add(1),
            width: inner.width,
            height: 1,
        };
        self.render_prompt_filter_chips(frame, chips_row, pane_id, tab_id, presentation);

        let mut list_top = inner.y.saturating_add(2);
        if inner.height >= 5 {
            let divider_area = Rect {
                x: inner.x,
                y: list_top,
                width: inner.width,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(render::horizontal_rule_line(
                    divider_area.width,
                    self.palette,
                    self.icon_mode,
                )),
                divider_area,
            );
            list_top = list_top.saturating_add(1);
        }

        let list_area = Rect {
            x: inner.x,
            y: list_top,
            width: inner.width,
            height: inner.bottom().saturating_sub(list_top),
        };
        if list_area.height == 0 {
            return;
        }
        self.push_prompt_hit(pane_id, tab_id, list_area, PromptHitKind::ListViewport);

        if presentation.visible_rows.is_empty() {
            let empty_msg = if self.settings.prompts.filter_mode == PromptFilterMode::Customized
                && self.settings.prompts.filter.trim().is_empty()
            {
                "No customized prompts."
            } else {
                "No matching prompts."
            };
            frame.render_widget(
                Paragraph::new(Line::styled(empty_msg, self.palette.muted_style())),
                list_area,
            );
            return;
        }

        let max_scroll = presentation.max_scroll(list_area.height);
        self.settings.prompts.list_scroll = self.settings.prompts.list_scroll.min(max_scroll);
        let scroll = self.settings.prompts.list_scroll;
        let selected_item = self.settings.prompts.selected_item.clone();
        let dirty_row_id = self
            .settings
            .prompts
            .dirty()
            .then(|| self.settings.prompts.selected_entry_row_id().cloned())
            .flatten();

        let mut rendered_lines = Vec::with_capacity(usize::from(list_area.height));
        for (offset, visible_index) in (scroll..presentation.visible_rows.len())
            .take(usize::from(list_area.height))
            .enumerate()
        {
            let row = &presentation.visible_rows[visible_index];
            let is_selected = selected_item.as_ref() == Some(&row.to_list_item());
            let row_rect = Rect {
                x: list_area.x,
                y: list_area.y.saturating_add(offset as u16),
                width: list_area.width,
                height: 1,
            };
            match row {
                PromptVisibleRow::Group {
                    group_index,
                    category,
                    expanded,
                } => {
                    let group = &presentation.groups[*group_index];
                    let chevron = match (*expanded, self.icon_mode == IconMode::Ascii) {
                        (true, false) => "▾",
                        (false, false) => "▸",
                        (true, true) => "v",
                        (false, true) => ">",
                    };
                    let count_suffix = if group.customized > 0 {
                        format!(" ({} · {} mod)", group.entries.len(), group.customized)
                    } else {
                        format!(" ({})", group.entries.len())
                    };
                    let label = format!("{chevron} {category}{count_suffix}");
                    let fitted = pad_display_width(
                        &truncate_display_width(&label, usize::from(list_area.width)),
                        usize::from(list_area.width),
                    );
                    let style = if is_selected {
                        self.palette.selection_style()
                    } else {
                        Style::default()
                            .fg(self.palette.accent)
                            .add_modifier(Modifier::BOLD)
                    };
                    rendered_lines.push(Line::styled(fitted, style));
                    self.push_prompt_hit(
                        pane_id,
                        tab_id,
                        row_rect,
                        PromptHitKind::GroupHeader(visible_index),
                    );
                }
                PromptVisibleRow::Entry {
                    group_index,
                    entry_index,
                    row_id,
                } => {
                    let (_, entry) = &presentation.groups[*group_index].entries[*entry_index];
                    let is_unsaved = dirty_row_id.as_ref() == Some(row_id);
                    let line = self.render_prompt_list_entry_line(
                        entry,
                        is_selected,
                        is_unsaved,
                        list_area.width,
                    );
                    rendered_lines.push(line);
                    self.push_prompt_hit(
                        pane_id,
                        tab_id,
                        row_rect,
                        PromptHitKind::PromptRow(visible_index),
                    );
                }
            }
        }
        frame.render_widget(Paragraph::new(rendered_lines), list_area);
    }

    fn render_prompt_search_bar(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) {
        let editing = self.settings.prompts.search_editing;
        let has_query = !self.settings.prompts.filter.is_empty();
        let clear_label = if self.icon_mode == IconMode::Ascii {
            "[x]"
        } else {
            "[×]"
        };
        let clear_width = if has_query && area.width >= 6 {
            display_width(clear_label) as u16
        } else {
            0
        };
        let search_width =
            area.width
                .saturating_sub(if clear_width > 0 { clear_width + 1 } else { 0 });

        let mut spans = Vec::new();
        let prefix_style = if editing {
            Style::default()
                .fg(self.palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            self.palette.muted_style()
        };
        spans.push(Span::styled("/ ", prefix_style));

        let text_budget = usize::from(search_width.saturating_sub(2));
        if editing {
            let text = format!("{}_", self.settings.prompts.filter);
            let shown = tail_display_width(&text, text_budget);
            spans.push(Span::styled(shown, self.palette.text_style()));
        } else if has_query {
            let shown = truncate_display_width(&self.settings.prompts.filter, text_budget);
            spans.push(Span::styled(shown, self.palette.text_style()));
        } else {
            let placeholder = if self.icon_mode == IconMode::Ascii {
                "Search..."
            } else {
                "Search…"
            };
            let shown = truncate_display_width(placeholder, text_budget);
            spans.push(Span::styled(shown, self.palette.muted_style()));
        }

        let used = spans_width(&spans);
        if clear_width > 0 {
            let pad = area.width.saturating_sub(used.saturating_add(clear_width));
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(usize::from(pad))));
            }
            spans.push(Span::styled(clear_label, self.palette.muted_style()));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x: area.right().saturating_sub(clear_width),
                    y: area.y,
                    width: clear_width,
                    height: 1,
                },
                PromptHitKind::SearchClear,
            );
        }
        self.push_prompt_hit(
            pane_id,
            tab_id,
            Rect {
                x: area.x,
                y: area.y,
                width: search_width,
                height: 1,
            },
            PromptHitKind::Search,
        );
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_prompt_filter_chips(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        presentation: &PromptPresentation,
    ) {
        let all_label = format!(" All ({}) ", presentation.total_catalog_entries);
        let custom_label = format!(" Customized ({}) ", presentation.total_customized_entries);
        let custom_compact = format!(" Mod ({}) ", presentation.total_customized_entries);
        let chosen_custom = if display_width(&all_label) + 1 + display_width(&custom_label)
            <= usize::from(area.width)
        {
            custom_label
        } else {
            custom_compact
        };

        let all_active = self.settings.prompts.filter_mode == PromptFilterMode::All;
        let custom_active = self.settings.prompts.filter_mode == PromptFilterMode::Customized;

        let all_style = if all_active {
            self.palette.selection_style()
        } else {
            self.palette.muted_style()
        };
        let custom_style = if custom_active {
            self.palette.selection_style()
        } else if presentation.total_customized_entries > 0 {
            Style::default().fg(self.palette.accent)
        } else {
            self.palette.muted_style()
        };

        let mut spans = Vec::new();
        let mut x = area.x;
        for (index, (label, style, mode)) in [
            (all_label, all_style, PromptFilterMode::All),
            (chosen_custom, custom_style, PromptFilterMode::Customized),
        ]
        .into_iter()
        .enumerate()
        {
            if index > 0 {
                if x.saturating_add(1) >= area.right() {
                    break;
                }
                spans.push(Span::raw(" "));
                x = x.saturating_add(1);
            }
            let remaining = usize::from(area.right().saturating_sub(x));
            if remaining == 0 {
                break;
            }
            let fitted = truncate_display_width(&label, remaining);
            let width = display_width(&fitted).min(usize::from(u16::MAX)) as u16;
            spans.push(Span::styled(fitted, style));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x,
                    y: area.y,
                    width,
                    height: 1,
                },
                PromptHitKind::FilterChip(mode),
            );
            x = x.saturating_add(width);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_prompt_list_entry_line(
        &self,
        entry: &PromptFamilyEntry,
        selected: bool,
        unsaved: bool,
        width: u16,
    ) -> Line<'static> {
        let total_width = usize::from(width);
        if total_width == 0 {
            return Line::default();
        }
        let title = prompt_entry_title(entry);
        let prefix = if unsaved {
            if self.icon_mode == IconMode::Ascii {
                "* "
            } else {
                "● "
            }
        } else {
            "  "
        };
        let prefix_style = if selected {
            self.palette.selection_style()
        } else if unsaved {
            Style::default()
                .fg(self.palette.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            self.palette.text_style()
        };

        let mut badges: Vec<(String, Style)> = Vec::new();
        if let Some((label, style)) = prompt_row_status_badge(entry, unsaved, self.palette) {
            badges.push((label.to_owned(), style));
        }
        if entry
            .definition
            .as_ref()
            .is_some_and(|def| def.risk_level == PromptRiskLevel::Critical)
        {
            badges.push((
                "Crit".to_owned(),
                Style::default()
                    .fg(self.palette.error)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if entry.members.len() > 1 {
            let mult = if self.icon_mode == IconMode::Ascii {
                format!("{}x", entry.members.len())
            } else {
                format!("{}×", entry.members.len())
            };
            badges.push((mult, self.palette.muted_style()));
        }

        let badge_width: usize = badges
            .iter()
            .map(|(text, _)| display_width(text))
            .sum::<usize>()
            .saturating_add(badges.len().saturating_sub(1));
        let min_title_budget = 6_usize;
        let show_badges = !badges.is_empty() && badge_width + 2 + min_title_budget <= total_width;
        let right_reserved = if show_badges { badge_width + 1 } else { 0 };
        let left_budget = total_width.saturating_sub(right_reserved);
        let title_budget = left_budget.saturating_sub(display_width(prefix));
        let fitted_title = truncate_with_ellipsis(title, title_budget, self.icon_mode);

        let title_style = if selected {
            self.palette.selection_style()
        } else if entry.definition.is_none() {
            Style::default().fg(self.palette.error)
        } else {
            self.palette.text_style()
        };

        let mut spans = vec![
            Span::styled(prefix, prefix_style),
            Span::styled(fitted_title.clone(), title_style),
        ];
        let left_used = display_width(prefix).saturating_add(display_width(&fitted_title));
        if show_badges {
            let gap = total_width.saturating_sub(left_used.saturating_add(badge_width));
            let gap_style = if selected {
                self.palette.selection_style()
            } else {
                Style::default()
            };
            if gap > 0 {
                spans.push(Span::styled(" ".repeat(gap), gap_style));
            }
            for (index, (text, style)) in badges.into_iter().enumerate() {
                if index > 0 {
                    spans.push(Span::styled(" ", gap_style));
                }
                let final_style = if selected {
                    self.palette.selection_style()
                } else {
                    style
                };
                spans.push(Span::styled(text, final_style));
            }
        } else if left_used < total_width {
            let pad_style = if selected {
                self.palette.selection_style()
            } else {
                Style::default()
            };
            spans.push(Span::styled(
                " ".repeat(total_width.saturating_sub(left_used)),
                pad_style,
            ));
        }

        Line::from(spans)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_prompt_group_overview(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
        category: &str,
        presentation: &PromptPresentation,
    ) {
        let focused = pane_focused && self.settings.prompts.region != PromptSettingsRegion::List;
        let block = focused_panel_block("Group Overview", focused, self.palette);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let Some(group) = presentation.group(category) else {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "No prompts in this group.",
                    self.palette.muted_style(),
                )),
                inner,
            );
            return;
        };

        let auto_expanded = self.settings.prompts.auto_expand_groups();
        let is_expanded =
            auto_expanded || !self.settings.prompts.collapsed_groups.contains(category);

        // Row 0: Group title + action buttons
        let header_row = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        };
        let mut actions: Vec<(&'static str, PromptHeaderAction, Style)> = Vec::new();
        if !auto_expanded {
            actions.push((
                if is_expanded {
                    "[Collapse]"
                } else {
                    "[Expand]"
                },
                PromptHeaderAction::ToggleSelectedGroup,
                self.palette.muted_style(),
            ));
        }
        if group.resettable > 0 && self.owns_workspace() {
            actions.push((
                "[Reset group]",
                PromptHeaderAction::ResetSelectedGroup,
                Style::default()
                    .fg(self.palette.warning)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let actions_width: usize = actions
            .iter()
            .map(|(label, _, _)| display_width(label))
            .sum::<usize>()
            .saturating_add(actions.len().saturating_sub(1));
        let title_budget = usize::from(header_row.width).saturating_sub(if actions_width > 0 {
            actions_width + 2
        } else {
            0
        });
        let title = truncate_with_ellipsis(category, title_budget, self.icon_mode);
        let title_len = display_width(&title);
        let mut header_spans = vec![Span::styled(
            title,
            Style::default()
                .fg(self.palette.accent)
                .add_modifier(Modifier::BOLD),
        )];
        if !actions.is_empty() && title_len + 1 + actions_width <= usize::from(header_row.width) {
            let pad = usize::from(header_row.width).saturating_sub(title_len + actions_width);
            header_spans.push(Span::raw(" ".repeat(pad)));
            let mut x = header_row.x.saturating_add((title_len + pad) as u16);
            for (index, (label, action, style)) in actions.into_iter().enumerate() {
                if index > 0 {
                    header_spans.push(Span::raw(" "));
                    x = x.saturating_add(1);
                }
                let width = display_width(label) as u16;
                header_spans.push(Span::styled(label, style));
                self.push_prompt_hit(
                    pane_id,
                    tab_id,
                    Rect {
                        x,
                        y: header_row.y,
                        width,
                        height: 1,
                    },
                    PromptHitKind::HeaderAction(action),
                );
                x = x.saturating_add(width);
            }
        }
        frame.render_widget(Paragraph::new(Line::from(header_spans)), header_row);

        let body_area = Rect {
            x: inner.x,
            y: inner.y.saturating_add(1),
            width: inner.width,
            height: inner.height.saturating_sub(1),
        };
        if body_area.height == 0 {
            return;
        }

        let mut lines: Vec<Line<'static>> = Vec::new();
        for wrapped in soft_wrap_line(
            &Line::styled(
                prompt_group_description(category),
                self.palette.muted_style(),
            ),
            body_area.width,
        ) {
            lines.push(wrapped);
        }

        let mut summary_spans = vec![
            Span::styled(
                format!(
                    "{} prompt{}",
                    group.entries.len(),
                    if group.entries.len() == 1 { "" } else { "s" }
                ),
                self.palette.text_style(),
            ),
            Span::styled(" · ", self.palette.muted_style()),
            Span::styled(
                format!("{} customized", group.customized),
                if group.customized > 0 {
                    Style::default().fg(self.palette.success)
                } else {
                    self.palette.muted_style()
                },
            ),
        ];
        if group.attention > 0 {
            summary_spans.push(Span::styled(" · ", self.palette.muted_style()));
            summary_spans.push(Span::styled(
                format!("{} need attention", group.attention),
                Style::default()
                    .fg(self.palette.warning)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        lines.push(Line::from(summary_spans));
        lines.push(render::horizontal_rule_line(
            body_area.width,
            self.palette,
            self.icon_mode,
        ));

        for (row_id, entry) in &group.entries {
            let mut item_spans = vec![Span::styled(
                prompt_entry_title(entry).to_owned(),
                self.palette.text_style().add_modifier(Modifier::BOLD),
            )];
            if let Some((badge, style)) = prompt_row_status_badge(entry, false, self.palette) {
                item_spans.push(Span::raw("  "));
                item_spans.push(Span::styled(badge, style));
            }
            if let Some(def) = entry.definition.as_ref()
                && def.risk_level != PromptRiskLevel::Low
            {
                item_spans.push(Span::raw("  "));
                item_spans.push(Span::styled(
                    if def.risk_level == PromptRiskLevel::Critical {
                        "Critical"
                    } else {
                        "Elevated"
                    },
                    prompt_risk_style(def.risk_level, self.palette),
                ));
            }
            if entry.members.len() > 1 {
                item_spans.push(Span::styled(
                    format!("  {} uses", entry.members.len()),
                    self.palette.muted_style(),
                ));
            }
            lines.push(Line::from(item_spans));

            let desc = entry
                .definition
                .as_ref()
                .map(|def| def.description.as_str())
                .unwrap_or(row_id.persisted_id());
            let desc_line = Line::styled(format!("  {desc}"), self.palette.muted_style());
            lines.extend(soft_wrap_line(&desc_line, body_area.width));
            lines.push(Line::default());
        }

        let max_scroll = lines.len().saturating_sub(usize::from(body_area.height));
        self.settings.prompts.group_overview_scroll =
            self.settings.prompts.group_overview_scroll.min(max_scroll);
        let visible = lines
            .into_iter()
            .skip(self.settings.prompts.group_overview_scroll)
            .take(usize::from(body_area.height))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(visible), body_area);
        self.push_prompt_hit(pane_id, tab_id, body_area, PromptHitKind::ReferenceViewport);
    }
}

pub(super) fn prompt_row_status_badge(
    entry: &PromptFamilyEntry,
    unsaved: bool,
    palette: ThemePalette,
) -> Option<(&'static str, Style)> {
    if unsaved {
        return Some((
            "Unsaved",
            Style::default()
                .fg(palette.warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if entry.mixed {
        return Some((
            "Mixed",
            Style::default()
                .fg(palette.warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    match entry.status {
        PromptEntryStatus::Default => None,
        PromptEntryStatus::Modified => Some(("Mod", Style::default().fg(palette.success))),
        PromptEntryStatus::Drifted => Some(("Drifted", Style::default().fg(palette.warning))),
        PromptEntryStatus::InvalidFallback => Some((
            "Invalid",
            Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD),
        )),
        PromptEntryStatus::Configured => Some(("Auto", Style::default().fg(palette.accent))),
        PromptEntryStatus::Orphaned => Some(("Orphan", Style::default().fg(palette.error))),
    }
}

pub(super) fn prompt_risk_style(risk: PromptRiskLevel, palette: ThemePalette) -> Style {
    match risk {
        PromptRiskLevel::Low => palette.muted_style(),
        PromptRiskLevel::Elevated => Style::default().fg(palette.warning),
        PromptRiskLevel::Critical => Style::default()
            .fg(palette.error)
            .add_modifier(Modifier::BOLD),
    }
}

pub(super) fn truncate_with_ellipsis(text: &str, max_width: usize, icon_mode: IconMode) -> String {
    if display_width(text) <= max_width {
        return text.to_owned();
    }
    let ellipsis = if icon_mode == IconMode::Ascii {
        "..."
    } else {
        "…"
    };
    let ellipsis_width = display_width(ellipsis);
    if max_width <= ellipsis_width {
        return truncate_display_width(text, max_width);
    }
    let head = truncate_display_width(text, max_width.saturating_sub(ellipsis_width));
    format!("{head}{ellipsis}")
}

fn tail_display_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_owned();
    }
    let mut kept = Vec::new();
    let mut width = 0_usize;
    for grapheme in UnicodeSegmentation::graphemes(text, true).rev() {
        let g_width = UnicodeWidthStr::width(grapheme);
        if width + g_width > max_width {
            break;
        }
        width += g_width;
        kept.push(grapheme);
    }
    kept.reverse();
    kept.concat()
}
