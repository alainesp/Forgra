use super::*;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, Default)]
pub(in crate::tui) struct Slots {
    pub receipts: Vec<(usize, Uuid)>,
    copied: HashSet<Uuid>,
    embedded: Vec<Embedded>,
    pub result: bool,
    pub live: bool,
    pub live_start: usize,
    pub embedded_only: bool,
    pub compact: bool,
    pub answer_end: Option<usize>,
    pub ask_answer: bool,
    pub revision: u64,
}

#[derive(Clone, Debug)]
struct Embedded {
    message: Option<String>,
    generation: Option<u64>,
    receipt_row: usize,
    dest: String,
    destination_hash: String,
    link: Option<String>,
    anchor: Option<usize>,
    span: Range<usize>,
    block: Range<usize>,
    after: usize,
    pub(super) labels: Vec<(usize, Range<usize>)>,
}

impl Slots {
    // The complete-copy path preserves raw Markdown without building a
    // document layout. Explicit embeds already carry their label in that text.
    pub fn copy_embeds(&mut self, body: &str) {
        if body.contains("forgra:image/") {
            for event in Parser::new_ext(body, pulldown_cmark::Options::ENABLE_TABLES) {
                if let Event::Start(Tag::Image { dest_url, .. }) = event
                    && let Some(id) = dest_url
                        .strip_prefix("forgra:image/")
                        .and_then(|s| s.parse::<Uuid>().ok())
                {
                    self.copied.insert(id);
                }
            }
        }
    }

    pub fn copy_labels(
        &self,
        scope: Scope,
        catalog: anyhow::Result<Catalog>,
        text: &mut Text<'static>,
    ) {
        let mut images = Images::new(ModelImages::Labels);
        images.catalogs.insert(
            self.index(scope.clone()),
            catalog
                .map(Arc::new)
                .map_err(|error| crate::log_redaction::redact_transcript_text(&error.to_string())),
        );
        let layout = images.project(self, scope, Rect::new(0, 0, u16::MAX, 1), text.lines.len());
        for (row, label, _, _) in layout.additions().rev() {
            if let Some(label) = label {
                text.lines.insert(row, Line::raw(label.to_owned()));
            }
        }
    }

