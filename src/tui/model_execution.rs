//! Presentation of recorded workflow requests. Never use billing defaults as provider evidence.
use super::{
    IconMode,
    model_labels::{model_label, model_labels},
    review_effort_label,
};
use crate::artifacts::{
    HarnessInvocationStatus as Status, ModelRequest, ModelSelection, ReviewEffortDecision,
    SelectionOrigin, StepExecutionRecord as Execution, TaskMetadata, TranscriptRequest,
    TranscriptStatus,
};
use crate::harness_catalog::{
    ANTIGRAVITY_DEFAULT_MODEL,
    antigravity::{model_choice, split_effort_suffix},
};
use crate::workflows::types::{HarnessKind, HarnessRole, StepKind, ToolSpec};

fn provider(kind: HarnessKind) -> &'static str {
    match kind.real_kind() {
        HarnessKind::Antigravity => "AGY",
        HarnessKind::OpenCode => "OpenCode",
        _ => "Codex",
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
pub(super) fn compact(r: &ModelRequest, running: bool, icons: IconMode) -> String {
    let mut fields = requested(&r.selection);
    let (_, confirmed_model, model_mismatch) = model_pair_display(
        r.selection.harness,
        r.selection.model.as_deref(),
        actual_model(r),
    );
    let mut missing = false;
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
            fields[i] = if mismatch {
                format!("{value} {}", warning(icons))
            } else {
                value
            };
        } else if i == 2 && r.evidence.as_ref().is_some_and(|e| e.managed) {
            fields[i] = "Provider managed".into();
        } else if r.evidence.is_none() {
            missing = true;
        } else {
            fields[i].push_str(if running {
                " · Requested"
            } else {
                " · Unconfirmed"
            });
        }
    }
    let mut text = fields.join(" / ");
    if missing {
        text.push_str(if running {
            " · Requested"
        } else {
            " · Unconfirmed"
        });
    }
    text
}
fn profile_label(s: &ModelSelection) -> &'static str {
    use HarnessRole::*;
    match s.role {
        Some(ImplementHigh | ReviewHigh) => "High",
        Some(ImplementMedium | ReviewMedium) => "Medium",
        Some(ImplementLow | ReviewLow) => "Low",
        Some(ConflictResolution) => "Conflict resolution",
        Some(Git) => "Git",
        Some(WorkflowAsk) => "Ask",
        Some(WorkflowPlan) => "Plan",
        _ => "Workflow",
    }
}

fn profile(s: &ModelSelection) -> String {
    let rating = profile_label(s);
    let mut why = format!("{rating} profile");
    if s.manual {
        why.push_str(" · Manually selected");
    }
    if let Some(d) = s.difficulty {
        why.push_str(&format!(" · {d:?} difficulty"));
    } else if s.plan.is_some() && !s.manual {
        why.push_str(" · Difficulty unavailable");
    }
    if let Some(f) = &s.fallback {
        why.push_str(&format!(" · {f}"));
    }
    why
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
        Self(
            plan.into_iter()
                .flat_map(|e| &e.forecast)
                .map(|s| {
                    let [provider, model, effort] = planned_values(s).0;
                    [
                        title(&s.step),
                        provider,
                        model,
                        effort,
                        profile_label(s).into(),
                    ]
                })
                .collect(),
        )
    }

    pub(in crate::tui) fn rows(&self) -> &[[String; 5]] {
        &self.0
    }
}

