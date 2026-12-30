//! Only the worker and explicit launch preparation read the repository. A
//! publication is not evidence of what the user saw on the previous frame.
use super::*;

#[derive(Clone, Debug)]
pub(in crate::tui) struct Displayed {
    key: Key,
    snapshot: Arc<Option<Snapshot>>,
}

struct Entry {
    key: Key,
    store: ProjectionStore<Option<Snapshot>>,
    worker: Option<u64>,
    location: Option<PreviewLocation>,
}

#[derive(Default)]
pub(in crate::tui) struct Cache {
    entries: Vec<Entry>,
    active: Option<Key>,
    serial: u64,
}

pub(in crate::tui) struct PreviewResult {
    worker: u64,
    generation: u64,
    result: Result<Option<Snapshot>, String>,
    location: Option<PreviewLocation>,
}

impl Cache {
    pub(in crate::tui) fn invalidate(&mut self) {
        self.active = None;
        for entry in &mut self.entries {
            entry.store.invalidate();
        }
    }

    pub(in crate::tui) fn clear_failure_warnings(&mut self) {
        for entry in &mut self.entries {
            entry.store.clear_warning();
        }
    }

    fn entry(&mut self, key: &Key) -> &mut Entry {
        let entry = if let Some(i) = self.entries.iter().position(|e| e.key == *key) {
            self.entries.remove(i)
        } else {
            // Bound retained directories and agent names. Worker IDs are never
            // reused even if the same key is evicted and recreated.
            if self.entries.len() >= 32 {
                self.entries.remove(0);
            }
            Entry {
                key: key.clone(),
                store: ProjectionStore::default(),
                worker: None,
                location: None,
            }
        };
        self.entries.push(entry);
        self.entries.last_mut().unwrap()
    }

    fn publish(&mut self, key: Key, snapshot: Snapshot) -> Displayed {
        let entry = self.entry(&key);
        entry.store.publish_now(Some(snapshot));
        Displayed {
            key,
            snapshot: entry.store.snapshot(),
        }
    }

    fn request(&mut self, key: Key, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.active.as_ref() == Some(&key) {
            return;
        }
        if let Some(previous) = self.active.replace(key.clone())
            && let Some(entry) = self.entries.iter_mut().find(|e| e.key == previous)
        {
            entry.store.invalidate();
        }
        self.serial = self.serial.wrapping_add(1);
        let worker = self.serial;
        let entry = self.entry(&key);
        entry.store.invalidate();
        let Some(generation) = entry.store.begin_refresh() else {
            return;
        };
        entry.worker = Some(worker);
        let cached_location = entry.location.clone();
        let tx = tx.clone();
        let load = move || {
            // Dashboard targets may be relative. Normalize on the worker
            // just as the explicit launch does, keeping the raw cache key.
            let mut location = cached_location;
            let loaded =
                crate::codex_process_pool::normalize_codex_process_cwd(&key.cwd).and_then(|cwd| {
                    let normalized = Key {
                        cwd: cwd.clone(),
                        ..key.clone()
                    };
                    let active_location = if let Some(location) = location.clone() {
                        location
                    } else {
                        PreviewLocation::verify(&normalized.cwd)?
                    };
                    let snapshot = Snapshot::load_with_location(&normalized, &active_location)?;
                    location = Some(active_location);
                    Ok(snapshot)
                });
            let result = loaded.map(Some).map_err(|error| format!("{error:#}"));
            let _ = tx.send(TuiMessage::PermissionPreview(Box::new(PreviewResult {
                worker,
                generation,
                result,
                location,
            })));
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(load);
        } else {
            thread::spawn(load);
        }
    }
}

