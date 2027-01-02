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
    ordinary: bool,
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
        let mut budget = image_history::MARKUP_BUDGET;
        for (base, doc) in documents {
            // Use the renderer's link spans. They include bare file URLs,
            // reference definitions, Windows escaping and wrapped hints.
            let mut links = BTreeMap::new();
            for run in doc.layout.iter().flatten() {
                if let Some(link) = &run.link {
                    links.entry(link.range.start).or_insert(link);
                }
            }
            if !doc.source_lines.iter().any(|l| l.contains("!["))
                && !links
                    .values()
                    .any(|l| image_history::image_link(&l.destination))
            {
                continue;
            }
            let source = doc.source_lines.join("\n");
            let mut blocks = Vec::new();
            let mut enclosing = None;
            let mut candidates = Vec::new();
            let mut parser =
                Parser::new_ext(&source, markdown::markdown_options()).into_offset_iter();
            while let Some((event, span)) = parser.next() {
                match event {
                    Event::Start(
                        Tag::Paragraph | Tag::Heading { .. } | Tag::Item | Tag::TableCell,
                    ) => blocks.push(span),
                    Event::Start(Tag::Link { dest_url, .. }) => {
                        enclosing = Some((span.start, dest_url));
                    }
                    Event::End(TagEnd::Link) => enclosing = None,
                    Event::Start(Tag::Image {
                        dest_url,
                        link_type,
                        id,
                        ..
                    }) => {
                        let dest_url = markdown::windows_destination(
                            &source[span.clone()],
                            link_type,
                            &dest_url,
                            || Some(&source[parser.reference_definitions().get(&id)?.span.clone()]),
                        )
                        .map(Into::into)
                        .unwrap_or(dest_url);
                        let cost = enclosing
                            .as_ref()
                            .map_or(0, |(_, url)| url.len())
                            .saturating_add(dest_url.len());
                        if cost > budget
                            || self.embedded.len() + candidates.len()
                                >= image_history::MAX_REFERENCES
                        {
                            break;
                        }
                        budget -= cost;
                        let link = enclosing.as_ref().map(|(start, url)| {
                            // An image inside a link owns the placement. Keep
                            // the enclosing destination as its action.
                            links
                                .remove(start)
                                .map_or_else(|| url.to_string(), |l| l.destination.clone())
                        });
                        candidates.push((span, dest_url.into_string(), link, false));
                    }
                    _ => {}
                }
            }
            for link in links.into_values() {
                if !image_history::image_link(&link.destination) {
                    continue;
                }
                let cost = link.destination.len();
                if cost > budget
                    || self.embedded.len() + candidates.len() >= image_history::MAX_REFERENCES
                {
                    break;
                }
                budget -= cost;
                candidates.push((link.range.clone(), link.destination.clone(), None, true));
            }
            // Walk the wrapped runs once, even for a long list of pictures.
            // Nested items and paragraphs use the innermost containing block.
            candidates.sort_by_key(|(span, ..)| span.start);
            let block_for = |offset: usize| {
                blocks[..blocks.partition_point(|b| b.start <= offset)]
                    .iter()
                    .rev()
                    .find(|b| b.contains(&offset))
            };
            let mut ends = HashMap::new();
            let mut targets: Vec<Vec<(usize, Range<usize>)>> = vec![Vec::new(); candidates.len()];
            for (i, row) in doc.layout.iter().enumerate() {
                let mut x = 0;
                for run in row {
                    let end = x + run.width();
                    let linked = run.link.as_ref().map(|l| &l.range);
                    if let Some(range) = run.source.as_ref().or(linked) {
                        if let Some(block) = block_for(range.start) {
                            ends.insert(block.start, *base + i + 1);
                        }
                        let next =
                            candidates.partition_point(|(span, ..)| span.start <= range.start);
                        // Text before or after a linked thumbnail belongs to
                        // the same action. Check both neighboring spans.
                        let target = (next.saturating_sub(1)..=next).find(|&index| {
                            let Some((span, _, link, ordinary)) = candidates.get(index) else {
                                return false;
                            };
                            if *ordinary {
                                linked == Some(span)
                            } else {
                                span.contains(&range.start)
                                    || (link.is_some()
                                        && linked.is_some_and(|r| r.contains(&span.start)))
                            }
                        });
                        if let Some(index) = target.filter(|_| x < end) {
                            let labels = &mut targets[index];
                            if let Some((line, cols)) = labels.last_mut()
                                && *line == *base + i
                                && cols.end == x
                            {
                                cols.end = end;
                            } else {
                                labels.push((*base + i, x..end));
                            }
                        }
                    }
                    x = end;
                }
            }
            for ((span, dest, link, ordinary), labels) in candidates.into_iter().zip(targets) {
                let block = block_for(span.start).unwrap_or(&span).clone();
                let after = ends
                    .get(&block.start)
                    .copied()
                    .unwrap_or_else(|| labels.last().map_or(*base, |(row, _)| row + 1));
                if !labels.is_empty() {
                    let mut revision = DefaultHasher::new();
                    self.revision.hash(&mut revision);
                    source[span.clone()].hash(&mut revision);
                    self.revision = revision.finish();
                    self.embedded.push(Embedded {
                        message: message.map(str::to_owned),
                        generation,
                        receipt_row,
                        destination_hash: crate::hashing::sha256_hex(dest.as_bytes()),
                        dest,
                        ordinary,
                        anchor: link.as_deref().and_then(|d| doc.anchor_row(*base, d)),
                        link,
                        span,
                        block,
                        after,
                        labels,
                    });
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
            item.generation.hash(&mut hash);
            item.message.hash(&mut hash);
            item.span.hash(&mut hash);
            if !item.ordinary {
                item.block.hash(&mut hash);
            }
            item.link.hash(&mut hash);
        }
        Index {
            scope,
            revision: hash.finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct VisualDiagramTarget {
    pub(in crate::tui) row_start: usize,
    pub(in crate::tui) row_end: usize,
    pub(in crate::tui) source: OriginalRef,
    pub(in crate::tui) digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Placement {
    pub(super) id: LabelId,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    pub fn missing_catalog_only(&self, images: &Images, area: Rect) -> bool {
        self.stamp.as_ref().is_some_and(|(index, _, f)| {
            *f == images.format(area) && !images.catalogs.contains_key(index)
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
        // The first decode may have used a tiny popup. Fit the original
        // dimensions to the available area before choosing the next height.
        let mut slots = Slots::default();
        slots.collect(&body.documents);
        let catalog = self
            .catalogs
            .get(&slots.index(scope))
            .and_then(|c| c.as_ref().ok());
        let mut rows = extra;
        let mut current = HashMap::new();
        for item in &slots.embedded {
            if item.dest.starts_with("forgra:image/") {
                continue;
            }
            // Captured embeds already contribute their label or saved size.
            let label = usize::from(item.ordinary || extra == 0);
            rows += label;
            if format.mode != ModelImages::Labels {
                if let Some(source) =
                    catalog.and_then(|c| c.legacy(&item.dest, item.generation, false))
                {
                    current.entry(source).or_insert((0, label));
                } else {
                    rows += label;
                }
            }
        }
        if !current.is_empty() {
            // A source may have several cached sizes after a resize.
            for (key, (age, image)) in &self.cache.items {
                if let Some((latest, height)) = current.get_mut(&key.source)
                    && *age > *latest
                    && let Some(fit) = format.fit(image.dimensions)
                {
                    *latest = *age;
                    *height = usize::from(fit.size.height);
                }
            }
            rows += current.values().map(|(_, height)| height).sum::<usize>();
        }
        if rows > 0 && format.mode != ModelImages::Labels {
            rows.max(2)
        } else {
            rows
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
    /// Estimate extra vertical rows needed for inline Plan Visual Summary
    /// diagrams during dialog sizing without mutating cache or touching disk.
    pub fn plan_visual_extra_rows(
        &self,
        area: Rect,
        record: &crate::plan_visual_store::PlanVisualRecord,
    ) -> usize {
        let format = self.visual_summary_format(area);
        record
            .images
            .iter()
            .map(|slot| match slot {
                crate::plan_visual_store::PlanVisualImageSlot::Available(asset) => format
                    .fit((asset.width, asset.height))
                    .map_or(0, |fit| usize::from(fit.size.height)),
                crate::plan_visual_store::PlanVisualImageSlot::Unavailable { .. } => 1,
            })
            .sum()
    }

    /// Project Plan Visual Summary Markdown image embeds directly from the
    /// in-memory `PlanVisualRecord` without enqueueing any `Job::Index`
    /// filesystem scan. Strictly matches Markdown image embeds (`!ordinary`)
    /// against `record.images` in order, applying the taller visual-summary
    /// height budget and returning ordered targets for keyboard viewer launch.
    pub fn plan_visual(
        &mut self,
        body: &mut SelectableTextBody,
        area: Rect,
        base: &Utf8Path,
        record: &crate::plan_visual_store::PlanVisualRecord,
    ) -> Vec<VisualDiagramTarget> {
        use crate::plan_visual_store::PlanVisualImageSlot;

        let mut slots = Slots {
            result: true,
            embedded_only: true,
            ..Default::default()
        };
        slots.collect(&body.documents);
        let format = self.visual_summary_format(area);
        let index = slots.index(Scope::PlanVisual(record.id));
        let mut layout = Layout {
            stamp: Some((index, self.epoch, format)),
            placements: Vec::new(),
        };

        let mut embed_ordinal = 0usize;
        for (slot_ordinal, item) in slots.embedded.iter().enumerate() {
            if item.ordinary {
                continue;
            }
            let slot = record
                .images
                .get(embed_ordinal)
                .or_else(|| {
                    item.dest
                        .strip_prefix("plan-visual:unavailable/")
                        .and_then(|idx| idx.parse::<usize>().ok())
                        .and_then(|idx| record.images.get(idx))
                })
                .or_else(|| {
                    let normalized = item
                        .dest
                        .trim()
                        .strip_prefix("./")
                        .unwrap_or(item.dest.trim());
                    record.images.iter().find(|candidate| match candidate {
                        PlanVisualImageSlot::Available(asset) => {
                            asset.original_relative_path == normalized
                        }
                        PlanVisualImageSlot::Unavailable {
                            original_relative_path,
                            ..
                        } => original_relative_path == normalized,
                    })
                });
            embed_ordinal += 1;

            let placement = match slot {
                Some(PlanVisualImageSlot::Available(asset)) => {
                    let original =
                        OriginalRef::plan_visual(base, record.id, &asset.filename, &asset.digest);
                    let key = (format.mode != ModelImages::Labels).then(|| Preview {
                        source: original.clone(),
                        format,
                    });
                    if let Some(reason) = key.as_ref().and_then(|k| self.failures.get(k).cloned()) {
                        Placement {
                            id: LabelId::Embedded(slot_ordinal),
                            at: item.after,
                            labels: item.labels.clone(),
                            label: Some(clamp_label(
                                format!("[image unavailable: {reason}]"),
                                format.width,
                            )),
                            action: Action::Notice(reason),
                            key,
                            size: ratatui::layout::Size::default(),
                        }
                    } else {
                        let size = key
                            .as_ref()
                            .and_then(|_| format.fit((asset.width, asset.height)))
                            .map(|fit| fit.size)
                            .unwrap_or_default();
                        Placement {
                            id: LabelId::Embedded(slot_ordinal),
                            at: item.after,
                            labels: item.labels.clone(),
                            label: None,
                            action: Action::Open(original, Some(asset.digest.clone())),
                            key,
                            size,
                        }
                    }
                }
                Some(PlanVisualImageSlot::Unavailable { reason, .. }) => Placement {
                    id: LabelId::Embedded(slot_ordinal),
                    at: item.after,
                    labels: item.labels.clone(),
                    label: Some(clamp_label(
                        format!("[image unavailable: {reason}]"),
                        format.width,
                    )),
                    action: Action::Notice(reason.clone()),
                    key: None,
                    size: ratatui::layout::Size::default(),
                },
                None => Placement {
                    id: LabelId::Embedded(slot_ordinal),
                    at: item.after,
                    labels: item.labels.clone(),
                    label: Some(clamp_label(
                        "[image unavailable: missing asset]".into(),
                        format.width,
                    )),
                    action: Action::Notice("missing asset".into()),
                    key: None,
                    size: ratatui::layout::Size::default(),
                },
            };
            layout.placements.push(placement);
        }

        layout.placements.sort_by_key(|p| {
            let order = match p.id {
                LabelId::Embedded(i) => i,
                LabelId::Receipt(_) => usize::MAX,
            };
            (p.at, order)
        });

        let mut targets = Vec::new();
        let mut shift = 0usize;
        for p in &layout.placements {
            let mut row = p.at + shift;
            if p.label.is_some() {
                row += 1;
                shift += 1;
            }
            let height = usize::from(p.size.height);
            let img_start = row;
            let img_end = row + height;
            shift += height;
            if let Action::Open(source, Some(digest)) = &p.action {
                let first_label = p.labels.first().map(|(line, _)| layout.map(*line));
                let last_label = p.labels.last().map(|(line, _)| layout.map(*line) + 1);
                let row_start = first_label.map_or(img_start, |label_row| {
                    if height > 0 {
                        label_row.min(img_start)
                    } else {
                        label_row
                    }
                });
                let row_end = if height > 0 {
                    last_label.map_or(img_end, |label_end| label_end.max(img_end))
                } else {
                    last_label.unwrap_or(row_start + 1)
                };
                targets.push(VisualDiagramTarget {
                    row_start,
                    row_end,
                    source: source.clone(),
                    digest: digest.clone(),
                });
            }
        }

        body.insert_images(layout, area.width);
        targets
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
        // Equivalent spellings (a path, a file URL, a reference definition)
        // must share the displayed preview's digest on activation. Prefer an
        // explicit embed, but never merge different replies or turns.
        let mut previews = HashMap::new();
        let mut saved_previews = HashMap::new();
        let mut downloads = HashSet::new();
        let items = slots.embedded.iter().enumerate();
        let embeds = items.clone().filter(|(_, item)| !item.ordinary);
        let links = items.filter(|(_, item)| item.ordinary);
        for (ordinal, item) in embeds.chain(links) {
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
            let path = markdown::navigation::resolve::image_path(&item.dest).ok();
            let preview = path.as_ref().map_or(ordinal, |path| {
                let row = (!slots.result).then_some(item.receipt_row);
                *previews
                    .entry((item.generation, row, path.clone()))
                    .or_insert(ordinal)
            });
            let path = path.as_deref();
            let dest = &slots.embedded[preview].dest;
            let current = catalog.and_then(|c| c.legacy(dest, item.generation, answer));
            let external = current
                .as_ref()
                .is_some_and(|source| path.is_some_and(|p| source.external(p)));
            let unsupported = path.is_some_and(|p| !image_history::supported(p));
            if item.ordinary && unsupported && current.is_some() && !external {
                // Unsupported formats inside the workspace retain ordinary
                // Ctrl+click navigation and never acquire a plain-click target.
                continue;
            }
            let entry = catalog.and_then(|c| {
                if item.ordinary {
                    return c.generation(current.as_ref()?, path?);
                }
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
            let mut duplicate = item.ordinary && preview != ordinal;
            let mut original = None;
            let mut saved_digest = None;
            let mut dimensions = None;
            let mut failure = None;
            if let Some(url) = &remote {
                label = Some(format!("[remote: {}]", url.host_str().unwrap_or_default()));
            } else if let Some(m) =
                entry.filter(|m| m.available || !external || m.inherited || explicit.is_some())
            {
                used.insert(m.id);
                if let Some(digest) = m.digest.as_deref() {
                    if !item.ordinary
                        && m.preview
                        && !slots.compact
                        && format.mode != ModelImages::Labels
                    {
                        saved_previews.insert(ordinal, digest);
                    }
                    // A full result can omit a preferred embed from earlier
                    // commentary. Deduplicate against what it actually shows.
                    let first = mentioned.insert((m.owner(), digest));
                    duplicate |= (item.ordinary && !first)
                        || (!slots.result && !m.preferred && (item.ordinary || !m.direct))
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
                && (item.ordinary || external || (!live && !c.entries.iter().any(owns)))
            {
                if unsupported {
                    failure = Some("Unsupported image format".into());
                } else if let Some(source) = current {
                    original = Some(source);
                    label = Some("[current file]".into());
                    if item.ordinary
                        && let Some(&digest) = saved_previews.get(&preview)
                    {
                        // Keep one current-file check even when the saved
                        // embed supplies the only visible preview.
                        saved_digest = Some(digest);
                        duplicate = !downloads.insert(preview);
                        label = None;
                    }
                } else {
                    failure = Some("No matching image history".into());
                }
            } else if result.is_some() && !live {
                failure = Some("No matching image history".into());
            }
            let mut p = self.placement(
                format,
                item.after,
                LabelId::Embedded(ordinal),
                original,
                saved_digest,
                dimensions,
                label,
                failure,
                slots.compact || duplicate,
            );
            p.labels.clone_from(&item.labels);
            if let Some(link) = &item.link {
                // The enclosing destination wins. A thumbnail can link to a
                // full-size local image outside ordinary file navigation.
                if let Ok(target) = markdown::navigation::resolve::image_path(link)
                    && image_history::supported(&target)
                {
                    if path != Some(target.as_path()) {
                        p.action = if let Some(c) = catalog
                            && c.failure.is_none()
                            && let Some(source) = c.legacy(link, item.generation, answer)
                        {
                            let original = c
                                .generation(&source, &target)
                                .map_or(source, image_history::Metadata::original_ref);
                            Action::Open(original, None)
                        } else {
                            Action::Notice("Missing image history".into())
                        };
                    }
                } else {
                    p.action = Action::Navigate(link.clone(), item.anchor);
                }
            } else if remote.is_some() || (!external && unsupported && entry.is_none()) {
                p.action = Action::Navigate(item.dest.clone(), None);
            }
            if slots.compact || (item.ordinary && duplicate) {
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
                    None,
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
        // Restore source order for links and embeds sharing a paragraph.
        layout.placements.sort_by_key(|p| {
            let order = match p.id {
                LabelId::Embedded(i) => i,
                LabelId::Receipt(_) => usize::MAX,
            };
            (p.at, order)
        });
        layout
    }

    #[allow(clippy::too_many_arguments)]
    fn placement(
        &self,
        format: Format,
        at: usize,
        id: LabelId,
        original: Option<OriginalRef>,
        saved_digest: Option<&str>,
        mut dimensions: Option<(u32, u32)>,
        mut label: Option<String>,
        mut failure: Option<String>,
        compact: bool,
    ) -> Placement {
        let key = original
            .clone()
            .filter(|_| format.mode != ModelImages::Labels && failure.is_none())
            .map(|source| Preview { source, format });
        let mut expected = saved_digest.map(str::to_owned);
        if let Some(k) = &key {
            if let Some((_, prepared)) = self.cache.items.get(k) {
                dimensions = Some(prepared.dimensions);
                if saved_digest == Some(&prepared.digest) {
                    dimensions = None;
                } else if prepared.current_file {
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
            // A current file can be restored while the view stays open.
            // The viewer worker rechecks it on an explicit click.
            match original {
                Some(source) if source.current_file() => Action::Open(source, expected),
                _ => Action::Notice(reason),
            }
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
        let key = key.filter(|_| !compact);
        let size = key
            .as_ref()
            .and(dimensions)
            .and_then(|d| format.fit(d))
            .map(|f| f.size)
            .unwrap_or_default();
        if let Some(text) = &mut label {
            *text = clamp_label(std::mem::take(text), format.width);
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

fn clamp_label(raw: String, width: u16) -> String {
    let mut text: String = raw.chars().filter(|c| !c.is_control()).take(120).collect();
    while text.width() > usize::from(width) {
        text.pop();
    }
    text
}