    pub fn empty(&self) -> bool {
        self.receipts.is_empty() && self.embedded.is_empty() && !self.result && !self.ask_answer
    }
    pub fn collect(&mut self, documents: &[(usize, MarkdownPreviewText)]) {
        for document @ (base, doc) in documents {
            self.collect_message(
                std::slice::from_ref(document),
                None,
                None,
                base + doc.layout.len(),
            );
        }
    }
    pub fn collect_message(
        &mut self,
        documents: &[(usize, MarkdownPreviewText)],
        message: Option<&str>,
        generation: Option<u64>,
        receipt_row: usize,
    ) {
        for (base, doc) in documents {
            if !doc.source_lines.iter().any(|l| l.contains("![")) {
                continue;
            }
            let source = doc.source_lines.join("\n");
            let mut paragraph = None;
            let mut enclosing: Option<String> = None;
            let mut budget = image_history::MARKUP_BUDGET;
            for (event, span) in
                Parser::new_ext(&source, pulldown_cmark::Options::ENABLE_TABLES).into_offset_iter()
            {
                match event {
                    Event::Start(
                        Tag::Paragraph | Tag::Heading { .. } | Tag::Item | Tag::TableCell,
                    ) => paragraph = Some(span),
                    Event::Start(Tag::Link { dest_url, .. }) => {
                        enclosing = Some(dest_url.into_string())
                    }
                    Event::End(TagEnd::Link) => enclosing = None,
                    Event::Start(Tag::Image { dest_url, .. }) => {
                        let cost = enclosing
                            .as_ref()
                            .map_or(0, String::len)
                            .saturating_add(dest_url.len());
                        if cost > budget || self.embedded.len() >= image_history::MAX_REFERENCES {
                            break;
                        }
                        budget -= cost;
                        let block = paragraph
                            .clone()
                            .filter(|r| r.contains(&span.start))
                            .unwrap_or(span.clone());
                        let mut labels = vec![];
                        let mut after = *base;
                        for (i, row) in doc.layout.iter().enumerate() {
                            let mut x = 0;
                            for run in row {
                                let end = x + run.width();
                                if let Some(range) = &run.source {
                                    if range.start < block.end && range.end > block.start {
                                        after = *base + i + 1
                                    }
                                    if range.start < span.end && range.end > span.start && x < end {
                                        labels.push((*base + i, x..end));
                                    }
                                }
                                x = end;
                            }
                        }
                        if !labels.is_empty() {
                            // Streaming text after a completed block must not invalidate its history.
                            let mut revision = DefaultHasher::new();
                            self.revision.hash(&mut revision);
                            source[span.clone()].hash(&mut revision);
                            self.revision = revision.finish();
                            self.embedded.push(Embedded {
                                message: message.map(str::to_owned),
                                generation,
                                receipt_row,
                                destination_hash: crate::trust_store::sha256_hex(
                                    dest_url.as_bytes(),
                                ),
                                dest: dest_url.into_string(),
                                link: enclosing.clone(),
                                anchor: enclosing.as_deref().and_then(|d| doc.anchor_row(*base, d)),
                                span,
                                block,
                                after,
                                labels,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    pub fn map(&mut self, f: impl Fn(usize) -> usize) {
        self.live_start = f(self.live_start);
        for (row, _) in &mut self.receipts {
            *row = f(*row)
        }
        for item in &mut self.embedded {
            item.receipt_row = f(item.receipt_row);
            item.after = f(item.after);
            item.anchor = item.anchor.map(&f);
            for (row, _) in &mut item.labels {
                *row = f(*row)
            }
        }
        self.answer_end = self.answer_end.map(f);
    }
    pub(super) fn index(&self, scope: Scope) -> Index {
        let mut hash = DefaultHasher::new();
        self.revision.hash(&mut hash);
        self.live.hash(&mut hash);
        for (_, id) in &self.receipts {
            id.hash(&mut hash)
        }
        for item in &self.embedded {
            item.dest.hash(&mut hash);
            item.span.hash(&mut hash);
            item.block.hash(&mut hash);
            item.link.hash(&mut hash);
        }
        Index {
            scope,
            revision: hash.finish(),
        }
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum Action {
    Navigate(String, Option<usize>),
    Open(OriginalRef, Option<String>),
    Notice(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum LabelId {
    Receipt(Uuid),
    Embedded(usize),
}

#[derive(Clone, Debug)]
pub(super) struct Placement {
    id: LabelId,
    pub(super) at: usize,
    pub(super) labels: Vec<(usize, Range<usize>)>,
    pub(super) label: Option<String>,
    pub(super) action: Action,
    pub(super) key: Option<Preview>,
    pub(super) size: ratatui::layout::Size,
}
impl Placement {
    fn len(&self) -> usize {
        usize::from(self.label.is_some()) + usize::from(self.size.height)
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::tui) struct Layout {
    pub(super) stamp: Option<(Index, u64, Format)>,
    pub(super) placements: Vec<Placement>,
}
impl Layout {
    pub fn fresh(&self) -> bool {
        self.stamp.is_none()
    }
    pub fn current(&self, images: &Images, area: Rect) -> bool {
        self.stamp.as_ref().is_none_or(|(index, e, f)| {
            *e == images.epoch && *f == images.format(area) && images.catalogs.contains_key(index)
        })
    }
    pub fn same_document(&self, next: &Self, width: u16) -> bool {
        matches!((&self.stamp, &next.stamp),
            (Some((old, _, format)), Some((new, _, _))) if old == new && format.width == width)
    }
    pub fn map(&self, row: usize) -> usize {
        row + self
            .placements
            .iter()
            .take_while(|p| p.at <= row)
            .map(Placement::len)
            .sum::<usize>()
    }
    pub fn unmap(&self, mut row: usize) -> usize {
        for p in &self.placements {
            if p.at > row {
                break;
            }
            if row < p.at + p.len() {
                return p.at.saturating_sub(1);
            }
            row -= p.len();
        }
        row
    }
    pub fn additions(
        &self,
    ) -> impl DoubleEndedIterator<Item = (usize, Option<&str>, usize, LabelId)> {
        self.placements
            .iter()
            .filter(|p| p.len() > 0)
            .map(|p| (p.at, p.label.as_deref(), usize::from(p.size.height), p.id))
    }
    pub fn remap_ranges(&self, ranges: &mut [Range<usize>]) {
        for range in ranges {
            range.start = self.map(range.start);
            range.end = self.map(range.end.saturating_sub(1)) + 1;
        }
    }
    pub fn replace(
        &mut self,
        next: Self,
        text: &mut Text<'static>,
        rows: &mut WorkflowRows,
        headers: &mut [(usize, FoldId)],
        calls: &mut [Range<usize>],
        links: &mut [DocumentLink],
    ) {
        let map = |row| next.map(self.unmap(row));
        for (row, _) in rows.blocks.iter_mut().chain(headers) {
            *row = map(*row)
        }
        for call in calls {
            call.start = map(call.start);
            call.end = map(call.end.saturating_sub(1)) + 1;
        }
        for link in links {
            link.row = map(link.row);
            link.anchor_row = link.anchor_row.map(map);
        }
        for p in &self.placements {
            let at = p.at;
            text.lines.drain(at..at + p.len());
            if !rows.offsets.is_empty() {
                rows.offsets.drain(at..at + p.len());
            }
        }
        for (at, label, height, _) in next.additions().rev() {
            let lines = label
                .into_iter()
                .map(|s| Line::raw(s.to_owned()))
                .chain(std::iter::repeat_n(Line::default(), height));
            if !rows.offsets.is_empty() {
                let offset = rows.offsets[at.saturating_sub(1)];
                rows.offsets.splice(
                    at..at,
                    std::iter::repeat_n(offset, height + usize::from(label.is_some())),
                );
            }
            text.lines.splice(at..at, lines);
        }
        *self = next;
    }
}

impl Images {
    pub fn direct_offsets(&self, scope: &Scope) -> BTreeMap<Uuid, usize> {
        self.catalogs
            .iter()
            .filter(|(index, _)| &index.scope == scope)
            .filter_map(|(_, result)| result.as_ref().ok())
            .flat_map(|catalog| catalog.direct_offsets(scope))
            .collect()
    }

    // Short answers normally get only two rows. Measure cached metadata
    // before choosing the popup height so a generated image has room to fit.
    pub fn result_space(
        &self,
        area: Rect,
        task: Uuid,
        step: &str,
        sequence: Option<u32>,
        body: &SelectableTextBody,
    ) -> usize {
        let format = self.format(area);
        let scope = Scope::Step(task, step.to_owned(), sequence);
        let extra: usize = self
            .catalogs
            .iter()
            .filter(|(index, _)| index.scope == scope)
            .filter_map(|(_, catalog)| catalog.as_ref().ok())
            .flat_map(|catalog| catalog.entries.iter())
            .filter(|m| m.preferred && !(m.direct && m.inherited))
            .map(|m| {
                let rows = m
                    .dimensions
                    .filter(|_| m.preview)
                    .and_then(|d| format.fit(d))
                    .map_or(0, |f| usize::from(f.size.height));
                rows + usize::from(m.direct || !m.available || !m.preview)
            })
            .sum();
        // A one-line paragraph needs at least three body rows for even
        // one graphics row to fit under the 40% height limit.
        if format.mode != ModelImages::Labels
            && (extra == 1
                || (extra == 0
                    && body.row_count() < 3
                    && body
                        .documents
                        .iter()
                        .any(|(_, doc)| doc.source_lines.iter().any(|line| line.contains("![")))))
        {
            2
        } else {
            extra
        }
    }

    pub fn result(
        &mut self,
        body: &mut SelectableTextBody,
        area: Rect,
        task: Uuid,
        step: &str,
        sequence: Option<u32>,
        compact: bool,
    ) {
        let mut slots = Slots {
            result: true,
            compact,
            ..Default::default()
        };
        slots.collect(&body.documents);
        let next = self.project(
            &slots,
            Scope::Step(task, step.to_owned(), sequence),
            area,
            body.row_count(),
        );
        body.insert_images(next, area.width);
    }
    pub fn project(&mut self, slots: &Slots, scope: Scope, area: Rect, end: usize) -> Layout {
        if slots.empty() {
            return Layout::default();
        }
        let format = self.format(area);
        let index = slots.index(scope);
        let mut layout = Layout {
            stamp: Some((index.clone(), self.epoch, format)),
            placements: vec![],
        };
        let result = self.catalogs.get(&index);
        if result.is_none() {
            self.queue.request(Job::Index(index.clone()), true)
        }
        let catalog = result.and_then(|r| r.as_ref().ok());
        let mut seen = HashSet::new();
        let mut used = HashSet::new();
        let mut mentioned = HashSet::new();
        let mut receipts: HashMap<_, _> =
            slots.receipts.iter().map(|&(row, id)| (id, row)).collect();
        for (ordinal, item) in slots.embedded.iter().enumerate() {
            let explicit = item
                .dest
                .strip_prefix("forgra:image/")
                .and_then(|id| id.parse::<Uuid>().ok());
            let remote = url::Url::parse(&item.dest)
                .ok()
                .filter(|u| matches!(u.scheme(), "http" | "https"));
            let answer = slots.ask_answer && slots.answer_end == Some(item.receipt_row);
            let live = slots.live && item.receipt_row > slots.live_start;
            // Named streams keep receipts across revisions. Plain agent messages
            // own the consecutive receipts immediately following their text.
            let owns = |m: &image_history::Metadata| {
                slots.result
                    || (answer && m.ask_answer())
                    || receipts.get(&m.id).is_some_and(|row| {
                        item.message
                            .as_ref()
                            .map_or(*row == item.receipt_row, |key| key == &m.message)
                    })
            };
            let entry = catalog.and_then(|c| {
                c.entries
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        if let Some(id) = explicit {
                            return m.id == id && (owns(m) || receipts.contains_key(&id));
                        }
                        if !owns(m) || m.direct {
                            return false;
                        }
                        m.source == item.dest
                            || (m.inherited
                                && m.destination_hash
                                    .as_ref()
                                    .map_or(m.placement == item.span, |token| {
                                        token == &item.destination_hash
                                    }))
                    })
                    .min_by_key(|(order, m)| {
                        (
                            used.contains(&m.id),
                            m.link != item.link,
                            m.placement != item.span,
                            m.block.as_ref().is_none_or(|r| r.start != item.block.start),
                            receipts
                                .get(&m.id)
                                .map_or(usize::MAX, |row| row.abs_diff(item.after)),
                            // The final handoff follows commentary in provider order.
                            std::cmp::Reverse(if (slots.result || answer) && !m.inherited {
                                *order
                            } else {
                                0
                            }),
                        )
                    })
                    .map(|(_, m)| m)
            });
            let mut label = None;
            let mut duplicate = false;
            let mut original = None;
            let mut dimensions = None;
            let mut failure = None;
            if let Some(url) = &remote {
                label = Some(format!("[remote: {}]", url.host_str().unwrap_or_default()));
            } else if let Some(m) = entry {
                used.insert(m.id);
                if let Some(digest) = m.digest.as_deref() {
                    mentioned.insert((m.owner(), digest));
                    duplicate = (!slots.result && !m.preferred && !m.direct)
                        || !seen.insert((m.owner(), digest, item.link.as_deref()));
                }
                original = Some(m.original_ref());
                dimensions = m.dimensions;
                if !m.available {
                    failure = m.failure.clone()
                } else if !m.preview {
                    label = Some("[image too large to preview]".into());
                    duplicate = true
                }
            } else if let Some(Err(error)) = result {
                failure = Some(error.clone());
            } else if let Some(error) = catalog.and_then(|c| c.failure.as_ref()) {
                failure = Some(error.clone());
            } else if let Some(c) = catalog
                && explicit.is_none()
                && !c.entries.iter().any(owns)
                && !live
            {
                let extension =
                    Utf8Path::new(item.dest.split('#').next().unwrap_or_default()).extension();
                if extension.is_some_and(|ext| {
                    !matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp"
                    )
                }) {
                    failure = Some("Unsupported image format".into());
                } else {
                    original = c.legacy(&item.dest, item.generation, answer);
                    if original.is_some() {
                        label = Some("[current file]".into());
                    } else {
                        failure = Some("No matching image history".into());
                    }
                }
            } else if result.is_some() && !live {
                failure = Some("No matching image history".into());
            }
            let mut p = self.placement(
                format,
                item.after,
                LabelId::Embedded(ordinal),
                original,
                dimensions,
                label,
                failure,
                slots.compact || duplicate,
            );
            p.labels.clone_from(&item.labels);
            if let Some(link) = &item.link {
                p.action = Action::Navigate(link.clone(), item.anchor);
            } else if remote.is_some()
                || (explicit.is_none()
                    && matches!(&p.action, Action::Notice(reason) if reason == "Unsupported image format"))
            {
                p.action = Action::Navigate(item.dest.clone(), None);
            }
            if slots.compact {
                p.label = None
            }
            layout.placements.push(p);
        }
        if !slots.embedded_only
            && let Some(c) = catalog
        {
            for m in &c.entries {
                let event_row = receipts.remove(&m.id);
                if !m.direct || used.contains(&m.id) || slots.copied.contains(&m.id) {
                    continue;
                }
                let at = if slots.result {
                    if m.inherited {
                        continue;
                    }
                    end
                } else if m.ask_answer() && matches!(index.scope, Scope::Session(..)) {
                    if !slots.ask_answer {
                        continue;
                    }
                    let Some(after) = slots.answer_end else {
                        continue;
                    };
                    after
                } else {
                    if !m.preferred {
                        continue;
                    }
                    let Some(row) = event_row else {
                        continue;
                    };
                    row
                };
                if let Some(digest) = &m.digest
                    && !mentioned.insert((m.owner(), digest))
                {
                    continue;
                }
                let label = if m.available && !m.preview {
                    "[image too large to preview]".to_owned()
                } else if m.alt.is_empty() {
                    "[image]".to_owned()
                } else {
                    format!("[image: {}]", m.alt)
                };
                layout.placements.push(self.placement(
                    format,
                    at,
                    LabelId::Receipt(m.id),
                    Some(m.original_ref()),
                    m.dimensions,
                    Some(label),
                    m.failure.clone(),
                    !m.preview || slots.compact,
                ));
            }
        }
        // A failed turn has no metadata. Preserve its event positions without
        // repeating labels for other turns or intentionally suppressed images.
        if !slots.embedded_only {
            let error = result
                .and_then(|r| r.as_ref().err())
                .or_else(|| catalog?.failure.as_ref());
            for &(at, id) in &slots.receipts {
                if !receipts.contains_key(&id) || catalog.is_some_and(|c| c.known.contains(&id)) {
                    continue;
                }
                layout.placements.push(
                    self.placement(
                        format,
                        at,
                        LabelId::Receipt(id),
                        None,
                        None,
                        Some("[image]".into()),
                        error
                            .cloned()
                            .or_else(|| result.map(|_| "Missing image history".into())),
                        true,
                    ),
                );
            }
        }
        layout.placements.sort_by_key(|p| p.at);
        layout
    }

    #[allow(clippy::too_many_arguments)]
    fn placement(
        &self,
        format: Format,
        at: usize,
        id: LabelId,
        original: Option<OriginalRef>,
        mut dimensions: Option<(u32, u32)>,
        mut label: Option<String>,
        mut failure: Option<String>,
        compact: bool,
    ) -> Placement {
        let key = original
            .clone()
            .filter(|_| !compact && format.mode != ModelImages::Labels && failure.is_none())
            .map(|source| Preview { source, format });
        let mut expected = None;
        if let Some(k) = &key {
            if let Some((_, prepared)) = self.cache.items.get(k) {
                dimensions = Some(prepared.dimensions);
                if prepared.current_file {
                    label = Some("[current file]".into());
                    expected = Some(prepared.digest.clone())
                }
            }
            if let Some(error) = self.failures.get(k) {
                failure = Some(error.clone());
                // Keep the key while this layout is displayed. Otherwise the next
                // frame evicts the failure and retries the same bad original.
                dimensions = None;
            }
        }
        let action = if let Some(reason) = failure {
            label = Some(format!("[image unavailable: {reason}]"));
            Action::Notice(reason)
        } else if let Some(source) = original {
            if source.current_file()
                && format.mode != ModelImages::Labels
                && !compact
                && expected.is_none()
            {
                Action::Notice("Checking current file".into())
            } else {
                Action::Open(source, expected)
            }
        } else {
            Action::Notice("Image history is loading".into())
        };
        let size = key
            .as_ref()
            .and(dimensions)
            .and_then(|d| format.fit(d))
            .map(|f| f.size)
            .unwrap_or_default();
        if let Some(text) = &mut label {
            *text = text.chars().filter(|c| !c.is_control()).take(120).collect();
            while text.width() > usize::from(format.width) {
                text.pop();
            }
        }
        Placement {
            id,
            at,
            label,
            action,
            key,
            size,
            labels: vec![],
        }
    }
}
