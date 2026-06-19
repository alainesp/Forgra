use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{forgra_root, read_json, write_json};

use super::config::{TrackerProvider, normalize_connector_id};
use super::source::{
    CodeHostPullRequestLink, TrackerIssueLink, TrackerItemSource, TrackerStartedTaskLink,
};

pub(super) const CONNECTORS_DIR: &str = "connectors";
pub(super) const CONNECTOR_STATE_FILE: &str = "state.json";
pub(super) const CONNECTOR_STATE_RESET_WARNING: &str =
    "Connector state was reset after corrupt state.json was quarantined.";
const CONNECTOR_STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerLastSyncStatus {
    pub synced_at: OffsetDateTime,
    pub provider: TrackerProvider,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    pub auto_started: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorState {
    pub version: u32,
    #[serde(default)]
    pub ignored_remote_ids: BTreeSet<String>,
    #[serde(default)]
    pub started_item_links: BTreeMap<String, TrackerStartedTaskLink>,
    #[serde(default)]
    pub created_item_links: BTreeMap<Uuid, TrackerIssueLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub created_pr_links: BTreeMap<Uuid, CodeHostPullRequestLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync: Option<TrackerLastSyncStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl Default for ConnectorState {
    fn default() -> Self {
        Self {
            version: CONNECTOR_STATE_VERSION,
            ignored_remote_ids: BTreeSet::new(),
            started_item_links: BTreeMap::new(),
            created_item_links: BTreeMap::new(),
            created_pr_links: BTreeMap::new(),
            last_sync: None,
            warnings: Vec::new(),
        }
    }
}

pub fn connector_state_path(base: &Utf8Path, connector_id: &str) -> Result<Utf8PathBuf> {
    let id = normalize_connector_id(connector_id)
        .ok_or_else(|| anyhow!("invalid connector id '{connector_id}'"))?;
    Ok(forgra_root(base)
        .join(CONNECTORS_DIR)
        .join(id)
        .join(CONNECTOR_STATE_FILE))
}

pub fn load_connector_state(base: &Utf8Path, connector_id: &str) -> Result<ConnectorState> {
    let path = connector_state_path(base, connector_id)?;
    if !path.exists() {
        return Ok(ConnectorState::default());
    }
    let state: ConnectorState = match read_json(&path) {
        Ok(state) => state,
        Err(error) => {
            crate::artifacts::quarantine_corrupt_json(&path, "connector state", &error);
            let mut state = ConnectorState::default();
            state
                .warnings
                .push(CONNECTOR_STATE_RESET_WARNING.to_owned());
            save_connector_state(base, connector_id, &state)?;
            return Ok(state);
        }
    };
    if state.version != CONNECTOR_STATE_VERSION {
        bail!(
            "unsupported connector state version {} in {path}",
            state.version
        );
    }
    Ok(state)
}

pub fn save_connector_state(
    base: &Utf8Path,
    connector_id: &str,
    state: &ConnectorState,
) -> Result<()> {
    write_json(connector_state_path(base, connector_id)?, state)
}

pub fn ignore_tracker_source(base: &Utf8Path, source: &TrackerItemSource) -> Result<()> {
    let connector_id = source.connector_state_id();
    let mut state = load_connector_state(base, &connector_id)?;
    state.ignored_remote_ids.insert(source.remote_id.clone());
    save_connector_state(base, &connector_id, &state)
}
