use camino::Utf8Path;
use forgra::connectors::{
    CodeHostConnectorConfig, CodeHostProvider, ConnectorConfig, TrackerConnectorConfig,
    TrackerProvider,
};
use forgra::github::{GitHubPrMode, GitHubRepo, read_tui_max_active_tasks};
use forgra::tui::tui_config_path;

#[test]
fn retained_configuration_api_paths_compile() {
    let _: Option<ConnectorConfig> = None;
    let _: Option<TrackerConnectorConfig> = None;
    let _: Option<CodeHostConnectorConfig> = None;
    let _: Option<TrackerProvider> = None;
    let _: Option<CodeHostProvider> = None;
    let _: Option<GitHubRepo> = None;
    let _: Option<GitHubPrMode> = None;
    let _: fn(&Utf8Path) -> anyhow::Result<Option<usize>> = read_tui_max_active_tasks;
    let _: fn(&Utf8Path) -> camino::Utf8PathBuf = tui_config_path;
}