fn title(id: &str) -> String {
    let mut chars = id.chars();
    chars.next().map_or_else(String::new, |c| {
        format!("{}{}", c.to_ascii_uppercase(), chars.as_str())
    })
}
pub(super) fn repair_preview(draft: &super::ReviewDraft) -> Option<String> {
    let context = draft.context.as_ref()?;
    let auto = draft.recommendation()?;
    let manual = draft
        .effort
        .as_deref()
        .map(|value| context.resolve(&draft.checkpoint.artifact, &draft.indices(), Some(value)));
    let choice = manual.as_ref().unwrap_or(&auto);
    let conditional =
        choice.harness == HarnessKind::Antigravity && context.requested_model.is_none();
    let name = context.requested_model.as_deref().map_or_else(
        || {
            if conditional {
                model_label(ANTIGRAVITY_DEFAULT_MODEL)
            } else {
                "Automatic".into()
            }
        },
        |id| model(choice.harness, id),
    );
    let effort = |d: &ReviewEffortDecision| {
        level(d.requested.as_deref().or(conditional.then_some("High"))).to_owned()
    };
    let mut text = format!(
        "Rework with\nNext Implement repair · {} / {name} / {} · Planned{}\n{}",
        provider(choice.harness),
        effort(choice),
        if conditional { " · If available" } else { "" },
        adjustment(choice)
    );
    if manual.is_some() {
        text.push_str(&format!(
            "\nAuto would use {} · {}",
            effort(&auto),
            adjustment(&auto)
        ));
    }
    Some(text)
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
fn auxiliary(r: &ModelRequest) -> bool {
    r.selection.step == crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION
}
pub(super) fn main<'a>(meta: &'a TaskMetadata, e: &Execution) -> Option<&'a ModelRequest> {
    requests(meta, e).rev().find(|r| !auxiliary(r))
}
pub(super) fn summary(meta: &TaskMetadata, e: &Execution, icons: IconMode) -> Option<String> {
    let r = main(meta, e)?;
    Some(compact(r, is_running(meta, e, r), icons))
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
        SelectionOrigin::StepOverride => "Step override",
        SelectionOrigin::Catalog => "Catalog default",
        SelectionOrigin::Provider => "Provider selection",
        SelectionOrigin::Rework => "Review repair",
    }
}
fn comparison(r: &ModelRequest, running: bool, icons: IconMode) -> String {
    let s = &r.selection;
    let e = r.evidence.as_ref();
    let mut lines = vec!["Requested  /  Confirmed".into()];
    let want = requested(s);
    let got = confirmed(r);
    let model_mismatch = match (s.model.as_deref(), actual_model(r)) {
        (Some(requested), Some(confirmed)) => !same_model(s.harness, requested, confirmed),
        _ => false,
    };
    for (i, label) in ["Provider", "Model", "Effort"].into_iter().enumerate() {
        let request = if i == 1 {
            s.model.as_ref().unwrap_or(&want[i])
        } else {
            &want[i]
        };
        let actual = if let Some(value) = &got[i] {
            let raw = if i == 1 {
                e.and_then(|v| v.model_id.as_ref().or(v.model.as_ref()))
                    .unwrap_or(value)
            } else {
                value
            };
            let differs = if i == 1 {
                model_mismatch
            } else {
                mismatch(&want[i], value)
            };
            if differs {
                format!("{raw} {}", warning(icons))
            } else {
                raw.clone()
            }
        } else if i == 2 && e.is_some_and(|v| v.managed) {
            "Provider managed".into()
        } else if running {
            "Requested".into()
        } else {
            "Unconfirmed".into()
        };
        lines.push(format!("{label}  {request} / {actual}"));
    }
    if let Some(e) = e {
        if let Some(name) = &e.backend {
            lines.push(format!("Backend  {name}"));
        }
        if let Some(name) = &e.thread_default {
            lines.push(format!("Thread default  {name}"));
        }
        if e.model_id.is_some() {
            lines.push(format!("Negotiated  {}", compact(r, running, icons)));
        }
        if let Some(reason) = &e.fallback {
            lines.push(reason.clone());
        }
    }
    lines.extend([
        "".into(),
        "Why this selection?".into(),
        profile(s),
        format!(
            "Provider  {}\nModel  {}\nEffort  {}",
            origin(s.provider_origin),
            origin(s.model_origin),
            origin(s.effort_origin)
        ),
    ]);
    if let Some(plan) = s.plan {
        lines.push(format!("Plan execution {plan}"));
    }
    if let Some(d) = &s.rework {
        lines.push(adjustment(d));
    }
    lines.join("\n")
}
#[derive(Debug, Clone)]
pub(super) struct Details {
    pub summary: String,
    pub body: String,
    pub saved_scroll: Option<usize>,
    pub hit: Option<ratatui::layout::Rect>,
}
pub(super) fn details(meta: &TaskMetadata, e: &Execution) -> Option<Details> {
    let r = main(meta, e)?;
    let name = if e.role == Some(HarnessRole::ConflictResolution) {
        "Conflict resolution".into()
    } else {
        title(&e.step_id)
    };
    let mut body = format!(
        "Model details\n{name} · Attempt {} · {}",
        e.attempt,
        status(meta, e, r)
    );
    let all = requests(meta, e).collect::<Vec<_>>();
    let classification_transcript = e
        .transcripts
        .iter()
        .find(|t| matches!(t.request, TranscriptRequest::Classification { .. }));
    let mut classification_attempt = 0u32;
    for item in all
        .iter()
        .rev()
        .filter(|r| !auxiliary(r))
        .chain(all.iter().filter(|r| auxiliary(r)))
    {
        let mut running = is_running(meta, e, item);
        if all.len() > 1 {
            let index = item.index;
            let (label, outcome) = if auxiliary(item) {
                classification_attempt += 1;
                let label = if classification_attempt == 1 {
                    format!("Classification attempt {classification_attempt} (request {index})")
                } else {
                    format!(
                        "Classification attempt {classification_attempt} (repair, request {index})"
                    )
                };
                let outcome = if let Some(t) = classification_transcript {
                    running = t.status == TranscriptStatus::Running;
                    format!("{:?}", t.status)
                } else {
                    format!("{:?}", item.status)
                };
                (label, outcome)
            } else {
                (format!("Request {index}"), format!("{:?}", item.status))
            };
            body.push_str(&format!("\n\n{label} · {outcome}"));
        }
        body.push_str("\n\n");
        body.push_str(&comparison(item, running, IconMode::Unicode));
    }
    for t in &e.transcripts {
        if let TranscriptRequest::Explain { number, request_id } = t.request {
            body.push_str(&format!("\n\nExplain {number} · {:?}", t.status));
            if let Some(record) = meta
                .steps
                .iter()
                .flat_map(|s| &s.explanation_usage)
                .find(|v| v.request_id == request_id)
            {
                let evidence = record.evidence.as_deref();
                // Older ACP replies recorded the active session label. A Codex
                // usage model, even after success, may only be the thread default.
                let actual = match evidence {
                    Some(e) => e.model_id.as_ref().or(e.model.as_ref()),
                    None if record.harness.real_kind() == HarnessKind::Antigravity
                        && !record.model_requested =>
                    {
                        record.model.as_ref()
                    }
                    None => None,
                };
                let missing = if t.status == TranscriptStatus::Running {
                    "Requested"
                } else {
                    "Unconfirmed"
                };
                let label = match actual {
                    Some(id) => id.clone(),
                    None if record.model_requested => format!(
                        "{} · {missing}",
                        record.model.as_deref().unwrap_or("Automatic")
                    ),
                    None => missing.into(),
                };
                body.push_str(&format!("\n{} / {label}", provider(record.harness)));
                if let Some(default) = evidence.and_then(|e| e.thread_default.as_ref()) {
                    body.push_str(&format!("\nThread default  {default}"));
                }
            }
        }
    }
    Some(Details {
        summary: compact(r, is_running(meta, e, r), IconMode::Unicode),
        body,
        saved_scroll: None,
        hit: None,
    })
}
pub(super) fn ascii(text: &str, icons: IconMode) -> String {
    if icons == IconMode::Ascii {
        text.replace('⚠', "!")
            .replace('·', "-")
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
                .and_then(|g| g.step(&e.step_id))
                .map_or_else(
                    || {
                        matches!(
                            e.step_id.as_str(),
                            "plan" | "review" | "git" | "ask" | "implement"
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
fn changes(prev: &ModelRequest, r: &ModelRequest) -> Vec<String> {
    let mut changes = vec![];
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
        let (a, b, suffix) = match (&before[i], &after[i]) {
            (Some(a), Some(b)) => (a, b, ""),
            _ => (&old[i], &new[i], " (request only)"),
        };
        let unchanged = if i == 1 { model_same } else { same(a, b) };
        if unchanged {
            continue;
        }
        let change = match i {
            0 => "Provider changed",
            1 => "Model changed",
            _ => match (rank(a), rank(b)) {
                (Some(x), Some(y)) if y > x => "Effort ↑",
                (Some(x), Some(y)) if y < x => "Effort ↓",
                _ => "Effort changed",
            },
        };
        changes.push(format!("{change}{suffix}"));
    }
    changes
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryColumn {
    Step,
    Status,
    Cost,
    Tokens,
    Model,
    Confirmed,
    Notes,
}

impl HistoryColumn {
    pub(super) const fn header(self) -> &'static str {
        match self {
            Self::Step => "Step",
            Self::Status => "Status",
            Self::Cost => "Cost",
            Self::Tokens => "Tokens in/out/cached",
            Self::Model => "Provider/Model/Effort",
            Self::Confirmed => "Confirmed",
            Self::Notes => "Notes",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct HistoryCells {
    pub step: String,
    pub cost: String,
    pub tokens: String,
    pub model: String,
    pub confirmed: String,
    pub notes: String,
}

impl HistoryCells {
    pub(super) fn value(&self, column: HistoryColumn) -> &str {
        match column {
            HistoryColumn::Step => &self.step,
            HistoryColumn::Status => "",
            HistoryColumn::Cost => &self.cost,
            HistoryColumn::Tokens => &self.tokens,
            HistoryColumn::Model => &self.model,
            HistoryColumn::Confirmed => &self.confirmed,
            HistoryColumn::Notes => &self.notes,
        }
    }

    pub(super) fn values_mut(&mut self) -> [&mut String; 6] {
        [
            &mut self.step,
            &mut self.cost,
            &mut self.tokens,
            &mut self.model,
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
        HistoryColumn::Tokens,
        HistoryColumn::Model,
        HistoryColumn::Confirmed,
        HistoryColumn::Notes,
    ]);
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

fn selection_notes(r: &ModelRequest, full: bool) -> Vec<String> {
    let s = &r.selection;
    let mut notes = Vec::new();
    if s.manual {
        notes.push(if full {
            "Manually selected".into()
        } else {
            "Manual".into()
        });
    }
    if let Some(d) = s.difficulty {
        notes.push(format!("{d:?} difficulty"));
    } else if s.plan.is_some() && !s.manual {
        notes.push("Difficulty unavailable".into());
    }
    if let Some(f) = &s.fallback {
        notes.push(if full {
            f.clone()
        } else {
            format!("Fallback: {f}")
        });
    }
    for (field, source) in [
        ("Provider", s.provider_origin),
        ("Model", s.model_origin),
        ("Effort", s.effort_origin),
    ] {
        if full || !matches!(source, SelectionOrigin::Profile) {
            notes.push(format!("{field}: {}", origin(source)));
        }
    }
    if let Some(plan) = s.plan {
        notes.push(if full {
            format!("Plan execution {plan}")
        } else {
            format!("Plan #{plan}")
        });
    }
    if let Some(d) = &s.rework {
        notes.push(if full {
            adjustment(d)
        } else {
            format!("{} · {}", d.mode.label(), d.reason)
        });
    }
    if let Some(f) = r.evidence.as_ref().and_then(|e| e.fallback.as_ref()) {
        notes.push(format!("Fallback: {f}"));
    }
    notes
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
        .flat_map(|e| &e.requests)
        .filter(|r| !auxiliary(r))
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
            let mut classifications: std::collections::BTreeSet<_> = e
                .transcripts
                .iter()
                .filter_map(|t| match t.request {
                    TranscriptRequest::Classification { invocation } => Some(invocation),
                    _ => None,
                })
                .collect();
            for r in requests(meta, e) {
                if auxiliary(r) {
                    if classifications.is_empty() {
                        classifications.insert(r.index);
                    }
                    continue;
                }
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
                    model: [
                        transition(provider, actual_provider.as_deref()),
                        model,
                        effort,
                    ]
                    .join(" / "),
                    confirmed: confirmation.into(),
                    notes: selection_notes(r, full).join(" · "),
                    ..Default::default()
                };
                if !settings.contains(&cells) {
                    settings.push(cells);
                }
            }
            let mut notes = vec![];
            let main_request = main(meta, e);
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
                    model: "—".into(),
                    confirmed: "—".into(),
                    ..Default::default()
                });
                e.outcome.map_or_else(|| "—".into(), |v| format!("{v:?}"))
            };
            let explains = e
                .transcripts
                .iter()
                .filter(|t| matches!(t.request, TranscriptRequest::Explain { .. }))
                .count();
            for (count, label) in [
                (classifications.len(), "classification"),
                (explains, "explain"),
            ] {
                if count > 0 {
                    notes.push(format!(
                        "{count} {label}{}",
                        if count == 1 { "" } else { "s" }
                    ));
                }
            }
            let first = &mut settings[0];
            let count = attempt_counts.get(e.step_id.as_str()).copied().unwrap_or(1);
            first.step = if count > 1 || e.attempt != 1 {
                format!("{name} #{}", e.attempt)
            } else {
                name
            };
            let (cost, tokens) = match usage.get(&e.sequence) {
                Some(usage) => (
                    usage.cost_text(),
                    format!(
                        "{} / {} / {}",
                        usage.tokens_in_compact(),
                        usage.tokens_out_compact(),
                        usage.cached_compact()
                    ),
                ),
                None => ("—".into(), "— / — / —".into()),
            };
            first.cost = cost;
            first.tokens = if main_request.is_some() {
                tokens
            } else {
                "—".into()
            };
            for note in notes {
                if !first.notes.is_empty() {
                    first.notes.push_str(" · ");
                }
                first.notes.push_str(&note);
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
    let separator = vec!["---"; columns.len()].join(" | ");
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
