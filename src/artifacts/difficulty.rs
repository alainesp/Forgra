use super::TaskMetadata;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanClassification {
    Pending,
    Submitted,
    Scored(Assessment),
    Classified {
        difficulty: Difficulty,
        reason: String,
    },
    Skipped {
        warning: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Difficulty {
    XHigh,
    High,
    Medium,
    Low,
}

pub(crate) const NUMERIC_PROMPT: &str = "workflow.plan_implement_review.difficulty_numeric";
pub(crate) const LEGACY_PROMPT: &str = "workflow.plan_implement_review.difficulty";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DifficultyContract {
    Legacy,
    Numeric,
    Subtasks,
}

impl DifficultyContract {
    pub(crate) fn from_schema(schema: &serde_json::Value) -> Self {
        let fields = &schema["properties"];
        if fields.get("subtasks").is_some() {
            Self::Subtasks
        } else if fields["difficulty"]["type"] == "integer" {
            Self::Numeric
        } else {
            Self::Legacy
        }
    }

    pub(crate) fn instruction(self, legacy: &'static str) -> &'static str {
        match self {
            Self::Legacy => legacy,
            Self::Numeric => NUMERIC_CONTRACT,
            Self::Subtasks => SUBTASKS_CONTRACT,
        }
    }
}

impl TaskMetadata {
    pub(crate) fn difficulty_prompt(&self) -> Option<&'static str> {
        let templates = &self.prompt_snapshot.as_ref()?.templates;
        [NUMERIC_PROMPT, LEGACY_PROMPT]
            .into_iter()
            .find(|key| templates.contains_key(*key))
    }

    pub(crate) fn numeric_difficulty(&self) -> bool {
        self.difficulty_prompt() == Some(NUMERIC_PROMPT)
    }

    pub(crate) fn routing_tier(&self, classification: &PlanClassification) -> Option<Difficulty> {
        match (self.difficulty_prompt(), classification) {
            (Some(NUMERIC_PROMPT), PlanClassification::Scored(_)) => classification.tier(),
            (Some(LEGACY_PROMPT), PlanClassification::Classified { reason, .. })
                if valid_reason(reason.trim()) =>
            {
                classification.tier()
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialRisk {
    SecurityPermissions,
    SensitiveInformation,
    DataIntegrity,
    DurableExecutionRecovery,
    GitIsolationDelivery,
}

impl MaterialRisk {
    pub(crate) const ALL: [Self; 5] = [
        Self::SecurityPermissions,
        Self::SensitiveInformation,
        Self::DataIntegrity,
        Self::DurableExecutionRecovery,
        Self::GitIsolationDelivery,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::SecurityPermissions => "security permissions",
            Self::SensitiveInformation => "sensitive information",
            Self::DataIntegrity => "data integrity",
            Self::DurableExecutionRecovery => "durable execution recovery",
            Self::GitIsolationDelivery => "Git isolation and delivery",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assessment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakdown: Option<Breakdown>,
    pub difficulty: u8,
    pub raw_difficulty: u8,
    pub tier: Difficulty,
    pub architectural_interactions: u8,
    pub implementation_complexity: u8,
    pub defect_risk: u8,
    pub verification_difficulty: u8,
    pub material_risks: Vec<MaterialRisk>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prerequisite {
    pub id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub id: String,
    pub title: String,
    pub scope: String,
    pub verification: String,
    pub complexity: Difficulty,
    pub depends_on: Vec<Prerequisite>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Breakdown {
    Split { subtasks: Vec<Outcome> },
    Indivisible { reason: String },
    Unavailable {},
}

impl Breakdown {
    pub(crate) fn parse(value: &serde_json::Value) -> Self {
        let Some(items) = value.get("subtasks").and_then(|v| v.as_array()) else {
            return Self::Unavailable {};
        };
        if items.is_empty() {
            if let Some(reason) = value["no_split_reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Self::Indivisible {
                    reason: reason.into(),
                };
            }
        } else if value.get("no_split_reason").is_some_and(|v| v.is_null())
            && items.iter().all(|item| {
                item.is_object()
                    && item["complexity"].is_string()
                    && item["depends_on"]
                        .as_array()
                        .is_some_and(|edges| edges.iter().all(serde_json::Value::is_object))
            })
            && let Ok(tasks) = Vec::<Outcome>::deserialize(&value["subtasks"])
            && let Some(subtasks) = Self::ordered(tasks)
        {
            return Self::Split { subtasks };
        }
        Self::Unavailable {}
    }

    fn ordered(mut tasks: Vec<Outcome>) -> Option<Vec<Outcome>> {
        for task in &mut tasks {
            for field in [
                &mut task.id,
                &mut task.title,
                &mut task.scope,
                &mut task.verification,
            ] {
                *field = field.trim().to_owned();
            }
            for edge in &mut task.depends_on {
                edge.id = edge.id.trim().into();
                edge.reason = edge.reason.trim().into();
            }
        }
        let order = Self::prerequisite_order(&tasks)?;
        let mut tasks: Vec<_> = tasks.into_iter().map(Some).collect();
        order.into_iter().map(|i| tasks[i].take()).collect()
    }

    fn prerequisite_order(tasks: &[Outcome]) -> Option<Vec<usize>> {
        use std::collections::{BTreeSet, HashMap, HashSet};
        let canonical = |s: &str| !s.is_empty() && s.trim() == s;
        if tasks.len() < 2 {
            return None;
        }
        let mut ids = HashMap::new();
        for (i, t) in tasks.iter().enumerate() {
            if !canonical(&t.id)
                || !canonical(&t.title)
                || !canonical(&t.scope)
                || !canonical(&t.verification)
                || ids.insert(t.id.as_str(), i).is_some()
            {
                return None;
            }
        }
        let mut next = vec![vec![]; tasks.len()];
        let mut degree = vec![];
        let mut ready = BTreeSet::new();
        for (i, t) in tasks.iter().enumerate() {
            let mut seen = HashSet::new();
            for edge in &t.depends_on {
                let &j = ids.get(edge.id.as_str())?;
                if j == i || !seen.insert(j) || !canonical(&edge.reason) {
                    return None;
                }
                next[j].push(i);
            }
            degree.push(seen.len());
            if seen.is_empty() {
                ready.insert(i);
            }
        }
        let mut result = Vec::new();
        while let Some(i) = ready.pop_first() {
            result.push(i);
            for &j in &next[i] {
                degree[j] -= 1;
                if degree[j] == 0 {
                    ready.insert(j);
                }
            }
        }
        (result.len() == tasks.len()).then_some(result)
    }

    pub(crate) fn valid(&self) -> bool {
        match self {
            // Saved numbers are stable only if the stored order is already topological.
            Self::Split { subtasks } => Self::prerequisite_order(subtasks)
                .is_some_and(|order| order.into_iter().eq(0..subtasks.len())),
            Self::Indivisible { reason } => !reason.trim().is_empty(),
            Self::Unavailable {} => true,
        }
    }
}

impl Assessment {
    fn calculate(&self) -> Result<(u8, Difficulty), &'static str> {
        if self.architectural_interactions > 3
            || self.implementation_complexity > 2
            || self.defect_risk > 2
            || self.verification_difficulty > 2
        {
            return Err("difficulty component outside its range");
        }
        let raw = 1
            + self.architectural_interactions
            + self.implementation_complexity
            + self.defect_risk
            + self.verification_difficulty;
        if raw != self.raw_difficulty {
            return Err("difficulty must equal one plus the four components");
        }
        if self
            .material_risks
            .iter()
            .enumerate()
            .any(|(i, r)| self.material_risks[..i].contains(r))
        {
            return Err("material_risks must be distinct");
        }
        if self.reason.trim().is_empty() {
            return Err("reason must be a non-empty string");
        }
        if !valid_reason(self.reason.trim()) {
            return Err("reason must contain two or three complete sentences");
        }
        let score = if self.material_risks.is_empty() {
            raw
        } else {
            raw.max(7)
        };
        Ok((
            score,
            match score {
                1..=3 => Difficulty::Low,
                4..=6 => Difficulty::Medium,
                7..=8 => Difficulty::High,
                _ => Difficulty::XHigh,
            },
        ))
    }

    pub(crate) fn parse(value: &serde_json::Value) -> Result<PlanClassification, &'static str> {
        let object = value.as_object().ok_or("expected a JSON object")?;
        let integer = |key: &str| {
            object
                .get(key)
                .and_then(|v| v.as_u64())
                .and_then(|n| u8::try_from(n).ok())
                .ok_or("difficulty and all four components must be nonnegative integers")
        };
        let risks = value["material_risks"]
            .as_array()
            .filter(|risks| {
                risks.len() <= MaterialRisk::ALL.len()
                    && risks.iter().all(serde_json::Value::is_string)
            })
            .ok_or("material_risks must be an array of distinct risk names")?;
        let mut assessment = Self {
            breakdown: None,
            raw_difficulty: integer("difficulty")?,
            architectural_interactions: integer("architectural_interactions")?,
            implementation_complexity: integer("implementation_complexity")?,
            defect_risk: integer("defect_risk")?,
            verification_difficulty: integer("verification_difficulty")?,
            material_risks: risks
                .iter()
                .map(MaterialRisk::deserialize)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "material_risks must be an array of known risks")?,
            reason: value["reason"]
                .as_str()
                .ok_or("reason must be a non-empty string")?
                .trim()
                .to_owned(),
            difficulty: 0,
            tier: Difficulty::Low,
        };
        (assessment.difficulty, assessment.tier) = assessment.calculate()?;
        Ok(PlanClassification::Scored(assessment))
    }
}

impl Difficulty {
    pub(crate) const DESCENDING: [Self; 4] = [Self::XHigh, Self::High, Self::Medium, Self::Low];
    pub fn range(self) -> &'static str {
        match self {
            Self::XHigh => "9-10",
            Self::High => "7-8",
            Self::Medium => "4-6",
            Self::Low => "1-3",
        }
    }

    pub fn range_label(self, ascii: bool) -> String {
        let (low, high) = match self {
            Self::XHigh => (9, 10),
            Self::High => (7, 8),
            Self::Medium => (4, 6),
            Self::Low => (1, 3),
        };
        if ascii {
            format!("{low}-{high}")
        } else {
            format!("{low}–{high}")
        }
    }

    pub fn threshold_label(self) -> &'static str {
        match self {
            Self::XHigh => "9+",
            Self::High => "7+",
            Self::Medium => "4+",
            Self::Low => "1+",
        }
    }

    pub fn score_label(score: u8) -> String {
        format!("{score}/10")
    }

    pub fn compact(self, score: Option<u8>, _width: usize, ascii: bool) -> String {
        match score {
            Some(score) => Self::score_label(score),
            None => format!("{}/10", self.range_label(ascii)),
        }
    }
}

impl PlanClassification {
    pub fn tier(&self) -> Option<Difficulty> {
        match self {
            Self::Scored(a) if a.calculate() == Ok((a.difficulty, a.tier)) => Some(a.tier),
            Self::Classified { difficulty, reason }
                if *difficulty != Difficulty::XHigh && !reason.trim().is_empty() =>
            {
                Some(*difficulty)
            }
            _ => None,
        }
    }

    pub fn score(&self) -> Option<u8> {
        if let Self::Scored(a) = self {
            self.tier().map(|_| a.difficulty)
        } else {
            None
        }
    }

    pub fn details(&self, ascii: bool) -> Option<String> {
        match self {
            Self::Pending | Self::Submitted => None,
            Self::Skipped { warning } => Some(warning.clone()),
            Self::Classified { reason, .. } => Some(reason.clone()),
            Self::Scored(a) if self.tier().is_some() => {
                let risks = if a.material_risks.is_empty() {
                    "none".into()
                } else {
                    a.material_risks
                        .iter()
                        .map(|r| r.label())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let adjustment = if a.raw_difficulty != a.difficulty {
                    format!(
                        "Raw score {}/10 {} 7/10 minimum\n\n",
                        a.raw_difficulty,
                        if ascii { "->" } else { "→" }
                    )
                } else {
                    String::new()
                };
                Some(format!(
                    "Difficulty: {}/10\n\n{adjustment}Architectural interactions {}/3, implementation complexity {}/2, defect risk {}/2, verification difficulty {}/2\n\nMaterial risks: {risks}\n\n{}",
                    a.difficulty,
                    a.architectural_interactions,
                    a.implementation_complexity,
                    a.defect_risk,
                    a.verification_difficulty,
                    a.reason
                ))
            }
            Self::Scored(_) => {
                Some("Difficulty unavailable because the saved assessment is inconsistent.".into())
            }
        }
    }
}

pub(crate) fn valid_reason(reason: &str) -> bool {
    let sentences = reason
        .split_whitespace()
        .filter(|word| {
            word.trim_end_matches(['"', ')', '”'])
                .ends_with(['.', '!', '?'])
                && word.chars().any(char::is_alphanumeric)
        })
        .count();
    (2..=3).contains(&sentences)
        && reason
            .trim_end_matches(['"', ')', '”'])
            .ends_with(['.', '!', '?'])
}

pub(crate) const SUBTASKS_CONTRACT: &str = "Return exactly one JSON object with no Markdown fences or surrounding prose. Include only integer fields `difficulty` (1-10), `architectural_interactions` (0-3), `implementation_complexity` (0-2), `defect_risk` (0-2), `verification_difficulty` (0-2), array `material_risks`, string `reason`, array `subtasks` and nullable string `no_split_reason`. Report raw difficulty = 1 + architectural_interactions + implementation_complexity + defect_risk + verification_difficulty. Do not apply a minimum. List distinct applicable risks (security_permissions, sensitive_information, data_integrity, durable_execution_recovery, git_isolation_delivery), or []. Give two or three complete sentences grounded in the plan, explaining any material risks. For an indivisible plan return [] and a short nonblank explanation. Otherwise return at least two outcomes and null. Each outcome requires a unique string `id`, short action-oriented `title`, self-contained implementation `scope`, concrete acceptance check `verification`, `complexity` (low, medium, high or xhigh), and `depends_on`, an array of objects with prerequisite `id` and `reason` explaining why it is required. All text must be nonblank. Do not include extra keys or schema metadata.";

pub(crate) const NUMERIC_CONTRACT: &str = "Return exactly one JSON object with no Markdown fences or surrounding prose. Include only integer fields `difficulty` (1-10), `architectural_interactions` (0-3), `implementation_complexity` (0-2), `defect_risk` (0-2), `verification_difficulty` (0-2), the array `material_risks` and the string `reason`. Report raw difficulty = 1 + architectural_interactions + implementation_complexity + defect_risk + verification_difficulty. Do not apply a minimum. List distinct applicable risks (security_permissions, sensitive_information, data_integrity, durable_execution_recovery, git_isolation_delivery), or []. Give two or three complete sentences grounded in the plan, explaining any material risks. Do not include extra keys or schema metadata.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn difficulty_compact_labels_preserve_score_at_narrow_widths() {
        let tier = Difficulty::High;
        assert_eq!(tier.compact(Some(8), 40, false), "8/10");
        assert_eq!(tier.compact(Some(8), 40, true), "8/10");
        assert_eq!(tier.compact(Some(8), 9, true), "8/10");
        assert_eq!(tier.compact(Some(8), 4, false), "8/10");
        assert_eq!(tier.compact(None, 40, false), "7–8/10");
        assert_eq!(tier.compact(None, 40, true), "7-8/10");
    }

    #[test]
    fn difficulty_numeric_labels_cover_every_boundary() {
        for (tier, unicode_range, threshold) in [
            (Difficulty::Low, "1–3", "1+"),
            (Difficulty::Medium, "4–6", "4+"),
            (Difficulty::High, "7–8", "7+"),
            (Difficulty::XHigh, "9–10", "9+"),
        ] {
            assert_eq!(tier.range_label(false), unicode_range);
            assert_eq!(tier.range_label(true), unicode_range.replace('–', "-"));
            assert_eq!(tier.threshold_label(), threshold);
            assert_eq!(tier.compact(None, 40, false), format!("{unicode_range}/10"));
        }
        for score in [1u8, 3, 4, 6, 7, 8, 9, 10] {
            assert_eq!(Difficulty::score_label(score), format!("{score}/10"));
        }
    }

    #[test]
    fn difficulty_all_components_risks_and_roundtrips() {
        use Difficulty::*;
        let expected = [
            Low, Low, Low, Medium, Medium, Medium, High, High, XHigh, XHigh,
        ];
        let mut count = 0;
        for a in 0..=3 {
            for b in 0..=2 {
                for c in 0..=2 {
                    for d in 0..=2 {
                        count += 1;
                        let raw: u8 = 1 + a + b + c + d;
                        for risk in std::iter::once(None).chain(MaterialRisk::ALL.map(Some)) {
                            let result = Assessment::parse(&json!({
                                "difficulty":raw,"architectural_interactions":a,
                                "implementation_complexity":b,"defect_risk":c,"verification_difficulty":d,
                                "material_risks":risk.into_iter().collect::<Vec<_>>(),
                                "reason":"One check changes. Validate the permission boundary."
                            })).unwrap();
                            let score = if risk.is_some() { raw.max(7) } else { raw };
                            assert_eq!(result.score(), Some(score));
                            assert_eq!(result.tier(), Some(expected[usize::from(score - 1)]));
                            use crate::harness_config::RefactorMinimum as Minimum;
                            for (threshold, start) in [
                                (Minimum::Low, 1),
                                (Minimum::Medium, 4),
                                (Minimum::High, 7),
                                (Minimum::XHigh, 9),
                                (Minimum::Disabled, 11),
                            ] {
                                assert_eq!(
                                    threshold.allows(result.tier().unwrap()),
                                    score >= start
                                );
                            }
                            let saved = serde_json::to_value(&result).unwrap();
                            assert_eq!(saved["raw_difficulty"], raw);
                            assert_eq!(saved["status"], "scored");
                            assert_eq!(
                                serde_json::from_value::<PlanClassification>(saved).unwrap(),
                                result
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(count, 108);
    }

    #[test]
    fn difficulty_validates_raw_before_floor_and_rechecks_saved_evidence() {
        let response = json!({"difficulty":5,"architectural_interactions":1,"implementation_complexity":1,
            "defect_risk":2,"verification_difficulty":0,"material_risks":["security_permissions"],
            "reason":"Change a permission. Test access."});
        for field in response.as_object().unwrap().keys() {
            let mut incomplete = response.clone();
            incomplete.as_object_mut().unwrap().remove(field);
            assert!(Assessment::parse(&incomplete).is_err());
            for v in [json!(1.5), json!(-1), json!(11), json!(null)] {
                incomplete[field] = v;
                assert!(Assessment::parse(&incomplete).is_err());
            }
        }
        for (key, bad) in [
            ("difficulty", json!(7)),
            ("reason", json!("One.")),
            ("reason", json!("A. B. C. D.")),
            ("material_risks", json!("data_integrity")),
            ("material_risks", json!(["unknown"])),
            ("material_risks", json!([{"data_integrity":null}])),
            (
                "material_risks",
                json!(["data_integrity", "data_integrity"]),
            ),
        ] {
            let mut value = response.clone();
            value[key] = bad;
            assert!(Assessment::parse(&value).is_err());
        }
        let result = Assessment::parse(&response).unwrap();
        assert!(
            result
                .details(false)
                .unwrap()
                .contains("Raw score 5/10 → 7/10 minimum")
        );
        let saved = serde_json::to_value(result).unwrap();
        for (key, bad) in [
            ("difficulty", json!(5)),
            ("raw_difficulty", json!(7)),
            ("tier", json!("xhigh")),
            ("defect_risk", json!(3)),
            ("material_risks", json!([])),
        ] {
            let mut value = saved.clone();
            value[key] = bad;
            let unusable: PlanClassification = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(unusable.tier(), None);
            assert_eq!(serde_json::to_value(unusable).unwrap(), value);
        }
        let mut unsupported = saved;
        unsupported["future"] = json!(true);
        assert!(serde_json::from_value::<PlanClassification>(unsupported).is_err());
    }

    #[test]
    fn difficulty_subtasks_order_validate_and_roundtrip() {
        fn task(id: usize, deps: &[usize]) -> serde_json::Value {
            json!({"id":id.to_string(),"title":"Edit","scope":"Implement","verification":"Check","complexity":"low","depends_on":deps.iter().map(|d|json!({"id":d.to_string(),"reason":"Needs parser"})).collect::<Vec<_>>()})
        }
        let mut response = json!({"difficulty":5,"architectural_interactions":1,"implementation_complexity":1,"defect_risk":1,"verification_difficulty":1,"material_risks":["data_integrity"],"reason":"Writes durable records. Verify recovery.","subtasks":[task(4,&[2,3]),task(3,&[1]),task(1,&[]),task(2,&[1]),task(5,&[])],"no_split_reason":null});
        let mut score = Assessment::parse(&response).unwrap();
        let PlanClassification::Scored(a) = &mut score else {
            panic!()
        };
        assert!(
            serde_json::to_value(&*a)
                .unwrap()
                .get("breakdown")
                .is_none()
        );
        a.breakdown = Some(Breakdown::parse(&response));
        let Some(Breakdown::Split { subtasks }) = &a.breakdown else {
            panic!()
        };
        assert_eq!(
            subtasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["1", "3", "2", "4", "5"]
        );
        assert_eq!(subtasks[3].depends_on[0].reason, "Needs parser");
        let mut reordered = subtasks.clone();
        reordered.swap(0, 1);
        assert!(
            !Breakdown::Split {
                subtasks: reordered
            }
            .valid()
        );
        assert_eq!(score.score(), Some(7));
        assert_eq!(score.tier(), Some(Difficulty::High));
        let mut saved = serde_json::to_value(&score).unwrap();
        assert_eq!(
            serde_json::from_value::<PlanClassification>(saved.clone()).unwrap(),
            score
        );
        saved["breakdown"]["subtasks"][0]["bad"] = json!(true);
        assert!(serde_json::from_value::<PlanClassification>(saved).is_err());
        for items in [
            vec![],
            vec![task(1, &[])],
            vec![task(1, &[]), task(1, &[])],
            vec![task(1, &[2, 2]), task(2, &[])],
            vec![task(1, &[1]), task(2, &[])],
            vec![task(1, &[3]), task(2, &[])],
            vec![task(1, &[2]), task(2, &[1])],
        ] {
            response["subtasks"] = json!(items);
            assert_eq!(Breakdown::parse(&response), Breakdown::Unavailable {});
        }
        for reason in [json!("  "), json!(null), json!(42)] {
            response["subtasks"] = json!([task(1, &[]), task(2, &[1])]);
            response["subtasks"][1]["depends_on"][0]["reason"] = reason;
            assert_eq!(Breakdown::parse(&response), Breakdown::Unavailable {});
        }
        for field in [
            "id",
            "scope",
            "title",
            "verification",
            "complexity",
            "depends_on",
        ] {
            response["subtasks"] = json!([task(1, &[]), task(2, &[1])]);
            response["subtasks"][0][field] = json!(" ");
            assert_eq!(Breakdown::parse(&response), Breakdown::Unavailable {});
            response["subtasks"][0]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert_eq!(Breakdown::parse(&response), Breakdown::Unavailable {});
        }
        response["subtasks"] = json!(
            (0..1000)
                .rev()
                .map(|i| task(i, &(1..=i).rev().take(1).map(|x| x - 1).collect::<Vec<_>>()))
                .collect::<Vec<_>>()
        );
        let b = Breakdown::parse(&response);
        assert!(
            matches!(&b,Breakdown::Split{subtasks} if subtasks.len()==1000 && subtasks[999].id=="999")
        );
        assert_eq!(
            serde_json::from_value::<Breakdown>(serde_json::to_value(&b).unwrap()).unwrap(),
            b
        );
        response["no_split_reason"] = json!("One change");
        assert_eq!(Breakdown::parse(&response), Breakdown::Unavailable {});
        response["subtasks"] = json!([]);
        assert!(matches!(
            Breakdown::parse(&response),
            Breakdown::Indivisible { .. }
        ));
    }
}
