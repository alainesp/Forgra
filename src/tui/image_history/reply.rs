use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use anyhow::{Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use pulldown_cmark::{Event, Options, Parser, Tag};
use uuid::Uuid;

use crate::hashing::sha256_hex;
use crate::log_redaction::scrub_images;
use crate::tui::tasks::COPY_LIMIT;

use super::{Entry, ImageStore, Manifest, Outcome, Source, background, markdown, provider, source};

/// A page supplies the opaque IDs in its v3 records. Resolve the entire
/// owner's placement decisions first, so paging cannot resurrect a duplicate.
#[derive(Debug, Clone)]
pub(crate) struct Metadata {
    pub id: Uuid,
    #[allow(dead_code)]
    pub message: String,
    pub revision: usize,
    pub digest: Option<String>,
    pub source: String,
    pub(super) generation_path: Option<Utf8PathBuf>,
    pub destination_hash: Option<String>,
    pub direct: bool,
    pub placement: Range<usize>,
    pub block: Option<Range<usize>>,
    pub alt: String,
    pub link: Option<String>,
    pub available: bool,
    pub dimensions: Option<(u32, u32)>,
    pub failure: Option<String>,
    pub preview: bool,
    pub preferred: bool,
    pub inherited: bool,
    pub(super) store: ImageStore,
}

impl Entry {
    pub(super) fn digest(&self) -> Option<&str> {
        match &self.outcome {
            Outcome::Saved(original) => Some(&original.digest),
            Outcome::Unavailable(_) => None,
        }
    }

    fn source_label(&self) -> &str {
        match &self.source {
            Source::Local(path) | Source::Provider(path) => path,
            Source::Inline => "inline",
            Source::CompletedGeneration { .. } => "codex",
            Source::Copy { .. } => "inherited",
        }
    }
}

impl Manifest {
    pub(super) fn current(&self) -> impl DoubleEndedIterator<Item = &Entry> + Clone {
        // Keep the original provider slot when a summary repairs a direct
        // result. Within a message, the revision determines placement order,
        // even when a correction inserts an image before an unchanged one.
        let by_id: HashMap<_, _> = self.entries.iter().map(|e| (e.id, e)).collect();
        let mut seen = HashSet::new();
        let mut current = Vec::new();
        for entry in &self.entries {
            if let Some(revision) = self.current.get(&entry.message) {
                if seen.insert(&entry.message) {
                    current.extend(revision.ids.iter().filter_map(|id| {
                        by_id
                            .get(id)
                            .copied()
                            .filter(|e| e.message == entry.message)
                    }));
                }
            } else {
                current.push(entry);
            }
        }
        current.into_iter()
    }

    pub(super) fn current_entries(&self) -> impl DoubleEndedIterator<Item = Entry> {
        self.current().map(|e| {
            let mut entry = e.clone();
            if let Some(position) = self
                .current
                .get(&e.message)
                .and_then(|r| r.moved.get(&e.id))
            {
                entry.start = position.span.start;
                entry.end = position.span.end;
                entry.block.clone_from(&position.block);
            }
            entry
        })
    }

    fn placements(&self) -> impl Iterator<Item = &Entry> {
        let current = self.current();
        let embedded: HashSet<_> = current
            .clone()
            .filter(|e| !e.direct)
            .filter_map(Entry::digest)
            .collect();
        let mut seen = HashSet::new();
        current.filter(move |e| {
            e.digest().is_none_or(|digest| {
                !(e.direct && embedded.contains(digest)) && seen.insert((digest, &e.link))
            })
        })
    }
}

impl ImageStore {
    #[cfg(test)]
    pub(crate) fn metadata(&self, ids: Vec<Uuid>) -> Result<Vec<Metadata>> {
        let store = self.clone();
        background(move || {
            let ids: HashSet<_> = ids.into_iter().collect();
            Ok(store
                .index(&mut HashSet::new())?
                .into_iter()
                .filter(|e| e.preferred && ids.contains(&e.id))
                .collect())
        })
    }

    // Availability here describes the capture receipt. Reading the blob, hashing
    // and checking a possible fallback is deferred to preparation or activation.
    pub(super) fn index(&self, known: &mut HashSet<Uuid>) -> Result<Vec<Metadata>> {
        self.index_at(&self.directory()?, known)
    }

    pub(super) fn index_at(
        &self,
        dir: &Utf8Path,
        known: &mut HashSet<Uuid>,
    ) -> Result<Vec<Metadata>> {
        let manifest = self.manifest(dir)?;
        known.extend(manifest.entries.iter().map(|e| e.id));
        let preferred: HashSet<_> = manifest.placements().map(|e| e.id).collect();
        Ok(manifest
            .current_entries()
            .map(|e| {
                let (dimensions, preview, failure) = match &e.outcome {
                    Outcome::Saved(m) => (Some((m.width, m.height)), m.preview, None),
                    Outcome::Unavailable(reason) => (None, false, Some(reason.clone())),
                };
                Metadata {
                    store: self.clone(),
                    id: e.id,
                    revision: manifest.current.get(&e.message).map_or(0, |r| r.number),
                    preferred: preferred.contains(&e.id),
                    inherited: matches!(e.source, Source::Copy { .. }),
                    digest: e.digest().map(str::to_owned),
                    source: e.source_label().into(),
                    generation_path: match &e.source {
                        Source::CompletedGeneration { path, .. } if dimensions.is_some() => {
                            Some(path.clone())
                        }
                        _ => None,
                    },
                    destination_hash: e
                        .token
                        .as_deref()
                        .map(|token| token.split(':').next().unwrap_or_default().to_owned()),
                    placement: e.start..e.end,
                    block: e.block,
                    message: e.message,
                    direct: e.direct,
                    alt: e.alt,
                    link: e.link,
                    available: dimensions.is_some(),
                    dimensions,
                    preview,
                    failure,
                }
            })
            .collect())
    }

    // Only saved originals qualify for the clipboard, never a fallback file.
    fn file_url(&self, dir: &Utf8Path, entry: &Entry) -> Option<String> {
        let Outcome::Saved(meta) = &entry.outcome else {
            return None;
        };
        let path = dir.join(meta.filename().ok()?);
        if sha256_hex(&source::read(&self.base, &path).ok()?) != meta.digest {
            return None;
        }
        let url = url::Url::from_file_path(path).ok()?;
        Some(url.as_str().replace('(', "%28").replace(')', "%29"))
    }

    pub(in crate::tui) fn clipboard(&self, text: String, ids: Vec<Uuid>) -> Result<String> {
        if ids.is_empty() && !text.contains("forgra:image/") {
            return Ok(text);
        }
        let store = self.clone();
        background(move || {
            let loaded = store
                .directory()
                .and_then(|dir| {
                    let manifest = store.manifest(&dir)?;
                    Ok((dir, manifest))
                })
                .ok();
            let mut entries = Vec::new();
            if let Some((_, manifest)) = &loaded {
                let ids: HashSet<_> = ids.into_iter().collect();
                entries.extend(manifest.current().filter(|entry| ids.contains(&entry.id)));
            }
            let mut urls = HashMap::new();
            let mut url = |entry: &Entry| {
                let digest = entry.digest()?;
                urls.entry(digest.to_owned())
                    .or_insert_with(|| store.file_url(&loaded.as_ref()?.0, entry))
                    .clone()
            };
            let mut mentioned = HashSet::new();
            // A download link can name the verified generation without
            // embedding it. Compare destinations without opening any links.
            let generated: HashMap<_, _> = entries
                .iter()
                .filter_map(|entry| match &entry.source {
                    Source::CompletedGeneration { path, .. } => {
                        Some((path.as_path(), entry.digest()?))
                    }
                    _ => None,
                })
                .collect();
            let mut edits = BTreeMap::new();
            let mut parser = Parser::new_ext(&text, Options::ENABLE_TABLES).into_offset_iter();
            while let Some((event, span)) = parser.next() {
                let (dest_url, id) = match event {
                    Event::Start(Tag::Image { dest_url, id, .. }) => (dest_url, id),
                    Event::Start(Tag::Link { dest_url, .. }) if !generated.is_empty() => {
                        if let Some(path) = provider::generation_path(&dest_url)
                            && let Some(digest) = generated.get(path.as_path())
                        {
                            mentioned.insert(*digest);
                        }
                        continue;
                    }
                    _ => continue,
                };
                let Some(reference) = markdown::internal_id(&dest_url) else {
                    for e in &entries {
                        if matches!(&e.source, Source::Local(s) if s == dest_url.as_ref())
                            && let Some(digest) = e.digest()
                        {
                            mentioned.insert(digest);
                        }
                    }
                    continue;
                };
                let entry = entries.iter().find(|e| e.id == reference);
                if let Some(digest) = entry.and_then(|e| e.digest()) {
                    mentioned.insert(digest);
                }
                let target = parser
                    .reference_definitions()
                    .get(&id)
                    .filter(|_| !id.is_empty())
                    .map_or_else(|| span.clone(), |def| def.span.clone());
                if let Some(link) = entry.and_then(|e| url(e))
                    && let Some((at, len)) =
                        markdown::data_span(&text[target.clone()], !id.is_empty(), &dest_url)
                {
                    edits.insert(target.start + at, (target.start + at + len, link));
                } else {
                    edits.insert(span.start, (span.end, "Image unavailable".to_owned()));
                    if !id.is_empty() {
                        edits.insert(target.start, (target.end, String::new()));
                    }
                }
            }
            let mut result = String::new();
            let mut cursor = 0;
            for (start, (end, replacement)) in edits {
                if start < cursor {
                    continue;
                }
                result.push_str(&text[cursor..start]);
                result.push_str(&replacement);
                cursor = end;
                ensure!(result.len() <= COPY_LIMIT, "Oversized reply");
            }
            result.push_str(&text[cursor..]);
            for entry in entries {
                if !entry.direct || entry.digest().is_some_and(|d| !mentioned.insert(d)) {
                    continue;
                }
                if let Some(link) = url(entry) {
                    result.push_str(&format!("\n\n![Image]({link})"));
                } else if !result.contains("Image unavailable") {
                    result.push_str("\n\nImage unavailable");
                }
                ensure!(result.len() <= COPY_LIMIT, "Oversized reply");
            }
            Ok(scrub_images(&result).into_owned())
        })
    }
}
