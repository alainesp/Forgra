//! The owning TUI samples these counters. Only the runner owns a registration,
//! so an adapter left with a cloned handle cannot revive a finished invocation.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct InvocationKey {
    pub task: Uuid,
    pub step: String,
    pub execution: u32,
    pub invocation: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LiveUsageStore(Arc<Mutex<BTreeMap<InvocationKey, LiveUsageHandle>>>);

#[derive(Clone, Debug, Default)]
pub(crate) struct LiveUsageHandle(Arc<Mutex<LiveUsage>>);

pub(crate) struct LiveRegistration {
    store: LiveUsageStore,
    key: InvocationKey,
    pub handle: LiveUsageHandle,
}

impl LiveUsageStore {
    #[allow(dead_code)]
    pub fn register(
        &self,
        key: InvocationKey,
        requested_model: Option<String>,
    ) -> LiveRegistration {
        self.register_with_provider(key, super::provider::Provider::default(), requested_model)
    }

    pub fn register_with_provider(
        &self,
        key: InvocationKey,
        provider: super::provider::Provider,
        requested_model: Option<String>,
    ) -> LiveRegistration {
        let handle = LiveUsageHandle(Arc::new(Mutex::new(LiveUsage {
            requested_model,
            provider,
            ..Default::default()
        })));
        self.0.lock().unwrap().insert(key.clone(), handle.clone());
        LiveRegistration {
            store: self.clone(),
            key,
            handle,
        }
    }

    pub(crate) fn confirmed_model(&self, key: &InvocationKey) -> Option<String> {
        let handle = self.0.lock().unwrap().get(key)?.clone();
        let usage = handle.lock();
        usage.prompts.values().flatten().rev().find_map(|segment| {
            (!segment.assumed)
                .then_some(segment.model.as_ref().or(segment.model_id.as_ref()))
                .flatten()
                .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
                .cloned()
        })
    }

    pub fn snapshots(&self) -> BTreeMap<InvocationKey, LiveUsage> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(key, handle)| {
                let usage = handle.lock();
                (!usage.prompts.is_empty()).then(|| (key.clone(), usage.clone()))
            })
            .collect()
    }

    pub fn snapshot(&self, key: &InvocationKey) -> Option<LiveUsage> {
        let handle = self.0.lock().unwrap().get(key)?.clone();
        let usage = handle.lock();
        (!usage.prompts.is_empty()).then(|| usage.clone())
    }
}

impl Drop for LiveRegistration {
    fn drop(&mut self) {
        let mut entries = self.store.0.lock().unwrap();
        if entries
            .get(&self.key)
            .is_some_and(|current| Arc::ptr_eq(&current.0, &self.handle.0))
        {
            entries.remove(&self.key);
        }
    }
}

impl LiveUsageHandle {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, LiveUsage> {
        self.0.lock().unwrap()
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LiveUsage {
    pub requested_model: Option<String>,
    pub provider: super::provider::Provider,
    pub prompts: BTreeMap<u64, Vec<LiveSegment>>,
    pub reported_usd: Option<f64>,
    pub reported_usd_final: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LiveSegment {
    pub model: Option<String>,
    pub model_id: Option<String>,
    pub assumed: bool,
    pub input_chars: u64,
    pub output_chars: u64,
    pub input_tokens: Option<u64>,
    // Only a visible output report covers streamed response characters.
    pub output_tokens: Option<u64>,
    pub thought_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: Option<u64>,
    pub copilot_provenance: Option<String>,
    pub copilot_nano_aiu: Option<u64>,
    pub copilot_premium_requests: Option<serde_json::Number>,
}