impl Snapshot {
    fn pending(&self) -> Option<&'static str> {
        match &self.authorization {
            Authorization::Claude {
                repository: false, ..
            } if self.mode == Mode::Default => Some("repository trust required"),
            Authorization::Claude { full: false, .. } if self.requested == Policy::FullAccess => {
                Some("Claude Code Full Access grant required")
            }
            Authorization::AntigravityChat {
                repository: false, ..
            } if self.mode == Mode::Default => Some("repository trust required"),
            Authorization::AntigravityChat { full: false, .. }
                if self.requested == Policy::FullAccess =>
            {
                Some("Antigravity Full Access grant required")
            }
            Authorization::CodexChat {
                repository: false, ..
            } if self.mode == Mode::Default => Some("repository trust required"),
            Authorization::CodexChat { full: false, .. }
                if self.requested == Policy::FullAccess =>
            {
                Some("Codex chat-full-access grant required")
            }
            Authorization::Review { grant: None, .. } => Some("Trust required"),
            Authorization::MuseChat { granted: false, .. }
                if self.muse_chat_required() && self.requested == Policy::FullAccess =>
            {
                Some("chat-full-access grant required")
            }
            Authorization::MuseChat { granted: false, .. } if self.muse_chat_required() => {
                Some("chat grant required")
            }
            Authorization::MuseChat { shell: false, .. } if self.muse_shell_required() => {
                Some("shell grant required")
            }
            Authorization::CopilotChat { granted: false }
                if self.requested == Policy::FullAccess =>
            {
                Some("chat-full-access grant required")
            }
            Authorization::CopilotChat { granted: false } => Some("repository trust required"),
            Authorization::OpenCodeChat(scope) if !scope.repository => {
                Some("repository trust required")
            }
            Authorization::OpenCodeChat(_) if self.needs_chat_confirmation() => {
                Some("agent trust required")
            }
            Authorization::None
                if self.common_dir.is_none()
                    && self.mode == Mode::Default
                    && matches!(
                        self.provider,
                        Provider::Codex
                            | Provider::Muse
                            | Provider::OpenCode
                            | Provider::Claude
                            | Provider::Copilot
                            | Provider::Antigravity
                    ) =>
            {
                Some("Git trust required")
            }
            // An explicit Codex Full Access chat request outside Git has no
            // authorization record at all, so surface the grant requirement
            // instead of silently reporting no pending state.
            Authorization::None
                if self.provider == Provider::Codex
                    && self.mode == Mode::Default
                    && self.source == Source::Chat
                    && self.requested == Policy::FullAccess =>
            {
                Some("Git repository and chat-full-access required")
            }
            _ => None,
        }
    }

    // Keep the resolver's complete reasons in history. The header already
    // identifies the mode and shows the effective policy.
    fn detail(&self, approval: &Resolution) -> Option<String> {
        let reason = approval.reason.as_deref()?;
        let why = if self.mode == Mode::Review
            && self.common_dir.is_none()
            && matches!(
                self.provider,
                Provider::Codex | Provider::OpenCode | Provider::Antigravity | Provider::Claude
            ) {
            "outside Git"
        } else if let Some(required) = self.required_profile()
            && !matches!(self.authorization, Authorization::Profile { .. })
        {
            if required == HarnessKind::OpenCode {
                "no matching OpenCode profile trust"
            } else {
                "no matching Codex trust"
            }
        } else if self.requested == Policy::Auto
            && approval.effective.is_local_auto()
            && matches!(self.provider, Provider::Copilot | Provider::OpenCode)
        {
            if self.provider == Provider::Copilot {
                "no provider-native Auto for Copilot"
            } else {
                "no provider-native Auto for OpenCode"
            }
        } else if self.requested == Policy::Auto {
            if approval.effective.is_provider_auto() {
                "dangerous sandbox ignored"
            } else if self.mode == Mode::Default {
                "needs writable chat"
            } else {
                "needs writable Default chat"
            }
        } else {
            reason
        };
        Some(format!(
            "Requested {} · {why}",
            self.requested.display_label()
        ))
    }

    fn description(&self) -> String {
        let approval = self.resolve();
        let agent = self
            .effective_agent(approval.sandbox)
            .map(|a| format!(", agent {a}"))
            .unwrap_or_default();
        let pending = self.pending().map(|p| format!(", {p}")).unwrap_or_default();
        format!(
            "requested {}, effective {} ({}{agent}{pending})",
            self.requested.display_label(),
            approval.effective.display_label(),
            approval.sandbox.cli_value()
        )
    }
}

