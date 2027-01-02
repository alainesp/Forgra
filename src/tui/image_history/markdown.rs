use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;

use camino::Utf8Path;
use pulldown_cmark::{BrokenLink, Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;
use uuid::Uuid;

use crate::artifacts::TranscriptEvent;
use crate::codex_semantic::ASSISTANT_MESSAGE;
use crate::hashing::sha256_hex;
use crate::log_redaction::{redact_secrets, redact_transcript_text, scrub_images};
use crate::tui::markdown::navigation::is_rooted_windows_drive_path;
use crate::tui::markdown::{bare_urls, markdown_options, windows_destination};

use super::{
    Entry, ImageStore, MARKUP_BUDGET, MAX_REFERENCES, MAX_STREAM_BYTES, Owner, Placement, Receipt,
    Revision, Source, background, codec, notify_revision, provider,
};

#[derive(Default)]
pub(crate) struct Capture {
    pub text: String,
    pub events: Vec<TranscriptEvent>,
    // Later definitions can still change an image or its enclosing link.
    pub unresolved_images: bool,
    // A checkpoint needs all current IDs, including previously streamed ones.
    pub current: Vec<Uuid>,
    // Raw destination spans and their replacements for ACP block boundaries.
    substitutions: Vec<(Range<usize>, Uuid)>,
}

impl Capture {
    // A receipt separates physical text events. If a later definition
    // resolves an earlier image or link, the renderer needs both halves
    // in one Markdown document, even when no URL required substitution.
    pub(crate) fn replaces_prefix(&self, raw: &str, published_images: bool) -> bool {
        self.text != raw || (published_images && self.text.contains("]:"))
    }

    pub(crate) fn retained_offset(&self, body: &str, raw: usize, start: usize) -> usize {
        // The common case also accounts for any redacted payloads.
        if let Some(prefix) = self.text.strip_suffix(&body[raw..]) {
            return redact_secrets(prefix).len();
        }
        let mut prefix = String::new();
        let mut cursor = 0;
        for (span, id) in &self.substitutions {
            if start + span.end > raw {
                break;
            }
            prefix.push_str(&body[cursor..start + span.start]);
            prefix.push_str(&format!("forgra:image/{id}"));
            cursor = start + span.end;
        }
        prefix.push_str(&body[cursor..raw]);
        redact_secrets(&prefix).len()
    }
}

// The parser resolves escapes and character references in destinations.
// Locate the raw token in the parsed image or reference definition, leaving
// the surrounding brackets, title and any enclosing link intact.
pub(super) fn data_span(raw: &str, definition: bool, destination: &str) -> Option<(usize, usize)> {
    for (i, _) in raw.rmatch_indices(if definition { "]:" } else { "](" }) {
        let suffix = raw[i + 2..].trim_start();
        let (suffix, angle) = match suffix.strip_prefix('<') {
            Some(s) => (s, true),
            None => (suffix, false),
        };
        let end = suffix
            .find(|c: char| {
                if angle {
                    c == '>'
                } else {
                    c.is_ascii_whitespace() || c == ')'
                }
            })
            .unwrap_or(suffix.len());
        let token = &suffix[..end];
        if token != destination {
            if !token.contains(['\\', '&']) {
                continue;
            }
            let probe = format!("![](<{token}>)");
            if !Parser::new(&probe).any(|event| {
                matches!(event,
                Event::Start(Tag::Image { dest_url, .. }) if dest_url.as_ref() == destination)
            }) {
                continue;
            }
        }
        return Some((raw.len() - suffix.len(), end));
    }
    None
}

impl ImageStore {
    pub(crate) fn mark_prepared(&self) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Receipt::Prepared);
    }

    pub(crate) fn take_prepared(&self) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        last.take_if(|r| matches!(r, Receipt::Prepared)).is_some()
    }

    pub(crate) fn handoff(&self, text: &str) -> Capture {
        let receipt = self.last.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(Receipt::Markdown { original, retained }) = receipt
            && (retained == text || original == sha256_hex(text.as_bytes()))
        {
            return Capture {
                text: retained,
                ..Default::default()
            };
        }
        self.markdown(Uuid::new_v4().to_string(), text)
    }

    pub(crate) fn markdown(&self, message: String, text: &str) -> Capture {
        self.capture_markdown(message, text, None)
    }

    pub(crate) fn capture_markdown(
        &self,
        message: String,
        text: &str,
        redact: Option<fn(&str) -> String>,
    ) -> Capture {
        self.capture(message, text, redact, false)
    }

    fn capture(
        &self,
        message: String,
        text: &str,
        redact: Option<fn(&str) -> String>,
        streaming: bool,
    ) -> Capture {
        if text.contains("![") {
            let store = self.clone();
            let body = text.to_owned();
            match background(move || Ok(store.parse(message, &body, redact, streaming))) {
                Ok(result) => {
                    if !streaming && matches!(self.owner, Owner::Execution { .. }) {
                        *self.last.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(Receipt::Markdown {
                                original: sha256_hex(text.trim().as_bytes()),
                                retained: result.text.trim().to_owned(),
                            });
                    }
                    return result;
                }
                Err(e) => tracing::warn!("Cannot capture images: {e}"),
            }
        }
        Capture {
            text: scrub_images(text).into_owned(),
            ..Default::default()
        }
    }

    // Reparse the completed prefix with its reference definitions. A blank
    // line closes a paragraph, a single line ending need not close it.
    pub(crate) fn progress(
        &self,
        message: &str,
        text: &str,
        redact: Option<fn(&str) -> String>,
    ) -> Option<(usize, Capture)> {
        self.completed_blocks(0, message, text, redact)
            .filter(|(_, capture)| !capture.events.is_empty())
    }

    pub(crate) fn completed_blocks(
        &self,
        minimum: usize,
        message: &str,
        text: &str,
        redact: Option<fn(&str) -> String>,
    ) -> Option<(usize, Capture)> {
        if text.len() > MAX_STREAM_BYTES || !text.contains("![") {
            return None;
        }
        let end = completed_prefix(text).filter(|&end| end >= minimum)?;
        let capture = self.capture(message.into(), &text[..end], redact, true);
        Some((end, capture))
    }

    pub(crate) fn clear_message(&self, message: String) {
        let store = self.clone();
        if let Err(e) = background(move || {
            let manifest = store.manifest(&store.directory()?)?;
            if let Some(old) = manifest.current.get(&message)
                && !old.ids.is_empty()
            {
                let revision = Revision {
                    number: old.number + 1,
                    ids: vec![],
                    moved: HashMap::new(),
                };
                store.publish([], |manifest, _| {
                    manifest.current.insert(message, revision);
                })?;
                notify_revision();
            }
            Ok(())
        }) {
            tracing::warn!("Cannot retire image placement: {e}");
        }
    }

    fn parse(
        &self,
        message: String,
        text: &str,
        redact: Option<fn(&str) -> String>,
        streaming: bool,
    ) -> Capture {
        let mut unresolved_images = false;
        let mut parser = Parser::new_with_broken_link_callback(
            text,
            Options::ENABLE_TABLES,
            Some(|link: BrokenLink<'_>| {
                unresolved_images |= text[link.span].contains("![");
                None
            }),
        )
        .into_offset_iter();
        let mut link: Option<String> = None;
        // A reference can point to a long definition and thousands of
        // images can share one enclosing link. Bound expansion before cloning.
        let mut budget = MARKUP_BUDGET;
        let mut inline_budget = MAX_STREAM_BYTES;
        let exhausted = || Capture {
            text: format!(
                "{}\n\nImage unavailable (too many image references)",
                scrub_images(text)
            ),
            ..Default::default()
        };
        let mut images = Vec::new();
        let mut active = Vec::new();
        let mut edits = BTreeMap::new();
        while let Some((event, span)) = parser.next() {
            match event {
                Event::Start(Tag::Link { dest_url, .. }) => {
                    link = Some(redact_transcript_text(&dest_url))
                }
                Event::End(TagEnd::Link) => link = None,
                Event::Start(Tag::Image {
                    dest_url,
                    link_type,
                    id,
                    ..
                }) => {
                    let dest_url =
                        windows_destination(&text[span.clone()], link_type, &dest_url, || {
                            Some(&text[parser.reference_definitions().get(&id)?.span.clone()])
                        })
                        .map(Into::into)
                        .unwrap_or(dest_url);
                    let inline = dest_url
                        .get(..5)
                        .is_some_and(|s| s.eq_ignore_ascii_case("data:"));
                    let cost = link
                        .as_ref()
                        .map_or(0, String::len)
                        .saturating_add(if inline { 0 } else { dest_url.len() });
                    // Bound repeated expansions of a large shared data URL.
                    if inline {
                        let Some(remaining) = inline_budget.checked_sub(dest_url.len()) else {
                            return exhausted();
                        };
                        inline_budget = remaining;
                    }
                    if images.len() >= MAX_REFERENCES || cost > budget {
                        return exhausted();
                    }
                    budget -= cost;
                    let mut entry = Entry::new(message.clone(), Source::Inline);
                    let mut token = sha256_hex(dest_url.as_bytes());
                    if !id.is_empty() {
                        token.push(':');
                        token.push_str(&sha256_hex(id.as_bytes()));
                    }
                    entry.start = span.start;
                    entry.end = span.end;
                    entry.link = link.clone();
                    if inline {
                        let target = parser
                            .reference_definitions()
                            .get(&id)
                            .filter(|_| !id.is_empty())
                            .map_or(span, |def| def.span.clone());
                        if let Some((i, len)) =
                            data_span(&text[target.clone()], !id.is_empty(), &dest_url)
                        {
                            // Multiple images may use the same reference definition.
                            edits.entry(target.start + i).or_insert((len, images.len()));
                        }
                    } else {
                        entry.source = Source::Local(redact_transcript_text(&dest_url));
                    }
                    active.push(images.len());
                    images.push((entry, dest_url, token));
                }
                Event::Text(t) | Event::Code(t) => {
                    let cost = t.len().saturating_mul(active.len());
                    if cost > budget {
                        return exhausted();
                    }
                    budget -= cost;
                    for &index in &active {
                        images[index].0.alt.push_str(&t);
                    }
                }
                Event::HardBreak | Event::SoftBreak => {
                    for &index in &active {
                        images[index].0.alt.push(' ');
                    }
                }
                Event::End(TagEnd::Image) => {
                    if let Some(index) = active.pop() {
                        let entry = &mut images[index].0;
                        entry.alt = redact_transcript_text(&entry.alt);
                    }
                }
                _ => {}
            }
        }

        // A late reference may still turn a definition into a short ID.
        // Never flush its original spelling into an append-only stream.
        let unresolved_definition = parser.reference_definitions().iter().any(|(_, def)| {
            def.dest
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
                && edits.range(def.span.clone()).next().is_none()
        });
        drop(parser);
        unresolved_images |= unresolved_definition;
        let manifest = self.directory().and_then(|d| self.manifest(&d)).ok();
        let previous = manifest.as_ref().and_then(|m| m.current.get(&message));
        let mut originals = HashMap::new();
        let mut prior = HashMap::new();
        let mut by_id = HashMap::new();
        let mut generated = HashMap::new();
        if let Some(manifest) = &manifest {
            for entry in &manifest.entries {
                by_id.insert(entry.id, entry);
            }
            for entry in manifest.current() {
                if entry.message == message
                    && let Some(token) = &entry.token
                {
                    if entry.digest().is_some() {
                        originals.insert(destination_hash(token), entry);
                    }
                    prior
                        .entry(token.as_str())
                        .or_insert_with(VecDeque::new)
                        .push_back(entry);
                }
                if let Source::CompletedGeneration { path, .. } = &entry.source
                    && entry.digest().is_some()
                {
                    generated.insert(path.as_path(), entry);
                }
            }
        }
        let render = |ids: &[Uuid]| {
            let mut body = String::new();
            let mut cursor = 0;
            for (&start, &(len, index)) in &edits {
                body.push_str(&text[cursor..start]);
                body.push_str(&format!("forgra:image/{}", ids[index]));
                cursor = start + len;
            }
            body.push_str(&text[cursor..]);
            if let Cow::Owned(clean) = scrub_images(&body) {
                body = clean;
            }
            body
        };
        let mut ids = Vec::new();
        let mut fresh = Vec::new();
        let mut loads = HashMap::new();
        let mut duplicates = Vec::new();
        for (mut entry, dest, token) in images {
            // A late definition can insert another use of this destination
            // before an already published image. Match the placement first.
            if let Some(candidates) = prior.get_mut(token.as_str())
                && let Some(index) = candidates
                    .iter()
                    .position(|e| e.alt == entry.alt && e.link == entry.link)
                && let Some(existing) = candidates.remove(index)
            {
                let retry = !streaming
                    && existing.digest().is_none()
                    && matches!(existing.source, Source::Local(_))
                    && (!dest.contains("://") || dest.starts_with("file:///"));
                if !retry {
                    ids.push(existing.id);
                    continue;
                }
                // A file can appear between a streamed paragraph and the
                // final answer. Repair its receipt at the original block.
                entry.id = existing.id;
            }
            let hash = destination_hash(&token);
            let old = originals.get(hash).copied();
            let explicit = internal_id(&dest).and_then(|id| by_id.get(&id).copied());
            let reuse = old.or(explicit).or_else(|| {
                if generated.is_empty() || !matches!(entry.source, Source::Local(_)) {
                    return None;
                }
                let path = provider::generation_path(&dest)?;
                generated.get(path.as_path()).copied()
            });
            let load = if let Some(previous) = reuse {
                entry.outcome = previous.outcome.clone();
                None
            } else if let Some(&first) = loads.get(hash) {
                // Keep one placement per use, but read and decode a shared
                // destination only once, including failed and linked uses.
                duplicates.push((fresh.len(), first));
                None
            } else {
                loads.insert(hash.to_owned(), fresh.len());
                Some(dest)
            };
            entry.token = Some(token);
            ids.push(entry.id);
            fresh.push((entry, load));
        }
        let mut result = Capture {
            text: render(&ids),
            substitutions: edits
                .iter()
                .map(|(&start, &(len, index))| (start..start + len, ids[index]))
                .collect(),
            unresolved_images,
            ..Default::default()
        };
        if ids.is_empty() && previous.is_none() {
            return result;
        }

        // A failed capture still has a receipt. Keep its Markdown token so
        // the view can show the reason, preserve alt text and links, and
        // accept later generation evidence without rewriting the reply.
        let redacted = redact.map(|filter| filter(&result.text));
        let retained = redacted.as_deref().unwrap_or(&result.text);
        let mut moved = HashMap::new();
        let mut new: HashMap<_, _> = fresh.iter_mut().map(|(e, _)| (e.id, e)).collect();
        for (id, position) in ids.iter().zip(placements(retained)) {
            if let Some(entry) = by_id.get(id) {
                if entry.placement() != position {
                    moved.insert(*id, position);
                }
            } else if let Some(entry) = new.get_mut(id) {
                entry.start = position.span.start;
                entry.end = position.span.end;
                entry.block = position.block;
            }
        }
        result.current.clone_from(&ids);
        // A replay with no new images can avoid the writer entirely.
        if fresh.is_empty()
            && let Some(old) = previous
            && old.ids == ids
            && old.moved == moved
        {
            return result;
        }
        let entries = fresh.into_iter().map(|(entry, dest)| {
            let bytes = dest.map(|dest| match entry.source {
                Source::Inline => codec::data_url(&dest),
                _ => self.local(&dest),
            });
            (entry, bytes)
        });
        match self.publish(entries, |manifest, first| {
            for (index, original) in duplicates {
                manifest.entries[first + index].outcome =
                    manifest.entries[first + original].outcome.clone();
            }
            let mut repaired: HashMap<_, _> = manifest
                .entries
                .extract_if(first.., |e| by_id.contains_key(&e.id))
                .map(|e| (e.id, e.outcome))
                .collect();
            if !repaired.is_empty() {
                for entry in &mut manifest.entries[..first] {
                    if let Some(outcome) = repaired.remove(&entry.id) {
                        entry.outcome = outcome;
                    }
                }
            }
            let revision = Revision {
                number: previous.map_or(0, |r| r.number + 1),
                ids: ids.clone(),
                moved,
            };
            manifest.current.insert(message, revision);
        }) {
            Ok(saved) => {
                if saved.is_empty() {
                    notify_revision();
                }
                result.events.extend(saved.iter().map(Entry::event));
            }
            Err(e) => {
                tracing::warn!(
                    "Cannot save assistant images: {}",
                    redact_transcript_text(&e.to_string())
                );
                result.current.clear();
                result.text = unavailable(result.text, &ids.into_iter().collect());
                if !result.text.contains("Image unavailable") {
                    result
                        .text
                        .push_str("\n\nImage unavailable (could not save history)");
                }
                result.unresolved_images = true;
            }
        }
        result
    }

    // Explicit model prose only. In particular paths, IDs, evidence URLs,
    // command output and the prompt list for For Each are machine inputs.
    pub(crate) fn prose(&self, value: &mut Value, events: &mut Vec<TranscriptEvent>) {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.prose(item, events)
                }
            }
            Value::Object(map) => {
                for (key, field) in map {
                    match field {
                        Value::String(text) if prose_key(key) && text.contains("![") => {
                            let message = Uuid::new_v4().to_string();
                            let captured = self.markdown(message.clone(), text);
                            *text = captured.text;
                            if !captured.events.is_empty() {
                                // Associate each validated field with its own
                                // retained Markdown, including extracted URLs.
                                events.push(
                                    TranscriptEvent::tool_output(
                                        Some(ASSISTANT_MESSAGE.into()),
                                        Some(key.clone()),
                                        redact_transcript_text(text),
                                    )
                                    .with_item_id(Some(message))
                                    .with_status(Some("0".into())),
                                );
                                events.extend(captured.events);
                            }
                        }
                        Value::Object(_) | Value::Array(_) => self.prose(field, events),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn prose_key(key: &str) -> bool {
    matches!(
        key,
        "summary"
            | "validation_summary"
            | "issue"
            | "research_summary"
            | "description"
            | "rationale"
            | "improved_prompt"
            | "evidence"
            | "impact"
            | "recommendation"
            | "fix_prompt"
            | "observed_signal"
            | "missing_evidence"
            | "potential_impact"
            | "investigation"
            | "question"
            | "title"
    )
}

pub(in crate::tui) fn supported(path: &Utf8Path) -> bool {
    path.extension().is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
        )
    })
}

