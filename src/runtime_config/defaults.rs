use std::{fs, io::ErrorKind, path::Path};

use anyhow::{Context, Result, ensure};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::tui_document;
use crate::{
    artifacts::{write_atomic_text, write_atomic_text_noclobber},
    harness_adapters::{ApprovalPolicy, CodexSandboxMode},
    harness_config as harness,
};

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    #[serde(deserialize_with = "unique_value")]
    config: Value,
    #[serde(deserialize_with = "unique_value")]
    tui: Value,
}

// Reject duplicate keys before conversion to Value can discard the first occurrence.
fn unique_value<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Value, D::Error> {
    struct Unique;

    impl<'de> serde::de::DeserializeSeed<'de> for Unique {
        type Value = Value;

        fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
            de.deserialize_any(self)
        }
    }

    impl<'de> serde::de::Visitor<'de> for Unique {
        type Value = Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("JSON with unique object keys")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
            let mut object = serde_json::Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if object.contains_key(&key) {
                    return Err(serde::de::Error::custom(format!("duplicate key {key:?}")));
                }
                object.insert(key, map.next_value_seed(Unique)?);
            }
            Ok(Value::Object(object))
        }

        fn visit_seq<S: serde::de::SeqAccess<'de>>(self, mut seq: S) -> Result<Value, S::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element_seed(Unique)? {
                items.push(item);
            }
            Ok(Value::Array(items))
        }

        fn visit_unit<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }

        fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
            Ok(v.into())
        }

        fn visit_str<E>(self, v: &str) -> Result<Value, E> {
            Ok(v.into())
        }

        fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
            Ok(v.into())
        }

        fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
            Ok(v.into())
        }

        fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
            Ok(v.into())
        }
    }

    de.deserialize_any(Unique)
}

#[cfg(not(test))]
pub(crate) fn path() -> Result<std::path::PathBuf> {
    std::env::home_dir()
        .filter(|p| p.is_absolute())
        .map(|p| p.join(".forgra").join("defaults.json"))
        .context("could not resolve home directory")
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn select(value: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|&key| value.get(key).map(|v| (key.to_owned(), v.clone())))
            .collect(),
    )
}

fn portable(config: &Value, tui: &Value) -> Result<Snapshot> {
    let mut config = select(
        config,
        &[
            "harnesses",
            "roles",
            "harness_profiles",
            "classification",
            "labeling",
            "review",
            "replan",
            "refactor",
            "subtasks",
            "questions",
        ],
    );
    if let Some(roles) = config.get_mut("roles").and_then(Value::as_object_mut) {
        roles.remove("fast");
    }
    if let Some(profiles) = config
        .get_mut("harness_profiles")
        .and_then(Value::as_object_mut)
    {
        for profile in profiles.values_mut() {
            *profile = select(
                profile,
                &[
                    "harness",
                    "model",
                    "effort",
                    "codex_service_tier",
                    "approval_policy",
                    "codex_sandbox",
                ],
            );
            let _sandbox: Option<CodexSandboxMode> =
                serde_json::from_value(profile["codex_sandbox"].clone())?;
            let policy: Option<ApprovalPolicy> =
                serde_json::from_value(profile["approval_policy"].clone())?;
            if let Some(policy) = policy {
                // Canonicalize legacy identifiers `ask_user`/`provider_auto`
                // to `auto` in the portable form.
                profile["approval_policy"] = json!(policy.config_value());
            }
        }
    }
    let mut preferences = select(
        tui,
        &[
            "footer",
            "icons",
            "model_images",
            "theme",
            "colors",
            "panes",
            "tasks",
            "git",
            "labels",
            "chats",
        ],
    );
    canonicalize_chat_default_approval(&mut preferences)?;
    if let Some(preset) = tui.pointer("/onboarding/model_preset")
        && !preset.is_null()
    {
        preferences["onboarding"] = json!({"model_preset": preset});
    }
    if let Some(targets) = tui.pointer("/composer/targets") {
        preferences["composer"] = json!({"targets": targets});
    }
    Ok(Snapshot {
        version: 1,
        config,
        tui: preferences,
    })
}

fn validate(config: &str, tui: &str) -> Result<()> {
    ensure!(
        serde_json::from_str::<Value>(config)?.is_object(),
        "expected config object"
    );
    harness::validate_queue_tests(&harness::parse_forgra_config(config)?)?;
    tui_document::parse_and_validate_strict(tui)?;
    Ok(())
}

pub(crate) fn save(base: &Utf8Path, path: &Path, replace: bool) -> Result<bool> {
    let config = read(harness::config_path(base).as_std_path())?.unwrap_or_else(|| "{}".into());
    let tui =
        read(tui_document::tui_config_path(base).as_std_path())?.unwrap_or_else(|| "{}".into());
    validate(&config, &tui)?;
    let parsed = harness::parse_forgra_config(&config)?;
    let mut root = unique_value(&mut serde_json::Deserializer::from_str(&config))?;
    harness::persist_expanded_roles(&mut root, &parsed)?;
    let snapshot = portable(
        &root,
        &unique_value(&mut serde_json::Deserializer::from_str(&tui))?,
    )?;
    validate(&snapshot.config.to_string(), &snapshot.tui.to_string())?;
    let text = serde_json::to_string_pretty(&snapshot)?;
    if replace {
        write_atomic_text(path, &text)?;
        Ok(true)
    } else {
        write_atomic_text_noclobber(path, &text)
    }
}

