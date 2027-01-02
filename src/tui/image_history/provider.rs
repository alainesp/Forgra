use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use serde_json::Value;
use uuid::Uuid;

use crate::artifacts::TranscriptEvent;
use crate::hashing::sha256_hex;
use crate::log_redaction::redact_transcript_text;
use crate::tui::markdown::navigation::is_rooted_windows_drive_path;

use super::{
    Entry, ImageStore, Manifest, Outcome, Revision, Source, background,
    codec::{self, inline},
    notify_revision, source,
};

// One per admitted provider turn. A summary can fill a missing result, but
// cannot replace an already verified original or change its provider order.
#[derive(Default)]
pub(crate) struct DirectImages {
    codex: Option<(String, String, Option<Utf8PathBuf>)>,
    results: Vec<DirectResult>,
}

struct DirectResult {
    message: String,
    saved: Option<(Uuid, String)>,
    verified_path: bool,
}

impl DirectImages {
    pub(crate) fn bind(&mut self, thread: &str, turn: &str, home: Option<Utf8PathBuf>) {
        self.codex = Some((thread.into(), turn.into(), home));
    }

    // A completion summary may supply a missing earlier generation. Reorder
    // just the named slots from this turn, keeping omitted events in place.
    pub(crate) fn reconcile(&mut self, store: &ImageStore, params: &Value) {
        let Some((thread, turn, _)) = &self.codex else {
            return;
        };
        if self.results.len() < 2 || params["threadId"] != *thread || params["turn"]["id"] != *turn
        {
            return;
        }
        let mut order = HashMap::new();
        for item in params["turn"]["items"].as_array().into_iter().flatten() {
            if item["type"] == "imageGeneration"
                && item["status"] == "completed"
                && item["failure"].is_null()
                && let Some(id) = item["id"].as_str()
                && item.get("turnId").is_none_or(|t| t == turn)
                && item.get("threadId").is_none_or(|t| t == thread)
            {
                let message = sha256_hex(&serde_json::to_vec(&(thread, turn, id)).unwrap());
                let next = order.len();
                order.entry(message).or_insert(next);
            }
        }
        let positions = self.results.iter().filter_map(|r| order.get(&r.message));
        if positions.is_sorted() {
            return;
        }
        reorder(&mut self.results, &order, |r| &r.message);
        let store = store.clone();
        if let Err(error) = background(move || {
            store.publish([], |m, _| reorder(&mut m.entries, &order, |e| &e.message))?;
            notify_revision();
            Ok(())
        }) {
            tracing::warn!("Cannot update generation order: {error}");
        }
    }

