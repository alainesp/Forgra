//! Presentation of recorded workflow requests. Never use billing defaults as provider evidence.
use super::{
    IconMode,
    model_labels::{model_label, model_labels},
    review_effort_label,
};
use crate::artifacts::{
    HarnessInvocationStatus as Status, ModelRequest, ModelSelection, ReviewEffortDecision,
    SelectionOrigin, StepExecutionRecord as Execution, TaskMetadata, TranscriptRequest,
};
use crate::harness_catalog::{
    ANTIGRAVITY_DEFAULT_MODEL,
    antigravity::{model_choice, split_effort_suffix},
};
use crate::workflows::types::{HarnessKind, HarnessRole, StepKind, ToolSpec};

fn provider(kind: HarnessKind) -> &'static str {
    match kind.real_kind() {
        HarnessKind::Codex => "Codex",
        HarnessKind::Antigravity => "AGY",
        HarnessKind::OpenCode => "OpenCode",
        HarnessKind::Muse => "Muse",
        HarnessKind::Claude => "Claude Code",
        HarnessKind::Copilot => "Copilot",
        HarnessKind::FakeCodex
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode
        | HarnessKind::FakeMuse
        | HarnessKind::FakeCopilot => unreachable!("real_kind normalizes fake harness variants"),
    }
}
fn model(kind: HarnessKind, value: &str) -> String {
    model_label(model_name(kind, value))
}
fn model_name(kind: HarnessKind, value: &str) -> &str {
    if kind.real_kind() == HarnessKind::Antigravity {
        let (name, _) = model_choice(value, value);
        split_effort_suffix(name).map_or(name, |(m, _)| m)
    } else {
        value
    }
}
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
fn same_model(kind: HarnessKind, left: &str, right: &str) -> bool {
    let (left, right) = (model_name(kind, left), model_name(kind, right));
    same(left, right)
        || (kind.real_kind() != HarnessKind::OpenCode
            && same(&model_label(left), &model_label(right)))
}
fn model_pair_display(
    kind: HarnessKind,
    requested: Option<&str>,
    confirmed: Option<&str>,
) -> (Option<String>, Option<String>, bool) {
    let requested_label = requested.map(|value| model(kind, value));
    let confirmed_label = confirmed.map(|value| model(kind, value));
    let Some((requested, confirmed)) = requested.zip(confirmed) else {
        return (requested_label, confirmed_label, false);
    };
    let mismatch = !same_model(kind, requested, confirmed);
    if mismatch && requested_label == confirmed_label {
        (Some(requested.to_owned()), Some(confirmed.to_owned()), true)
    } else {
        (requested_label, confirmed_label, mismatch)
    }
}
fn level(v: Option<&str>) -> &str {
    v.map_or("Automatic", review_effort_label)
}
fn requested(s: &ModelSelection) -> [String; 3] {
    let embedded = s.model.as_deref().and_then(|v| {
        (s.harness == HarnessKind::Antigravity)
            .then(|| model_choice(v, v).1)
            .flatten()
    });
    [
        provider(s.harness).into(),
        s.model
            .as_deref()
            .map_or_else(|| "Automatic".into(), |m| model(s.harness, m)),
        level(s.effort.as_deref().or(embedded)).into(),
    ]
}
fn confirmed(r: &ModelRequest) -> [Option<String>; 3] {
    let Some(e) = &r.evidence else {
        return [None, None, None];
    };
    [
        e.provider.map(|p| provider(p).into()),
        actual_model(r).map(|m| model(r.selection.harness, m)),
        e.effort
            .as_deref()
            .or_else(|| {
                let value = e.model.as_deref()?;
                if e.provider == Some(HarnessKind::Antigravity) {
                    model_choice(value, value).1
                } else {
                    None
                }
            })
            .map(|v| review_effort_label(v).into()),
    ]
}
fn mismatch(want: &str, got: &str) -> bool {
    want != "Automatic" && !same(want, got)
}
fn warning(icons: IconMode) -> &'static str {
    if icons == IconMode::Ascii { "!" } else { "⚠" }
}
#[cfg(test)]
pub(super) fn compact(r: &ModelRequest, running: bool, icons: IconMode) -> String {
    request_label(r, Some(running), icons)
}

fn resolved_request_fields(
    r: &ModelRequest,
    running: Option<bool>,
    icons: IconMode,
) -> ([String; 3], [bool; 3], bool) {
    let mut fields = requested(&r.selection);
    let (_, confirmed_model, model_mismatch) = model_pair_display(
        r.selection.harness,
        r.selection.model.as_deref(),
        actual_model(r),
    );
    let mut missing = false;
    let mut mismatches = [false; 3];
    for (i, actual) in confirmed(r).into_iter().enumerate() {
        if let Some(value) = actual {
            let value = if i == 1 {
                confirmed_model.clone().unwrap_or(value)
            } else {
                value
            };
            let mismatch = if i == 1 {
                model_mismatch
            } else {
                mismatch(&fields[i], &value)
            };
            mismatches[i] = mismatch;
            fields[i] = if mismatch {
                format!("{value} {}", warning(icons))
            } else {
                value
            };
        } else if i == 2 && r.evidence.as_ref().is_some_and(|e| e.managed) {
            fields[i] = "Provider managed".into();
        } else if running.is_none() {
            continue;
        } else if r.evidence.is_none() {
            missing = true;
        } else {
            fields[i].push_str(if running == Some(true) {
                " · Requested"
            } else {
                " · Unconfirmed"
            });
        }
    }
    (fields, mismatches, missing)
}

