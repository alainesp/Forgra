use crate::tui::app::TrackerSyncFeedback;

use super::*;
use SettingsAction::{
    GitHubAutoStartLabel, GitHubBacklogLabel, GitHubClaimOnStart, GitHubCreateForLocalTasks,
    GitHubCreateLabels, GitHubDefaultWorkflow, GitHubEnabled, GitHubInProgressLabel, GitHubPrBase,
    GitHubPrMode as Destination, GitHubRepo, GitHubSyncNow, GitPrUiPreview,
    GitRemotePushAfterTaskDelivery,
};

struct Control {
    action: SettingsAction,
    heading: Option<&'static str>,
    label: &'static str,
    help: &'static str,
}

const CONTROLS: &[Control] = &[
    Control {
        action: Destination,
        heading: Some("Delivery defaults"),
        label: "Destination",
        help: "Choose where completed work goes. Saved workflow settings override this default.",
    },
    Control {
        action: GitRemotePushAfterTaskDelivery,
        heading: None,
        label: "Push current branch",
        help: "Push after delivery to the current branch. Pull requests always push their own branch.",
    },
    Control {
        action: GitHubPrBase,
        heading: None,
        label: "PR base branch",
        help: "Enter the target branch for pull requests. Leave blank for the repository default.",
    },
    Control {
        action: GitPrUiPreview,
        heading: None,
        label: "PR UI preview",
        help: "Run UI Preview on the Git step and include captured images and change details in GitHub pull requests.",
    },
    Control {
        action: GitHubRepo,
        heading: Some("GitHub issues"),
        label: "Repository",
        help: "Enter owner/repo or leave blank to infer it from origin.",
    },
    Control {
        action: GitHubEnabled,
        heading: None,
        label: "GitHub integration",
        help: "Enable or disable the GitHub issue tracker and code host together.",
    },
    Control {
        action: GitHubSyncNow,
        heading: None,
        label: "Sync all trackers now",
        help: "Refresh all enabled trackers in the background, including GitHub, Linear and Jira.",
    },
    Control {
        action: GitHubAutoStartLabel,
        heading: Some("Issue automation"),
        label: "Auto-start label",
        help: "Use a label only trusted people can apply. Matching issues launch tasks automatically. Leave blank to disable.",
    },
    Control {
        action: GitHubDefaultWorkflow,
        heading: None,
        label: "Default workflow",
        help: "Choose the workflow for automatic launches. An unlisted saved ID stays in use until you choose a replacement.",
    },
    Control {
        action: GitHubCreateLabels,
        heading: None,
        label: "Labels for new issues",
        help: "Enter comma-separated labels. Blank entries and duplicates are removed.",
    },
    Control {
        action: GitHubClaimOnStart,
        heading: None,
        label: "Claim issues on start",
        help: "Verify open/unassigned status before starting and assign GitHub issues to you on start.",
    },
    Control {
        action: GitHubCreateForLocalTasks,
        heading: None,
        label: "Create issues for local tasks",
        help: "Automatically create and track issues in the enabled default tracker for locally created plan_implement_review tasks.",
    },
    Control {
        action: GitHubBacklogLabel,
        heading: None,
        label: "Backlog label",
        help: "Optional GitHub label required for an issue to be treated as in the backlog and removed on start.",
    },
    Control {
        action: GitHubInProgressLabel,
        heading: None,
        label: "In-progress label",
        help: "Optional GitHub label checked as absent before starting and added when claiming an issue.",
    },
];

const MODES: [GitHubPrMode; 2] = [GitHubPrMode::DirectApply, GitHubPrMode::PullRequest];