pub(in crate::tui) fn image_link(dest: &str) -> bool {
    let rooted_drive = is_rooted_windows_drive_path(dest);
    if !rooted_drive
        && let Some((scheme, _)) = dest.split_once(':')
        && scheme.len() > 1
        && !scheme.eq_ignore_ascii_case("file")
    {
        return false;
    }
    let raw = dest.split('#').next().unwrap_or_default();
    let decoded = percent_encoding::percent_decode_str(raw).decode_utf8_lossy();
    let path = Utf8Path::new(decoded.as_ref());
    supported(path)
        || (path.is_absolute()
            || raw
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
            || rooted_drive)
            && path.extension().is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "svg" | "avif" | "heic" | "heif" | "tif" | "tiff" | "ico"
                )
            })
}

// Structured views otherwise render plain fields. Keep code, paths and
// non-image links on their normal rendering path.
pub(in crate::tui) fn has_image(text: &str) -> bool {
    if !text.contains(['[', ':']) {
        return false;
    }
    let mut skip_text = false;
    Parser::new_ext(text, markdown_options()).any(|event| match event {
        Event::Start(Tag::Image { .. }) => true,
        Event::Start(Tag::Link { dest_url, .. }) => {
            skip_text = true;
            image_link(&dest_url)
        }
        Event::Start(Tag::CodeBlock(_)) => {
            skip_text = true;
            false
        }
        Event::End(TagEnd::CodeBlock | TagEnd::Link) => {
            skip_text = false;
            false
        }
        Event::Text(t) if !skip_text && t.contains(":///") => {
            bare_urls(&t).any(|(_, url)| image_link(url))
        }
        _ => false,
    })
}

