pub(crate) mod defaults;
pub(crate) mod projects;
pub(crate) mod tui_document;

use crate::harness_config::{ForgraConfig, ModelPreset};
use camino::Utf8Path;

/// Resolve the project's TUI model preset from the owning workspace for a
/// verified Forgra-managed worktree, or from the target itself otherwise.
pub(crate) fn project_model_preset_base(base: &Utf8Path) -> anyhow::Result<camino::Utf8PathBuf> {
    Ok(crate::git::managed_owner_for_git_root(base)?.unwrap_or_else(|| base.to_path_buf()))
}

pub(crate) fn project_model_preset(base: &Utf8Path) -> anyhow::Result<ModelPreset> {
    let preference_base = project_model_preset_base(base)?;
    Ok(tui_document::read_strict(&preference_base)?
        .map(|document| document.onboarding.model_preset)
        .unwrap_or_default())
}

/// Project-aware Forgra config loader. Preserves the configuration-only
/// `harness_config::load_forgra_config` behavior while resolving the runtime
/// preset from the target's validated TUI document.
pub(crate) fn load_forgra_config(base: &Utf8Path) -> (ForgraConfig, Option<String>) {
    let (mut config, warning) = crate::harness_config::load_forgra_config(base);
    if warning.is_some() {
        return (config, warning);
    }
    match project_model_preset(base) {
        Ok(preset) => {
            config.model_preset = preset;
            (config, None)
        }
        Err(error) => (
            config,
            Some(format!(
                "TUI config ignored at {}: {error:#}",
                tui_document::tui_config_path(base)
            )),
        ),
    }
}

pub(crate) fn load_validated_forgra_config(base: &Utf8Path) -> anyhow::Result<ForgraConfig> {
    let mut config = crate::harness_config::load_validated_forgra_config(base)?;
    config.model_preset = project_model_preset(base)?;
    Ok(config)
}

pub(crate) fn check_repo_launch_harness_settings(
    repo_root: &camino::Utf8Path,
    storage_base: &camino::Utf8Path,
) -> anyhow::Result<()> {
    load_repo_launch_config(repo_root, storage_base).map(drop)
}