pub(in crate::tui) struct Preview {
    pub displayed: Option<Displayed>,
    pub label: String,
    pub detail: Option<String>,
    pub warning: bool,
}

impl TuiApp {
    pub(in crate::tui) fn finish_permission_preview(&mut self, result: PreviewResult) {
        let cache = &mut self.permission_previews;
        let Some(entry) = cache
            .entries
            .iter_mut()
            .find(|e| e.worker == Some(result.worker))
        else {
            return;
        };
        entry.worker = None;
        if result.location.is_some() {
            entry.location = result.location;
        }
        let outcome = entry.store.finish_refresh(result.generation, result.result);
        if outcome.follow_up
            && cache.active.as_ref() == Some(&entry.key)
            && let Some(tx) = &self.runtime_tx
        {
            let key = entry.key.clone();
            cache.active = None;
            cache.request(key, tx);
        }
    }

    fn preview_cwd(&self) -> &Utf8Path {
        self.focused_chat()
            .map(|chat| chat.cwd.as_path())
            .unwrap_or_else(|| {
                let input = self.target_input.trim();
                if input.is_empty() {
                    &self.base_dir
                } else {
                    Utf8Path::new(input)
                }
            })
    }

    // A shortcut moves the same draft from the Dashboard into a new or
    // reused chat. Carry the visible comparison across path normalization.
    pub(in crate::tui) fn take_dashboard_preview(
        &mut self,
        cwd: &Utf8Path,
        provider: Provider,
        mode: Mode,
        reuse: Option<Uuid>,
    ) -> Option<Displayed> {
        let mut displayed = self.composer.displayed_permissions.take()?;
        if displayed.key != Key::new(self.preview_cwd(), provider, mode, &self.composer) {
            return None;
        }
        // An empty tab may still have its own override or agent. Compare
        // those selections with the preview until the tab itself is painted.
        let destination = reuse
            .and_then(|id| self.chat_drafts.get(&id))
            .unwrap_or(&self.composer);
        displayed.key = Key::new(cwd, provider, mode, destination);
        Some(displayed)
    }

    // Until Enter applies a provider shortcut, pickers still edit the selected
    // provider. Identify the destination on the approval label separately.
    pub(in crate::tui) fn draft_approval_preview(
        &mut self,
        provider: Provider,
        mode: Mode,
    ) -> Preview {
        let mut preview = self.permission_preview(provider, mode);
        if provider != self.composer.interactive_harness {
            preview.label = format!("{} · {}", provider.label(), preview.label);
        }
        preview
    }

    pub(in crate::tui) fn plan_permission_baseline(
        &mut self,
        cwd: &Utf8Path,
        composer: &ComposerState,
        snapshot: Snapshot,
    ) -> Displayed {
        let key = Key::new(cwd, snapshot.provider, Mode::Default, composer);
        self.permission_previews.publish(key, snapshot)
    }

    pub(in crate::tui) fn permission_preview(&mut self, provider: Provider, mode: Mode) -> Preview {
        let cwd = self.preview_cwd();
        let key = Key::new(cwd, provider, mode, &self.composer);
        let cache = &mut self.permission_previews;
        if let Some(tx) = &self.runtime_tx {
            cache.request(key.clone(), tx);
        }
        let entry = cache.entries.iter().find(|e| e.key == key);
        let store_warning = entry.and_then(|e| e.store.warning());
        let inputs_stale = self.permission_previews_stale;
        let warning = store_warning
            .or(inputs_stale.then_some("Configuration or trust inputs are unreadable"));
        let value = entry.map(|e| e.store.snapshot()).unwrap_or_default();
        let Some(snapshot) = value.as_ref() else {
            return Preview {
                displayed: None,
                label: if warning.is_some() {
                    "Approvals unavailable"
                } else {
                    "Loading approvals…"
                }
                .into(),
                detail: warning.map(str::to_owned),
                warning: warning.is_some(),
            };
        };
        let approval = snapshot.resolve();
        let mut label = approval.effective.display_label().to_owned();
        let mut detail = snapshot.detail(&approval);
        let pending = snapshot.pending();
        if let Some(pending) = pending {
            label = format!("{pending} · {label}");
        }
        if let Some(error) = warning {
            label = format!("Stale · {label}");
            detail = Some(format!("Refresh failed · {error}"));
        }
        Preview {
            warning: detail.is_some() || pending.is_some(),
            displayed: Some(Displayed {
                key,
                snapshot: value,
            }),
            label,
            detail,
        }
    }