// Pretty JSON has one string field per line. Decode only captured prose,
// keeping code examples and machine inputs in their original JSON form.
pub(in crate::tui) fn json_image_field(line: &str) -> Option<(&str, String)> {
    let (label, value) = line.split_once(": ")?;
    let key = label.trim_start().strip_prefix('"')?.strip_suffix('"')?;
    if !prose_key(key) || !value.contains(['[', ':']) {
        return None;
    }
    let text: String = serde_json::from_str(value.strip_suffix(',').unwrap_or(value)).ok()?;
    has_image(&text).then_some((label, text))
}

fn destination_hash(token: &str) -> &str {
    token.split_once(':').map_or(token, |(hash, _)| hash)
}

fn placements(text: &str) -> impl Iterator<Item = Placement> {
    let mut block = None;
    Parser::new_ext(text, Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(move |(event, span)| match event {
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::Item | Tag::TableCell) => {
                let end = span.start + text[span.clone()].trim_end_matches(['\r', '\n']).len();
                block = Some(span.start..end);
                None
            }
            Event::Start(Tag::Image { .. }) => Some(Placement {
                span,
                block: block.clone(),
            }),
            _ => None,
        })
}

pub(super) fn internal_id(dest: &str) -> Option<Uuid> {
    dest.strip_prefix("forgra:image/")?.parse().ok()
}