/// Validate each participating workspace once. Only the verified owner can
/// supply a preference in place of the target project's own preference.
pub(crate) fn load_repo_launch_config(
    repo_root: &Utf8Path,
    storage_base: &Utf8Path,
) -> anyhow::Result<ForgraConfig> {
    load_workflow_launch_config(repo_root, storage_base).map(|launch| launch.config)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptLabelDefinition {
    pub(crate) name: String,
    pub(crate) description: Option<String>,
}

pub(crate) struct WorkflowLaunchConfig {
    pub config: ForgraConfig,
    pub diagram: tui_document::ValidatedWorkflowOverrides,
    pub label_definitions: Vec<PromptLabelDefinition>,
    pub pr_ui_preview: bool,
}

/// Read each owner once so preset, diagram, labels, and git delivery defaults
/// come from the same document.
pub(crate) fn load_workflow_launch_config(
    repo_root: &Utf8Path,
    storage_base: &Utf8Path,
) -> anyhow::Result<WorkflowLaunchConfig> {
    let owner = crate::git::managed_owner_for_git_root(repo_root)?;
    let managed = owner.as_deref().map(read_launch_config).transpose()?;
    let local = read_launch_config(repo_root)?;
    let mut config = local.config;
    if let Some(owner_launch) = &managed {
        config.model_preset = owner_launch.config.model_preset;
    }
    let (diagram, label_definitions, pr_ui_preview) = if storage_base == repo_root {
        (local.diagram, local.label_definitions, local.pr_ui_preview)
    } else if owner.as_deref() == Some(storage_base) {
        let owner_launch = managed.unwrap();
        (
            owner_launch.diagram,
            owner_launch.label_definitions,
            owner_launch.pr_ui_preview,
        )
    } else {
        let storage_launch = read_launch_config(storage_base)?;
        (
            storage_launch.diagram,
            storage_launch.label_definitions,
            storage_launch.pr_ui_preview,
        )
    };
    Ok(WorkflowLaunchConfig {
        config,
        diagram,
        label_definitions,
        pr_ui_preview,
    })
}

pub(crate) fn check_launch_harness_settings(base: &Utf8Path) -> anyhow::Result<()> {
    read_launch_config(base).map(drop)
}

fn read_launch_config(base: &Utf8Path) -> anyhow::Result<WorkflowLaunchConfig> {
    let mut config = crate::harness_config::load_validated_forgra_config(base)
        .map_err(|e| anyhow::anyhow!("correct config.json manually before launch: {e:#}"))?;
    let doc = tui_document::read_strict(base).map_err(|e| {
        anyhow::anyhow!("correct tui.json manually before launch at {base}/.forgra/tui.json: {e:#}")
    })?;
    config.model_preset = doc
        .as_ref()
        .map(|d| d.onboarding.model_preset)
        .unwrap_or_default();
    let label_definitions = tui_document::effective_label_definitions(doc.as_ref())
        .into_iter()
        .map(|label| PromptLabelDefinition {
            name: label.name,
            description: label.description,
        })
        .collect();
    let pr_ui_preview = doc
        .as_ref()
        .map(|d| d.git)
        .unwrap_or_default()
        .pr_ui_preview;
    Ok(WorkflowLaunchConfig {
        config,
        diagram: doc.map(|d| d.workflow_overrides).unwrap_or_default(),
        label_definitions,
        pr_ui_preview,
    })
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
        assert_eq!(cpu_count(None), 1);
        for (count, expected) in [(1, 1), (2, 1), (5, 2), (8, 4)] {
            assert_eq!(default_for_cpus(count), expected);
        }
        assert_eq!(effective_max_active_tasks(Some(3)), 3);
        assert_eq!(effective_max_active_tasks(None), default_max_active_tasks());
        assert!(effective_max_active_tasks(None) > 0);
    }

    #[test]
    fn project_model_preset_defaults_parses_valid_choices_and_rejects_invalid_strictly() {
        use crate::harness_config::parse_forgra_config;
        use std::fs;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let tui_path = tui_document::tui_config_path(&root);
        let config_path = crate::harness_config::config_path(&root);

        assert_eq!(project_model_preset(&root).unwrap(), ModelPreset::Balance);
        assert_eq!(
            crate::runtime_config::load_forgra_config(&root)
                .0
                .model_preset,
            ModelPreset::Balance
        );
        fs::create_dir_all(tui_path.parent().unwrap()).unwrap();
        for (contents, expected) in [
            ("{}", ModelPreset::Balance),
            ("{\"onboarding\":null}", ModelPreset::Balance),
            ("{\"tasks\":null,\"onboarding\":null}", ModelPreset::Balance),
            (
                "{\"onboarding\":{\"completed_version\":1}}",
                ModelPreset::Balance,
            ),
            (
                "{\"onboarding\":{\"model_preset\":\"quality\"}}",
                ModelPreset::Quality,
            ),
            (
                "{\"onboarding\":{\"model_preset\":\"balance\"}}",
                ModelPreset::Balance,
            ),
            (
                "{\"onboarding\":{\"model_preset\":\"cheap\"}}",
                ModelPreset::Cheap,
            ),
        ] {
            fs::write(&tui_path, contents).unwrap();
            assert_eq!(project_model_preset(&root).unwrap(), expected, "{contents}");
            assert_eq!(
                crate::runtime_config::load_forgra_config(&root)
                    .0
                    .model_preset,
                expected,
                "{contents}"
            );
            assert_eq!(
                crate::runtime_config::load_validated_forgra_config(&root)
                    .unwrap()
                    .model_preset,
                expected,
                "{contents}"
            );
            // The configuration-only parser never reads the TUI document.
            assert_eq!(
                crate::harness_config::load_forgra_config(&root)
                    .0
                    .model_preset,
                ModelPreset::Balance,
                "{contents}"
            );
        }
        assert!(!config_path.exists());
        for invalid in [
            "{\"onboarding\":{\"model_preset\":\"fast\"}}",
            "{\"onboarding\":{\"model_preset\":\"Balance\"}}",
            "{\"onboarding\":{\"model_preset\":\"QUALITY\"}}",
            "{\"onboarding\":{\"model_preset\":null}}",
            "{\"onboarding\":{\"model_preset\":1}}",
            "{\"onboarding\":{\"model_preset\":[]}}",
            "{\"onboarding\":[]}",
            "{\"onboarding\":{\"model_preset\":\"cheap\",\"unknown\":true}}",
        ] {
            fs::write(&tui_path, invalid).unwrap();
            assert!(project_model_preset(&root).is_err(), "{invalid}");
            assert!(
                crate::runtime_config::load_validated_forgra_config(&root).is_err(),
                "{invalid}"
            );
            let (config, warning) = crate::runtime_config::load_forgra_config(&root);
            assert_eq!(config.model_preset, ModelPreset::Balance, "{invalid}");
            assert!(
                warning
                    .as_deref()
                    .is_some_and(|warning| warning.contains("TUI config ignored")),
                "{invalid}: {warning:?}"
            );
            assert_eq!(fs::read_to_string(&tui_path).unwrap(), invalid);
            assert!(!config_path.exists());
        }
        assert!(parse_forgra_config("{}").unwrap().model_preset == ModelPreset::Balance);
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
    fn check_launch_harness_settings_rejects_fake_claude_selectors() {
        for (file_name, setting, content) in [
            (
                "config.json",
                "harnesses.enabled[0]",
                r#"{"harnesses":{"enabled":["fake_claude"]}}"#,
            ),
            (
                "config.json",
                "harness_profiles.quick.harness",
                r#"{"harness_profiles":{"quick":{"harness":"fake_claude"}}}"#,
            ),
            (
                "tui.json",
                "composer.interactive_harness",
                r#"{"composer":{"interactive_harness":"fake_claude"}}"#,
            ),
            (
                "tui.json",
                "composer.targets.fake_claude",
                r#"{"composer":{"targets":{"fake_claude":{}}}}"#,
            ),
            (
                "tui.json",
                "workflow_overrides.ask.ask.harness",
                r#"{"workflow_overrides":{"ask":{"ask":{"harness":"fake_claude"}}}}"#,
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
                error.contains("fake_claude")
                    && error.contains(file_name)
                    && error.contains(setting.split('.').next().unwrap()),
                "{error}"
            );
        }
    }
}