    pub(crate) fn codex_item(
        &mut self,
        store: &ImageStore,
        params: &Value,
        item: &Value,
        summary: bool,
    ) -> Option<TranscriptEvent> {
        let (thread, turn, home) = self.codex.as_ref()?;
        let id = item["id"].as_str().filter(|id| !id.trim().is_empty())?;
        if item["type"] != "imageGeneration"
            || item["status"] != "completed"
            || !item["failure"].is_null()
            || thread.is_empty()
            || turn.is_empty()
            || params["threadId"] != *thread
            || (if summary {
                &params["turn"]["id"]
            } else {
                &params["turnId"]
            }) != turn
            || params.get("turnId").is_some_and(|t| t != turn)
            || params.get("itemId").is_some_and(|i| i != id)
            || item.get("turnId").is_some_and(|t| t != turn)
            || item.get("threadId").is_some_and(|t| t != thread)
        {
            return None;
        }
        let message = sha256_hex(&serde_json::to_vec(&(thread, turn, id)).ok()?);
        // Only matched completion fields enter the worker. Ignore input
        // images and URI/display hints, and decode an inline result just once.
        let file = home.as_ref().and_then(|home| {
            let path = Utf8PathBuf::from(item["savedPath"].as_str()?);
            let thread = thread
                .parse::<Uuid>()
                .ok()
                .filter(|id| id.to_string() == *thread)?;
            let home = home.clone();
            let turn = turn.clone();
            let item = id.to_owned();
            Some(move || -> Result<_> {
                let bytes = source::codex_file(&home, thread, &path)?;
                let source = Source::CompletedGeneration {
                    home,
                    thread,
                    turn,
                    item,
                    path,
                };
                Ok((source, bytes))
            })
        });
        if let Some(result) = self.results.iter_mut().find(|r| r.message == message)
            && let Some((reference, digest)) = result.saved.clone()
        {
            if !result.verified_path {
                let file = file?;
                let store = store.clone();
                result.verified_path = background(move || {
                    store.directory()?;
                    let Ok((source, bytes)) = file() else {
                        return Ok(false);
                    };
                    if sha256_hex(&bytes) != digest {
                        return Ok(false);
                    }
                    // The summary can add proof of a path to an earlier inline
                    // result without changing its bytes or emitting another ID.
                    store.publish([], |manifest, _| {
                        if let Some(entry) = manifest.entries.iter_mut().find(|entry| {
                            entry.id == reference
                                && entry.message == message
                                && entry.digest() == Some(&digest)
                        }) {
                            entry.source = source;
                            manifest.match_generation(reference);
                        }
                    })?;
                    notify_revision();
                    Ok(true)
                })
                .unwrap_or(false);
            }
            return None;
        }
        let encoded = bounded(&item["result"]);
        let file_id = item["fileId"]
            .as_str()
            .is_some_and(|id| !id.trim().is_empty());
        self.capture(store, message, 0, move || {
            let inline = encoded.and_then(|data| inline(&data));
            let valid_inline = || {
                inline
                    .as_ref()
                    .is_ok_and(|data| codec::inspect(data).is_ok())
            };
            if let Some(read) = file
                && (file_id || valid_inline())
            {
                // A valid inline result wins on disagreement. Only a file ID
                // independently authorizes fallback for an invalid result.
                match read() {
                    Ok((source, bytes))
                        if inline.as_ref().is_ok_and(|data| *data == bytes)
                            || (file_id && !valid_inline()) =>
                    {
                        return (source, Ok(bytes));
                    }
                    Err(error) if file_id && inline.is_err() => {
                        return (Source::Provider("codex".into()), Err(error));
                    }
                    _ => {}
                }
            }
            (Source::Provider("codex".into()), inline)
        })
    }

    pub(crate) fn acp(
        &mut self,
        store: &ImageStore,
        provider: &str,
        content: &Value,
        offset: usize,
    ) -> Option<TranscriptEvent> {
        self.acp_keyed(store, provider, content, offset, Uuid::new_v4().to_string())
    }

    pub(crate) fn acp_keyed(
        &mut self,
        store: &ImageStore,
        provider: &str,
        content: &Value,
        offset: usize,
        message: String,
    ) -> Option<TranscriptEvent> {
        let mime = content["mimeType"].as_str().unwrap_or_default();
        let data = mime
            .get(..6)
            .filter(|p| p.eq_ignore_ascii_case("image/") && mime.len() > 6)
            .context("Invalid image MIME type")
            .and_then(|_| bounded(&content["data"]));
        let source = Source::Provider(provider.into());
        self.capture(store, message, offset, move || {
            let bytes = data.and_then(|data| inline(&data));
            (source, bytes)
        })
    }

    fn capture(
        &mut self,
        store: &ImageStore,
        message: String,
        offset: usize,
        load: impl FnOnce() -> (Source, Result<Vec<u8>>) + Send + 'static,
    ) -> Option<TranscriptEvent> {
        let index = self.results.iter().position(|r| r.message == message);
        let number = usize::from(index.is_some());
        let result = match index {
            Some(i) => &mut self.results[i],
            None => {
                self.results.push(DirectResult {
                    message: message.clone(),
                    saved: None,
                    verified_path: false,
                });
                self.results.last_mut()?
            }
        };
        let store = store.clone();
        let entry = background(move || {
            store.directory()?;
            let (source, bytes) = load();
            if number != 0
                && !bytes
                    .as_ref()
                    .is_ok_and(|data| codec::inspect(data).is_ok())
            {
                return Ok(None);
            }
            let mut entry = Entry::new(message.clone(), source);
            entry.direct = true;
            entry.start = offset;
            entry.end = offset;
            let revision = Revision {
                number,
                ids: vec![entry.id],
                moved: HashMap::new(),
            };
            Ok(store
                .publish([(entry, Some(bytes))], |manifest, first| {
                    manifest.current.insert(message, revision);
                    manifest.match_generation(manifest.entries[first].id);
                })?
                .pop())
        });
        let entry = match entry {
            Ok(entry) => entry?,
            Err(error) => {
                tracing::warn!(
                    "Cannot save assistant image: {}",
                    redact_transcript_text(&error.to_string())
                );
                // An image-only turn also has the synthesized answer. Mixed
                // replies still need a visible notice at the failed block.
                return Some(TranscriptEvent::tool_output(
                    Some("warning".into()),
                    None,
                    "Image unavailable (could not save history)",
                ));
            }
        };
        if let Outcome::Saved(original) = &entry.outcome {
            result.saved = Some((entry.id, original.digest.clone()));
            result.verified_path = matches!(entry.source, Source::CompletedGeneration { .. });
        }
        Some(entry.event())
    }