/// Canonicalize the portable Chats approval to its written form. Unlike
/// role profiles, Full Access is preserved exactly; legacy identifiers
/// read as Auto and nulls resolve to the omitted Full Access default.
fn canonicalize_chat_default_approval(tui: &mut Value) -> Result<()> {
    if tui.get("chats").is_some_and(Value::is_null) {
        if let Some(object) = tui.as_object_mut() {
            object.remove("chats");
        }
        return Ok(());
    }
    let Some(chats) = tui.get_mut("chats") else {
        return Ok(());
    };
    if chats
        .get("default_mode_approval")
        .is_some_and(Value::is_null)
    {
        chats
            .as_object_mut()
            .expect("chats approval object")
            .remove("default_mode_approval");
        return Ok(());
    }
    let Some(approval) = chats.get_mut("default_mode_approval") else {
        return Ok(());
    };
    let policy: ApprovalPolicy = serde_json::from_value(approval.clone())?;
    *approval = json!(policy.config_value());
    Ok(())
}

/// Rewrite legacy approval values in an imported snapshot to their canonical
/// portable form while preserving Full Access and Codex sandbox settings.
fn canonicalize_portable_approvals(config: &mut Value) -> Result<()> {
    let Some(profiles) = config
        .get_mut("harness_profiles")
        .and_then(Value::as_object_mut)
    else {
        return Ok(());
    };
    for profile in profiles.values_mut() {
        let _sandbox: Option<CodexSandboxMode> =
            serde_json::from_value(profile["codex_sandbox"].clone())?;
        let policy: Option<ApprovalPolicy> =
            serde_json::from_value(profile["approval_policy"].clone())?;
        if let Some(policy) = policy {
            profile["approval_policy"] = json!(policy.config_value());
        }
    }
    Ok(())
}

