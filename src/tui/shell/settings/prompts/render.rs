use super::*;

pub(super) const PROMPT_MEDIUM_MIN_WIDTH: u16 = 84;
pub(super) const PROMPT_MEDIUM_MIN_HEIGHT: u16 = 12;
pub(super) const PROMPT_WIDE_MIN_WIDTH: u16 = 148;
pub(super) const PROMPT_WIDE_MIN_HEIGHT: u16 = 14;

#[derive(Debug, Clone)]
pub(super) struct PromptTabSpec {
    pub(super) full: String,
    pub(super) compact: String,
    pub(super) single: String,
    pub(super) active: bool,
    pub(super) kind: PromptHitKind,
}

pub(super) fn horizontal_rule_line(
    width: u16,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> Line<'static> {
    let rule = if icon_mode == IconMode::Ascii {
        "-"
    } else {
        "─"
    };
    Line::styled(rule.repeat(usize::from(width)), palette.border_style())
}

pub(super) fn prompt_layout_mode_for(width: u16, height: u16) -> PromptLayoutMode {
    if width >= PROMPT_WIDE_MIN_WIDTH && height >= PROMPT_WIDE_MIN_HEIGHT {
        PromptLayoutMode::Wide
    } else if width >= PROMPT_MEDIUM_MIN_WIDTH && height >= PROMPT_MEDIUM_MIN_HEIGHT {
        PromptLayoutMode::Medium
    } else {
        PromptLayoutMode::Narrow
    }
}

pub(super) fn prompt_tab_labels(width: u16, tabs: &[PromptTabSpec]) -> (Vec<&str>, usize) {
    let candidates = [
        (
            tabs.iter().map(|tab| tab.full.as_str()).collect::<Vec<_>>(),
            2_usize,
        ),
        (
            tabs.iter()
                .map(|tab| tab.compact.as_str())
                .collect::<Vec<_>>(),
            1_usize,
        ),
        (
            tabs.iter()
                .map(|tab| tab.single.as_str())
                .collect::<Vec<_>>(),
            1_usize,
        ),
        (
            tabs.iter()
                .map(|tab| tab.single.as_str())
                .collect::<Vec<_>>(),
            0_usize,
        ),
    ];
    candidates
        .into_iter()
        .find(|(labels, gap)| {
            labels
                .iter()
                .map(|label| display_width(label))
                .sum::<usize>()
                .saturating_add((*gap).saturating_mul(labels.len().saturating_sub(1)))
                <= usize::from(width)
        })
        .unwrap_or_else(|| {
            (
                tabs.iter()
                    .map(|tab| tab.single.as_str())
                    .collect::<Vec<_>>(),
                0_usize,
            )
        })
}

impl TuiApp {
    pub(in crate::tui) fn render_settings_navigation(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) {
        self.render_prompt_settings_navigation(
            frame,
            area,
            PROMPT_MEDIUM_MIN_HEIGHT,
            pane_id,
            tab_id,
        );
    }

