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
    fn default_max_active_tasks_is_nonzero() {
        assert!(default_max_active_tasks() >= 1);
    }

    #[test]
    fn effective_max_active_tasks_uses_configured_or_default() {
        assert_eq!(effective_max_active_tasks(Some(3)), 3);
        assert_eq!(effective_max_active_tasks(None), default_max_active_tasks());
    }
}
