use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{forgra_root, read_json, write_json};

use super::config::{TrackerProvider, normalize_connector_id};
use super::source::{
    CodeHostClosedIssueLink, CodeHostPullRequestLink, TrackerClaimLink, TrackerIssueLink,
    TrackerItemSource, TrackerStartedTaskLink,
};

pub(super) const CONNECTORS_DIR: &str = "connectors";
pub(super) const CONNECTOR_STATE_FILE: &str = "state.json";
pub(super) const CONNECTOR_STATE_RESET_WARNING: &str =
    "Connector state was reset after corrupt state.json was quarantined.";
const CONNECTOR_STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
pub struct ConnectorState {
    pub version: u32,
    pub ignored_remote_ids: BTreeSet<String>,
    pub started_item_links: BTreeMap<String, TrackerStartedTaskLink>,
    #[serde(default)]
    pub created_item_links: BTreeMap<Uuid, TrackerIssueLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub created_pr_links: BTreeMap<Uuid, CodeHostPullRequestLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub closed_issue_links: BTreeMap<Uuid, CodeHostClosedIssueLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub claimed_item_links: BTreeMap<Uuid, TrackerClaimLink>,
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
            closed_issue_links: BTreeMap::new(),
            claimed_item_links: BTreeMap::new(),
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

// Lock a stable sibling of state.json. Atomic writes replace the state file itself.
pub(super) fn open_connector_lock(base: &Utf8Path, connector_id: &str, name: &str) -> Result<File> {
    let path = connector_state_path(base, connector_id)?.with_file_name(name);
    fs::create_dir_all(path.parent().unwrap())?;
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("opening connector lock {path}"))
}

fn lock_state(base: &Utf8Path, connector_id: &str) -> Result<File> {
    let file = open_connector_lock(base, connector_id, "state.lock")?;
    file.lock()
        .with_context(|| format!("locking state for connector '{connector_id}'"))?;
    Ok(file)
}

fn read_state(path: &Utf8Path) -> Result<ConnectorState> {
    if !path.try_exists()? {
        return Ok(ConnectorState::default());
    }
    let state: ConnectorState = match read_json(path) {
        Ok(state) => state,
        Err(error) if !error.is::<serde_json::Error>() => return Err(error),
        Err(error) => {
            crate::artifacts::quarantine_corrupt_json(path, "connector state", &error);
            let mut state = ConnectorState::default();
            state
                .warnings
                .push(CONNECTOR_STATE_RESET_WARNING.to_owned());
            write_json(path, &state)?;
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

pub fn load_connector_state(base: &Utf8Path, connector_id: &str) -> Result<ConnectorState> {
    let path = connector_state_path(base, connector_id)?;
    if !path.try_exists()? {
        return Ok(ConnectorState::default());
    }
    // Recovery of corrupt state also writes a replacement.
    let _lock = lock_state(base, connector_id)?;
    read_state(&path)
}

pub fn save_connector_state(
    base: &Utf8Path,
    connector_id: &str,
    state: &ConnectorState,
) -> Result<()> {
    let _lock = lock_state(base, connector_id)?;
    let path = connector_state_path(base, connector_id)?;
    read_state(&path)?;
    write_json(path, state)
}

pub(crate) fn update_connector_state<T>(
    base: &Utf8Path,
    connector_id: &str,
    update: impl FnOnce(&mut ConnectorState) -> T,
) -> Result<T> {
    let _lock = lock_state(base, connector_id)?;
    let path = connector_state_path(base, connector_id)?;
    let mut state = read_state(&path)?;
    let result = update(&mut state);
    write_json(path, &state)?;
    Ok(result)
}

pub fn ignore_tracker_source(base: &Utf8Path, source: &TrackerItemSource) -> Result<()> {
    update_connector_state(base, &source.connector_state_id(), |state| {
        state.ignored_remote_ids.insert(source.remote_id.clone());
    })
}
