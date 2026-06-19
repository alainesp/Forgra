use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};

use super::schedule::{parse_clock_time, parse_weekly_at};
use super::types::{
    AutomationConfig, AutomationRuleConfig, AutomationTriggerConfig, AutomationWorkflowActionConfig,
};
use crate::labels::normalize_labels;

pub fn validate_automation_config(config: &AutomationConfig) -> Result<()> {
    if config.poll_interval_seconds == 0 {
        bail!("automation poll_interval_seconds must be positive");
    }
    if config.max_active_tasks == 0 {
        bail!("automation max_active_tasks must be positive");
    }
    let mut ids = BTreeSet::new();
    for rule in &config.rules {
        validate_rule_id(&rule.id)?;
        if !ids.insert(rule.id.clone()) {
            bail!("duplicate automation rule id '{}'", rule.id);
        }
        validate_trigger(rule)?;
        validate_action(&rule.action)
            .with_context(|| format!("validating automation rule '{}'", rule.id))?;
        validate_prompt_placeholders(rule)
            .with_context(|| format!("validating automation rule '{}'", rule.id))?;
    }
    Ok(())
}

fn validate_rule_id(id: &str) -> Result<()> {
    if id.trim().is_empty() {
        bail!("automation rule id cannot be empty");
    }
    if id
        .chars()
        .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')))
    {
        bail!(
            "automation rule id '{id}' may contain only ASCII letters, numbers, '.', '-', and '_'"
        );
    }
    Ok(())
}

fn validate_trigger(rule: &AutomationRuleConfig) -> Result<()> {
    match &rule.trigger {
        AutomationTriggerConfig::Schedule {
            every,
            daily_at,
            weekly_at,
        } => match (every, daily_at, weekly_at) {
            (Some(every), None, None) if every.seconds == 0 => {
                bail!("schedule every for rule '{}' must be positive", rule.id);
            }
            (Some(_), None, None) => {}
            (None, Some(daily_at), None) => {
                parse_clock_time(daily_at)
                    .with_context(|| format!("invalid daily_at for rule '{}'", rule.id))?;
            }
            (None, None, Some(weekly_at)) => {
                parse_weekly_at(weekly_at)
                    .with_context(|| format!("invalid weekly_at for rule '{}'", rule.id))?;
            }
            _ => bail!(
                "schedule trigger for rule '{}' must set exactly one of every, daily_at, or weekly_at",
                rule.id
            ),
        },
        AutomationTriggerConfig::TrackerIssue {
            connector_id,
            labels_any,
            labels_all,
            labels_none,
        } => {
            validate_tracker_connector_id(&rule.id, connector_id)?;
            for (field, labels) in [
                ("labels_any", labels_any),
                ("labels_all", labels_all),
                ("labels_none", labels_none),
            ] {
                validate_tracker_label_filters(&rule.id, field, labels)?;
            }
        }
    }
    Ok(())
}

fn validate_tracker_connector_id(rule_id: &str, connector_id: &str) -> Result<()> {
    let trimmed = connector_id.trim();
    if trimmed.is_empty() {
        bail!("tracker_issue connector_id for rule '{rule_id}' cannot be empty");
    }
    if trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        bail!(
            "tracker_issue connector_id '{connector_id}' for rule '{rule_id}' may contain only ASCII letters, numbers, '.', '-', and '_'"
        );
    }
    Ok(())
}

fn validate_tracker_label_filters(rule_id: &str, field: &str, labels: &[String]) -> Result<()> {
    for label in labels {
        if label.trim().is_empty() {
            bail!("tracker_issue {field} for rule '{rule_id}' cannot contain empty labels");
        }
    }
    Ok(())
}

fn validate_action(action: &AutomationWorkflowActionConfig) -> Result<()> {
    if action.workflow_id.trim().is_empty() {
        bail!("automation workflow_id cannot be empty");
    }
    if action.jobs == 0 {
        bail!("automation jobs must be positive");
    }
    normalize_labels(action.labels.iter().map(String::as_str))?;
    Ok(())
}