    // Called only for an explicit submission, before attachments or tabs change.
    pub(in crate::tui) fn reconcile_permissions(
        &mut self,
        cwd: &Utf8Path,
        options: &InteractiveLaunchOptions,
        plan: Option<(PlanOrigin, &ComposerState)>,
    ) -> Result<()> {
        let Some(current) = options.permissions.as_deref() else {
            return Ok(());
        };
        let origin = plan.map(|(origin, _)| origin);
        let composer = plan.map_or(&self.composer, |(_, c)| c);
        // A dashboard target can be relative or a symlink. Match the key
        // painted for that input. The snapshots compare verified locations.
        let directory = if origin.is_some() {
            cwd
        } else {
            self.preview_cwd()
        };
        let key = Key::new(directory, current.provider, options.preset, composer);
        let displayed = if let Some(origin) = origin {
            self.codex_session_tab_ref_by_id(origin.tab_id)
                .and_then(|tab| tab.proposal.as_ref())
                .and_then(|proposal| proposal.displayed_permissions.as_ref())
        } else {
            self.composer
                .displayed_permissions
                .as_ref()
                .filter(|d| d.key == key)
        };
        let Some(previous) = displayed.and_then(|d| d.snapshot.as_ref().as_ref()) else {
            return Ok(());
        };
        if previous.same_permissions(current) {
            return Ok(());
        }
        let explanation =
            if previous.root != current.root || previous.common_dir != current.common_dir {
                "Chat repository changed".to_owned()
            } else if let (
                Authorization::MuseChat { workspace: a, .. },
                Authorization::MuseChat { workspace: b, .. },
            ) = (&previous.authorization, &current.authorization)
                && a != b
            {
                format!(
                    "Muse workspace trust changed to {}",
                    if *b { "enabled" } else { "disabled" }
                )
            } else {
                let mode = current.mode.label();
                let before = previous.description();
                let after = current.description();
                if before == after {
                    format!("Authorization changed for {mode} · {after}")
                } else {
                    format!("Permissions changed for {mode} from {before} to {after}")
                }
            };
        let fresh = self.permission_previews.publish(key, current.clone());
        if let Some(origin) = origin {
            if let Some(tab) = self.codex_session_tab_mut_by_id(origin.tab_id)
                && let Some(plan) = &mut tab.proposal
            {
                plan.displayed_permissions = Some(fresh);
            }
        } else {
            self.composer.displayed_permissions = Some(fresh);
        }
        bail!("{explanation}. Check the new permissions and submit again.")
    }
}

#[cfg(test)]
impl TuiApp {
    pub(in crate::tui) fn seed_permission_preview(&mut self, provider: Provider, mode: Mode) {
        let cwd = self.chat_launch_cwd().unwrap();
        let key = Key::new(self.preview_cwd(), provider, mode, &self.composer);
        let snapshot = Snapshot::load(&cwd, provider, mode, &self.composer).unwrap();
        self.permission_previews.publish(key, snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_git_repo;

    #[test]
    fn preview_location_reuses_verified_paths_without_git() {
        let (_temp, root) = temp_git_repo();
        let composer = ComposerState::from_config_with_history(ComposerConfig::default(), vec![]);
        let key = Key::new(&root, Provider::Codex, Mode::Default, &composer);
        let location = PreviewLocation::verify(&root).unwrap();
        let _observer = crate::git::SpawnObserverGuard::start();
        let _first = Snapshot::load_with_location(&key, &location).unwrap();
        let _second = Snapshot::load_with_location(&key, &location).unwrap();
        assert_eq!(
            crate::git::SpawnObserverGuard::count(),
            0,
            "{:?}",
            crate::git::SpawnObserverGuard::recorded()
        );
    }
}
