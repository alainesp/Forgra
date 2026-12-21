use super::*;

const SETTINGS_TABLE_COLUMNS_WIDE: [Constraint; 6] = [
    Constraint::Length(24),
    Constraint::Length(12),
    Constraint::Min(16),
    Constraint::Length(10),
    Constraint::Length(14),
    Constraint::Length(24),
];

const SETTINGS_TABLE_COLUMNS_NARROW: [Constraint; 6] = [
    Constraint::Max(24),
    Constraint::Length(11),
    Constraint::Length(5),
    Constraint::Length(6),
    Constraint::Length(9),
    Constraint::Length(21),
];

pub(in crate::tui) fn settings_table_columns(width: u16) -> [Constraint; 6] {
    if width < 110 {
        SETTINGS_TABLE_COLUMNS_NARROW
    } else {
        SETTINGS_TABLE_COLUMNS_WIDE
    }
}

const SETTINGS_APPROVAL_ENTRIES: [ApprovalPolicy; 4] = [
    ApprovalPolicy::AskUser,
    ApprovalPolicy::Auto,
    ApprovalPolicy::ProviderAuto,
    ApprovalPolicy::FullAccess,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreferenceRow {
    Heading(&'static str),
    Control(&'static str, SettingsAction),
}

pub(super) const PREFERENCES: &[PreferenceRow] = &[
    PreferenceRow::Heading("Tasks"),
    PreferenceRow::Control("Max active tasks", SettingsAction::MaxActiveTasks),
    PreferenceRow::Control("Dashboard task age", SettingsAction::DashboardTaskAge),
    PreferenceRow::Heading("Review"),
    PreferenceRow::Control("Minimum review impact", SettingsAction::MinimumReviewImpact),
    PreferenceRow::Control("Review rework effort", SettingsAction::ReviewEffort),
    PreferenceRow::Control("Auto review reworks", SettingsAction::AutoReviewReworks),
    PreferenceRow::Heading("Workspace"),
    PreferenceRow::Control(
        "Save as global defaults",
        SettingsAction::SaveGlobalDefaults,
    ),
    PreferenceRow::Control("First-use onboarding", SettingsAction::RerunOnboarding),
    PreferenceRow::Control("Label definitions", SettingsAction::LabelDefinitions),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct PickerEntry {
    pub(in crate::tui) label: String,
    pub(in crate::tui) value: String,
}

pub(in crate::tui) fn settings_roles() -> &'static [HarnessRoleInfo] {
    &HARNESS_ROLE_INFOS
}

pub(in crate::tui) fn settings_harness_entries() -> &'static [HarnessKind] {
    HarnessKind::REAL_HARNESSES
}

pub(in crate::tui) fn settings_approval_entries() -> &'static [ApprovalPolicy] {
    &SETTINGS_APPROVAL_ENTRIES
}

pub(in crate::tui) fn preference_actions() -> impl Iterator<Item = SettingsAction> {
    PREFERENCES.iter().filter_map(|row| match row {
        PreferenceRow::Control(_, action) => Some(*action),
        PreferenceRow::Heading(_) => None,
    })
}

pub(in crate::tui) fn settings_first_action() -> SettingsAction {
    preference_actions()
        .next()
        .expect("Preferences has controls")
}

pub(in crate::tui) fn settings_next_action(
    action: SettingsAction,
    review_enabled: bool,
) -> SettingsAction {
    let actions = preference_actions().collect::<Vec<_>>();
    let Some(index) = actions.iter().position(|&item| item == action) else {
        return action;
    };
    actions[index.saturating_add(1)..]
        .iter()
        .copied()
        .find(|item| !item.requires_review() || review_enabled)
        .unwrap_or(action)
}

pub(in crate::tui) fn settings_previous_action(
    action: SettingsAction,
    review_enabled: bool,
) -> SettingsSelection {
    let actions = preference_actions().collect::<Vec<_>>();
    let index = actions.iter().position(|&item| item == action).unwrap_or(0);
    actions[..index]
        .iter()
        .rev()
        .copied()
        .find(|item| !item.requires_review() || review_enabled)
        .map(SettingsSelection::Action)
        .unwrap_or_else(|| SettingsSelection::Role(settings_roles().len().saturating_sub(1)))
}

pub(in crate::tui) fn preference_row_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        palette.selection_style()
    } else {
        palette.text_style()
    }
}