pub(super) fn request_label(r: &ModelRequest, running: Option<bool>, icons: IconMode) -> String {
    let (fields, _, missing) = resolved_request_fields(r, running, icons);
    let mut text = fields.join(" / ");
    if missing {
        text.push_str(if running == Some(true) {
            " · Requested"
        } else {
            " · Unconfirmed"
        });
    }
    text
}

pub(super) fn transcript_header_candidates(
    meta: &TaskMetadata,
    e: &Execution,
    icons: IconMode,
) -> Vec<String> {
    let Some(r) = main(meta, e) else {
        return Vec::new();
    };
    let (fields, mismatches, _) = resolved_request_fields(r, None, icons);
    let mut candidates = Vec::new();
    let mut push = |text: String| {
        let text = ascii(&super::sanitize_plain_text(&text), icons);
        if !candidates.contains(&text) {
            candidates.push(text);
        }
    };
    push(format!("{} / {} / {}", fields[0], fields[1], fields[2]));
    if !mismatches[0] {
        push(format!("{} / {}", fields[1], fields[2]));
    }
    if !mismatches[0] && !mismatches[2] {
        push(fields[1].clone());
    }
    candidates
}
fn profile_label(s: &ModelSelection) -> String {
    use crate::artifacts::Difficulty;
    use HarnessRole::*;
    if s.manual {
        return "Manual".into();
    }
    if let Some(tier) = s.role.and_then(crate::harness_config::role_difficulty) {
        return match (tier, s.difficulty) {
            (Difficulty::XHigh, None) | (Difficulty::High, None) => {
                format!("{} fallback", tier.range_label(false))
            }
            _ => tier.range_label(false),
        };
    }
    match s.role {
        Some(ConflictResolution) => "Conflict resolution",
        Some(Git) => "Git",
        Some(WorkflowAsk) => "Ask",
        Some(Explain) => "Explain",
        Some(UiPreview) => "UI Preview",
        Some(Replan) => "Replan",
        Some(Refactor) => "Refactor",
        Some(WorkflowPlan) => "Plan",
        _ => "Workflow",
    }
    .into()
}

