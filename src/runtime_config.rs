pub(crate) mod defaults;
pub(crate) mod projects;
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

pub(crate) fn check_launch_harness_settings(base: &camino::Utf8Path) -> anyhow::Result<()> {
    crate::harness_config::load_validated_forgra_config(base)
        .map_err(|e| anyhow::anyhow!("correct config.json manually before launch: {e:#}"))?;
    tui_document::read_strict(base)
        .map_err(|e| anyhow::anyhow!("correct tui.json manually before launch: {e:#}"))?;
    Ok(())
}

pub fn default_max_active_tasks() -> usize {
    default_for_cpus(available_cpus())
}

pub(crate) fn default_for_cpus(count: usize) -> usize {
    (count / 2).max(1)
}

pub(crate) fn available_cpus() -> usize {
    cpu_count(std::thread::available_parallelism().ok())
}

fn cpu_count(detected: Option<std::num::NonZeroUsize>) -> usize {
    detected.map_or(1, std::num::NonZeroUsize::get)
}

pub fn effective_max_active_tasks(configured: Option<usize>) -> usize {
    configured.unwrap_or_else(default_max_active_tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_max_active_tasks_uses_configured_or_default() {
        assert_eq!(default_for_cpus(cpu_count(None)), 1);
        for (count, expected) in [(1, 1), (2, 1), (5, 2), (8, 4)] {
            assert_eq!(default_for_cpus(count), expected);
        }
        assert_eq!(effective_max_active_tasks(Some(3)), 3);
        assert_eq!(effective_max_active_tasks(None), default_max_active_tasks());
        assert!(effective_max_active_tasks(None) > 0);
    }

    #[test]
    fn launch_rejects_ambiguous_tests_settings_without_rewriting() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_document::tui_config_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"workflow_overrides":{"plan_implement_review":{
            "tests":{"commands":[["cargo","test"]]},"tests ":{"commands":[]}
        }}}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(check_launch_harness_settings(&root).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        std::fs::write(&path, raw.replace("tests ", "checks")).unwrap();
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
            assert!(
                error.contains("claude")
                    && error.contains(file_name)
                    && error.contains(setting.split('.').next().unwrap()),
                "{error}"
            );
        }
    }
}