fn unavailable(mut body: String, failed: &HashSet<Uuid>) -> String {
    if failed.is_empty() {
        return body;
    }
    let mut edits = BTreeMap::new();
    let mut parser = Parser::new_ext(&body, Options::ENABLE_TABLES).into_offset_iter();
    while let Some((event, span)) = parser.next() {
        if let Event::Start(Tag::Image { dest_url, id, .. }) = event
            && internal_id(&dest_url).is_some_and(|uuid| failed.contains(&uuid))
        {
            edits.insert(span.start, (span.end, "Image unavailable"));
            if !id.is_empty()
                && let Some(def) = parser.reference_definitions().get(&id)
            {
                edits.insert(def.span.start, (def.span.end, ""));
            }
        }
    }
    drop(parser);
    let mut end = body.len();
    for (start, (stop, replacement)) in edits.into_iter().rev() {
        if stop <= end {
            body.replace_range(start..stop, replacement);
            end = start;
        }
    }
    body
}

fn completed_prefix(text: &str) -> Option<usize> {
    let complete = &text[..=text.rfind('\n')?];
    let mut lines = complete.split_inclusive('\n').rev();
    if lines.next()?.trim().is_empty() {
        return Some(complete.len());
    }
    // A line can interrupt the previous paragraph without a blank line.
    // Only consider fully received lines, including reference definitions.
    let parser = Parser::new_ext(complete, Options::ENABLE_TABLES);
    let mut end = parser
        .reference_definitions()
        .iter()
        .map(|(_, def)| def.span.end)
        .max()
        .unwrap_or_default();
    for (event, span) in parser.into_offset_iter() {
        match event {
            Event::End(TagEnd::Heading(_)) => end = end.max(span.end),
            Event::End(TagEnd::Paragraph | TagEnd::Item)
                if span.end < complete.len() && complete[span.end..].contains('\n') =>
            {
                end = end.max(span.end);
            }
            _ => {}
        }
    }
    (end > 0).then_some(end)
}