    pub(in crate::tui) fn render_prompt_settings_navigation(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        content_height: u16,
        pane_id: u64,
        tab_id: u64,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let page_tabs = vec![
            PromptTabSpec {
                full: "General [g]".to_owned(),
                compact: "Gen".to_owned(),
                single: "G".to_owned(),
                active: self.settings.page == SettingsPage::General,
                kind: PromptHitKind::Page(SettingsPage::General),
            },
            PromptTabSpec {
                full: "Git & GitHub [h]".to_owned(),
                compact: "Git".to_owned(),
                single: "H".to_owned(),
                active: self.settings.page == SettingsPage::GitHub,
                kind: PromptHitKind::Page(SettingsPage::GitHub),
            },
            PromptTabSpec {
                full: "Prompts [p]".to_owned(),
                compact: "Prm".to_owned(),
                single: "P".to_owned(),
                active: self.settings.page == SettingsPage::Prompts,
                kind: PromptHitKind::Page(SettingsPage::Prompts),
            },
        ];

        let narrow_prompts = self.settings.page == SettingsPage::Prompts
            && prompt_layout_mode_for(area.width, content_height) == PromptLayoutMode::Narrow;
        if narrow_prompts {
            let in_catalog = self.settings.prompts.region == PromptSettingsRegion::List;
            let region_tabs = vec![
                PromptTabSpec {
                    full: "Catalog".to_owned(),
                    compact: "Cat".to_owned(),
                    single: "C".to_owned(),
                    active: in_catalog,
                    kind: PromptHitKind::NarrowRegion(false),
                },
                PromptTabSpec {
                    full: "Prompt".to_owned(),
                    compact: "Pmt".to_owned(),
                    single: "W".to_owned(),
                    active: !in_catalog,
                    kind: PromptHitKind::NarrowRegion(true),
                },
            ];
            self.render_narrow_settings_navigation(
                frame,
                area,
                pane_id,
                tab_id,
                &page_tabs,
                &region_tabs,
            );
            return;
        }

        let summary = (self.settings.page == SettingsPage::Prompts)
            .then(|| self.prompt_catalog_summary_counts())
            .flatten()
            .map(|(total, customized)| {
                if customized > 0 {
                    format!("{total} prompts · {customized} customized")
                } else {
                    format!("{total} prompts")
                }
            });

        let left_width =
            self.render_prompt_tab_strip_returning_width(frame, area, pane_id, tab_id, &page_tabs);
        if let Some(summary) = summary {
            let summary_width = display_width(&summary) as u16;
            if left_width.saturating_add(2).saturating_add(summary_width) <= area.width {
                let summary_rect = Rect {
                    x: area.right().saturating_sub(summary_width),
                    y: area.y,
                    width: summary_width,
                    height: 1,
                };
                frame.render_widget(
                    Paragraph::new(Line::styled(summary, self.palette.muted_style())),
                    summary_rect,
                );
            }
        }
    }