fn workflow_name(id: &str) -> String {
    id.split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl TuiApp {
    pub(super) fn select_github_action(&mut self, action: SettingsAction) {
        if let Some(index) = CONTROLS.iter().position(|c| c.action == action) {
            self.select_github_index(index);
        }
    }

    pub(in crate::tui) fn select_github_index(&mut self, index: usize) {
        if self.settings.github_index != index {
            self.settings.github_help_scroll = 0;
            self.settings.github_index = index;
        }
    }

    pub(in crate::tui) fn move_github_selection(&mut self, delta: isize) {
        self.select_github_index(move_index(
            self.settings.github_index,
            CONTROLS.len(),
            delta,
        ));
    }

    pub(super) fn github_key(&mut self, key: KeyCode, tx: &mpsc::UnboundedSender<TuiMessage>) {
        match key {
            KeyCode::Home => self.select_github_index(0),
            KeyCode::End => self.select_github_index(CONTROLS.len() - 1),
            KeyCode::PageUp => {
                self.settings.github_help_scroll =
                    self.settings.github_help_scroll.saturating_sub(1)
            }
            KeyCode::PageDown => {
                self.settings.github_help_scroll =
                    self.settings.github_help_scroll.saturating_add(1)
            }
            KeyCode::Up => self.move_github_selection(-1),
            KeyCode::Down => self.move_github_selection(1),
            KeyCode::Enter | KeyCode::Char(' ') => self.dispatch_settings_action(
                CONTROLS[self.settings.github_index].action,
                tx,
                SettingsActionTrigger::Keyboard,
            ),
            _ => {}
        }
    }

    pub(super) fn open_github_picker(&mut self, action: SettingsAction) {
        let selected = if action == Destination {
            MODES
                .iter()
                .position(|mode| *mode == self.github_settings.pr_mode)
        } else {
            self.workflows
                .iter()
                .position(|w| w.id == self.github_settings.default_workflow_id)
        }
        .unwrap_or(0);
        self.settings.popover = Some(SettingsPopover::GitHubPicker { action, selected });
    }

    pub(super) fn github_picker_labels(&self, action: SettingsAction) -> Vec<String> {
        if action == Destination {
            MODES
                .iter()
                .map(|mode| github_pr_mode_label(*mode).to_owned())
                .collect()
        } else {
            self.workflows
                .iter()
                .map(|w| format!("{}  —  {}", workflow_name(&w.id), w.description))
                .collect()
        }
    }

    pub(super) fn github_picker_key(
        &mut self,
        action: SettingsAction,
        mut selected: usize,
        key: KeyCode,
    ) {
        let destination = action == Destination;
        let len = if destination {
            MODES.len()
        } else {
            self.workflows.len()
        };
        match key {
            KeyCode::Esc => return,
            KeyCode::Up | KeyCode::BackTab => selected = previous_index(selected, len),
            KeyCode::Down | KeyCode::Tab => selected = next_index(selected, len),
            KeyCode::Home => selected = 0,
            KeyCode::End => selected = len.saturating_sub(1),
            KeyCode::Enter
                if selected < len && self.ensure_workspace_owner("update GitHub settings") =>
            {
                let mut settings = self.github_settings.clone();
                let label = if destination {
                    settings.pr_mode = MODES[selected];
                    "Destination"
                } else {
                    settings.default_workflow_id = self.workflows[selected].id.clone();
                    "Default workflow"
                };
                if self.persist_github_settings(label, &settings) {
                    return;
                }
            }
            _ => {}
        }
        self.settings.popover = Some(SettingsPopover::GitHubPicker { action, selected });
    }

    fn github_control_disabled(&self, action: SettingsAction) -> bool {
        action == GitHubSyncNow && (self.github_sync_pending || !self.has_enabled_trackers())
    }

    fn github_value(&self, action: SettingsAction) -> String {
        let settings = &self.github_settings;
        let toggle = |on| {
            if on {
                "On".to_owned()
            } else {
                "Off".to_owned()
            }
        };
        match action {
            Destination => github_pr_mode_label(settings.pr_mode).to_owned(),
            GitRemotePushAfterTaskDelivery => toggle(self.remote_push_after_task_delivery),
            GitPrUiPreview => toggle(self.pr_ui_preview),
            GitHubPrBase => settings
                .pr_base_branch
                .clone()
                .unwrap_or_else(|| "Repository default".into()),
            GitHubRepo => github_repo_label(settings),
            GitHubEnabled => toggle(settings.enabled),
            GitHubSyncNow if self.github_sync_pending => "Syncing…".into(),
            GitHubSyncNow if !self.has_enabled_trackers() => "No trackers enabled".into(),
            GitHubSyncNow => "Sync now".into(),
            GitHubAutoStartLabel => settings
                .auto_start_label
                .clone()
                .unwrap_or_else(|| "Off".into()),
            GitHubDefaultWorkflow
                if self
                    .workflows
                    .iter()
                    .any(|w| w.id == settings.default_workflow_id) =>
            {
                workflow_name(&settings.default_workflow_id)
            }
            GitHubDefaultWorkflow => settings.default_workflow_id.clone(),
            GitHubCreateLabels => github_create_labels_label(settings),
            GitHubClaimOnStart => toggle(settings.claim_on_start),
            GitHubCreateForLocalTasks => toggle(settings.create_for_local_tasks),
            GitHubBacklogLabel => settings
                .backlog_label
                .clone()
                .unwrap_or_else(|| "Off".into()),
            GitHubInProgressLabel => settings
                .in_progress_label
                .clone()
                .unwrap_or_else(|| "Off".into()),
            _ => unreachable!("General preference"),
        }
    }

    pub(super) fn render_github_settings(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        focused: bool,
    ) {
        if area.is_empty() {
            return;
        }
        let selected = self.settings.github_index;
        let width = usize::from(area.width);
        let height = usize::from(area.height);
        let mut rows = Vec::new();
        let mut current = 0;
        for (index, control) in CONTROLS.iter().enumerate() {
            if control.heading.is_some() {
                rows.push((index, true));
            }
            if selected == index {
                current = rows.len();
            }
            rows.push((index, false));
        }
        let label_width = (width / 2).min(25);
        let value_width = width - label_width;
        let accent = Style::default()
            .fg(self.palette.accent)
            .add_modifier(Modifier::BOLD);
        let control = &CONTROLS[selected];
        let mut lines = soft_wrap_line(&Line::styled(control.label, accent), area.width);
        let value = self.github_value(control.action);
        if display_width(&value) + 4 > value_width {
            lines.extend(soft_wrap_line(&Line::from(value), area.width));
        }
        lines.extend(soft_wrap_line(&Line::from(control.help), area.width));
        let sync_alert = match (&self.github_sync_warning, &self.github_sync_feedback) {
            (Some(warning), Some(TrackerSyncFeedback::Failed(_))) => Some((warning.as_str(), true)),
            (Some(warning), _) => Some((warning.as_str(), false)),
            (None, Some(TrackerSyncFeedback::Failed(text))) => Some((text.as_str(), true)),
            (None, Some(TrackerSyncFeedback::Warning(text))) => Some((text.as_str(), false)),
            _ => None,
        };
        if let Some((text, failed)) = sync_alert {
            let (prefix, color) = if failed {
                ("Sync error:", self.palette.error)
            } else {
                ("Sync warning:", self.palette.warning)
            };
            let labelled = if text.starts_with(prefix) {
                text.to_owned()
            } else {
                format!("{prefix} {text}")
            };
            lines.extend(soft_wrap_line(
                &Line::styled(labelled, Style::default().fg(color)),
                area.width,
            ));
        } else if control.action == GitHubSyncNow
            && let Some(TrackerSyncFeedback::Success(summary)) = &self.github_sync_feedback
        {
            lines.extend(soft_wrap_line(
                &Line::styled(
                    format!("Last sync: {summary}"),
                    Style::default().fg(self.palette.success),
                ),
                area.width,
            ));
        }
        // Reserve a hint row and give the list any space left after wrapping.
        let visible = height.saturating_sub(lines.len() + 1).clamp(1, rows.len());
        // Keep the group title in view when returning to its first control.
        let show_heading = visible > 1 && CONTROLS[selected].heading.is_some();
        let first = current - usize::from(show_heading);
        let offset = self.settings.github_scroll.clamp(
            (current + 1).saturating_sub(visible),
            first.min(rows.len() - visible),
        );
        self.settings.github_scroll = offset;
        for (i, &(index, heading)) in rows.iter().skip(offset).take(visible).enumerate() {
            let control = &CONTROLS[index];
            let y = area.y + i as u16;
            let rect = Rect::new(area.x, y, area.width, 1);
            if let Some(title) = control.heading.filter(|_| heading) {
                frame.render_widget(Paragraph::new(title).style(accent), rect);
                continue;
            }
            let active = selected == index;
            let style = preference_row_style(active && focused, self.palette);
            let prefix = if active { "› " } else { "  " };
            let label = truncate_display_width(
                &format!("{prefix}{}", control.label),
                label_width.saturating_sub(1),
            );
            let raw = self.github_value(control.action);
            let disabled = self.github_control_disabled(control.action);
            let arrow = if matches!(control.action, Destination | GitHubDefaultWorkflow)
                && value_width >= 6
            {
                " ▾"
            } else {
                ""
            };
            let value = if disabled || value_width < 3 {
                truncate_display_width(&raw, value_width)
            } else {
                format!(
                    "[{}{arrow}]",
                    truncate_display_width(&raw, value_width - 2 - display_width(arrow))
                )
            };
            let split = label_width as u16;
            let label_area = Rect::new(area.x, y, split, 1);
            let value_area = Rect::new(area.x + split, y, display_width(&value) as u16, 1);
            frame.render_widget(Paragraph::new(label).style(style), label_area);
            frame.render_widget(Paragraph::new(value).style(style), value_area);
            for (area, kind) in [
                (label_area, MainContentHitKind::GitHubLabel(index)),
                (
                    value_area,
                    if disabled {
                        MainContentHitKind::GitHubLabel(index)
                    } else {
                        MainContentHitKind::SettingsAction(control.action)
                    },
                ),
            ] {
                self.layout.main_content_hits.push(MainContentHit {
                    pane_id,
                    tab_id,
                    area,
                    scope: TaskDetailHitScope::Tab,
                    kind,
                });
            }
        }
        let remaining = height - visible;
        if remaining == 0 {
            return;
        }
        let mut help_area = Rect::new(
            area.x,
            area.y + visible as u16,
            area.width,
            remaining as u16,
        );
        if remaining >= 2 {
            help_area.height -= 1;
            let hints = match control.action {
                _ if lines.len() > usize::from(help_area.height) => "PgUp/PgDn Help   Enter Edit",
                GitHubSyncNow if self.github_control_disabled(control.action) => {
                    "↑↓ Select   g General   p Prompts"
                }
                GitHubSyncNow => "↑↓ Select   Enter Sync   g General   p Prompts",
                GitHubEnabled
                | GitHubClaimOnStart
                | GitHubCreateForLocalTasks
                | GitRemotePushAfterTaskDelivery
                | GitPrUiPreview => "↑↓ Select   Space Toggle   g General   p Prompts",
                _ => "↑↓ Select   Enter Edit   g General   p Prompts",
            };
            frame.render_widget(
                Paragraph::new(hints).style(Style::default().fg(self.palette.muted)),
                Rect::new(area.x, area.bottom() - 1, area.width, 1),
            );
        }
        let capacity = usize::from(help_area.height);
        let scroll = self
            .settings
            .github_help_scroll
            .min(lines.len().saturating_sub(capacity));
        self.settings.github_help_scroll = scroll;
        let border = capacity > lines.len();
        let mut help = Paragraph::new(
            lines
                .into_iter()
                .skip(scroll)
                .take(capacity)
                .collect::<Vec<_>>(),
        );
        if border {
            help = help.block(Block::default().borders(Borders::TOP));
        }
        frame.render_widget(help, help_area);
    }
}