fn planned_values(s: &ModelSelection) -> ([String; 3], bool) {
    let mut fields = requested(s);
    let conditional = s.harness == HarnessKind::Antigravity && s.model.is_none();
    if conditional {
        fields[1] = model_label(ANTIGRAVITY_DEFAULT_MODEL);
        if s.effort.is_none() {
            fields[2] = "High".into();
        }
    }
    (fields, conditional)
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Forecast(Vec<[String; 5]>);

impl Forecast {
    pub(in crate::tui) const HEADERS: [&'static str; 5] =
        ["Step", "Provider", "Model", "Effort", "Profile"];

    pub(in crate::tui) fn new(plan: Option<&Execution>) -> Self {
        Self::from_rows(plan.into_iter().flat_map(|e| &e.forecast))
    }

    pub(in crate::tui) fn from_rows<'a>(rows: impl Iterator<Item = &'a ModelSelection>) -> Self {
        Self(
            rows.map(|s| {
                if s.disabled {
                    return Self::disabled_row(&s.step);
                }
                let [provider, model, effort] = planned_values(s).0;
                [title(&s.step), provider, model, effort, profile_label(s)]
            })
            .collect(),
        )
    }

    fn disabled_row(step: &str) -> [String; 5] {
        [
            format!("{} — Disabled", title(step)),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ]
    }

    pub(in crate::tui) fn set_refactor(
        &mut self,
        index: usize,
        minimum: crate::harness_config::RefactorMinimum,
        mode: Option<bool>,
        auto: bool,
        manual: Option<&ModelSelection>,
    ) {
        if minimum == crate::harness_config::RefactorMinimum::Disabled {
            self.0[index] = Self::disabled_row("refactor");
            return;
        }
        let step = match mode {
            None => "Refactor [F: Auto]",
            Some(true) => "Refactor [F: Force]",
            Some(false) => "Refactor [F: Skip]",
        };
        if !mode.unwrap_or(auto) {
            let profile = if mode.is_none() {
                format!("Skipped ({})", minimum.threshold())
            } else {
                "Skipped".into()
            };
            self.0[index] = [
                step.into(),
                String::new(),
                String::new(),
                String::new(),
                profile,
            ];
            return;
        }
        if let Some(selection) = manual {
            self.mark_manual(index, selection);
            self.0[index][0] = step.into();
            return;
        }
        self.0[index][0] = step.into();
        self.0[index][4] = if mode == Some(true) {
            "Forced".into()
        } else {
            minimum.threshold().into()
        };
    }

    pub(in crate::tui) fn push_disabled_refactor(&mut self) {
        self.0.push(Self::disabled_row("refactor"));
    }
    pub(in crate::tui) fn mark_manual(&mut self, index: usize, selection: &ModelSelection) {
        let [provider, model, mut effort] = requested(selection);
        if selection.harness == HarnessKind::OpenCode && selection.effort.is_none() {
            effort = "Default".into();
        }
        self.0[index] = [
            title(&selection.step),
            provider,
            model,
            effort,
            "Manual [Reset]".into(),
        ];
    }

    pub(in crate::tui) fn rows(&self) -> &[[String; 5]] {
        &self.0
    }
}

fn title(id: &str) -> String {
    if let Some(n) = crate::artifacts::rework_number(id) {
        return format!("Rework #{n}");
    }
    let mut chars = id.chars();
    chars.next().map_or_else(String::new, |c| {
        format!("{}{}", c.to_ascii_uppercase(), chars.as_str())
    })
}
pub(super) struct RepairPreview {
    pub provider: &'static str,
    pub model: String,
    pub effort: String,
    pub auto_target: String,
    pub explanation: String,
}

fn explanation(d: &ReviewEffortDecision, manual: Option<&str>, target: &str) -> String {
    let reason = d.reason.as_str();
    let cause = match reason {
        "Persistent High" => " for a repeated High finding".into(),
        r if r.contains(" High") => format!(" for {r} findings"),
        _ => String::new(),
    };
    if let Some(choice) = manual {
        return format!(
            "You chose {}. Auto would use {target}{cause}.",
            review_effort_label(choice)
        );
    }
    let from = d
        .escalation_from
        .as_deref()
        .map_or(target, review_effort_label);
    match reason {
        "Pinned" => format!("Your configured override keeps effort at {target}."),
        "Original" => format!("Same keeps the original {target} effort."),
        "Baseline" => format!(
            "Adaptive kept {target} because the selected findings didn’t warrant an increase."
        ),
        _ if d.escalation_from.is_none() => format!("No automatic increase is available{cause}."),
        _ if d.requested == d.escalation_from && matches!(target, "Max" | "Ultra") => {
            format!("{target} is above the automatic limit of XHigh.")
        }
        _ if d.requested == d.escalation_from => {
            format!("Effort is already at the automatic limit of {target}.")
        }
        "Every repair" => format!("Always higher raised effort from {from} to {target}."),
        _ => format!("Adaptive raised effort from {from} to {target}{cause}."),
    }
}

pub(super) fn repair_preview(draft: &super::ReviewDraft) -> Option<RepairPreview> {
    let context = draft.context.as_ref()?;
    let auto = draft.recommendation()?;
    let implicit = auto.harness == HarnessKind::Antigravity && context.requested_model.is_none();
    let name = match context.requested_model.as_deref() {
        Some(id) => model(auto.harness, id),
        None if implicit => model_label(ANTIGRAVITY_DEFAULT_MODEL),
        None => "Automatic".into(),
    };
    let target = auto
        .requested
        .as_deref()
        .map(review_effort_label)
        .unwrap_or(if implicit { "High" } else { "Provider" });
    let manual = draft.effort.as_deref();
    Some(RepairPreview {
        provider: auto.harness.display_name(),
        model: name,
        effort: manual.map_or_else(
            || format!("Auto · {target}"),
            |v| review_effort_label(v).into(),
        ),
        auto_target: target.into(),
        explanation: explanation(&auto, manual, target),
    })
}

pub(super) fn adjustment(d: &ReviewEffortDecision) -> String {
    let reason = match d.reason.as_str() {
        "Manual" => "Manually selected",
        "Pinned" => "Manual effort preserved",
        "Original" => "Keep original effort",
        "Persistent High" => "Repeated High finding",
        "Baseline" => "Below threshold (2 High, repeated High or 5 High and Medium combined)",
        other => other,
    };
    let change = if d.escalation_from.is_some() && d.requested == d.escalation_from {
        format!(
            "Unchanged at escalation limit ({})",
            level(d.requested.as_deref())
        )
    } else if d.requested == d.baseline {
        if !d.manual
            && (matches!(d.reason.as_str(), "Every repair" | "Persistent High")
                || d.reason.contains(" High"))
        {
            "Unchanged · No supported increase".to_owned()
        } else {
            "Unchanged".to_owned()
        }
    } else {
        format!("Adjusted to {}", level(d.requested.as_deref()))
    };
    format!(
        "{} · Original effort {} · {change} · {reason}",
        d.mode.label(),
        level(d.baseline.as_deref())
    )
}

fn requests<'a>(
    meta: &'a TaskMetadata,
    e: &Execution,
) -> impl DoubleEndedIterator<Item = &'a ModelRequest> {
    let seq = e.sequence;
    meta.step_executions.iter().flat_map(move |owner| {
        owner.requests.iter().filter(move |r| {
            owner
                .transcript_routes
                .iter()
                .find(|(index, _)| *index == r.index)
                .map_or(owner.sequence, |(_, dest)| *dest)
                == seq
        })
    })
}
fn auxiliary(e: &Execution, r: &ModelRequest) -> bool {
    if !crate::harness_adapters::is_isolated_plan_auxiliary_invocation(&r.selection.step) {
        return false;
    }
    if !e.interactive_import {
        return true;
    }
    // On an imported Plan, keep Classification as the primary row when present;
    // fall back to Labeling only when it is the sole workflow request.
    r.selection.step == crate::harness_adapters::PLAN_LABELING_INVOCATION
        && e.requests.iter().any(|other| {
            other.selection.step == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION
        })
}
pub(super) fn main<'a>(meta: &'a TaskMetadata, e: &Execution) -> Option<&'a ModelRequest> {
    requests(meta, e).rev().find(|r| !auxiliary(e, r))
}
fn is_running(meta: &TaskMetadata, e: &Execution, r: &ModelRequest) -> bool {
    r.status == Status::Running
        && e.completed_at.is_none()
        && matches!(
            meta.status,
            crate::artifacts::TaskStatus::Running | crate::artifacts::TaskStatus::WaitingForUser
        )
}
fn status(meta: &TaskMetadata, e: &Execution, r: &ModelRequest) -> String {
    if r.status == Status::Running && !is_running(meta, e, r) {
        "Interrupted".into()
    } else if e.outcome == Some(crate::artifacts::StepStatus::WaitingForUser)
        && r.status == Status::Failed
    {
        "Failed".into()
    } else if let Some(status) = e.outcome {
        format!("{status:?}")
    } else if meta.step(&e.step_id).is_some_and(|s| {
        s.attempts == e.attempt && s.status == crate::artifacts::StepStatus::Failed
    }) {
        "Failed".into()
    } else {
        format!("{:?}", r.status)
    }
}
fn origin(o: SelectionOrigin) -> &'static str {
    match o {
        SelectionOrigin::Profile => "Inherited from profile",
        SelectionOrigin::RoleOverride => "Role override",
        SelectionOrigin::Diagram => "Workflow diagram",
        SelectionOrigin::TaskApproval => "Task approval",
        SelectionOrigin::StepOverride => "Step override",
        SelectionOrigin::Catalog => "Catalog default",
        SelectionOrigin::Provider => "Provider selection",
        SelectionOrigin::Rework => "Review repair",
    }
}
pub(super) fn ascii(text: &str, icons: IconMode) -> String {
    if icons == IconMode::Ascii {
        text.replace('⚠', "!")
            .replace('·', "-")
            .replace('→', "->")
            .replace('↑', "up")
            .replace('↓', "down")
    } else {
        text.into()
    }
}
pub(super) fn attempts(meta: &TaskMetadata) -> impl Iterator<Item = &Execution> {
    meta.step_executions.iter().filter(|e| {
        e.role == Some(HarnessRole::ConflictResolution)
            || !e.requests.is_empty()
            || e.invocation.is_some()
            || meta
                .graph
                .as_ref()
                .and_then(|g| g.step(crate::artifacts::configuration_id(&e.step_id)))
                .map_or_else(
                    || {
                        matches!(
                            crate::artifacts::configuration_id(&e.step_id),
                            "plan" | "replan" | "review" | "git" | "ask" | "implement" | "refactor"
                        )
                    },
                    |s| {
                        matches!(
                            s.kind,
                            StepKind::Harness
                                | StepKind::Tool {
                                    tool: ToolSpec::Git { .. }
                                }
                        )
                    },
                )
    })
}
fn rank(level: &str) -> Option<usize> {
    [
        "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
    ]
    .iter()
    .position(|v| same(v, level))
}
fn changes(prev: &ModelRequest, r: &ModelRequest) -> Option<String> {
    let mut fields = Vec::new();
    let old = requested(&prev.selection);
    let new = requested(&r.selection);
    let mut before = confirmed(prev);
    let mut after = confirmed(r);
    let prev_actual = actual_model(prev);
    let next_actual = actual_model(r);
    before[1] = prev_actual.map(|v| model(prev.selection.harness, v));
    after[1] = next_actual.map(|v| model(r.selection.harness, v));
    let model_same = match (prev_actual, next_actual) {
        (Some(a), Some(b)) => same_model(r.selection.harness, a, b),
        _ => match (
            prev.selection.model.as_deref(),
            r.selection.model.as_deref(),
        ) {
            (None, None) => true,
            (Some(a), Some(b)) => same_model(r.selection.harness, a, b),
            _ => false,
        },
    };
    for i in 0..3 {
        let (a, b) = match (&before[i], &after[i]) {
            (Some(a), Some(b)) => (a, b),
            _ => (&old[i], &new[i]),
        };
        let unchanged = if i == 1 { model_same } else { same(a, b) };
        if unchanged {
            continue;
        }
        let change = match i {
            0 => "provider",
            1 => "model",
            _ => match (rank(a), rank(b)) {
                (Some(x), Some(y)) if y > x => "effort ↑",
                (Some(x), Some(y)) if y < x => "effort ↓",
                _ => "effort",
            },
        };
        fields.push(change);
    }
    (!fields.is_empty()).then(|| fields.join(", "))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryColumn {
    Step,
    Status,
    Cost,
    In,
    Out,
    Cached,
    Provider,
    Model,
    Effort,
    Confirmed,
    Notes,
}

impl HistoryColumn {
    pub(super) const fn header(self) -> &'static str {
        match self {
            Self::Step => "Step",
            Self::Status => "Status",
            Self::Cost => "Cost",
            Self::In => "In",
            Self::Out => "Out",
            Self::Cached => "Cached",
            Self::Provider => "Provider",
            Self::Model => "Model",
            Self::Effort => "Effort",
            Self::Confirmed => "Confirmed",
            Self::Notes => "Notes",
        }
    }

    pub(super) const fn right_aligned(self) -> bool {
        matches!(self, Self::Cost | Self::In | Self::Out | Self::Cached)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct HistoryCells {
    pub step: String,
    pub cost: String,
    pub tokens_in: String,
    pub tokens_out: String,
    pub cached: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub confirmed: String,
    pub notes: String,
}

impl HistoryCells {
    pub(super) fn value(&self, column: HistoryColumn) -> &str {
        match column {
            HistoryColumn::Step => &self.step,
            HistoryColumn::Status => "",
            HistoryColumn::Cost => &self.cost,
            HistoryColumn::In => &self.tokens_in,
            HistoryColumn::Out => &self.tokens_out,
            HistoryColumn::Cached => &self.cached,
            HistoryColumn::Provider => &self.provider,
            HistoryColumn::Model => &self.model,
            HistoryColumn::Effort => &self.effort,
            HistoryColumn::Confirmed => &self.confirmed,
            HistoryColumn::Notes => &self.notes,
        }
    }

    pub(super) fn values_mut(&mut self) -> [&mut String; 10] {
        [
            &mut self.step,
            &mut self.cost,
            &mut self.tokens_in,
            &mut self.tokens_out,
            &mut self.cached,
            &mut self.provider,
            &mut self.model,
            &mut self.effort,
            &mut self.confirmed,
            &mut self.notes,
        ]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct HistoryRow {
    pub sequence: u32,
    pub status: String,
    pub settings: Vec<HistoryCells>,
}

impl HistoryRow {
    pub(super) fn value(&self, setting: usize, column: HistoryColumn) -> &str {
        if column == HistoryColumn::Status {
            return if setting == 0 { &self.status } else { "" };
        }
        self.settings
            .get(setting)
            .map_or("", |cells| cells.value(column))
    }
}

pub(super) fn history_columns(rows: &[HistoryRow]) -> Vec<HistoryColumn> {
    let mut columns = vec![HistoryColumn::Step];
    if rows.iter().any(|row| row.status != "Completed") {
        columns.push(HistoryColumn::Status);
    }
    columns.extend([
        HistoryColumn::Cost,
        HistoryColumn::In,
        HistoryColumn::Out,
        HistoryColumn::Cached,
        HistoryColumn::Provider,
        HistoryColumn::Model,
        HistoryColumn::Effort,
        HistoryColumn::Confirmed,
    ]);
    if rows
        .iter()
        .flat_map(|row| &row.settings)
        .any(|setting| !setting.notes.is_empty())
    {
        columns.push(HistoryColumn::Notes);
    }
    columns
}

fn actual_model(r: &ModelRequest) -> Option<&str> {
    let evidence = r.evidence.as_ref()?;
    evidence
        .model_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .or(evidence.model.as_deref())
        .filter(|v| !v.trim().is_empty())
}

fn fallbacks(r: &ModelRequest) -> impl Iterator<Item = &str> {
    [
        r.selection.fallback.as_deref(),
        r.evidence.as_ref().and_then(|e| e.fallback.as_deref()),
    ]
    .into_iter()
    .flatten()
    .filter(|reason| !reason.trim().is_empty())
}

fn repair_note(reason: &str) -> String {
    let reason = match reason {
        "Manual" | "Pinned" => "manual effort",
        "Original" => "original effort",
        "Persistent High" => "repeated High finding",
        "Baseline" => "below escalation threshold",
        "Every repair" => "every repair",
        other => {
            if let Some((count, severity @ ("High" | "High or Medium"))) = other.split_once(' ')
                && let Ok(n) = count.parse::<usize>()
            {
                return format!("Review repair ({n} {severity} findings)");
            }
            return "Review repair".into();
        }
    };
    format!("Review repair ({reason})")
}

pub(super) fn selection_details(meta: &TaskMetadata, e: &Execution) -> String {
    let mut selections = Vec::new();
    let mut classification = Vec::new();
    let mut labeling = Vec::new();
    for r in requests(meta, e) {
        let s = &r.selection;
        let [provider, _, effort] = requested(s);
        let mut lines = vec![
            format!("Provider: {provider} ({})", origin(s.provider_origin)),
            format!(
                "Model: {} ({})",
                s.model.as_deref().unwrap_or("Automatic"),
                origin(s.model_origin)
            ),
            format!("Effort: {effort} ({})", origin(s.effort_origin)),
        ];
        if s.manual {
            lines.push("Manually selected".into());
        }
        if let Some(plan) = s.plan {
            lines.push(format!("Plan execution {plan}"));
        }
        if let Some(d) = s.difficulty {
            let score = s
                .plan
                .and_then(|seq| meta.execution(seq))
                .and_then(|plan| plan.difficulty.as_ref())
                .filter(|a| a.tier() == Some(d))
                .and_then(|a| a.score());
            lines.push(format!(
                "Difficulty: {}",
                d.compact(score, usize::MAX, false)
            ));
        } else if s.plan.is_some() && !s.manual {
            lines.push(format!("Difficulty unavailable ({})", profile_label(s)));
        }
        for reason in fallbacks(r) {
            let line = format!("Fallback: {reason}");
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        if let Some(d) = &s.rework {
            lines.push(adjustment(d));
        }
        let detail = lines.join("\n");
        let selections = if r.selection.step == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION
        {
            &mut classification
        } else if r.selection.step == crate::harness_adapters::PLAN_LABELING_INVOCATION {
            &mut labeling
        } else {
            &mut selections
        };
        if !selections.contains(&detail) {
            selections.push(detail);
        }
    }
    let mut blocks: Vec<_> = selections
        .into_iter()
        .enumerate()
        .map(|(i, selection)| format!("Selection {}\n{selection}", i + 1))
        .collect();
    blocks.extend(
        classification
            .iter()
            .map(|s| format!("Classification\n{s}")),
    );
    blocks.extend(labeling.iter().map(|s| format!("Labeling\n{s}")));
    let mut seen_plans = std::collections::BTreeSet::new();
    for seq in (e.step_id == "plan")
        .then_some(e.sequence)
        .into_iter()
        .chain(requests(meta, e).filter_map(|r| r.selection.plan))
    {
        if seen_plans.insert(seq)
            && let Some(plan) = meta.execution(seq).filter(|p| p.step_id == "plan")
        {
            if let Some(details) = plan.difficulty.as_ref().and_then(|a| a.details(false)) {
                blocks.push(format!("Plan execution {seq}\n{details}"));
            }
            let forecast = Forecast::new(Some(plan));
            if !forecast.rows().is_empty() {
                blocks.push(format!(
                    "Original forecast\n{}",
                    forecast
                        .rows()
                        .iter()
                        .map(|row| row.join(" / "))
                        .collect::<Vec<_>>()
                        .join("\n")
                ));
            }
        }
    }
    let classifications = e
        .transcripts
        .iter()
        .filter_map(|t| match t.request {
            TranscriptRequest::Classification { invocation, .. } => Some(invocation),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        .max(usize::from(!classification.is_empty()));
    let explains = e
        .transcripts
        .iter()
        .filter(|t| matches!(t.request, TranscriptRequest::Explain { .. }))
        .count();
    let labelings = e
        .transcripts
        .iter()
        .filter_map(|t| match t.request {
            TranscriptRequest::Labeling { invocation } => Some(invocation),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        .max(usize::from(!labeling.is_empty()));
    for (label, count) in [
        ("Classification", classifications),
        ("Labeling", labelings),
        ("Explain", explains),
    ] {
        if count > 0 {
            blocks.push(format!("{label}: {count}"));
        }
    }
    blocks.join("\n\n")
}

fn transition(want: String, got: Option<&str>) -> String {
    match got {
        Some(value) if want == "Automatic" => value.into(),
        Some(value) if !same(&want, value) => format!("{want} → {value}"),
        _ => want,
    }
}

#[allow(dead_code)]
pub(super) fn history(meta: &TaskMetadata, full: bool) -> Vec<HistoryRow> {
    history_with_usage(meta, full, &std::collections::BTreeMap::new())
}

pub(super) fn history_with_usage(
    meta: &TaskMetadata,
    full: bool,
    usage: &std::collections::BTreeMap<u32, super::task_cost::AttemptUsage>,
) -> Vec<HistoryRow> {
    history_rows(meta, full, None, usage)
}

#[derive(Debug, Clone)]
pub(super) struct StepHistory {
    pub rows: Vec<HistoryRow>,
    pub markdown: std::sync::Arc<str>,
}

impl StepHistory {
    #[allow(dead_code)]
    pub(super) fn capture(meta: &TaskMetadata, step: &str) -> Option<Self> {
        Self::capture_with_usage(meta, step, &std::collections::BTreeMap::new())
    }

    pub(super) fn capture_with_usage(
        meta: &TaskMetadata,
        step: &str,
        usage: &std::collections::BTreeMap<u32, super::task_cost::AttemptUsage>,
    ) -> Option<Self> {
        let ordered = |full| {
            let mut rows = history_rows(meta, full, Some(step), usage);
            rows.sort_by_key(|row| row.sequence);
            rows
        };
        let rows = ordered(false);
        if rows.is_empty() {
            return None;
        }
        Some(Self {
            rows,
            markdown: format_history(ordered(true)).into(),
        })
    }
}

fn history_rows(
    meta: &TaskMetadata,
    full: bool,
    step: Option<&str>,
    usage: &std::collections::BTreeMap<u32, super::task_cost::AttemptUsage>,
) -> Vec<HistoryRow> {
    let ids: Vec<_> = meta
        .step_executions
        .iter()
        .flat_map(|e| e.requests.iter().filter(move |r| !auxiliary(e, r)))
        .flat_map(|r| {
            [r.selection.model.as_deref(), actual_model(r)]
                .into_iter()
                .flatten()
                .map(|id| model_name(r.selection.harness, id))
        })
        .collect();
    let labels = model_labels(ids.iter().copied());
    let labels: std::collections::HashMap<_, _> = ids.into_iter().zip(labels).collect();
    let mut attempt_counts: std::collections::BTreeMap<&str, usize> =
        std::collections::BTreeMap::new();
    for e in attempts(meta) {
        *attempt_counts.entry(e.step_id.as_str()).or_default() += 1;
    }
    attempts(meta)
        .filter(|e| step.is_none_or(|id| e.step_id == id))
        .map(|e| {
            let name = if e.role == Some(HarnessRole::ConflictResolution) {
                "Conflict resolution".into()
            } else {
                title(&e.step_id)
            };
            let mut settings = Vec::new();
            let mut final_index = 0;
            let mut fallback_flags = Vec::new();
            for r in requests(meta, e).filter(|r| !auxiliary(e, r)) {
                let s = &r.selection;
                let [provider, _, effort] = requested(s);
                let [actual_provider, _, reported] = confirmed(r);
                let label = |id: &str| {
                    if full {
                        id.to_owned()
                    } else {
                        labels[model_name(s.harness, id)].clone()
                    }
                };
                let actual = actual_model(r);
                let model = transition(
                    s.model.as_deref().map_or_else(|| "Automatic".into(), label),
                    actual.map(label).as_deref(),
                );
                let effort = if reported.is_some() {
                    transition(effort, reported.as_deref())
                } else if r.evidence.as_ref().is_some_and(|v| v.managed) {
                    "Managed".into()
                } else {
                    format!("{effort} (req)")
                };
                let confirmation = if actual.is_some() {
                    "Yes"
                } else if is_running(meta, e, r) {
                    "Pending"
                } else {
                    "No"
                };
                let cells = HistoryCells {
                    provider: transition(provider, actual_provider.as_deref()),
                    model,
                    effort,
                    confirmed: confirmation.into(),
                    ..Default::default()
                };
                final_index = settings
                    .iter()
                    .position(|setting| setting == &cells)
                    .unwrap_or_else(|| {
                        settings.push(cells);
                        fallback_flags.push([false; 3]);
                        settings.len() - 1
                    });
                for reason in fallbacks(r) {
                    let lower = reason.to_ascii_lowercase();
                    let index = if lower.contains("effort") {
                        1
                    } else if lower.contains("model") {
                        0
                    } else {
                        2
                    };
                    fallback_flags[final_index][index] = true;
                }
            }
            for (setting, flags) in settings.iter_mut().zip(fallback_flags) {
                setting.notes = ["Model fallback", "Effort fallback", "Fallback"]
                    .into_iter()
                    .zip(flags)
                    .filter_map(|(label, present)| present.then_some(label))
                    .collect::<Vec<_>>()
                    .join(" · ");
            }
            let main_request = main(meta, e);
            let mut notes: Vec<_> = main_request
                .and_then(|r| r.selection.rework.as_ref())
                .or(e.review_effort.as_ref())
                .map(|decision| repair_note(&decision.reason))
                .into_iter()
                .collect();
            use crate::artifacts::RetryCause;
            if let Some(cause) = e.retry_cause.or_else(|| {
                crate::artifacts::rework_number(&e.step_id)?;
                meta.step(&e.step_id)?
                    .retry_state
                    .rework
                    .as_ref()
                    .filter(|_| e.attempt == 1)
                    .map(|o| RetryCause::Rework(o.trigger))
            }) {
                notes.push(match cause {
                    RetryCause::Validation => "Output validation failed".into(),
                    RetryCause::Process => "Process failed".into(),
                    RetryCause::Automatic => "Automatic retry after failure".into(),
                    RetryCause::Manual => "Manual retry".into(),
                    RetryCause::Rework(trigger) => {
                        use crate::artifacts::ReworkTrigger;
                        match trigger {
                            ReworkTrigger::Checkpoint => "Manual rework",
                            ReworkTrigger::Tests => "Tests failed",
                            ReworkTrigger::Review => "Review feedback",
                            ReworkTrigger::DeliveryTests => "Delivery tests failed",
                            ReworkTrigger::GitTests => "Git tests failed",
                        }
                        .into()
                    }
                });
            }
            let outcome = if let Some(r) = main_request {
                if let Some(prev) = meta
                    .step_executions
                    .iter()
                    .rev()
                    .find(|p| p.sequence < e.sequence && p.step_id == e.step_id)
                    .and_then(|p| main(meta, p))
                {
                    notes.extend(changes(prev, r));
                }
                status(meta, e, r)
            } else {
                settings.push(HistoryCells {
                    provider: "—".into(),
                    model: "—".into(),
                    effort: "—".into(),
                    confirmed: "—".into(),
                    ..Default::default()
                });
                e.outcome.map_or_else(|| "—".into(), |v| format!("{v:?}"))
            };
            let first = &mut settings[0];
            let count = attempt_counts.get(e.step_id.as_str()).copied().unwrap_or(1);
            first.step = if crate::artifacts::rework_number(&e.step_id).is_some()
                && (count > 1 || e.attempt != 1)
            {
                format!("{name} · attempt {}", e.attempt)
            } else if count > 1 || e.attempt != 1 {
                format!("{name} #{}", e.attempt)
            } else {
                name
            };
            let (cost, tokens_in, tokens_out, cached) = match usage.get(&e.sequence) {
                Some(usage) => (
                    usage.cost_text(),
                    usage.tokens_in_compact(),
                    usage.tokens_out_compact(),
                    usage.cached_compact(),
                ),
                None => ("—".into(), "—".into(), "—".into(), "—".into()),
            };
            first.cost = cost;
            if main_request.is_some() {
                first.tokens_in = tokens_in;
                first.tokens_out = tokens_out;
                first.cached = cached;
            } else {
                first.tokens_in = "—".into();
                first.tokens_out = "—".into();
                first.cached = "—".into();
            }
            let target = &mut settings[final_index];
            for note in notes {
                if !target.notes.is_empty() {
                    target.notes.push_str(" · ");
                }
                target.notes.push_str(&note);
            }
            HistoryRow {
                sequence: e.sequence,
                status: outcome,
                settings,
            }
        })
        .collect()
}

#[allow(dead_code)]
pub(super) fn history_markdown(meta: &TaskMetadata) -> String {
    history_markdown_with_usage(meta, &std::collections::BTreeMap::new())
}

pub(super) fn history_markdown_with_usage(
    meta: &TaskMetadata,
    usage: &std::collections::BTreeMap<u32, super::task_cost::AttemptUsage>,
) -> String {
    format_history(history_with_usage(meta, true, usage))
}

fn format_history(rows: Vec<HistoryRow>) -> String {
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\\', "\\\\")
            .replace('|', "\\|")
            .replace("\r\n", "\n")
            .replace(['\r', '\n'], "<br>")
    }
    let columns = history_columns(&rows);
    let headers = columns
        .iter()
        .map(|column| column.header())
        .collect::<Vec<_>>();
    let separator = columns
        .iter()
        .map(|column| {
            if column.right_aligned() {
                "---:"
            } else {
                "---"
            }
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let mut result = format!("| {} |\n| {separator} |", headers.join(" | "));
    for row in rows {
        let cells = columns
            .iter()
            .map(|&column| {
                let mut values = (0..row.settings.len())
                    .map(|setting| escape(row.value(setting, column)))
                    .collect::<Vec<_>>();
                while values.last().is_some_and(String::is_empty) {
                    values.pop();
                }
                values.join("<br>")
            })
            .collect::<Vec<_>>();
        result.push_str(&format!("\n| {} |", cells.join(" | ")));
    }
    result
}

#[test]
fn history_review_repair_notes() {
    for (reason, label) in [
        ("Manual", "manual effort"),
        ("Pinned", "manual effort"),
        ("Original", "original effort"),
        ("Baseline", "below escalation threshold"),
        ("Persistent High", "repeated High finding"),
        ("2 High", "2 High findings"),
        ("5 High or Medium", "5 High or Medium findings"),
    ] {
        assert_eq!(repair_note(reason), format!("Review repair ({label})"));
    }
    assert_eq!(repair_note("other"), "Review repair");
}

#[test]
fn review_repair_explanations() {
    let mut d = ReviewEffortDecision {
        review_step: "review".into(),
        index: 1,
        mode: crate::harness_config::ReviewReworkEffort::Adaptive,
        harness: HarnessKind::Codex,
        model: None,
        baseline: Some("medium".into()),
        requested: Some("high".into()),
        manual: false,
        escalation_from: Some("medium".into()),
        increased: true,
        reason: "2 High".into(),
        highs: Vec::new(),
    };
    assert_eq!(
        explanation(&d, Some("low"), "High"),
        "You chose Low. Auto would use High for 2 High findings."
    );
    for (reason, expected) in [
        (
            "2 High",
            "Adaptive raised effort from Medium to High for 2 High findings.",
        ),
        ("Persistent High", "for a repeated High finding."),
        ("5 High or Medium", "for 5 High or Medium findings."),
        (
            "Every repair",
            "Always higher raised effort from Medium to High.",
        ),
        ("Original", "Same keeps the original High effort."),
        ("Pinned", "Your configured override keeps effort at High."),
        (
            "Baseline",
            "Adaptive kept High because the selected findings didn’t warrant an increase.",
        ),
    ] {
        d.reason = reason.into();
        assert!(explanation(&d, None, "High").ends_with(expected));
    }
    d.reason = "Every repair".into();
    d.escalation_from = d.requested.clone();
    assert_eq!(
        explanation(&d, None, "High"),
        "Effort is already at the automatic limit of High."
    );
    for level in ["Max", "Ultra"] {
        d.requested = Some(level.into());
        d.escalation_from = d.requested.clone();
        assert_eq!(
            explanation(&d, None, level),
            format!("{level} is above the automatic limit of XHigh.")
        );
    }
    d.escalation_from = None;
    assert_eq!(
        explanation(&d, None, "High"),
        "No automatic increase is available."
    );
}
