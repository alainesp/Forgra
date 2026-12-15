pub(crate) mod tui_document;

pub(crate) fn check_repo_launch_harness_settings(
    repo_root: &camino::Utf8Path,
    storage_base: &camino::Utf8Path,
) -> anyhow::Result<()> {
    if let Some(owner) = crate::git::managed_owner_for_git_root(repo_root)?
        && owner != storage_base
    {
        check_launch_harness_settings(&owner)?;
    }
    if storage_base != repo_root {
        check_launch_harness_settings(storage_base)?;
    }
    check_launch_harness_settings(repo_root)
}

/// A stale provider selection cannot use the defaults normally offered by the TUI
/// when a settings document fails validation. Check the on-disk selectors before
/// starting a harness, including when another section of the document is invalid.
pub(crate) fn check_launch_harness_settings(base: &camino::Utf8Path) -> anyhow::Result<()> {
    use crate::workflows::types::removed_harness_id;
    use serde_json::Value;

    for path in [
        crate::harness_config::config_path(base),
        tui_document::tui_config_path(base),
    ] {
        // Each settings loader owns its normal handling of unreadable files.
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // Leave malformed JSON to the document's existing error handling.
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let check = |id: Option<&str>, setting: &str| -> anyhow::Result<()> {
            if let Some(id) = id.filter(|id| removed_harness_id(id.trim())) {
                anyhow::bail!(
                    "unsupported harness '{id}' in {path} at {setting}. Edit this setting manually before launching."
                );
            }
            Ok(())
        };
        if path.file_name() == Some("config.json") {
            for (index, id) in doc["harnesses"]["enabled"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                check(id.as_str(), &format!("harnesses.enabled[{index}]"))?;
            }
            for (name, profile) in doc["harness_profiles"].as_object().into_iter().flatten() {
                check(
                    profile["harness"].as_str(),
                    &format!("harness_profiles.{name}.harness"),
                )?;
            }
        } else {
            let composer = &doc["composer"];
            check(
                composer["interactive_harness"].as_str(),
                "composer.interactive_harness",
            )?;
            for target in composer["targets"]
                .as_object()
                .into_iter()
                .flat_map(|map| map.keys())
            {
                check(Some(target), &format!("composer.targets.{target}"))?;
            }
            for (workflow, steps) in doc["workflow_overrides"].as_object().into_iter().flatten() {
                for (step, settings) in steps.as_object().into_iter().flatten() {
                    if workflow.trim() == "plan_implement_review"
                        && step.trim() == "checks"
                        && steps.as_object().is_some_and(|nodes| {
                            nodes.iter().any(|(id, node)| {
                                id.trim() == "tests" && node["harness"].is_string()
                            })
                        })
                    {
                        continue;
                    }
                    check(
                        settings["harness"].as_str(),
                        &format!("workflow_overrides.{workflow}.{step}.harness"),
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub fn default_max_active_tasks() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

pub fn effective_max_active_tasks(configured: Option<usize>) -> usize {
    configured.unwrap_or_else(default_max_active_tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_max_active_tasks_uses_configured_or_default() {
        assert_eq!(effective_max_active_tasks(Some(3)), 3);
        assert_eq!(effective_max_active_tasks(None), default_max_active_tasks());
        assert!(effective_max_active_tasks(None) > 0);
    }

    #[test]
    fn launch_respects_trimmed_tests_harness_precedence() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_document::tui_config_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"workflow_overrides":{"plan_implement_review":{
            " checks ":{"harness":"claude"}," tests ":{"harness":"codex"}
        }}}"#;
        std::fs::write(&path, raw).unwrap();
        check_launch_harness_settings(&root).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        std::fs::write(&path, raw.replace(" tests ", " run_tests ")).unwrap();
        assert!(check_launch_harness_settings(&root).is_err());
    }

    #[test]
    fn check_launch_harness_settings_rejects_removed_claude_selectors() {
        for (file_name, setting, content) in [
            (
                "config.json",
                "harnesses.enabled[0]",
                r#"{"harnesses":{"enabled":["claude"]}}"#,
            ),
            (
                "config.json",
                "harness_profiles.quick.harness",
                r#"{"harness_profiles":{"quick":{"harness":"claude"}}}"#,
            ),
            (
                "tui.json",
                "composer.interactive_harness",
                r#"{"composer":{"interactive_harness":"claude"}}"#,
            ),
            (
                "tui.json",
                "composer.targets.claude",
                r#"{"composer":{"targets":{"claude":{}}}}"#,
            ),
            (
                "tui.json",
                "workflow_overrides.ask.ask.harness",
                r#"{"workflow_overrides":{"ask":{"ask":{"harness":"claude"}}}}"#,
            ),
        ] {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            let path = crate::artifacts::forgra_root(&root).join(file_name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();

            let error = check_launch_harness_settings(&root)
                .unwrap_err()
                .to_string();
            assert!(error.contains("unsupported harness 'claude'"), "{error}");
            assert!(error.contains(setting), "{error}");
        }
    }
}