    pub(crate) fn answer(&self) -> Option<String> {
        let mut seen = HashSet::new();
        let parts: Vec<_> = self
            .results
            .iter()
            .filter_map(|r| match &r.saved {
                Some((id, digest)) => seen
                    .insert(digest)
                    .then(|| format!("![Image](forgra:image/{id})")),
                None => Some("Image unavailable".to_owned()),
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

fn reorder<T>(items: &mut Vec<T>, order: &HashMap<String, usize>, key: impl Fn(&T) -> &str) {
    let mut selected = Vec::new();
    let slots: Vec<_> = items
        .drain(..)
        .map(|item| {
            if let Some(&rank) = order.get(key(&item)) {
                selected.push((rank, item));
                None
            } else {
                Some(item)
            }
        })
        .collect();
    selected.sort_by_key(|(rank, _)| *rank);
    let mut selected = selected.into_iter();
    items.extend(
        slots
            .into_iter()
            .map(|slot| slot.unwrap_or_else(|| selected.next().unwrap().1)),
    );
}

impl ImageStore {
    pub(crate) fn reposition(&self, changes: HashMap<Uuid, usize>) {
        if changes.is_empty() {
            return;
        }
        let store = self.clone();
        if let Err(error) = background(move || {
            store.publish([], |manifest, _| {
                for entry in &mut manifest.entries {
                    if entry.direct
                        && let Some(offset) = changes.get(&entry.id)
                    {
                        entry.start = *offset;
                        entry.end = *offset;
                    }
                }
            })?;
            notify_revision();
            Ok(())
        }) {
            tracing::warn!("Cannot update image positions: {error}");
        }
    }
}

impl Manifest {
    // Markdown may complete before the generation is reported in the summary.
    // A match reuses verified bytes without reading a model-supplied path.
    fn match_generation(&mut self, reference: Uuid) {
        let Some(entry) = self.entries.iter().find(|e| e.id == reference) else {
            return;
        };
        let (Source::CompletedGeneration { path, .. }, Outcome::Saved(original)) =
            (&entry.source, &entry.outcome)
        else {
            return;
        };
        let path = path.clone();
        let original = original.clone();
        for entry in &mut self.entries {
            if matches!(entry.outcome, Outcome::Unavailable(_))
                && let Source::Local(destination) = &entry.source
                && generation_path(destination).as_deref() == Some(path.as_path())
                && self
                    .current
                    .get(&entry.message)
                    .is_some_and(|r| r.ids.contains(&entry.id))
            {
                entry.outcome = Outcome::Saved(original.clone());
            }
        }
    }
}

// Compare only with already verified generation paths. Never read a file
// using the destination supplied by Markdown.
pub(super) fn generation_path(destination: &str) -> Option<Utf8PathBuf> {
    if destination.starts_with("file:///") {
        let path = url::Url::parse(destination).ok()?.to_file_path().ok()?;
        return Utf8PathBuf::from_path_buf(path).ok();
    }
    let rooted_drive = is_rooted_windows_drive_path(destination);
    let decoded = percent_encoding::percent_decode_str(destination)
        .decode_utf8()
        .ok()?;
    let decoded = if rooted_drive {
        decoded.strip_prefix('/').unwrap_or(decoded.as_ref())
    } else {
        decoded.as_ref()
    };
    Some(Utf8PathBuf::from(decoded))
}

fn bounded(value: &Value) -> Result<String> {
    let data = value
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Missing inline image data")?;
    codec::check_encoded_size(data)?;
    Ok(data.to_owned())
}
