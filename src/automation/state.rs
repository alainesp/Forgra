use super::lock::{AutomationLock, automation_lock_status};
use super::types::{
    AUTOMATION_DIR, AUTOMATION_LOCK_FILE, AUTOMATION_STATE_FILE, AUTOMATION_STATE_VERSION,
    AutomationRuleState, AutomationRuleStatus, AutomationState, AutomationStatusReport,
};
use crate::artifacts::{forgra_root, read_json, write_json};
use anyhow::{Result, bail};
use camino::{Utf8Path, Utf8PathBuf};

pub fn automation_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(AUTOMATION_DIR)
}

pub fn automation_lock_path(base: &Utf8Path) -> Utf8PathBuf {
    automation_root(base).join(AUTOMATION_LOCK_FILE)
}

pub fn automation_state_path(base: &Utf8Path) -> Utf8PathBuf {
    automation_root(base).join(AUTOMATION_STATE_FILE)
}

pub fn load_automation_state(base: &Utf8Path) -> Result<AutomationState> {
    let path = automation_state_path(base);
    if !path.try_exists()? {
        return Ok(AutomationState::new());
    }
    let state: AutomationState = read_json(&path)?;
    validate_version(&path, &state)?;
    Ok(state)
}

fn validate_version(path: &Utf8Path, state: &AutomationState) -> Result<()> {
    if state.version != AUTOMATION_STATE_VERSION {
        bail!(
            "unsupported automation state version {} in {path}",
            state.version
        );
    }
    Ok(())
}

pub fn save_automation_state(base: &Utf8Path, state: &AutomationState) -> Result<()> {
    let path = automation_state_path(base);
    validate_version(&path, state)?;
    load_automation_state(base)?;
    write_json(path, state)
}

pub fn reset_automation_state(
    base: &Utf8Path,
    rule_id: &str,
    fire_key: Option<&str>,
) -> Result<AutomationState> {
    let _lock = AutomationLock::acquire(base)?;
    let mut state = load_automation_state(base)?;
    let rule = state.rule_mut(rule_id);
    if let Some(fire_key) = fire_key {
        rule.fired_keys.remove(fire_key);
        if rule.last_fire_key.as_deref() == Some(fire_key) {
            rule.last_fire_key = None;
            rule.last_fired_at = None;
        }
    } else {
        *rule = AutomationRuleState {
            last_evaluated_at: rule.last_evaluated_at,
            ..AutomationRuleState::default()
        };
    }
    save_automation_state(base, &state)?;
    Ok(state)
}

pub fn automation_status(base: &Utf8Path) -> Result<AutomationStatusReport> {
    let config = crate::harness_config::load_validated_forgra_config(base)?.automation;
    let state = load_automation_state(base)?;
    let lock = automation_lock_status(base)?;
    let rules = config
        .rules
        .iter()
        .map(|rule| {
            let rule_state = state.rules.get(&rule.id);
            AutomationRuleStatus {
                id: rule.id.clone(),
                enabled: rule.enabled,
                trigger_kind: rule.trigger.kind_id().to_owned(),
                next_due: rule_state.and_then(|state| state.next_due),
                last_fired_at: rule_state.and_then(|state| state.last_fired_at),
                last_fire_key: rule_state.and_then(|state| state.last_fire_key.clone()),
                last_error: rule_state.and_then(|state| state.last_error.clone()),
                fired_key_count: rule_state.map_or(0, |state| state.fired_keys.len()),
            }
        })
        .collect();
    Ok(AutomationStatusReport {
        enabled: config.enabled,
        poll_interval_seconds: config.poll_interval_seconds,
        max_active_tasks: config.max_active_tasks,
        lock,
        last_evaluated_at: state.last_evaluated_at,
        rules,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::OffsetDateTime;

    #[test]
    fn default_state_round_trips_and_invalid_versions_cannot_overwrite_it() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut state = AutomationState::default();
        assert_eq!(state.version, 1);
        save_automation_state(&root, &state).unwrap();
        assert_eq!(load_automation_state(&root).unwrap(), state);
        for version in [0, 2] {
            state.version = version;
            assert!(save_automation_state(&root, &state).is_err());
            assert_eq!(
                load_automation_state(&root).unwrap(),
                AutomationState::default()
            );
        }
        write_json(automation_state_path(&root), &state).unwrap();
        assert!(load_automation_state(&root).is_err());
    }

    #[test]
    fn missing_rule_history_blocks_overwrite() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = automation_state_path(&root);
        write_json(&path, &serde_json::json!({"version":1})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(load_automation_state(&root).is_err());
        assert!(save_automation_state(&root, &AutomationState::default()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn status_omits_auto_learn_and_reports_enabled_empty_rules() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
                    "rules": []
                }
            }),
        )
        .unwrap();

        let status = automation_status(&root).unwrap();
        let value = serde_json::to_value(&status).unwrap();

        assert!(status.enabled);
        assert!(status.rules.is_empty());
        assert!(value.get("auto_learn").is_none());
    }

    #[test]
    fn state_reset_removes_non_latest_fire_key_and_preserves_metadata() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut state = AutomationState::new();
        let original = populated_rule_state();
        *state.rule_mut("nightly") = original.clone();
        save_automation_state(&root, &state).unwrap();

        let state = reset_automation_state(&root, "nightly", Some("a")).unwrap();

        let mut expected = original;
        expected.fired_keys.remove("a");
        assert_eq!(state.rules["nightly"], expected);
    }

    #[test]
    fn state_reset_removes_latest_fire_key_and_clears_last_fire_metadata() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut state = AutomationState::new();
        let original = populated_rule_state();
        *state.rule_mut("nightly") = original.clone();
        save_automation_state(&root, &state).unwrap();

        let state = reset_automation_state(&root, "nightly", Some("b")).unwrap();

        let mut expected = original;
        expected.fired_keys.remove("b");
        expected.last_fire_key = None;
        expected.last_fired_at = None;
        assert_eq!(state.rules["nightly"], expected);
    }

    #[test]
    fn state_reset_clears_rule_state_and_preserves_last_evaluated_at() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut state = AutomationState::new();
        let original = populated_rule_state();
        *state.rule_mut("nightly") = original.clone();
        save_automation_state(&root, &state).unwrap();

        let state = reset_automation_state(&root, "nightly", None).unwrap();

        assert_eq!(
            state.rules["nightly"],
            AutomationRuleState {
                last_evaluated_at: original.last_evaluated_at,
                ..AutomationRuleState::default()
            }
        );
        assert!(state.rules.contains_key("nightly"));
    }

    #[test]
    fn state_reset_uses_automation_lock() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let _lock = AutomationLock::acquire(&root).unwrap();

        let error = reset_automation_state(&root, "nightly", None).unwrap_err();

        assert!(format!("{error:#}").contains("automation operator is already running"));
    }

    fn populated_rule_state() -> AutomationRuleState {
        AutomationRuleState {
            last_evaluated_at: Some(OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()),
            next_due: Some(OffsetDateTime::from_unix_timestamp(1_700_000_100).unwrap()),
            last_fired_at: Some(OffsetDateTime::from_unix_timestamp(1_699_999_900).unwrap()),
            last_fire_key: Some("b".to_owned()),
            fired_keys: ["a".to_owned(), "b".to_owned()].into_iter().collect(),
            last_error: Some("previous failure".to_owned()),
        }
    }
}