/// Only the process that creates tui.json may automatically submit detection.
pub(crate) fn initialize(base: &Utf8Path, path: &Path) -> Result<bool> {
    let config_path = harness::config_path(base);
    let tui_path = tui_document::tui_config_path(base);
    if config_path.try_exists()? && tui_path.try_exists()? {
        return Ok(false);
    }
    let Some(text) = read(path)? else {
        return Ok(false);
    };
    let mut snapshot = serde_json::from_str::<crate::json_object::JsonObject<Snapshot>>(&text)?.0;
    canonicalize_portable_approvals(&mut snapshot.config)?;
    canonicalize_chat_default_approval(&mut snapshot.tui)?;
    ensure!(
        snapshot == portable(&snapshot.config, &snapshot.tui)?,
        "unsupported version or nonportable global defaults"
    );
    if snapshot
        .tui
        .pointer("/tasks/max_active")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > super::available_cpus() as u64)
    {
        snapshot.tui["tasks"]
            .as_object_mut()
            .unwrap()
            .remove("max_active");
    }
    validate(&snapshot.config.to_string(), &snapshot.tui.to_string())?;
    let onboarding = snapshot
        .tui
        .as_object_mut()
        .expect("validated TUI snapshot object")
        .entry("onboarding".to_owned())
        .or_insert_with(|| json!({}));
    if !onboarding.is_object() {
        *onboarding = json!({});
    }
    onboarding
        .as_object_mut()
        .expect("onboarding snapshot object")
        .insert("project_tests_pending".to_owned(), json!(true));
    if !config_path.try_exists()? {
        write_atomic_text_noclobber(
            config_path,
            &serde_json::to_string_pretty(&snapshot.config)?,
        )?;
    }
    if tui_path.try_exists()? {
        return Ok(false);
    }
    write_atomic_text_noclobber(tui_path, &serde_json::to_string_pretty(&snapshot.tui)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;

    #[test]
    fn global_defaults_filter_reset_and_preserve_previous_on_failure() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join(".forgra/defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        let config = harness::config_path(&base);
        let tui = tui_document::tui_config_path(&base);
        write_atomic_text(&config, r#"{
            "harnesses":{"enabled":[]},
            "roles":{"ask":"a","explain":"b","implement_xhigh":"a","review_xhigh":"b"},
            "harness_profiles":{
                "a":{"harness":"codex","approval_policy":"full_access","codex_sandbox":"danger_full_access"},
                "b":{"harness":"opencode","opencode_agent":"private","approval_policy":"auto"},
                "c":{"harness":"codex","codex_sandbox":"workspace_write"}
            },
            "queue":{"tests":[]}, "worktrees":{"reuse":true}
        }"#).unwrap();
        write_atomic_text(
            &tui,
            r#"{"labels":[],"tasks":{"max_active":null},"onboarding":{"completed_version":1,"model_preset":"balance"},
            "composer":{"interactive_harness":"codex","targets":{"codex":{"model_presets":[]}}}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, false).unwrap());
        let original = fs::read_to_string(&path).unwrap();
        let saved: Value = serde_json::from_str(&original).unwrap();
        assert_eq!(
            saved["config"],
            json!({"harnesses":{"enabled":[]},"roles":{"ask":"a","explain":"b","implement_xhigh":"implement_xhigh","review_xhigh":"review_xhigh","classification":"classification","ui_preview":"ui_preview","labeling":"labeling"},"harness_profiles":{"classification":{"harness":"codex"},
                "a":{"harness":"codex","approval_policy":"full_access","codex_sandbox":"danger_full_access"},
                "b":{"harness":"opencode","approval_policy":"auto"},
                "c":{"harness":"codex","codex_sandbox":"workspace_write"},
                "ui_preview":{"harness":"codex"},
                "labeling":{"harness":"codex"},
                "implement_xhigh":{"harness":"codex","approval_policy":"full_access","codex_sandbox":"danger_full_access"},
                "review_xhigh":{"harness":"opencode","approval_policy":"auto"}
            }})
        );
        assert_eq!(
            saved["tui"],
            json!({"labels":[],"tasks":{"max_active":null},"onboarding":{"model_preset":"balance"},"composer":{"targets":{"codex":{"model_presets":[]}}}})
        );
        for ambiguous in [
            r#"{"harness_profiles":{"a":{"harness":"codex"},"a":{"harness":"agy"}}}"#,
            r#"{"roles":{"ask":"a","ask":"a"},"harness_profiles":{"a":{"harness":"codex"}}}"#,
        ] {
            fs::write(&config, ambiguous).unwrap();
            let error = save(&base, &path, true).unwrap_err();
            assert!(error.to_string().contains("duplicate key"), "{error:#}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        for file in [&config, &tui] {
            fs::write(file, "{").unwrap();
            assert!(save(&base, &path, true).is_err());
            fs::write(file, "{}").unwrap();
        }
        assert!(!save(&base, &path, false).unwrap());
        {
            let _fault = crate::artifacts::set_before_persist_fault_hook(|_| {
                anyhow::bail!("injected failure")
            });
            assert!(save(&base, &path, true).is_err());
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert!(save(&base, &path, true).unwrap());
        assert_eq!(
            serde_json::from_str::<Value>(&fs::read_to_string(path).unwrap()).unwrap(),
            json!({"version":1,"config":{"roles":{"classification":"classification","explain":"explain","ui_preview":"ui_preview","labeling":"labeling","implement_xhigh":"implement_xhigh","review_xhigh":"review_xhigh"},"harness_profiles":{"classification":{"harness":"codex"},"explain":{"harness":"codex","approval_policy":"auto"},"ui_preview":{"harness":"codex"},"labeling":{"harness":"codex"},"implement_xhigh":{"harness":"codex"},"review_xhigh":{"harness":"codex"}}},"tui":{}})
        );
    }

    #[test]
    fn global_defaults_export_expands_copied_roles_and_import_expands_legacy_snapshot() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join(".forgra/defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"roles":{"ask":"a","plan":"p","implement_medium":"m"},
                "harness_profiles":{
                    "a":{"harness":"opencode","model":"ask/model","opencode_agent":"private","approval_policy":"full_access"},
                    "p":{"harness":"codex","model":"plan-model","approval_policy":"full_access","codex_sandbox":"workspace_write"},
                    "m":{"harness":"codex","model":"impl-model","effort":"medium","approval_policy":"full_access","codex_sandbox":"danger_full_access"}
                }}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, true).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let roles = &saved["config"]["roles"];
        for role in ["classification", "explain", "ui_preview", "labeling"] {
            assert!(roles.get(role).is_some(), "{role}: {saved}");
        }
        let profiles = &saved["config"]["harness_profiles"];
        // Explain is writable (for isolated Question Explain workspaces) and
        // preserves approval_policy while portable form drops opencode_agent;
        // Classification and Labeling remain strictly read-only and strip both.
        assert_eq!(profiles["explain"]["model"], "ask/model");
        assert_eq!(profiles["explain"]["approval_policy"], "full_access");
        assert!(
            profiles["explain"].get("opencode_agent").is_none(),
            "{profiles}"
        );
        assert_eq!(profiles["classification"]["model"], "plan-model");
        assert!(
            profiles["classification"].get("approval_policy").is_none(),
            "{profiles}"
        );
        assert!(
            profiles["classification"].get("codex_sandbox").is_none(),
            "{profiles}"
        );
        assert_eq!(profiles["labeling"]["model"], "plan-model");
        assert!(
            profiles["labeling"].get("approval_policy").is_none(),
            "{profiles}"
        );
        assert!(
            profiles["labeling"].get("codex_sandbox").is_none(),
            "{profiles}"
        );
        // UiPreview is writable and preserves the copied permissions.
        assert_eq!(profiles["ui_preview"]["model"], "impl-model");
        assert_eq!(profiles["ui_preview"]["approval_policy"], "full_access");
        assert_eq!(
            profiles["ui_preview"]["codex_sandbox"],
            "danger_full_access"
        );

        // An older version-1 snapshot without the copied roles imports and
        // expands cleanly on load.
        let (_dst_project, dst) = temp_utf8_dir();
        let legacy = home.join("legacy-defaults.json").into_std_path_buf();
        fs::write(
            &legacy,
            json!({"version": 1, "config": {
                "roles": {"ask": "a", "plan": "p", "implement_medium": "m"},
                "harness_profiles": {
                    "a": {"harness": "opencode", "model": "ask/model"},
                    "p": {"harness": "codex", "model": "plan-model", "approval_policy": "full_access"},
                    "m": {"harness": "codex", "model": "impl-model", "approval_policy": "auto"}
                }
            }, "tui": {}})
            .to_string(),
        )
        .unwrap();
        assert!(initialize(&dst, &legacy).unwrap());
        let config = harness::load_validated_forgra_config(&dst).unwrap();
        use crate::workflows::types::HarnessRole;
        for role in [
            HarnessRole::Classification,
            HarnessRole::Explain,
            HarnessRole::UiPreview,
            HarnessRole::Labeling,
        ] {
            assert!(config.roles.contains_key(&role), "{role:?}");
        }
        assert_eq!(
            harness::profile_for_role_or_default(&config, HarnessRole::Explain)
                .model
                .as_deref(),
            Some("ask/model")
        );
        assert_eq!(
            harness::profile_for_role_or_default(&config, HarnessRole::UiPreview)
                .model
                .as_deref(),
            Some("impl-model")
        );
        for role in [HarnessRole::Classification, HarnessRole::Labeling] {
            let copied = harness::profile_for_role_or_default(&config, role);
            assert_eq!(copied.model.as_deref(), Some("plan-model"), "{role:?}");
            assert!(copied.approval_policy.is_none(), "{role:?}");
        }
    }

    #[test]
    fn global_defaults_include_disabled_review_minimum() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join(".forgra/defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"replan":{"minimum_difficulty":"xhigh"},"refactor":{"minimum_difficulty":"medium"},"subtasks":{"minimum_difficulty":"low"},"review":{"minimum_impact":"disabled","rework_effort":"adaptive","max_auto_reworks":3}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["config"]["replan"]["minimum_difficulty"], "xhigh");
        assert_eq!(saved["config"]["refactor"]["minimum_difficulty"], "medium");
        assert_eq!(saved["config"]["subtasks"]["minimum_difficulty"], "low");
        assert_eq!(
            saved["config"]["review"],
            json!({"minimum_impact":"disabled","rework_effort":"adaptive","max_auto_reworks":3})
        );
    }

    #[test]
    fn global_defaults_import_legacy_approval_values_as_auto() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        // Legacy identifiers canonicalize to Auto while Full Access and
        // danger_full_access round-trip cleanly.
        fs::write(
            &path,
            json!({"version": 1, "config": {"harness_profiles": {
                "a": {"harness": "codex", "approval_policy": "ask_user"},
                "b": {"harness": "agy", "approval_policy": "provider_auto"},
                "c": {"harness": "codex", "approval_policy": "full_access", "codex_sandbox": "danger_full_access"},
                "d": {"harness": "codex", "approval_policy": "full_access", "codex_sandbox": "workspace_write"}
            }}, "tui": {}})
            .to_string(),
        )
        .unwrap();
        assert!(initialize(&base, &path).unwrap());
        let config = harness::load_validated_forgra_config(&base).unwrap();
        for name in ["a", "b"] {
            assert_eq!(
                config.harness_profiles[name].approval_policy,
                Some(ApprovalPolicy::Auto),
                "{name}"
            );
        }
        for name in ["c", "d"] {
            assert_eq!(
                config.harness_profiles[name].approval_policy,
                Some(ApprovalPolicy::FullAccess),
                "{name}"
            );
        }
        assert_eq!(
            config.harness_profiles["c"].codex_sandbox,
            Some(CodexSandboxMode::DangerFullAccess)
        );
        assert_eq!(
            config.harness_profiles["d"].codex_sandbox,
            Some(CodexSandboxMode::WorkspaceWrite)
        );
    }

    #[test]
    fn global_defaults_validate_before_creation_and_race_safely() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        for invalid in [
            "{",
            r#"{"version":1,"config":{"roles":{},"roles":{}},"tui":{}}"#,
            r#"{"version":1,"config":{},"tui":{"git":{"remote_push_after_task_delivery":true,"remote_push_after_task_delivery":false}}}"#,
            r#"{"version":2,"config":{},"tui":{}}"#,
            r#"{"version":1,"config":{"queue":{}},"tui":{}}"#,
            r#"{"version":1,"config":{},"tui":{"tasks":{"max_active":0}}}"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(initialize(&base, &path).is_err());
            assert!(!harness::config_path(&base).exists());
            assert!(!tui_document::tui_config_path(&base).exists());
        }
        fs::write(&path,json!({"version":1,"config":{},"tui":{"tasks":{"max_active":super::super::available_cpus()+1},"icons":"ascii"}}).to_string()).unwrap();
        std::thread::scope(|s| {
            let other = s.spawn(|| initialize(&base, &path).unwrap());
            assert_ne!(initialize(&base, &path).unwrap(), other.join().unwrap());
        });
        let tui = tui_document::read_strict(&base).unwrap().unwrap();
        assert!(tui.onboarding.project_tests_pending);
        assert!(tui.max_active_tasks.is_none());
        assert!(tui.icons.is_some());
    }

    #[test]
    fn global_defaults_preserve_chat_default_mode_approval() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&base), "{}").unwrap();
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r#"{"chats":{"default_mode_approval":"full_access"}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["tui"]["chats"]["default_mode_approval"],
            "full_access"
        );

        // Importing preserves Full Access exactly in a fresh project.
        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        let seeded: Value = serde_json::from_str(
            &fs::read_to_string(tui_document::tui_config_path(&fresh)).unwrap(),
        )
        .unwrap();
        assert_eq!(seeded["chats"]["default_mode_approval"], "full_access");
        assert_eq!(
            tui_document::read_strict(&fresh)
                .unwrap()
                .unwrap()
                .chat_default_mode_approval,
            ApprovalPolicy::FullAccess
        );

        // Legacy spellings canonicalize to Auto on save and import.
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {"chats": {"default_mode_approval": "provider_auto"}}})
                .to_string(),
        )
        .unwrap();
        let (_legacy, legacy_base) = temp_utf8_dir();
        assert!(initialize(&legacy_base, &path).unwrap());
        let seeded: Value = serde_json::from_str(
            &fs::read_to_string(tui_document::tui_config_path(&legacy_base)).unwrap(),
        )
        .unwrap();
        assert_eq!(seeded["chats"]["default_mode_approval"], "auto");

        write_atomic_text(
            tui_document::tui_config_path(&base),
            r#"{"chats":{"default_mode_approval":"ask_user"}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, true).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["tui"]["chats"]["default_mode_approval"], "auto");

        // A missing section imports and resolves to Full Access.
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {}}).to_string(),
        )
        .unwrap();
        let (_missing, missing_base) = temp_utf8_dir();
        assert!(initialize(&missing_base, &path).unwrap());
        assert_eq!(
            tui_document::read_strict(&missing_base)
                .unwrap()
                .unwrap()
                .chat_default_mode_approval,
            ApprovalPolicy::FullAccess
        );

        // An invalid section seeds no files.
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {"chats": {"unknown": true}}}).to_string(),
        )
        .unwrap();
        let (_invalid, invalid_base) = temp_utf8_dir();
        assert!(initialize(&invalid_base, &path).is_err());
        assert!(!harness::config_path(&invalid_base).exists());
        assert!(!tui_document::tui_config_path(&invalid_base).exists());
    }

    #[test]
    fn global_defaults_subtasks_minimum_export_initialize_and_precedence() {
        use crate::harness_config::RefactorMinimum;
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"subtasks":{"minimum_difficulty":"xhigh"}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["config"]["subtasks"]["minimum_difficulty"], "xhigh");
        // A fresh project seeded from the defaults resolves to the same value.
        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        assert_eq!(
            harness::load_validated_forgra_config(&fresh)
                .unwrap()
                .subtasks
                .minimum_difficulty,
            RefactorMinimum::XHigh
        );
        // An existing project configuration takes precedence over the defaults.
        let (_existing, existing) = temp_utf8_dir();
        let existing_config = harness::config_path(&existing);
        let existing_raw = r#"{"subtasks":{"minimum_difficulty":"medium"}}"#;
        write_atomic_text(&existing_config, existing_raw).unwrap();
        initialize(&existing, &path).unwrap();
        assert_eq!(fs::read_to_string(&existing_config).unwrap(), existing_raw);
        assert_eq!(
            harness::load_validated_forgra_config(&existing)
                .unwrap()
                .subtasks
                .minimum_difficulty,
            RefactorMinimum::Medium
        );
        // An older version 1 snapshot without `subtasks` seeds the Disabled default.
        let (_legacy, legacy) = temp_utf8_dir();
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {}}).to_string(),
        )
        .unwrap();
        assert!(initialize(&legacy, &path).unwrap());
        let legacy_config = harness::load_validated_forgra_config(&legacy).unwrap();
        assert_eq!(
            legacy_config.subtasks.minimum_difficulty,
            RefactorMinimum::Disabled
        );
        // A snapshot without `replan` seeds the Disabled default, while
        // Refactor keeps its 7+ default.
        assert_eq!(
            legacy_config.replan.minimum_difficulty,
            RefactorMinimum::Disabled
        );
        assert_eq!(
            legacy_config.refactor.minimum_difficulty,
            RefactorMinimum::High
        );
    }

    #[test]
    fn global_defaults_classification_export_initialize_and_legacy_default() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"classification":{"enabled":false}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["config"]["classification"], json!({"enabled": false}));
        // A fresh project seeded from the defaults resolves to the same value.
        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        assert!(
            !harness::load_validated_forgra_config(&fresh)
                .unwrap()
                .classification
                .enabled
        );
        // An existing project configuration takes precedence over the defaults.
        let (_existing, existing) = temp_utf8_dir();
        let existing_config = harness::config_path(&existing);
        let existing_raw = r#"{"classification":{"enabled":true}}"#;
        write_atomic_text(&existing_config, existing_raw).unwrap();
        initialize(&existing, &path).unwrap();
        assert_eq!(fs::read_to_string(&existing_config).unwrap(), existing_raw);
        assert!(
            harness::load_validated_forgra_config(&existing)
                .unwrap()
                .classification
                .enabled
        );
        // An older version 1 snapshot without `classification` seeds enabled.
        let (_legacy, legacy) = temp_utf8_dir();
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {}}).to_string(),
        )
        .unwrap();
        assert!(initialize(&legacy, &path).unwrap());
        assert!(
            harness::load_validated_forgra_config(&legacy)
                .unwrap()
                .classification
                .enabled
        );
    }

    #[test]
    fn global_defaults_labeling_export_initialize_and_legacy_default() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"labeling":{"enabled":false}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["config"]["labeling"], json!({"enabled": false}));
        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        assert!(
            !harness::load_validated_forgra_config(&fresh)
                .unwrap()
                .labeling
                .enabled
        );
        // Legacy snapshot without `labeling` seeds enabled.
        let (_legacy, legacy) = temp_utf8_dir();
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {}}).to_string(),
        )
        .unwrap();
        assert!(initialize(&legacy, &path).unwrap());
        assert!(
            harness::load_validated_forgra_config(&legacy)
                .unwrap()
                .labeling
                .enabled
        );
        for invalid in [
            r#"{"labeling":null}"#,
            r#"{"labeling":{"enabled":"bogus"}}"#,
            r#"{"labeling":{"enabled":true,"extra":1}}"#,
        ] {
            fs::write(harness::config_path(&base), invalid).unwrap();
            assert!(save(&base, &path, true).is_err(), "{invalid}");
        }
    }

    #[test]
    fn global_defaults_classification_rejects_invalid_before_writing() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"classification":{"enabled":true}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let original = fs::read_to_string(&path).unwrap();
        for invalid in [
            r#"{"classification":null}"#,
            r#"{"classification":[]}"#,
            r#"{"classification":"true"}"#,
            r#"{"classification":1}"#,
            r#"{"classification":{"enabled":"bogus"}}"#,
            r#"{"classification":{"enabled":true,"extra":1}}"#,
        ] {
            fs::write(harness::config_path(&base), invalid).unwrap();
            assert!(save(&base, &path, true).is_err(), "{invalid}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        let (_fresh, fresh) = temp_utf8_dir();
        for invalid in [
            json!({"version": 1, "config": {"classification": null}, "tui": {}}).to_string(),
            json!({"version": 1, "config": {"classification": {"enabled": 1}}, "tui": {}})
                .to_string(),
            json!({"version": 1, "config": {"classification": {"unknown": true}}, "tui": {}})
                .to_string(),
        ] {
            fs::write(&path, &invalid).unwrap();
            assert!(initialize(&fresh, &path).is_err(), "{invalid}");
            assert!(!harness::config_path(&fresh).exists());
            assert!(!tui_document::tui_config_path(&fresh).exists());
        }
    }

    #[test]
    fn global_defaults_subtasks_minimum_rejects_invalid_before_writing() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"subtasks":{"minimum_difficulty":"low"}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let original = fs::read_to_string(&path).unwrap();
        // Invalid project thresholds must not replace previously valid defaults.
        for invalid in [
            r#"{"subtasks":{"minimum_difficulty":"bogus"}}"#,
            r#"{"subtasks":{"minimum_difficulty":3}}"#,
            r#"{"subtasks":null}"#,
            r#"{"subtasks":{"minimum_difficulty":"low","extra":true}}"#,
        ] {
            fs::write(harness::config_path(&base), invalid).unwrap();
            assert!(save(&base, &path, true).is_err(), "{invalid}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        // Invalid snapshot thresholds must not create project files.
        let (_fresh, fresh) = temp_utf8_dir();
        for invalid in [
            json!({"version": 1, "config": {"subtasks": {"minimum_difficulty": "bogus"}}, "tui": {}})
                .to_string(),
            json!({"version": 1, "config": {"subtasks": {"minimum_difficulty": 3}}, "tui": {}})
                .to_string(),
            json!({"version": 1, "config": {"subtasks": {"unknown": 1}}, "tui": {}}).to_string(),
        ] {
            fs::write(&path, &invalid).unwrap();
            assert!(initialize(&fresh, &path).is_err(), "{invalid}");
            assert!(!harness::config_path(&fresh).exists());
            assert!(!tui_document::tui_config_path(&fresh).exists());
        }
    }

    #[test]
    fn global_defaults_dashboard_tasks_export_initialize_precedence_and_legacy() {
        use crate::runtime_config::tui_document::DashboardTasksMode;

        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&base), "{}").unwrap();
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r#"{"tasks":{"dashboard_tasks":"expanded_progress"}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["tui"]["tasks"]["dashboard_tasks"],
            "expanded_progress"
        );

        // A fresh project seeded from the defaults receives the saved mode.
        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        let seeded: Value = serde_json::from_str(
            &fs::read_to_string(tui_document::tui_config_path(&fresh)).unwrap(),
        )
        .unwrap();
        assert_eq!(seeded["tasks"]["dashboard_tasks"], "expanded_progress");
        assert_eq!(
            tui_document::read_strict(&fresh)
                .unwrap()
                .unwrap()
                .dashboard_tasks,
            Some(DashboardTasksMode::ExpandedProgress)
        );

        // An existing project's own TUI config takes precedence.
        let (_existing, existing) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&existing), "{}").unwrap();
        let existing_raw = r#"{"tasks":{"dashboard_tasks":"compact"}}"#;
        write_atomic_text(tui_document::tui_config_path(&existing), existing_raw).unwrap();
        assert!(!initialize(&existing, &path).unwrap());
        assert_eq!(
            fs::read_to_string(tui_document::tui_config_path(&existing)).unwrap(),
            existing_raw
        );
        assert_eq!(
            tui_document::read_strict(&existing)
                .unwrap()
                .unwrap()
                .dashboard_tasks,
            Some(DashboardTasksMode::Compact)
        );

        // Compact also exports explicitly and round-trips.
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r#"{"tasks":{"dashboard_tasks":"compact"}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, true).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["tui"]["tasks"]["dashboard_tasks"], "compact");

        // Older version-1 snapshots without dashboard_tasks resolve to Compact.
        write_atomic_text(
            &path,
            &json!({"version": 1, "config": {}, "tui": {}}).to_string(),
        )
        .unwrap();
        let (_legacy, legacy) = temp_utf8_dir();
        assert!(initialize(&legacy, &path).unwrap());
        assert_eq!(
            tui_document::read_strict(&legacy)
                .unwrap()
                .unwrap()
                .dashboard_tasks,
            None
        );

        // Invalid project values are rejected before replacing defaults or
        // seeding files.
        let original = fs::read_to_string(&path).unwrap();
        for invalid in [
            r#"{"tasks":{"dashboard_tasks":"expanded"}}"#,
            r#"{"tasks":{"dashboard_tasks":1}}"#,
            r#"{"tasks":{"dashboard_tasks":true}}"#,
            r#"{"tasks":{"dashboard_tasks":"compact","unknown":true}}"#,
        ] {
            write_atomic_text(tui_document::tui_config_path(&base), invalid).unwrap();
            assert!(save(&base, &path, true).is_err(), "{invalid}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        let (_invalid, invalid_base) = temp_utf8_dir();
        for invalid in [
            json!({"version": 1, "config": {}, "tui": {"tasks": {"dashboard_tasks": "expanded"}}})
                .to_string(),
            json!({"version": 1, "config": {}, "tui": {"tasks": {"dashboard_tasks": 1}}})
                .to_string(),
            json!({"version": 1, "config": {}, "tui": {"tasks": {"dashboard_tasks": "compact", "unknown": true}}})
                .to_string(),
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(initialize(&invalid_base, &path).is_err());
            assert!(!harness::config_path(&invalid_base).exists());
            assert!(!tui_document::tui_config_path(&invalid_base).exists());
        }
    }

    #[test]
    fn global_defaults_round_trip_model_question_auto_answer() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(
            harness::config_path(&base),
            r#"{"questions":{"auto_answer":"recommended"}}"#,
        )
        .unwrap();
        write_atomic_text(tui_document::tui_config_path(&base), "{}").unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["config"]["questions"]["auto_answer"], "recommended");

        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        assert_eq!(
            harness::load_validated_forgra_config(&fresh)
                .unwrap()
                .questions
                .auto_answer,
            harness::ModelQuestionMode::Recommended
        );

        let (_legacy, legacy) = temp_utf8_dir();
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {}}).to_string(),
        )
        .unwrap();
        assert!(initialize(&legacy, &path).unwrap());
        assert_eq!(
            harness::load_validated_forgra_config(&legacy)
                .unwrap()
                .questions
                .auto_answer,
            harness::ModelQuestionMode::WaitForUser
        );

        let (_invalid, invalid) = temp_utf8_dir();
        for bad in [
            json!({"version": 1, "config": {"questions": {"auto_answer": "bogus"}}, "tui": {}}),
            json!({"version": 1, "config": {"questions": null}, "tui": {}}),
            json!({"version": 1, "config": {"questions": {"unknown": true}}, "tui": {}}),
        ] {
            fs::write(&path, bad.to_string()).unwrap();
            assert!(initialize(&invalid, &path).is_err());
            assert!(!harness::config_path(&invalid).exists());
            assert!(!tui_document::tui_config_path(&invalid).exists());
        }
    }

    #[test]
    fn global_defaults_round_trip_theme_and_background_color() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join(".forgra/defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&base), "{}").unwrap();
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r##"{"theme":"light","colors":{"background":"#f8f8f8","accent":"reset"}}"##,
        )
        .unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["tui"]["theme"], "light");
        assert_eq!(saved["tui"]["colors"]["background"], "#f8f8f8");
        assert_eq!(saved["tui"]["colors"]["accent"], "reset");

        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        let seeded: Value = serde_json::from_str(
            &fs::read_to_string(tui_document::tui_config_path(&fresh)).unwrap(),
        )
        .unwrap();
        assert_eq!(seeded["theme"], "light");
        assert_eq!(seeded["colors"]["background"], "#f8f8f8");
        assert_eq!(seeded["colors"]["accent"], "reset");
        let document = tui_document::read_strict(&fresh).unwrap().unwrap();
        assert_eq!(
            document.theme,
            Some(crate::runtime_config::tui_document::ThemeId::Light)
        );
        assert_eq!(
            document
                .colors
                .get(&crate::runtime_config::tui_document::ColorToken::Background),
            Some(&crate::runtime_config::tui_document::ColorValue::Rgb(
                248, 248, 248
            ))
        );

        // Reset background round-trips too.
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r#"{"theme":"dark","colors":{"background":"reset"}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, true).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["tui"]["colors"]["background"], "reset");

        // Invalid background values are rejected before writing defaults or seeding.
        let original = fs::read_to_string(&path).unwrap();
        for invalid in [
            r##"{"colors":{"background":"#12345"}}"##,
            r#"{"colors":{"background":"bogus"}}"#,
            r#"{"colors":{"background":1}}"#,
        ] {
            write_atomic_text(tui_document::tui_config_path(&base), invalid).unwrap();
            assert!(save(&base, &path, true).is_err(), "{invalid}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        let (_invalid, invalid_base) = temp_utf8_dir();
        for invalid in [
            json!({"version": 1, "config": {}, "tui": {"colors": {"background": "bogus"}}})
                .to_string(),
            json!({"version": 1, "config": {}, "tui": {"colors": {"background": 7}}}).to_string(),
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(initialize(&invalid_base, &path).is_err());
            assert!(!harness::config_path(&invalid_base).exists());
            assert!(!tui_document::tui_config_path(&invalid_base).exists());
        }
    }

    #[test]
    fn global_defaults_pr_ui_preview_export_initialize_precedence_and_legacy() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&base), "{}").unwrap();
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r#"{"git":{"remote_push_after_task_delivery":false,"pr_ui_preview":false}}"#,
        )
        .unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["tui"]["git"]["pr_ui_preview"], false);
        assert_eq!(
            saved["tui"]["git"]["remote_push_after_task_delivery"],
            false
        );

        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        assert!(!tui_document::read_git_config(&fresh).unwrap().pr_ui_preview);

        // Existing project config takes precedence (initialize writes nothing).
        let (_existing, existing) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&existing), "{}").unwrap();
        let existing_raw = r#"{"git":{"pr_ui_preview":true}}"#;
        write_atomic_text(tui_document::tui_config_path(&existing), existing_raw).unwrap();
        assert!(!initialize(&existing, &path).unwrap());
        assert!(
            tui_document::read_git_config(&existing)
                .unwrap()
                .pr_ui_preview
        );

        // Legacy snapshot without pr_ui_preview resolves to true.
        let (_legacy, legacy) = temp_utf8_dir();
        fs::write(
            &path,
            json!({"version": 1, "config": {}, "tui": {"git": {"remote_push_after_task_delivery": false}}})
                .to_string(),
        )
        .unwrap();
        assert!(initialize(&legacy, &path).unwrap());
        assert!(
            tui_document::read_git_config(&legacy)
                .unwrap()
                .pr_ui_preview
        );

        // Invalid types rejected before writing.
        let original = fs::read_to_string(&path).unwrap();
        for invalid in [
            r#"{"git":{"pr_ui_preview":null}}"#,
            r#"{"git":{"pr_ui_preview":"yes"}}"#,
            r#"{"git":{"pr_ui_preview":1}}"#,
        ] {
            write_atomic_text(tui_document::tui_config_path(&base), invalid).unwrap();
            assert!(save(&base, &path, true).is_err(), "{invalid}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
    }

    #[test]
    fn global_defaults_preserve_labels_with_remote_name_and_description() {
        let (_home, home) = temp_utf8_dir();
        let path = home.join("defaults.json").into_std_path_buf();
        let (_project, base) = temp_utf8_dir();
        write_atomic_text(harness::config_path(&base), "{}").unwrap();
        write_atomic_text(
            tui_document::tui_config_path(&base),
            r##"{"labels":[
                {"name":"good-first-issue","color":"#7057ff","remote_name":"good first issue","description":"Good for newcomers"},
                {"name":"bug","color":"#d73a4a"}
            ]}"##,
        )
        .unwrap();
        assert!(save(&base, &path, false).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["tui"]["labels"],
            json!([
                {
                    "name": "good-first-issue",
                    "color": "#7057ff",
                    "remote_name": "good first issue",
                    "description": "Good for newcomers"
                },
                {
                    "name": "bug",
                    "color": "#d73a4a"
                }
            ])
        );

        let (_fresh, fresh) = temp_utf8_dir();
        assert!(initialize(&fresh, &path).unwrap());
        let doc = tui_document::read_strict(&fresh).unwrap().unwrap();
        let labels = doc.labels.expect("labels seeded from global defaults");
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0].name, "good-first-issue");
        assert_eq!(labels[0].remote_name.as_deref(), Some("good first issue"));
        assert_eq!(labels[0].description.as_deref(), Some("Good for newcomers"));
        assert_eq!(labels[1].name, "bug");
        assert_eq!(labels[1].remote_name, None);
        assert_eq!(labels[1].description, None);
    }
}