fn validate_prompt_placeholders(rule: &AutomationRuleConfig) -> Result<()> {
    let allowed = rule
        .trigger
        .supported_placeholders()
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<BTreeSet<_>>();
    if let Err(error) = crate::prompt_catalog::render_template(
        &rule.action.prompt_template,
        &allowed,
        &crate::prompt_catalog::PromptValues::new(),
        &BTreeMap::new(),
    ) {
        let message = error.to_string();
        if let Some(variable) = message
            .strip_prefix("unknown template variable '")
            .and_then(|message| message.strip_suffix("'"))
        {
            bail!(
                "unsupported placeholder '{{{variable}}}' for {} trigger",
                rule.trigger.kind_id()
            );
        }
        return Err(error).with_context(|| {
            format!(
                "validating prompt_template for {} trigger",
                rule.trigger.kind_id()
            )
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::types::{EverySchedule, WeeklyAtConfig};
    use super::*;
    use crate::automation::test_support::schedule_rule;

    #[test]
    fn schedule_requires_exactly_one_mode() {
        for trigger in [
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: None,
                weekly_at: None,
            },
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: Some("09:00".to_owned()),
                weekly_at: None,
            },
        ] {
            let error = validate_rule_with_trigger(trigger).unwrap_err();

            assert_eq!(
                error.to_string(),
                "schedule trigger for rule 'nightly' must set exactly one of every, daily_at, or weekly_at"
            );
        }
    }

    #[test]
    fn schedule_every_must_be_positive() {
        let error = validate_rule_with_trigger(AutomationTriggerConfig::Schedule {
            every: Some(EverySchedule { seconds: 0 }),
            daily_at: None,
            weekly_at: None,
        })
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "schedule every for rule 'nightly' must be positive"
        );
    }

    #[test]
    fn malformed_schedule_modes_keep_field_context() {
        let daily_error = validate_rule_with_trigger(AutomationTriggerConfig::Schedule {
            every: None,
            daily_at: Some("noon".to_owned()),
            weekly_at: None,
        })
        .unwrap_err();
        assert_eq!(
            format!("{daily_error:#}"),
            "invalid daily_at for rule 'nightly': time must use HH:MM"
        );

        let weekly_error = validate_rule_with_trigger(AutomationTriggerConfig::Schedule {
            every: None,
            daily_at: None,
            weekly_at: Some(WeeklyAtConfig::Text("Funday 09:00".to_owned())),
        })
        .unwrap_err();
        assert_eq!(
            format!("{weekly_error:#}"),
            "invalid weekly_at for rule 'nightly': unknown weekday 'Funday'"
        );
    }

    #[test]
    fn tracker_label_filters_keep_field_specific_diagnostics() {
        for field in ["labels_any", "labels_all", "labels_none"] {
            let mut labels_any = Vec::new();
            let mut labels_all = Vec::new();
            let mut labels_none = Vec::new();
            match field {
                "labels_any" => labels_any.push(" ".to_owned()),
                "labels_all" => labels_all.push(" ".to_owned()),
                "labels_none" => labels_none.push(" ".to_owned()),
                _ => unreachable!(),
            }
            let error = validate_rule_with_trigger(AutomationTriggerConfig::TrackerIssue {
                connector_id: "linear-main".to_owned(),
                labels_any,
                labels_all,
                labels_none,
            })
            .unwrap_err();

            assert_eq!(
                error.to_string(),
                format!("tracker_issue {field} for rule 'nightly' cannot contain empty labels")
            );
        }
    }

    #[test]
    fn validates_duplicate_ids_and_bad_placeholders() {
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "Task at {{schedule.due_at}}",
        );
        let mut config = AutomationConfig {
            enabled: true,
            rules: vec![rule.clone(), rule],
            ..AutomationConfig::default()
        };
        assert!(
            validate_automation_config(&config)
                .unwrap_err()
                .to_string()
                .contains("duplicate automation rule id")
        );

        config.rules = vec![schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "Issue {{issue.number}}",
        )];
        let error = validate_automation_config(&config).unwrap_err();
        assert!(
            format!("{error:#}").contains("unsupported placeholder"),
            "{error:#}"
        );
    }

    #[test]
    fn tracker_issue_accepts_provider_neutral_placeholders() {
        let rule = schedule_rule(
            AutomationTriggerConfig::TrackerIssue {
                connector_id: "linear-main".to_owned(),
                labels_any: vec!["ready".to_owned()],
                labels_all: Vec::new(),
                labels_none: Vec::new(),
            },
            "{{issue.key}} {{issue.id}} {{issue.title}} {{issue.body}} {{issue.labels}} {{issue.url}} {{tracker.provider}} {{tracker.connector_id}}",
        );

        validate_automation_config(&AutomationConfig {
            enabled: true,
            rules: vec![rule],
            ..AutomationConfig::default()
        })
        .unwrap();
    }

    #[test]
    fn tracker_issue_rejects_legacy_github_placeholders() {
        for placeholder in ["issue.number", "repo.slug"] {
            let rule = schedule_rule(
                AutomationTriggerConfig::TrackerIssue {
                    connector_id: "github".to_owned(),
                    labels_any: Vec::new(),
                    labels_all: Vec::new(),
                    labels_none: Vec::new(),
                },
                &format!("{{{{{placeholder}}}}}"),
            );
            let error = validate_automation_config(&AutomationConfig {
                enabled: true,
                rules: vec![rule],
                ..AutomationConfig::default()
            })
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("unsupported placeholder"),
                "{error:#}"
            );
        }
    }

    #[test]
    fn single_brace_templates_are_rejected() {
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "Task at {schedule.due_at}",
        );
        assert!(
            validate_automation_config(&AutomationConfig {
                enabled: true,
                rules: vec![rule],
                ..AutomationConfig::default()
            })
            .is_err()
        );
    }

    fn validate_rule_with_trigger(trigger: AutomationTriggerConfig) -> Result<()> {
        validate_automation_config(&AutomationConfig {
            enabled: true,
            rules: vec![schedule_rule(trigger, "Task")],
            ..AutomationConfig::default()
        })
    }
}