fn automatic_acp_model_entry(harness: HarnessKind) -> Option<PickerEntry> {
    (harness.real_kind() == HarnessKind::Antigravity).then(|| PickerEntry {
        label: "Automatic".to_owned(),
        value: String::new(),
    })
}

fn automatic_acp_effort_entry(harness: HarnessKind) -> Option<PickerEntry> {
    match harness.real_kind() {
        HarnessKind::Antigravity => Some(PickerEntry {
            label: "Automatic".to_owned(),
            value: String::new(),
        }),
        HarnessKind::OpenCode => Some(PickerEntry {
            label: "Default".to_owned(),
            value: "default".to_owned(),
        }),
        _ => None,
    }
}

pub(in crate::tui) fn is_default_acp_effort(harness: HarnessKind, effort: &str) -> bool {
    harness.real_kind() == HarnessKind::OpenCode && effort.eq_ignore_ascii_case("default")
}

pub(in crate::tui) fn effort_picker_value(harness: HarnessKind, effort: Option<&str>) -> String {
    match effort.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) if is_default_acp_effort(harness, value) => "default".to_owned(),
        Some(value) => value.to_owned(),
        None if harness.real_kind() == HarnessKind::OpenCode => "default".to_owned(),
        None => String::new(),
    }
}

/// Narrow the picker while the user types a search query. When the text is an
/// exact entry ID (for example when opened on the current selection) or matches
/// nothing, keep the full list so custom values remain possible.
pub(in crate::tui) fn filter_picker_entries_for_query(
    entries: Vec<PickerEntry>,
    query: &str,
) -> Vec<PickerEntry> {
    let query = query.trim().to_lowercase();
    if query.is_empty()
        || entries
            .iter()
            .any(|entry| entry.value.eq_ignore_ascii_case(query.as_str()))
    {
        return entries;
    }
    let filtered = entries
        .iter()
        .filter(|entry| {
            entry.value.to_lowercase().contains(&query)
                || entry.label.to_lowercase().contains(&query)
        })
        .cloned()
        .collect::<Vec<_>>();
    if filtered.is_empty() {
        entries
    } else {
        filtered
    }
}

pub(in crate::tui) fn model_picker_entries(
    catalog: &HarnessCatalog,
    harness: HarnessKind,
    role: Option<HarnessRole>,
    presets: impl IntoIterator<Item = String>,
) -> Vec<PickerEntry> {
    picker_entries_for_models(
        harness,
        catalog.selectable_models_for_harness(harness, role),
        presets,
    )
}

pub(in crate::tui) fn picker_entries_for_models(
    harness: HarnessKind,
    models: Vec<HarnessModel>,
    presets: impl IntoIterator<Item = String>,
) -> Vec<PickerEntry> {
    let mut values: Vec<_> = models.into_iter().map(|model| model.value).collect();
    for preset in presets {
        push_picker_value(&mut values, preset);
    }
    let automatic = automatic_acp_model_entry(harness);
    // Reserve the action's label while keeping its empty selection value.
    let labels = model_labels(
        values
            .iter()
            .map(String::as_str)
            .chain(automatic.iter().map(|entry| entry.label.as_str())),
    );
    automatic
        .into_iter()
        .chain(
            values
                .into_iter()
                .zip(labels)
                .map(|(value, label)| PickerEntry { value, label }),
        )
        .collect()
}

