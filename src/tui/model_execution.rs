//! Presentation of recorded workflow requests. Never use billing defaults as provider evidence.
use super::{IconMode, model_labels::model_label, review_effort_label};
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
    if kind.real_kind() == HarnessKind::Antigravity {
        "AGY"
    } else {
        "Codex"
    }
}
fn model(kind: HarnessKind, value: &str) -> String {
    let name = if kind.real_kind() == HarnessKind::Antigravity {
        let (name, _) = model_choice(value, value);
        split_effort_suffix(name).map_or(name, |(m, _)| m)
    } else {
        value
    };
    model_label(name)
}
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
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
        e.model.as_deref().map(|m| model(r.selection.harness, m)),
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
    let mut missing = false;
    for (i, actual) in confirmed(r).into_iter().enumerate() {
        if let Some(value) = actual {
            fields[i] = if mismatch(&fields[i], &value) {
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
fn profile(s: &ModelSelection) -> String {
    use HarnessRole::*;
    let rating = match s.role {
        Some(ImplementHigh | ReviewHigh) => "High",
        Some(ImplementMedium | ReviewMedium) => "Medium",
        Some(ImplementLow | ReviewLow) => "Low",
        Some(ConflictResolution) => "Conflict resolution",
        Some(Git) => "Git",
        Some(WorkflowAsk) => "Ask",
        Some(WorkflowPlan) => "Plan",
        _ => "Workflow",
    };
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
fn planned(s: &ModelSelection) -> String {
    let (fields, conditional) = planned_values(s);
    format!(
        "{} · Planned{}",
        fields.join(" / "),
        if conditional { " · If available" } else { "" }
    )
}
pub(super) fn expectations(current: &[ModelSelection], original: &[ModelSelection]) -> String {
    let mut lines = vec!["Expected execution".to_owned()];
    for s in current {
        lines.push(format!(
            "{}  {} · {}",
            title(&s.step),
            planned(s),
            profile(s)
        ));
        if let Some(old) = original.iter().find(|o| o.step == s.step && *o != s) {
            lines.push(format!(
                "Original forecast  {} · {}",
                planned(old),
                profile(old)
            ));
        }
    }
    lines.join("\n")
}
pub(super) fn forecast(meta: &TaskMetadata, plan: &Execution) -> String {
    if plan.forecast.is_empty() {
        return String::new();
    }
    let mut text = "\n\nOriginal forecast".to_owned();
    for s in &plan.forecast {
        text.push_str(&format!(
            "\n\n{}  {} · {}",
            title(&s.step),
            planned(s),
            profile(s)
        ));
        if let Some(exec) = meta.step_executions.iter().rev().find(|e| {
            e.step_id == s.step
                && e.sequence > plan.sequence
                && main(meta, e).is_some_and(|r| r.selection.plan == Some(plan.sequence))
        }) && let Some(r) = main(meta, exec)
            && (requested(s) != requested(&r.selection)
                || confirmed(r)
                    .iter()
                    .zip(planned_values(s).0)
                    .any(|(a, b)| a.as_ref().is_some_and(|a| !same(a, &b))))
        {
            text.push_str(&format!(
                "\n\nLatest attempt {}  {}",
                exec.attempt,
                compact(r, is_running(meta, exec, r), IconMode::Unicode)
            ));
        }
    }
    text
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
            if mismatch(&want[i], value) {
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
    for item in all
        .iter()
        .rev()
        .filter(|r| !auxiliary(r))
        .chain(all.iter().filter(|r| auxiliary(r)))
    {
        let mut running = is_running(meta, e, item);
        if all.len() > 1 {
            let index = item.index;
            let label = if auxiliary(item) {
                "Classification"
            } else {
                "Request"
            };
            let request = TranscriptRequest::Classification { invocation: index };
            let outcome = if auxiliary(item)
                && let Some(t) = e.transcripts.iter().find(|t| t.request == request)
            {
                running = t.status == TranscriptStatus::Running;
                format!("{:?}", t.status)
            } else {
                format!("{:?}", item.status)
            };
            body.push_str(&format!("\n\n{label} {index} · {outcome}"));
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
    let before = confirmed(prev);
    let after = confirmed(r);
    for i in 0..3 {
        let (a, b, suffix) = match (&before[i], &after[i]) {
            (Some(a), Some(b)) => (a, b, ""),
            _ => (&old[i], &new[i], " (request only)"),
        };
        if same(a, b) {
            continue;
        }
        let mut change = b.clone();
        if i == 2
            && let (Some(x), Some(y)) = (rank(a), rank(b))
        {
            let why = r.selection.rework.as_ref().map_or(
                if r.selection.manual {
                    "Manual"
                } else {
                    "Profile"
                },
                |d| if d.manual { "Manual" } else { d.mode.label() },
            );
            change = format!("{b} {} {why}", if y > x { "↑" } else { "↓" });
        }
        changes.push(format!("{change}{suffix}"));
    }
    changes
}
pub(super) fn row(meta: &TaskMetadata, e: &Execution) -> (String, Vec<String>) {
    let name = if e.role == Some(HarnessRole::ConflictResolution) {
        "Conflict resolution".into()
    } else {
        title(&e.step_id)
    };
    let mut line = format!("{name} #{}", e.attempt);
    let Some(r) = main(meta, e) else {
        return (line + " · Details unavailable", vec![]);
    };
    let varied = requests(meta, e)
        .any(|v| !auxiliary(v) && requested(&v.selection) != requested(&r.selection));
    line.push_str(&format!(
        " · {} · {}",
        status(meta, e, r),
        compact(r, is_running(meta, e, r), IconMode::Unicode)
    ));
    if varied {
        line.push_str(" · Varied");
    }
    let changes = meta
        .step_executions
        .iter()
        .rev()
        .find(|p| p.sequence < e.sequence && p.step_id == e.step_id)
        .and_then(|p| main(meta, p))
        .map_or_else(Vec::new, |prev| changes(prev, r));
    (line, changes)
}