    fn render_narrow_settings_navigation(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        page_tabs: &[PromptTabSpec],
        region_tabs: &[PromptTabSpec],
    ) {
        let sep_char = if self.icon_mode == IconMode::Ascii {
            "|"
        } else {
            "│"
        };
        fn labels_for(tabs: &[PromptTabSpec], tier: u8) -> Vec<&str> {
            tabs.iter()
                .map(|t| match tier {
                    0 => t.full.as_str(),
                    1 => t.compact.as_str(),
                    _ => t.single.as_str(),
                })
                .collect()
        }
        let candidates = [
            (0_u8, 2_usize, format!("  {sep_char}  ")),
            (1_u8, 1_usize, format!(" {sep_char} ")),
            (2_u8, 1_usize, format!(" {sep_char} ")),
            (2_u8, 0_usize, sep_char.to_owned()),
            (2_u8, 0_usize, String::new()),
        ];

        let (tier, gap, sep) = candidates
            .into_iter()
            .find(|(tier, gap, sep)| {
                let group_w = |tabs: &[PromptTabSpec]| {
                    labels_for(tabs, *tier)
                        .iter()
                        .map(|l| display_width(l))
                        .sum::<usize>()
                        .saturating_add(gap.saturating_mul(tabs.len().saturating_sub(1)))
                };
                group_w(page_tabs) + display_width(sep) + group_w(region_tabs)
                    <= usize::from(area.width)
            })
            .unwrap_or((2, 0, String::new()));

        let mut spans = Vec::new();
        let mut x = area.x;
        let page_labels = labels_for(page_tabs, tier);
        self.push_nav_tab_group(
            &mut spans,
            &mut x,
            area,
            pane_id,
            tab_id,
            &page_labels,
            page_tabs,
            gap,
        );
        if !sep.is_empty() && x.saturating_add(display_width(&sep) as u16) <= area.right() {
            let sep_w = display_width(&sep) as u16;
            spans.push(Span::styled(sep, self.palette.muted_style()));
            x = x.saturating_add(sep_w);
        }
        let region_labels = labels_for(region_tabs, tier);
        self.push_nav_tab_group(
            &mut spans,
            &mut x,
            area,
            pane_id,
            tab_id,
            &region_labels,
            region_tabs,
            gap,
        );
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_nav_tab_group(
        &mut self,
        spans: &mut Vec<Span<'static>>,
        x: &mut u16,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        labels: &[&str],
        tabs: &[PromptTabSpec],
        gap: usize,
    ) {
        for (index, (label, tab)) in labels.iter().zip(tabs).enumerate() {
            if index > 0 && gap > 0 {
                spans.push(Span::raw(" ".repeat(gap)));
                *x = x.saturating_add(gap as u16);
            }
            let width =
                display_width(label).min(usize::from(area.right().saturating_sub(*x))) as u16;
            if width == 0 {
                break;
            }
            spans.push(Span::styled(
                (*label).to_owned(),
                if tab.active {
                    self.palette.selection_style()
                } else {
                    self.palette.muted_style()
                },
            ));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x: *x,
                    y: area.y,
                    width,
                    height: 1,
                },
                tab.kind,
            );
            *x = x.saturating_add(width);
        }
    }

    pub(super) fn render_prompt_tab_strip_returning_width(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tabs: &[PromptTabSpec],
    ) -> u16 {
        if area.width == 0 || area.height == 0 || tabs.is_empty() {
            return 0;
        }
        let (labels, gap) = prompt_tab_labels(area.width, tabs);
        let required_width = labels
            .iter()
            .map(|label| display_width(label))
            .sum::<usize>()
            .saturating_add(gap.saturating_mul(labels.len().saturating_sub(1)));
        if required_width > usize::from(area.width) {
            return 0;
        }
        let mut spans = Vec::new();
        let mut x = area.x;
        for (index, (label, tab)) in labels.iter().zip(tabs).enumerate() {
            if index > 0 && gap > 0 {
                spans.push(Span::raw(" ".repeat(gap)));
                x = x.saturating_add(gap.min(usize::from(u16::MAX)) as u16);
            }
            let width = display_width(label).min(usize::from(u16::MAX)) as u16;
            spans.push(Span::styled(
                (*label).to_owned(),
                if tab.active {
                    self.palette.selection_style()
                } else {
                    self.palette.muted_style()
                },
            ));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x,
                    y: area.y,
                    width,
                    height: 1,
                },
                tab.kind,
            );
            x = x.saturating_add(width);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
        x.saturating_sub(area.x)
    }

    pub(in crate::tui) fn render_prompt_settings(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        if self.settings.prompts.catalog.is_none() {
            frame.render_widget(
                Paragraph::new("Prompt catalog unavailable. Press g to return to General.")
                    .block(focused_panel_block("Prompts", pane_focused, self.palette)),
                area,
            );
            return;
        }
        if area.width == 0 || area.height == 0 {
            return;
        }

        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(area);
        let content = vertical[0];
        let footer_area = vertical[1];

        let new_mode = prompt_layout_mode_for(content.width, content.height);
        self.sync_prompt_layout_mode(new_mode);
        self.sanitize_prompt_tabs();
        let presentation = self.prompt_presentation();

        match new_mode {
            PromptLayoutMode::Wide => {
                let sidebar_width = ((u32::from(content.width) * 24) / 100).clamp(30, 40) as u16;
                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Length(sidebar_width), Constraint::Min(1)])
                    .split(content);
                self.render_prompt_catalog_list(
                    frame,
                    cols[0],
                    pane_id,
                    tab_id,
                    pane_focused,
                    &presentation,
                );
                self.render_prompt_wide_workspace(
                    frame,
                    cols[1],
                    pane_id,
                    tab_id,
                    pane_focused,
                    &presentation,
                );
            }
            PromptLayoutMode::Medium => {
                let sidebar_width = ((u32::from(content.width) * 30) / 100).clamp(28, 42) as u16;
                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Length(sidebar_width), Constraint::Min(1)])
                    .split(content);
                self.render_prompt_catalog_list(
                    frame,
                    cols[0],
                    pane_id,
                    tab_id,
                    pane_focused,
                    &presentation,
                );
                self.render_prompt_tabbed_workspace(
                    frame,
                    cols[1],
                    pane_id,
                    tab_id,
                    pane_focused,
                    &presentation,
                );
            }
            PromptLayoutMode::Narrow => {
                if self.settings.prompts.region == PromptSettingsRegion::List {
                    self.render_prompt_catalog_list(
                        frame,
                        content,
                        pane_id,
                        tab_id,
                        pane_focused,
                        &presentation,
                    );
                } else {
                    self.render_prompt_tabbed_workspace(
                        frame,
                        content,
                        pane_id,
                        tab_id,
                        pane_focused,
                        &presentation,
                    );
                }
            }
        }

        self.render_prompt_shortcut_bar(frame, footer_area);
    }

    fn sync_prompt_layout_mode(&mut self, next: PromptLayoutMode) {
        let prev = self.settings.prompts.layout_mode;
        if prev == next {
            return;
        }
        self.settings.prompts.layout_mode = next;
        if prev == PromptLayoutMode::Wide && next != PromptLayoutMode::Wide {
            if self.settings.prompts.region == PromptSettingsRegion::Reference {
                self.settings.prompts.workspace_tab =
                    PromptWorkspaceTab::from_reference_tab(self.settings.prompts.reference_tab);
            } else if self.settings.prompts.region == PromptSettingsRegion::Editor {
                self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
            }
        } else if prev != PromptLayoutMode::Wide
            && next == PromptLayoutMode::Wide
            && let Some(ref_tab) = self.settings.prompts.workspace_tab.to_reference_tab()
        {
            self.settings.prompts.reference_tab = ref_tab;
        }
    }

    fn render_prompt_tabbed_workspace(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
        presentation: &catalog_list::PromptPresentation,
    ) {
        if let Some(category) = self
            .settings
            .prompts
            .selected_group_name()
            .map(str::to_owned)
        {
            self.render_prompt_group_overview(
                frame,
                area,
                pane_id,
                tab_id,
                pane_focused,
                &category,
                presentation,
            );
            return;
        }

        let focused = pane_focused && self.settings.prompts.region != PromptSettingsRegion::List;
        let block = focused_panel_block("Prompt Workspace", focused, self.palette);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let header_height = self
            .prompt_workspace_header_height(inner.width)
            .min(inner.height);
        let header_area = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: header_height,
        };
        self.render_prompt_workspace_header(frame, header_area, pane_id, tab_id);

        let rest_y = header_area.bottom();
        let rest_height = inner.bottom().saturating_sub(rest_y);
        if rest_height == 0 {
            return;
        }

        let tab_area = Rect {
            x: inner.x,
            y: rest_y,
            width: inner.width,
            height: 1,
        };
        let workspace_tabs = self.build_workspace_tab_specs();
        self.render_prompt_tab_strip_returning_width(
            frame,
            tab_area,
            pane_id,
            tab_id,
            &workspace_tabs,
        );

        let mut body_y = tab_area.bottom();
        if inner.bottom().saturating_sub(body_y) >= 3 {
            frame.render_widget(
                Paragraph::new(horizontal_rule_line(
                    inner.width,
                    self.palette,
                    self.icon_mode,
                )),
                Rect {
                    x: inner.x,
                    y: body_y,
                    width: inner.width,
                    height: 1,
                },
            );
            body_y = body_y.saturating_add(1);
        }

        let body_area = Rect {
            x: inner.x,
            y: body_y,
            width: inner.width,
            height: inner.bottom().saturating_sub(body_y),
        };
        if body_area.height == 0 {
            return;
        }

        match self.settings.prompts.workspace_tab {
            PromptWorkspaceTab::Template => {
                let editor_focused =
                    pane_focused && self.settings.prompts.region == PromptSettingsRegion::Editor;
                self.render_prompt_editor_body(
                    frame,
                    body_area,
                    pane_id,
                    tab_id,
                    editor_focused,
                    true,
                );
            }
            other => {
                if let Some(ref_tab) = other.to_reference_tab() {
                    self.render_prompt_reference_body(frame, body_area, pane_id, tab_id, ref_tab);
                }
            }
        }
    }

    fn render_prompt_wide_workspace(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
        presentation: &catalog_list::PromptPresentation,
    ) {
        if let Some(category) = self
            .settings
            .prompts
            .selected_group_name()
            .map(str::to_owned)
        {
            self.render_prompt_group_overview(
                frame,
                area,
                pane_id,
                tab_id,
                pane_focused,
                &category,
                presentation,
            );
            return;
        }
        if area.width == 0 || area.height == 0 {
            return;
        }

        let header_height = self
            .prompt_workspace_header_height(area.width.saturating_sub(2))
            .saturating_add(2)
            .min(area.height.saturating_sub(4).max(3));
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(header_height), Constraint::Min(1)])
            .split(area);

        let header_block = panel_block("Prompt", self.palette);
        let header_inner = header_block.inner(rows[0]);
        frame.render_widget(header_block, rows[0]);
        self.render_prompt_workspace_header(frame, header_inner, pane_id, tab_id);

        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(63), Constraint::Percentage(37)])
            .split(rows[1]);

        // Center pane: Template Editor (no redundant Variables quick-bar).
        let editor_focused =
            pane_focused && self.settings.prompts.region == PromptSettingsRegion::Editor;
        let editor_block = focused_panel_block("Template Editor", editor_focused, self.palette);
        let editor_inner = editor_block.inner(panes[0]);
        frame.render_widget(editor_block, panes[0]);
        self.render_prompt_editor_body(frame, editor_inner, pane_id, tab_id, editor_focused, false);

        // Right pane: Live Reference pane.
        let ref_focused =
            pane_focused && self.settings.prompts.region == PromptSettingsRegion::Reference;
        let ref_block = focused_panel_block("Reference", ref_focused, self.palette);
        let ref_inner = ref_block.inner(panes[1]);
        frame.render_widget(ref_block, panes[1]);
        if ref_inner.width == 0 || ref_inner.height == 0 {
            return;
        }
        let tab_area = Rect {
            x: ref_inner.x,
            y: ref_inner.y,
            width: ref_inner.width,
            height: 1,
        };
        let ref_tabs = self.build_reference_tab_specs();
        self.render_prompt_tab_strip_returning_width(frame, tab_area, pane_id, tab_id, &ref_tabs);

        let mut body_y = tab_area.bottom();
        if ref_inner.bottom().saturating_sub(body_y) >= 3 {
            frame.render_widget(
                Paragraph::new(horizontal_rule_line(
                    ref_inner.width,
                    self.palette,
                    self.icon_mode,
                )),
                Rect {
                    x: ref_inner.x,
                    y: body_y,
                    width: ref_inner.width,
                    height: 1,
                },
            );
            body_y = body_y.saturating_add(1);
        }
        let ref_body = Rect {
            x: ref_inner.x,
            y: body_y,
            width: ref_inner.width,
            height: ref_inner.bottom().saturating_sub(body_y),
        };
        let active_ref_tab = self.settings.prompts.reference_tab;
        self.render_prompt_reference_body(frame, ref_body, pane_id, tab_id, active_ref_tab);
    }

    fn build_workspace_tab_specs(&self) -> Vec<PromptTabSpec> {
        let active = self.settings.prompts.workspace_tab;
        let mut tabs = vec![PromptTabSpec {
            full: "Template".to_owned(),
            compact: "Tmpl".to_owned(),
            single: "T".to_owned(),
            active: active == PromptWorkspaceTab::Template,
            kind: PromptHitKind::WorkspaceTab(PromptWorkspaceTab::Template),
        }];
        tabs.extend(self.build_reference_tab_specs_mapped(
            |tab| active == PromptWorkspaceTab::from_reference_tab(tab),
            |tab| PromptHitKind::WorkspaceTab(PromptWorkspaceTab::from_reference_tab(tab)),
        ));
        tabs
    }

    fn build_reference_tab_specs(&self) -> Vec<PromptTabSpec> {
        let active = self.settings.prompts.reference_tab;
        self.build_reference_tab_specs_mapped(|tab| active == tab, PromptHitKind::ReferenceTab)
    }

    fn build_reference_tab_specs_mapped(
        &self,
        is_active: impl Fn(PromptReferenceTab) -> bool,
        kind: impl Fn(PromptReferenceTab) -> PromptHitKind,
    ) -> Vec<PromptTabSpec> {
        let var_count = self
            .selected_prompt_definition()
            .map(|def| def.supported_variables.len())
            .unwrap_or(0);
        let member_count = self
            .selected_prompt_family_entry()
            .map(|entry| entry.members.len())
            .unwrap_or(0);

        let mut tabs = vec![
            PromptTabSpec {
                full: format!("Variables ({var_count})"),
                compact: format!("Vars({var_count})"),
                single: "V".to_owned(),
                active: is_active(PromptReferenceTab::Variables),
                kind: kind(PromptReferenceTab::Variables),
            },
            PromptTabSpec {
                full: "Preview".to_owned(),
                compact: "Prev".to_owned(),
                single: "P".to_owned(),
                active: is_active(PromptReferenceTab::Preview),
                kind: kind(PromptReferenceTab::Preview),
            },
            PromptTabSpec {
                full: "Diff".to_owned(),
                compact: "Diff".to_owned(),
                single: "D".to_owned(),
                active: is_active(PromptReferenceTab::Diff),
                kind: kind(PromptReferenceTab::Diff),
            },
            PromptTabSpec {
                full: "Details".to_owned(),
                compact: "Info".to_owned(),
                single: "I".to_owned(),
                active: is_active(PromptReferenceTab::Details),
                kind: kind(PromptReferenceTab::Details),
            },
        ];
        if member_count > 1 {
            tabs.push(PromptTabSpec {
                full: format!("Uses ({member_count})"),
                compact: format!("Uses({member_count})"),
                single: "U".to_owned(),
                active: is_active(PromptReferenceTab::Uses),
                kind: kind(PromptReferenceTab::Uses),
            });
        }
        tabs
    }

    fn render_prompt_shortcut_bar(&self, frame: &mut Frame<'_>, area: Rect) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let line = if self.settings.prompts.external_conflict {
            let text = if self.owns_workspace() {
                "External change detected: l Reload from disk  o Overwrite disk"
            } else {
                "External change detected: l Reload from disk"
            };
            Line::styled(
                text,
                Style::default()
                    .fg(self.palette.warning)
                    .add_modifier(Modifier::BOLD),
            )
        } else if self.settings.prompts.search_editing {
            Line::styled(
                "Type to filter  Enter/Esc Done  Backspace Delete",
                self.palette.muted_style(),
            )
        } else {
            let text = match self.settings.prompts.region {
                PromptSettingsRegion::List => {
                    if self.settings.prompts.selected_group_name().is_some() {
                        "↑↓ Move  Enter/Space Fold  → Expand  Alt+R Reset group  / Search  R Reset all  g/h Pages"
                    } else {
                        "↑↓ Move  Enter Edit  ← Group  Tab Workspace  / Search  Ctrl+S Save  Ctrl+R Reset  R Reset all"
                    }
                }
                PromptSettingsRegion::Editor => {
                    "Esc Catalog  Tab Reference  Ctrl+S Save  Ctrl+Z/Y Undo/Redo  Ctrl+←/→ Word  PgUp/PgDn Scroll"
                }
                PromptSettingsRegion::Reference => {
                    if self.settings.prompts.selected_group_name().is_some() {
                        "↑↓ Scroll  Enter/Space Fold  Alt+R Reset group  Tab/Esc Catalog"
                    } else {
                        let ref_tab = self.active_reference_tab();
                        let shared = self
                            .selected_prompt_family_entry()
                            .is_some_and(|e| e.members.len() > 1);
                        match ref_tab {
                            PromptReferenceTab::Variables => {
                                "↑↓ Select  Enter Insert  ←/→ Tabs  Tab Next pane  Esc Catalog  Ctrl+S Save"
                            }
                            PromptReferenceTab::Preview if shared => {
                                "↑↓ Scroll  ←/→ Context  [/] Tabs  Tab Next pane  Esc Catalog  Ctrl+S Save"
                            }
                            _ => "↑↓ Scroll  ←/→ Tabs  Tab Next pane  Esc Catalog  Ctrl+S Save",
                        }
                    }
                }
            };
            Line::styled(text, self.palette.muted_style())
        };
        let truncated = Line::from(truncate_spans_to_width(line.spans, area.width));
        frame.render_widget(Paragraph::new(truncated), area);
    }
}