pub(in crate::tui) fn effort_picker_entries(
    catalog: &HarnessCatalog,
    harness: HarnessKind,
    model: Option<&str>,
    saved_effort: Option<&str>,
) -> Vec<PickerEntry> {
    let catalog_efforts = model
        .and_then(|model| catalog.efforts_for_model(harness, model))
        .filter(|efforts| !efforts.is_empty());
    let efforts = catalog_efforts.unwrap_or_else(|| catalog.fallback_efforts_for_harness(harness));
    picker_entries_for_efforts(harness, efforts, saved_effort)
}

pub(in crate::tui) fn picker_entries_for_efforts(
    harness: HarnessKind,
    efforts: Vec<String>,
    saved_effort: Option<&str>,
) -> Vec<PickerEntry> {
    let automatic = automatic_acp_effort_entry(harness);
    let automatic_value = automatic
        .as_ref()
        .map(|entry| entry.value.as_str())
        .filter(|value| !value.is_empty());
    let is_duplicate = |value: &str| {
        automatic_value.is_some_and(|automatic| automatic.eq_ignore_ascii_case(value.trim()))
    };
    let mut values = Vec::new();
    for effort in efforts {
        if !is_duplicate(&effort) {
            push_picker_value(&mut values, effort);
        }
    }
    if let Some(saved) = saved_effort
        && !is_duplicate(saved)
    {
        push_picker_value(&mut values, saved.to_owned());
    }
    automatic
        .into_iter()
        .chain(values.into_iter().map(|value| PickerEntry {
            label: value.clone(),
            value,
        }))
        .collect()
}

pub(in crate::tui) fn push_picker_value(values: &mut Vec<String>, value: String) {
    let trimmed = value.trim();
    if !trimmed.is_empty() && !values.iter().any(|existing| existing == trimmed) {
        values.push(trimmed.to_owned());
    }
}

pub(in crate::tui) fn settings_status_group(text: &'static str) -> Line<'static> {
    Line::from(Span::styled(
        text,
        Style::default().add_modifier(Modifier::BOLD),
    ))
}

pub(in crate::tui) fn settings_status_row(
    label: &'static str,
    status: &str,
    path: &str,
    palette: ThemePalette,
) -> Line<'static> {
    let (status_word, detail) = split_status(status);
    let mut spans = vec![
        Span::styled(format!("{label:<17} "), palette.muted_style()),
        Span::styled(
            format!("{status_word:<9} "),
            settings_status_style(status_word, palette),
        ),
        Span::styled(path.to_owned(), Style::default().fg(palette.accent)),
    ];
    if let Some(detail) = detail {
        spans.push(Span::styled(format!("  {detail}"), palette.muted_style()));
    }
    Line::from(spans)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tui) fn settings_preferences_line(
    _theme_id: String,
    _icon_mode: String,
    _side_panel_width: u16,
    max_auto_open_panes: usize,
    max_active_tasks: usize,
    dashboard_max_age_hours: usize,
    palette: ThemePalette,
) -> Line<'static> {
    Line::from(vec![
        Span::styled("Preferences  panes ", palette.muted_style()),
        Span::styled(
            max_auto_open_panes.to_string(),
            settings_status_style("active", palette),
        ),
        Span::raw("  "),
        Span::styled("active tasks ", palette.muted_style()),
        Span::styled(
            max_active_tasks.to_string(),
            settings_status_style("active", palette),
        ),
        Span::raw("  "),
        Span::styled("dashboard age ", palette.muted_style()),
        Span::styled(
            dashboard_max_age_summary_label(dashboard_max_age_hours),
            settings_status_style("active", palette),
        ),
    ])
}

pub(in crate::tui) fn footer_fields_summary(
    left_fields: &[FooterField],
    right_fields: &[FooterField],
) -> String {
    format!(
        "left: {}; right: {}",
        footer_fields_label(left_fields),
        footer_fields_label(right_fields)
    )
}

