use super::*;

pub(super) const PROVIDER_HEALTH_VERSION: u32 = 1;
const PROVIDER_HEALTH_FILE: &str = "provider-health.json";
const MAX_DETAIL_CHARS: usize = 240;

pub(super) fn path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(PROVIDER_HEALTH_FILE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ProviderCheckKind {
    ModelDiscovery,
    Usage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct ProviderCheckKey {
    pub(super) provider: HarnessKind,
    pub(super) kind: ProviderCheckKind,
}

impl ProviderCheckKey {
    pub(super) fn new(provider: HarnessKind, kind: ProviderCheckKind) -> Self {
        Self {
            provider: provider.real_kind(),
            kind,
        }
    }

    /// Only model discovery is tracked. Usage keys remain loadable for
    /// backward compatibility with version 1 files but are legacy inert data.
    pub(super) fn is_tracked(self) -> bool {
        matches!(self.kind, ProviderCheckKind::ModelDiscovery)
    }

    pub(super) fn warning_message(&self, detail: Option<&str>) -> String {
        let name = self.provider.display_name();
        let base = match self.kind {
            ProviderCheckKind::ModelDiscovery => {
                format!("Model discovery stopped working for {name}")
            }
            ProviderCheckKind::Usage => format!("{name} usage check is unavailable"),
        };
        match detail {
            Some(detail) if !detail.trim().is_empty() => {
                format!("{base}: {}", sanitize_detail(detail))
            }
            _ => base,
        }
    }

    pub(super) fn notice_title(&self, event: AvailabilityEvent) -> String {
        let name = self.provider.display_name();
        let check = match self.kind {
            ProviderCheckKind::ModelDiscovery => "model discovery",
            ProviderCheckKind::Usage => "usage check",
        };
        let state = match event {
            AvailabilityEvent::Available => "available",
            AvailabilityEvent::Recovered => "recovered",
        };
        format!("Notice - {name} {check} {state}")
    }

    pub(super) fn notice_line(&self, event: AvailabilityEvent) -> String {
        let name = self.provider.display_name();
        match (self.kind, event) {
            (ProviderCheckKind::ModelDiscovery, AvailabilityEvent::Available) => {
                format!("Model discovery is now available for {name}.")
            }
            (ProviderCheckKind::ModelDiscovery, AvailabilityEvent::Recovered) => {
                format!("Model discovery for {name} has recovered.")
            }
            (ProviderCheckKind::Usage, AvailabilityEvent::Available) => {
                format!("Usage check is now available for {name}.")
            }
            (ProviderCheckKind::Usage, AvailabilityEvent::Recovered) => {
                format!("Usage check for {name} has recovered.")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AvailabilityEvent {
    Available,
    Recovered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum CheckOutcome {
    Success,
    Failure { detail: String },
    NoObservation,
}

impl CheckOutcome {
    pub(super) fn failure(detail: impl AsRef<str>) -> Self {
        Self::Failure {
            detail: sanitize_detail(detail.as_ref()),
        }
    }
}

pub(super) fn sanitize_detail(detail: &str) -> String {
    let redacted = crate::log_redaction::redact_secrets(detail);
    let collapsed = redacted.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(MAX_DETAIL_CHARS).collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct PersistedCheck {
    pub(super) ever_succeeded: bool,
    pub(super) last_succeeded: Option<bool>,
    pub(super) warning_dismissed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct ProviderHealthDocument {
    pub(super) version: u32,
    pub(super) baseline_complete: bool,
    #[serde(
        serialize_with = "serialize_checks",
        deserialize_with = "deserialize_checks"
    )]
    pub(super) checks: BTreeMap<ProviderCheckKey, PersistedCheck>,
}

fn serialize_checks<S>(
    checks: &BTreeMap<ProviderCheckKey, PersistedCheck>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    use serde::ser::SerializeMap;
    let mut map = serializer.serialize_map(Some(checks.len()))?;
    for (key, check) in checks {
        map.serialize_entry(
            &format!("{}:{}", key.provider.harness_id(), key.kind_id()),
            check,
        )?;
    }
    map.end()
}

fn kind_from_id(id: &str) -> Option<ProviderCheckKind> {
    match id {
        "model_discovery" => Some(ProviderCheckKind::ModelDiscovery),
        "usage" => Some(ProviderCheckKind::Usage),
        _ => None,
    }
}

impl ProviderCheckKey {
    fn kind_id(self) -> &'static str {
        match self.kind {
            ProviderCheckKind::ModelDiscovery => "model_discovery",
            ProviderCheckKind::Usage => "usage",
        }
    }
}

fn deserialize_checks<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<ProviderCheckKey, PersistedCheck>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    let entries = BTreeMap::<String, PersistedCheck>::deserialize(deserializer)?;
    let mut checks = BTreeMap::new();
    for (raw_key, check) in entries {
        let Some((provider_id, kind_id)) = raw_key.split_once(':') else {
            return Err(serde::de::Error::custom(
                "invalid provider health check key",
            ));
        };
        let Some(provider) = HarnessKind::from_harness_id(provider_id) else {
            return Err(serde::de::Error::custom("unknown provider health provider"));
        };
        let Some(kind) = kind_from_id(kind_id) else {
            return Err(serde::de::Error::custom(
                "unknown provider health check kind",
            ));
        };
        let key = ProviderCheckKey::new(provider, kind);
        checks.insert(key, check);
    }
    Ok(checks)
}

impl Default for ProviderHealthDocument {
    fn default() -> Self {
        Self {
            version: PROVIDER_HEALTH_VERSION,
            baseline_complete: false,
            checks: BTreeMap::new(),
        }
    }
}

/// Whole-list discovery evidence only: a generation stamp proves a real
/// discovery pass saved this entry. Static fallbacks, manually selected
/// models and models learned from an ACP session carry no generation.
pub(super) fn model_discovery_evidence(
    provider: HarnessKind,
    entry: Option<&crate::harness_catalog::HarnessCatalogEntry>,
) -> bool {
    let Some(entry) = entry else {
        return false;
    };
    if entry.models.is_empty() {
        return false;
    }
    if entry.generation.is_some() {
        return true;
    }
    provider.real_kind() == HarnessKind::OpenCode && !entry.opencode_listed_models.is_empty()
}

#[derive(Default)]
pub(super) struct ProviderHealth {
    pub(super) document: ProviderHealthDocument,
    confirmed: BTreeSet<ProviderCheckKey>,
    persistence_blocked: bool,
    dirty: bool,
    pub(super) warning: Option<String>,
    discoveries: BTreeMap<HarnessKind, (u64, crate::harness_catalog::DiscoveryState)>,
}

impl ProviderHealth {
    /// Latest per-provider discovery state (failed/empty/fresh). Loading is
    /// represented by the absence of a state while a refresh is pending.
    pub(super) fn discovery_state(
        &self,
        harness: HarnessKind,
    ) -> Option<(u64, crate::harness_catalog::DiscoveryState)> {
        self.discoveries.get(&harness.real_kind()).copied()
    }

    pub(super) fn muse_discovery(&self) -> Option<(u64, crate::harness_catalog::DiscoveryState)> {
        self.discovery_state(HarnessKind::Muse)
    }

    pub(super) fn record_discoveries(
        &mut self,
        discoveries: &BTreeMap<HarnessKind, (u64, crate::harness_catalog::DiscoveryState)>,
    ) {
        for (harness, outcome) in discoveries {
            let slot = self
                .discoveries
                .entry(harness.real_kind())
                .or_insert((0, outcome.1));
            if outcome.0 >= slot.0 {
                *slot = *outcome;
            }
        }
    }

    pub(super) fn clear_discoveries(&mut self) {
        self.discoveries.clear();
    }

    pub(super) fn load(base: &Utf8Path, catalog: &HarnessCatalog, owner: bool) -> Self {
        if !owner {
            return Self {
                persistence_blocked: true,
                ..Self::default()
            };
        }
        let mut health = Self::default();
        match fs::read_to_string(path(base)) {
            Ok(json) => match serde_json::from_str::<ProviderHealthDocument>(&json) {
                Ok(document) if document.version == PROVIDER_HEALTH_VERSION => {
                    health.document = document;
                }
                _ => {
                    health.warning = Some(
                        "Provider health state ignored (invalid or unsupported version)".to_owned(),
                    );
                    health.persistence_blocked = true;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                health.warning = Some(format!("Provider health load failed: {error}"));
                health.persistence_blocked = true;
            }
        }
        if !health.persistence_blocked && !health.document.baseline_complete {
            health.seed_baseline(catalog);
            health.document.baseline_complete = true;
            health.dirty = true;
        }
        health
    }

    fn seed_baseline(&mut self, catalog: &HarnessCatalog) {
        for &provider in HarnessKind::REAL_HARNESSES {
            let entry = catalog.harnesses.get(&provider);
            if model_discovery_evidence(provider, entry) {
                self.document
                    .checks
                    .entry(ProviderCheckKey::new(
                        provider,
                        ProviderCheckKind::ModelDiscovery,
                    ))
                    .or_insert(PersistedCheck {
                        ever_succeeded: true,
                        last_succeeded: Some(true),
                        warning_dismissed: false,
                        detail: None,
                    });
            }
        }
    }

    pub(super) fn record(
        &mut self,
        key: ProviderCheckKey,
        outcome: &CheckOutcome,
    ) -> Option<AvailabilityEvent> {
        if !key.is_tracked() {
            return None;
        }
        match outcome {
            CheckOutcome::NoObservation => None,
            CheckOutcome::Failure { detail } => {
                let record = self.document.checks.entry(key).or_default();
                record.last_succeeded = Some(false);
                record.detail = Some(sanitize_detail(detail));
                if record.ever_succeeded {
                    self.confirmed.insert(key);
                }
                self.dirty = true;
                None
            }
            CheckOutcome::Success => {
                let record = self.document.checks.entry(key).or_default();
                let previous_last = record.last_succeeded;
                let was_ever = record.ever_succeeded;
                record.ever_succeeded = true;
                record.last_succeeded = Some(true);
                record.warning_dismissed = false;
                record.detail = None;
                self.confirmed.remove(&key);
                self.dirty = true;
                match previous_last {
                    Some(false) => Some(if was_ever {
                        AvailabilityEvent::Recovered
                    } else {
                        AvailabilityEvent::Available
                    }),
                    _ => None,
                }
            }
        }
    }

    pub(super) fn dismiss(&mut self, key: ProviderCheckKey) {
        if !key.is_tracked() {
            return;
        }
        if let Some(record) = self.document.checks.get_mut(&key) {
            record.warning_dismissed = true;
            self.dirty = true;
        }
    }

    pub(super) fn is_visible(&self, key: ProviderCheckKey) -> bool {
        key.is_tracked()
            && self.confirmed.contains(&key)
            && self.document.checks.get(&key).is_some_and(|record| {
                record.ever_succeeded
                    && record.last_succeeded == Some(false)
                    && !record.warning_dismissed
            })
    }

    pub(super) fn visible_checks(&self) -> Vec<(ProviderCheckKey, Option<String>)> {
        self.document
            .checks
            .iter()
            .filter(|&(&key, _)| self.is_visible(key))
            .map(|(&key, record)| (key, record.detail.clone()))
            .collect()
    }

    pub(super) fn first_visible_message(&self) -> Option<String> {
        self.visible_checks()
            .first()
            .map(|(key, detail)| key.warning_message(detail.as_deref()))
    }

    #[cfg(test)]
    pub(super) fn is_dirty(&self) -> bool {
        self.dirty
    }

    #[cfg(test)]
    pub(super) fn is_confirmed(&self, key: ProviderCheckKey) -> bool {
        self.confirmed.contains(&key)
    }
}

impl TuiApp {
    pub(super) fn record_provider_check(
        &mut self,
        provider: HarnessKind,
        kind: ProviderCheckKind,
        outcome: CheckOutcome,
    ) {
        let key = ProviderCheckKey::new(provider, kind);
        if !key.is_tracked()
            || !self.owns_workspace()
            || matches!(outcome, CheckOutcome::NoObservation)
        {
            return;
        }
        let event = self.provider_health.record(key, &outcome);
        match (&outcome, event) {
            (CheckOutcome::Failure { .. }, _) => {
                self.notifications.withdraw_availability(key);
            }
            (CheckOutcome::Success, Some(event)) => {
                self.notifications.enqueue_availability(key, event);
            }
            _ => {}
        }
        self.save_provider_health();
    }

    pub(super) fn dismiss_provider_check(&mut self, key: ProviderCheckKey) {
        if !key.is_tracked() || !self.owns_workspace() {
            return;
        }
        self.provider_health.dismiss(key);
        self.save_provider_health();
    }

    pub(super) fn save_provider_health(&mut self) {
        if !self.owns_workspace() || self.provider_health.persistence_blocked {
            return;
        }
        if !self.provider_health.dirty {
            return;
        }
        if let Some(writer) = &self.writer {
            writer.provider_health(self.provider_health.document.clone());
            self.provider_health.dirty = false;
        }
        // Without the workspace writer (before it is installed, or in tests
        // that drive messages directly) recording must stay in memory only:
        // message handling runs under the no-sync-IO guard. The runtime
        // flushes the seeded document right after installing the writer,
        // and every later record goes through it.
    }
}