fn footer_fields_label(fields: &[FooterField]) -> String {
    if fields.is_empty() {
        "none".to_owned()
    } else {
        fields
            .iter()
            .map(|field| field.id())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(in crate::tui) fn github_repo_label(settings: &GitHubSettings) -> String {
    settings
        .repo
        .as_ref()
        .map(GitHubRepo::slug)
        .unwrap_or_else(|| "From origin".to_owned())
}

pub(in crate::tui) fn github_create_labels_label(settings: &GitHubSettings) -> String {
    if settings.default_issue_create_labels.is_empty() {
        "None".to_owned()
    } else {
        settings.default_issue_create_labels.join(", ")
    }
}

pub(in crate::tui) fn parse_github_create_label_text(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut labels = Vec::new();
    for label in text.split(',') {
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        let key = label.to_ascii_lowercase();
        if seen.insert(key) {
            labels.push(label.to_owned());
        }
    }
    labels
}

pub(in crate::tui) fn github_pr_mode_label(mode: GitHubPrMode) -> &'static str {
    match mode {
        GitHubPrMode::DirectApply => "Current branch",
        GitHubPrMode::PullRequest => "Pull request",
    }
}

pub(in crate::tui) fn github_settings_field_title(field: GitHubSettingsField) -> &'static str {
    match field {
        GitHubSettingsField::Repo => "Repository",
        GitHubSettingsField::AutoStartLabel => "Auto-start label",
        GitHubSettingsField::CreateLabels => "Labels for new issues",
        GitHubSettingsField::PrBase => "PR base branch",
    }
}

pub(in crate::tui) fn github_settings_field_placeholder(
    field: GitHubSettingsField,
) -> Option<&'static str> {
    match field {
        GitHubSettingsField::Repo => Some("owner/repo, blank uses origin"),
        GitHubSettingsField::AutoStartLabel => Some("GitHub label, blank disables auto-start"),
        GitHubSettingsField::CreateLabels => Some("triage, forgra"),
        GitHubSettingsField::PrBase => Some("blank uses repo default"),
    }
}

pub(in crate::tui) fn remote_push_after_task_delivery_label(enabled: bool) -> &'static str {
    if enabled { "enabled" } else { "disabled" }
}

pub(in crate::tui) fn split_status(status: &str) -> (&str, Option<&str>) {
    status
        .split_once(':')
        .map_or((status, None), |(word, detail)| {
            (word.trim(), Some(detail.trim()))
        })
}

pub(in crate::tui) fn settings_status_style(status: &str, palette: ThemePalette) -> Style {
    let color = match status {
        "loaded" => palette.success,
        "default" | "fallback" => palette.muted,
        "warning" | "ignored" | "refreshing" => palette.warning,
        "active" | "runtime" => palette.accent,
        _ => palette.text,
    };
    Style::default().fg(color)
}

pub(in crate::tui) fn matching_picker_entry(value: &str, entries: &[PickerEntry]) -> Option<usize> {
    entries.iter().position(|entry| entry.value == value.trim())
}

pub(in crate::tui) fn settings_approval_label(profile: &HarnessProfile) -> String {
    profile
        .approval_policy
        .unwrap_or(ApprovalPolicy::AskUser)
        .display_label()
        .to_owned()
}

pub(in crate::tui) fn label_definition_tokens(definitions: &[ConfiguredLabel<Color>]) -> String {
    definitions
        .iter()
        .map(|definition| {
            format!(
                "{}={}",
                definition.name,
                config_color_value(definition.color)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(in crate::tui) fn label_definitions_summary(definitions: &[ConfiguredLabel<Color>]) -> String {
    let tokens = label_definition_tokens(definitions);
    if tokens.is_empty() {
        "none".to_owned()
    } else {
        truncate_display_width(&tokens, 48)
    }
}

pub(in crate::tui) fn dashboard_max_age_summary_label(hours: usize) -> String {
    if hours == 0 {
        "off".to_owned()
    } else {
        format!("{hours}h")
    }
}

pub(in crate::tui) fn role_id_label(role: HarnessRole) -> &'static str {
    crate::harness_config::role_id(role)
}
