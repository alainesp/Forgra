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

const PLAN_VISUAL_MIN_COL_WIDTH: u16 = 32;
const PLAN_VISUAL_COL_GAP: u16 = 2;
const PLAN_VISUAL_MAX_COLS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct VisualBand {
    /// Base document row range replaced by `rows` (`start == end` for pure insertion).
    pub(in crate::tui) replace: Range<usize>,
    /// Rendered rows spliced in place of `replace` (blank image rows, styled caption rows,
    /// full-width unavailable rows, and inter-row blank spacers).
    pub(in crate::tui) rows: Vec<VisualBandRow>,
    /// Image placements positioned relative to band start (`band_start + row_offset`, `area.x + x_offset`).
    pub(super) images: Vec<VisualBandImage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct VisualBandRow {
    pub(in crate::tui) line: Line<'static>,
    /// Present for caption or unavailable-notice text rows (so mouse drag copies caption text).
    pub(in crate::tui) copyable_id: Option<LabelId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VisualBandImage {
    pub(super) id: LabelId,
    pub(super) row_offset: usize,
    pub(super) x_offset: u16,
    pub(super) size: ratatui::layout::Size,
    pub(super) key: Option<Preview>,
    pub(super) action: Action,
    pub(super) label_hits: Vec<(usize, Range<usize>)>,
    pub(super) caption_hits: Vec<(usize, Range<usize>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) struct Layout {
    pub(super) stamp: Option<(Index, u64, Format)>,
    pub(super) placements: Vec<Placement>,
    pub(in crate::tui) visual_bands: Vec<VisualBand>,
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
    pub fn same_layout(&self, other: &Self) -> bool {
        self.additions().eq(other.additions()) && self.visual_bands == other.visual_bands
    }
    pub fn map(&self, row: usize) -> usize {
        if !self.visual_bands.is_empty() {
            let mut shift: isize = 0;
            for band in &self.visual_bands {
                if row < band.replace.start {
                    break;
                }
                if row < band.replace.end {
                    return (band.replace.start as isize + shift).max(0) as usize;
                }
                shift += band.rows.len() as isize - band.replace.len() as isize;
            }
            return (row as isize + shift).max(0) as usize;
        }
        row + self
            .placements
            .iter()
            .take_while(|p| p.at <= row)
            .map(Placement::len)
            .sum::<usize>()
    }
    pub fn unmap(&self, mut row: usize) -> usize {
        if !self.visual_bands.is_empty() {
            let mut shift: isize = 0;
            for band in &self.visual_bands {
                let start = (band.replace.start as isize + shift).max(0) as usize;
                let end = start + band.rows.len();
                if row < start {
                    return (row as isize - shift).max(0) as usize;
                }
                if row < end {
                    return if band.replace.is_empty() {
                        band.replace.start.saturating_sub(1)
                    } else {
                        band.replace.start
                    };
                }
                shift += band.rows.len() as isize - band.replace.len() as isize;
            }
            return (row as isize - shift).max(0) as usize;
        }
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
    fn explain_visual_failure_entry(
        &self,
        area: Rect,
        base: &Utf8Path,
        visual_id: Uuid,
        asset: &crate::explain_visual_store::ExplainDiagramAsset,
    ) -> Option<(Preview, String)> {
        let format = self.visual_summary_format(area);
        if format.mode == ModelImages::Labels {
            return None;
        }
        let source = OriginalRef::explain_visual(base, visual_id, &asset.filename, &asset.digest);
        let key = Preview {
            source: source.clone(),
            format,
        };
        if let Some(reason) = self.failures.get(&key) {
            return Some((key, reason.clone()));
        }
        // Source-level decode/containment failures for content-addressed Explain
        // diagrams apply regardless of viewport dimensions, avoiding layout
        // oscillation and redundant doomed decodes during dialog sizing/resize.
        self.failures
            .iter()
            .find(|(k, _)| {
                k.source == source
                    && k.format.width > 0
                    && k.format.height > 0
                    && k.format.mode != ModelImages::Labels
            })
            .map(|(k, reason)| (k.clone(), reason.clone()))
    }

    /// Pure in-memory lookup of a cached decode failure for an Explain Visual
    /// diagram at `area` (zero disk I/O).
    pub fn explain_visual_failure(
        &self,
        area: Rect,
        base: &Utf8Path,
        visual_id: Uuid,
        asset: &crate::explain_visual_store::ExplainDiagramAsset,
    ) -> Option<String> {
        self.explain_visual_failure_entry(area, base, visual_id, asset)
            .map(|(_, reason)| reason)
    }

    /// Single source of truth for the clickable `[image: ...]` label rendered
    /// and hit-registered for Question Explain diagrams in `Labels` mode.
    pub fn explain_visual_labels_mode_text(
        asset: &crate::explain_visual_store::ExplainDiagramAsset,
        width: u16,
    ) -> String {
        let display = if !asset.caption.is_empty() {
            asset.caption.as_str()
        } else {
            asset
                .original_relative_path
                .rsplit('/')
                .next()
                .unwrap_or(&asset.filename)
        };
        clamp_label(format!("[image: {display}]"), width)
    }

    /// Single source of truth for the `[image unavailable: ...]` label rendered
    /// and hit-registered when an Explain diagram fails to decode.
    pub fn explain_visual_failure_label(reason: &str, width: u16) -> String {
        clamp_label(format!("[image unavailable: {reason}]"), width)
    }

    /// Pure in-memory check whether the Explain Visual diagram preview is
    /// already decoded and cached for `area` (zero disk I/O).
    pub fn explain_visual_preview_cached(
        &self,
        area: Rect,
        base: &Utf8Path,
        visual_id: Uuid,
        asset: &crate::explain_visual_store::ExplainDiagramAsset,
    ) -> bool {
        let format = self.visual_summary_format(area);
        if format.mode == ModelImages::Labels {
            return false;
        }
        let key = Preview {
            source: OriginalRef::explain_visual(base, visual_id, &asset.filename, &asset.digest),
            format,
        };
        self.cache.items.contains_key(&key)
    }

    /// Compute the rendered row height for a single Question Explain diagram
    /// without mutating cache or touching disk.
    pub fn explain_visual_diagram_rows(
        &self,
        area: Rect,
        base: Option<&Utf8Path>,
        visual_id: Option<Uuid>,
        diagram: &crate::explain_visual_store::ExplainDiagramSlot,
    ) -> usize {
        use crate::explain_visual_store::ExplainDiagramSlot;
        match diagram {
            ExplainDiagramSlot::Available(asset) => {
                let format = self.visual_summary_format(area);
                if format.mode == ModelImages::Labels {
                    return 1;
                }
                if let (Some(base), Some(visual_id)) = (base, visual_id)
                    && self
                        .explain_visual_failure(area, base, visual_id, asset)
                        .is_some()
                {
                    return 1;
                }
                format
                    .fit((asset.width, asset.height))
                    .map_or(0, |fit| usize::from(fit.size.height))
            }
            ExplainDiagramSlot::Unavailable { reason, .. } => usize::from(!reason.is_empty()),
        }
    }

    /// Build a zero-I/O `Projection` for a single Question Explain diagram
    /// placed at row `0` of the unified scrollable explanation region.
    /// Returns `(projection, open_target, label_text)`.
    pub fn explain_visual_projection(
        &self,
        area: Rect,
        base: &Utf8Path,
        visual_id: Uuid,
        diagram: &crate::explain_visual_store::ExplainDiagramSlot,
        label_rows: Vec<(usize, Range<usize>)>,
    ) -> (Layout, Option<(OriginalRef, String)>, Option<String>) {
        use crate::explain_visual_store::ExplainDiagramSlot;
        let format = self.visual_summary_format(area);
        let index = Index {
            scope: Scope::ExplainVisual(visual_id),
            revision: 0,
        };
        match diagram {
            ExplainDiagramSlot::Available(asset) => {
                let original =
                    OriginalRef::explain_visual(base, visual_id, &asset.filename, &asset.digest);
                let open_target = (original.clone(), asset.digest.clone());
                if format.mode == ModelImages::Labels {
                    let label = Self::explain_visual_labels_mode_text(asset, format.width);
                    let placement = Placement {
                        id: LabelId::Embedded(0),
                        at: 0,
                        labels: Vec::new(),
                        label: Some(label.clone()),
                        action: Action::Open(original, Some(asset.digest.clone())),
                        key: None,
                        size: ratatui::layout::Size::default(),
                    };
                    let layout = Layout {
                        stamp: Some((index, self.epoch, format)),
                        placements: vec![placement],
                        visual_bands: Vec::new(),
                    };
                    return (layout, Some(open_target), Some(label));
                }
                if let Some((failed_key, reason)) =
                    self.explain_visual_failure_entry(area, base, visual_id, asset)
                {
                    let label = Self::explain_visual_failure_label(&reason, format.width);
                    let placement = Placement {
                        id: LabelId::Embedded(0),
                        at: 0,
                        labels: Vec::new(),
                        label: Some(label.clone()),
                        action: Action::Notice(reason),
                        // Retain the exact recorded failure key so `paint_inner`
                        // keeps it wanted without enqueueing a new doomed decode.
                        key: Some(failed_key),
                        size: ratatui::layout::Size::default(),
                    };
                    let layout = Layout {
                        stamp: Some((index, self.epoch, format)),
                        placements: vec![placement],
                        visual_bands: Vec::new(),
                    };
                    return (layout, None, Some(label));
                }
                let key = Preview {
                    source: original.clone(),
                    format,
                };
                let size = format
                    .fit((asset.width, asset.height))
                    .map(|fit| fit.size)
                    .unwrap_or_default();
                let placement = Placement {
                    id: LabelId::Embedded(0),
                    at: 0,
                    labels: label_rows,
                    label: None,
                    action: Action::Open(original, Some(asset.digest.clone())),
                    key: Some(key),
                    size,
                };
                let layout = Layout {
                    stamp: Some((index, self.epoch, format)),
                    placements: vec![placement],
                    visual_bands: Vec::new(),
                };
                (layout, Some(open_target), None)
            }
            ExplainDiagramSlot::Unavailable { reason, .. } => {
                let notice =
                    (!reason.is_empty()).then(|| format!("[diagram unavailable: {reason}]"));
                (Layout::default(), None, notice)
            }
        }
    }

    /// Return the minimum outer dialog width (including 4-col frame/padding)
    /// needed to keep the widest consecutive available diagram run side-by-side
    /// when the terminal permits `wide_inner_width`, or `None` if no
    /// consecutive multi-column run fits. Strictly read-only and disk-free.
    pub fn plan_visual_wide_min_width(
        &self,
        wide_inner_width: u16,
        base: &Utf8Path,
        record: &crate::plan_visual_store::PlanVisualRecord,
    ) -> Option<u16> {
        use crate::plan_visual_store::PlanVisualImageSlot;

        if self.mode == ModelImages::Labels {
            return None;
        }
        let max_cols = plan_visual_max_cols(wide_inner_width);
        if max_cols < 2 {
            return None;
        }
        let base_format = self.visual_summary_format(Rect::new(0, 0, wide_inner_width, 1));
        let parsed = classify_plan_visual_embeds(&record.markdown);
        let mut current_run_id: Option<usize> = None;
        let mut contiguous_available: usize = 0;
        let mut best_run: usize = 0;
        for (embed_ordinal, embed) in parsed.iter().enumerate() {
            let Some((_, run_id)) = &embed.standalone else {
                current_run_id = None;
                contiguous_available = 0;
                continue;
            };
            if current_run_id != Some(*run_id) {
                current_run_id = Some(*run_id);
                contiguous_available = 0;
            }
            let available = matches!(
                resolve_plan_visual_slot(record, embed_ordinal, &embed.dest),
                Some(PlanVisualImageSlot::Available(asset))
                    if self
                        .plan_visual_failure(
                            &OriginalRef::plan_visual(
                                base,
                                record.id,
                                &asset.filename,
                                &asset.digest,
                            ),
                            base_format,
                        )
                        .is_none()
            );
            if available {
                contiguous_available += 1;
                best_run = best_run.max(contiguous_available);
            } else {
                contiguous_available = 0;
            }
        }
        let desired_cols = best_run.min(max_cols);
        if desired_cols < 2 {
            return None;
        }
        let inner = desired_cols as u16 * PLAN_VISUAL_MIN_COL_WIDTH
            + (desired_cols as u16 - 1) * PLAN_VISUAL_COL_GAP;
        Some(inner.saturating_add(4))
    }

    /// Apply a read-only Plan Visual Summary image layout preview onto `body`
    /// for exact dialog sizing and scroll-progress measurement without mutating
    /// cache or touching disk.
    pub fn apply_plan_visual_preview(
        &self,
        body: &mut SelectableTextBody,
        area: Rect,
        base: &Utf8Path,
        record: &crate::plan_visual_store::PlanVisualRecord,
        palette: ThemePalette,
    ) {
        let (layout, _) = self.build_plan_visual_layout(body, area, base, record, palette);
        body.insert_images(layout, area.width);
    }

    /// Project Plan Visual Summary Markdown image embeds directly from the
    /// in-memory `PlanVisualRecord` without enqueueing any `Job::Index`
    /// filesystem scan. In `Auto`/`Blocks` modes, consecutive standalone
    /// diagrams pack side-by-side (up to 3 columns per row when each column has
    /// `>= 32` cells) with clean muted captions rendered directly below each
    /// image. In `Labels` mode, clickable `[image: ...]` labels are preserved.
    pub fn plan_visual(
        &mut self,
        body: &mut SelectableTextBody,
        area: Rect,
        base: &Utf8Path,
        record: &crate::plan_visual_store::PlanVisualRecord,
        palette: ThemePalette,
    ) -> Vec<VisualDiagramTarget> {
        let (layout, targets) = self.build_plan_visual_layout(body, area, base, record, palette);
        body.insert_images(layout, area.width);
        targets
    }

    fn plan_visual_failure(
        &self,
        source: &OriginalRef,
        base_format: Format,
    ) -> Option<(Preview, String)> {
        self.failures
            .iter()
            .find(|(key, _)| {
                &key.source == source
                    && key.format.mode == base_format.mode
                    && key.format.native == base_format.native
                    && key.format.ascii == base_format.ascii
                    && key.format.cell == base_format.cell
                    && key.format.fit_mode == base_format.fit_mode
            })
            .map(|(key, reason)| (key.clone(), reason.clone()))
    }

    fn build_plan_visual_layout(
        &self,
        body: &SelectableTextBody,
        area: Rect,
        base: &Utf8Path,
        record: &crate::plan_visual_store::PlanVisualRecord,
        palette: ThemePalette,
    ) -> (Layout, Vec<VisualDiagramTarget>) {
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
            visual_bands: Vec::new(),
        };

        if format.mode == ModelImages::Labels {
            let targets =
                build_plan_visual_labels_layout(&mut layout, &slots, base, record, format);
            return (layout, targets);
        }

        // `Auto` and `Blocks` modes: group strictly consecutive standalone
        // image embeds into side-by-side rows with clean captions placed
        // directly below each image.
        let doc_source = body
            .documents
            .first()
            .map(|(_, doc)| doc.source_lines.join("\n"));
        let standalone_by_span: HashMap<Range<usize>, (Range<usize>, usize)> = doc_source
            .as_deref()
            .map(classify_plan_visual_embeds)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|embed| embed.standalone.map(|st| (embed.span, st)))
            .collect();

        enum ResolvedItem<'a> {
            Available {
                slot_ordinal: usize,
                asset: &'a crate::plan_visual_store::PlanVisualImageAsset,
                original: OriginalRef,
                label_hits: Vec<(usize, Range<usize>)>,
            },
            Unavailable {
                slot_ordinal: usize,
                reason: String,
                failed_key: Option<Preview>,
                label_hits: Vec<(usize, Range<usize>)>,
            },
        }

        struct EmbedEntry<'a> {
            standalone: Option<(Range<usize>, usize)>,
            first_label_row: usize,
            after: usize,
            resolved: ResolvedItem<'a>,
        }

        let mut entries: Vec<EmbedEntry<'_>> = Vec::new();
        let mut embed_ordinal = 0usize;
        for (slot_ordinal, item) in slots.embedded.iter().enumerate() {
            if item.ordinary {
                continue;
            }
            let slot = resolve_plan_visual_slot(record, embed_ordinal, &item.dest);
            embed_ordinal += 1;
            let standalone = standalone_by_span.get(&item.span).cloned();
            let first_label_row = item
                .labels
                .first()
                .map_or(item.after, |(row, _)| *row)
                .min(body.rows.len());
            let after = item.after.min(body.rows.len());
            let label_hits = if standalone.is_some() {
                Vec::new()
            } else {
                item.labels.clone()
            };
            let resolved = match slot {
                Some(PlanVisualImageSlot::Available(asset)) => {
                    let original =
                        OriginalRef::plan_visual(base, record.id, &asset.filename, &asset.digest);
                    if let Some((failed_key, reason)) = self.plan_visual_failure(&original, format)
                    {
                        ResolvedItem::Unavailable {
                            slot_ordinal,
                            reason,
                            failed_key: Some(failed_key),
                            label_hits,
                        }
                    } else {
                        ResolvedItem::Available {
                            slot_ordinal,
                            asset,
                            original,
                            label_hits,
                        }
                    }
                }
                Some(PlanVisualImageSlot::Unavailable { reason, .. }) => {
                    ResolvedItem::Unavailable {
                        slot_ordinal,
                        reason: reason.clone(),
                        failed_key: None,
                        label_hits,
                    }
                }
                None => ResolvedItem::Unavailable {
                    slot_ordinal,
                    reason: "missing asset".into(),
                    failed_key: None,
                    label_hits,
                },
            };
            entries.push(EmbedEntry {
                standalone,
                first_label_row,
                after,
                resolved,
            });
        }

        let max_cols = plan_visual_max_cols(area.width);
        let mut idx = 0usize;
        while idx < entries.len() {
            if let Some((ref first_para, first_run_id)) = entries[idx].standalone {
                let mut end = idx + 1;
                let mut prev_para = first_para;
                let mut prev_after = entries[idx].after;
                while end < entries.len() {
                    let Some((ref next_para, next_run_id)) = entries[end].standalone else {
                        break;
                    };
                    if next_run_id != first_run_id {
                        break;
                    }
                    let same_para = next_para == prev_para;
                    let gap_blank = if prev_after <= entries[end].first_label_row {
                        body.rows[prev_after..entries[end].first_label_row]
                            .iter()
                            .all(|row| row.text.trim().is_empty())
                    } else {
                        false
                    };
                    if !same_para && !gap_blank {
                        break;
                    }
                    prev_para = next_para;
                    prev_after = prev_after.max(entries[end].after);
                    end += 1;
                }
                let run = &entries[idx..end];
                let replace_start = run
                    .iter()
                    .map(|e| e.first_label_row)
                    .min()
                    .unwrap_or(0)
                    .min(body.rows.len());
                let replace_end = run
                    .iter()
                    .map(|e| e.after)
                    .max()
                    .unwrap_or(replace_start)
                    .max(replace_start)
                    .min(body.rows.len());

                let mut band_rows = Vec::new();
                let mut band_images = Vec::new();
                let mut pos = 0usize;
                while pos < run.len() {
                    match &run[pos].resolved {
                        ResolvedItem::Unavailable {
                            slot_ordinal,
                            reason,
                            failed_key,
                            label_hits,
                        } => {
                            if !band_rows.is_empty() {
                                band_rows.push(VisualBandRow {
                                    line: Line::default(),
                                    copyable_id: None,
                                });
                            }
                            append_visual_band_unavailable(
                                &mut band_rows,
                                &mut band_images,
                                *slot_ordinal,
                                reason,
                                failed_key.clone(),
                                label_hits.clone(),
                                format.width,
                                palette,
                            );
                            pos += 1;
                        }
                        ResolvedItem::Available { .. } => {
                            let sub_start = pos;
                            while pos < run.len()
                                && matches!(run[pos].resolved, ResolvedItem::Available { .. })
                            {
                                pos += 1;
                            }
                            let sub = &run[sub_start..pos];
                            let mut chunk_start = 0usize;
                            while chunk_start < sub.len() {
                                let remaining = sub.len() - chunk_start;
                                let cols = remaining.min(max_cols).max(1);
                                let chunk = &sub[chunk_start..chunk_start + cols];
                                if !band_rows.is_empty() {
                                    band_rows.push(VisualBandRow {
                                        line: Line::default(),
                                        copyable_id: None,
                                    });
                                }
                                append_visual_band_image_row(
                                    &mut band_rows,
                                    &mut band_images,
                                    chunk
                                        .iter()
                                        .map(|e| match &e.resolved {
                                            ResolvedItem::Available {
                                                slot_ordinal,
                                                asset,
                                                original,
                                                label_hits,
                                            } => VisualBandRowItem {
                                                slot_ordinal: *slot_ordinal,
                                                asset,
                                                original,
                                                label_hits,
                                            },
                                            ResolvedItem::Unavailable { .. } => unreachable!(),
                                        })
                                        .collect(),
                                    area,
                                    format,
                                    palette,
                                );
                                chunk_start += cols;
                            }
                        }
                    }
                }
                layout.visual_bands.push(VisualBand {
                    replace: replace_start..replace_end,
                    rows: band_rows,
                    images: band_images,
                });
                idx = end;
            } else {
                // Inline-in-prose embed (paragraph with prose, list, blockquote, or table):
                // emit a pure insertion band right after its enclosing block without
                // removing the surrounding prose line.
                let entry = &entries[idx];
                let mut band_rows = Vec::new();
                let mut band_images = Vec::new();
                match &entry.resolved {
                    ResolvedItem::Unavailable {
                        slot_ordinal,
                        reason,
                        failed_key,
                        label_hits,
                    } => {
                        append_visual_band_unavailable(
                            &mut band_rows,
                            &mut band_images,
                            *slot_ordinal,
                            reason,
                            failed_key.clone(),
                            label_hits.clone(),
                            format.width,
                            palette,
                        );
                    }
                    ResolvedItem::Available {
                        slot_ordinal,
                        asset,
                        original,
                        label_hits,
                    } => {
                        append_visual_band_image_row(
                            &mut band_rows,
                            &mut band_images,
                            vec![VisualBandRowItem {
                                slot_ordinal: *slot_ordinal,
                                asset,
                                original,
                                label_hits,
                            }],
                            area,
                            format,
                            palette,
                        );
                    }
                }
                layout.visual_bands.push(VisualBand {
                    replace: entry.after..entry.after,
                    rows: band_rows,
                    images: band_images,
                });
                idx += 1;
            }
        }

        normalize_visual_bands(&mut layout.visual_bands);
        let targets = plan_visual_band_targets(&layout.visual_bands);
        (layout, targets)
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
            visual_bands: vec![],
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

struct ParsedPlanVisualEmbed {
    span: Range<usize>,
    dest: String,
    standalone: Option<(Range<usize>, usize)>,
}

fn classify_plan_visual_embeds(source: &str) -> Vec<ParsedPlanVisualEmbed> {
    struct TopParagraph {
        span: Range<usize>,
        only_images: bool,
        embed_indices: Vec<usize>,
    }

    let mut embeds: Vec<ParsedPlanVisualEmbed> = Vec::new();
    let mut container_depth: usize = 0;
    let mut image_depth: usize = 0;
    let mut top_para: Option<TopParagraph> = None;
    let mut current_run: Option<usize> = None;
    let mut next_run_id: usize = 0;

    let mut parser = Parser::new_ext(source, markdown::markdown_options()).into_offset_iter();
    while let Some((event, span)) = parser.next() {
        match event {
            Event::Start(
                Tag::List(_)
                | Tag::Item
                | Tag::BlockQuote(_)
                | Tag::Table(_)
                | Tag::TableHead
                | Tag::TableRow
                | Tag::TableCell
                | Tag::FootnoteDefinition(_)
                | Tag::DefinitionList
                | Tag::DefinitionListTitle
                | Tag::DefinitionListDefinition,
            ) => {
                container_depth += 1;
                current_run = None;
            }
            Event::End(
                TagEnd::List(_)
                | TagEnd::Item
                | TagEnd::BlockQuote(_)
                | TagEnd::Table
                | TagEnd::TableHead
                | TagEnd::TableRow
                | TagEnd::TableCell
                | TagEnd::FootnoteDefinition
                | TagEnd::DefinitionList
                | TagEnd::DefinitionListTitle
                | TagEnd::DefinitionListDefinition,
            ) => {
                container_depth = container_depth.saturating_sub(1);
                current_run = None;
            }
            Event::Start(Tag::Paragraph) if container_depth == 0 => {
                top_para = Some(TopParagraph {
                    span,
                    only_images: true,
                    embed_indices: Vec::new(),
                });
            }
            Event::End(TagEnd::Paragraph) if container_depth == 0 => {
                if let Some(para) = top_para.take() {
                    if para.only_images && !para.embed_indices.is_empty() {
                        let run_id = *current_run.get_or_insert_with(|| {
                            let id = next_run_id;
                            next_run_id += 1;
                            id
                        });
                        for idx in para.embed_indices {
                            embeds[idx].standalone = Some((para.span.clone(), run_id));
                        }
                    } else {
                        current_run = None;
                    }
                }
            }
            Event::Start(Tag::Image {
                dest_url,
                link_type,
                id,
                ..
            }) => {
                if image_depth == 0 {
                    let resolved_dest = markdown::windows_destination(
                        &source[span.clone()],
                        link_type,
                        &dest_url,
                        || Some(&source[parser.reference_definitions().get(&id)?.span.clone()]),
                    )
                    .map(str::to_owned)
                    .unwrap_or_else(|| dest_url.into_string());
                    let idx = embeds.len();
                    embeds.push(ParsedPlanVisualEmbed {
                        span,
                        dest: resolved_dest,
                        standalone: None,
                    });
                    if let Some(para) = &mut top_para {
                        para.embed_indices.push(idx);
                    }
                }
                image_depth += 1;
            }
            Event::End(TagEnd::Image) => {
                image_depth = image_depth.saturating_sub(1);
            }
            _ if image_depth > 0 => {}
            Event::SoftBreak | Event::HardBreak if top_para.is_some() => {}
            Event::Text(text) if top_para.is_some() && text.trim().is_empty() => {}
            _ => {
                if let Some(para) = &mut top_para {
                    para.only_images = false;
                }
                if container_depth == 0 && top_para.is_none() {
                    current_run = None;
                }
            }
        }
    }
    embeds
}

fn resolve_plan_visual_slot<'a>(
    record: &'a crate::plan_visual_store::PlanVisualRecord,
    embed_ordinal: usize,
    dest: &str,
) -> Option<&'a crate::plan_visual_store::PlanVisualImageSlot> {
    use crate::plan_visual_store::PlanVisualImageSlot;
    record
        .images
        .get(embed_ordinal)
        .or_else(|| {
            dest.strip_prefix("plan-visual:unavailable/")
                .and_then(|idx| idx.parse::<usize>().ok())
                .and_then(|idx| record.images.get(idx))
        })
        .or_else(|| {
            let normalized = dest.trim().strip_prefix("./").unwrap_or(dest.trim());
            record.images.iter().find(|candidate| match candidate {
                PlanVisualImageSlot::Available(asset) => asset.original_relative_path == normalized,
                PlanVisualImageSlot::Unavailable {
                    original_relative_path,
                    ..
                } => original_relative_path == normalized,
            })
        })
}

fn plan_visual_max_cols(width: u16) -> usize {
    if width
        >= PLAN_VISUAL_MAX_COLS as u16 * PLAN_VISUAL_MIN_COL_WIDTH
            + (PLAN_VISUAL_MAX_COLS as u16 - 1) * PLAN_VISUAL_COL_GAP
    {
        PLAN_VISUAL_MAX_COLS
    } else if width >= 2 * PLAN_VISUAL_MIN_COL_WIDTH + PLAN_VISUAL_COL_GAP {
        2
    } else {
        1
    }
}

fn plan_visual_caption(asset: &crate::plan_visual_store::PlanVisualImageAsset) -> &str {
    let trimmed = asset.caption.trim();
    if !trimmed.is_empty() {
        trimmed
    } else {
        asset
            .original_relative_path
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(&asset.filename)
    }
}

fn clamp_to_display_width(text: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = crate::tui::shared::char_display_width(ch);
        if used + w > max_width {
            break;
        }
        used += w;
        out.push(ch);
    }
    out
}

struct VisualBandRowItem<'a> {
    slot_ordinal: usize,
    asset: &'a crate::plan_visual_store::PlanVisualImageAsset,
    original: &'a OriginalRef,
    label_hits: &'a [(usize, Range<usize>)],
}

fn append_visual_band_image_row(
    band_rows: &mut Vec<VisualBandRow>,
    band_images: &mut Vec<VisualBandImage>,
    items: Vec<VisualBandRowItem<'_>>,
    area: Rect,
    base_format: Format,
    palette: ThemePalette,
) {
    let cols = items.len().max(1);
    let col_width = if cols == 1 {
        area.width.max(1)
    } else {
        area.width
            .saturating_sub(PLAN_VISUAL_COL_GAP.saturating_mul((cols - 1) as u16))
            / (cols as u16)
    }
    .max(1);
    let col_format = Format {
        width: col_width,
        height: area.height,
        fit_mode: FitMode::VisualSummary,
        ..base_format
    };

    struct PreparedCol {
        id: LabelId,
        x_offset: u16,
        size: ratatui::layout::Size,
        key: Preview,
        action: Action,
        label_hits: Vec<(usize, Range<usize>)>,
        caption_lines: Vec<String>,
        caption_hits: Vec<(usize, Range<usize>)>,
    }

    let mut prepared: Vec<PreparedCol> = Vec::with_capacity(cols);
    let mut band_img_h = 0usize;
    let mut band_cap_h = 0usize;
    for (c, item) in items.into_iter().enumerate() {
        let x_offset = (c as u16).saturating_mul(col_width.saturating_add(PLAN_VISUAL_COL_GAP));
        let size = col_format
            .fit((item.asset.width, item.asset.height))
            .map(|fit| fit.size)
            .unwrap_or_default();
        band_img_h = band_img_h.max(usize::from(size.height));
        let caption = plan_visual_caption(item.asset);
        let caption_lines: Vec<String> =
            crate::tui::shared::wrap_display_columns(caption, usize::from(col_width))
                .into_iter()
                .map(|line| clamp_to_display_width(&line, usize::from(col_width)))
                .collect();
        band_cap_h = band_cap_h.max(caption_lines.len());
        prepared.push(PreparedCol {
            id: LabelId::Embedded(item.slot_ordinal),
            x_offset,
            size,
            key: Preview {
                source: item.original.clone(),
                format: col_format,
            },
            action: Action::Open(item.original.clone(), Some(item.asset.digest.clone())),
            label_hits: item.label_hits.to_vec(),
            caption_lines,
            caption_hits: Vec::new(),
        });
    }

    let img_base_row = band_rows.len();
    for _ in 0..band_img_h {
        band_rows.push(VisualBandRow {
            line: Line::default(),
            copyable_id: None,
        });
    }

    let cap_base_row = band_rows.len();
    for r in 0..band_cap_h {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut cur_x = 0usize;
        let mut copyable_id = None;
        for col in &mut prepared {
            if let Some(text) = col.caption_lines.get(r)
                && !text.is_empty()
            {
                let target_x = usize::from(col.x_offset);
                if target_x > cur_x {
                    spans.push(Span::raw(" ".repeat(target_x - cur_x)));
                    cur_x = target_x;
                }
                let w = display_width(text);
                spans.push(Span::styled(text.clone(), palette.muted_style()));
                col.caption_hits.push((cap_base_row + r, cur_x..cur_x + w));
                cur_x += w;
                if copyable_id.is_none() {
                    copyable_id = Some(col.id);
                }
            }
        }
        band_rows.push(VisualBandRow {
            line: Line::from(spans),
            copyable_id,
        });
    }

    for col in prepared {
        let row_offset = img_base_row + band_img_h.saturating_sub(usize::from(col.size.height));
        band_images.push(VisualBandImage {
            id: col.id,
            row_offset,
            x_offset: col.x_offset,
            size: col.size,
            key: Some(col.key),
            action: col.action,
            label_hits: col.label_hits,
            caption_hits: col.caption_hits,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn append_visual_band_unavailable(
    band_rows: &mut Vec<VisualBandRow>,
    band_images: &mut Vec<VisualBandImage>,
    slot_ordinal: usize,
    reason: &str,
    failed_key: Option<Preview>,
    label_hits: Vec<(usize, Range<usize>)>,
    width: u16,
    palette: ThemePalette,
) {
    let row_offset = band_rows.len();
    let notice = clamp_label(format!("[image unavailable: {reason}]"), width);
    let notice_w = display_width(&notice);
    let id = LabelId::Embedded(slot_ordinal);
    band_rows.push(VisualBandRow {
        line: Line::styled(notice, palette.muted_style()),
        copyable_id: Some(id),
    });
    band_images.push(VisualBandImage {
        id,
        row_offset,
        x_offset: 0,
        size: ratatui::layout::Size::default(),
        key: failed_key,
        action: Action::Notice(reason.to_owned()),
        label_hits,
        caption_hits: (notice_w > 0)
            .then_some((row_offset, 0..notice_w))
            .into_iter()
            .collect(),
    });
}

/// Ensure `visual_bands` are strictly ordered by base-row range and coalesce
/// consecutive pure-insertion bands sharing the same anchor row (for example
/// nested tight lists whose inner item ends before its enclosing outer item).
fn normalize_visual_bands(bands: &mut Vec<VisualBand>) {
    bands.sort_by_key(|band| (band.replace.start, band.replace.end));
    let mut normalized: Vec<VisualBand> = Vec::with_capacity(bands.len());
    for mut band in bands.drain(..) {
        if let Some(prev) = normalized.last_mut()
            && prev.replace.is_empty()
            && band.replace == prev.replace
        {
            if !prev.rows.is_empty() && !band.rows.is_empty() {
                prev.rows.push(VisualBandRow {
                    line: Line::default(),
                    copyable_id: None,
                });
            }
            let offset = prev.rows.len();
            for img in &mut band.images {
                img.row_offset += offset;
                for (cap_row, _) in &mut img.caption_hits {
                    *cap_row += offset;
                }
            }
            prev.rows.extend(band.rows);
            prev.images.extend(band.images);
        } else {
            normalized.push(band);
        }
    }
    *bands = normalized;
}

fn plan_visual_band_targets(bands: &[VisualBand]) -> Vec<VisualDiagramTarget> {
    let mut targets = Vec::new();
    let mut shift: isize = 0;
    for band in bands {
        let band_start = (band.replace.start as isize + shift).max(0) as usize;
        shift += band.rows.len() as isize - band.replace.len() as isize;
        for img in &band.images {
            if let Action::Open(source, Some(digest)) = &img.action {
                let img_start = band_start + img.row_offset;
                let img_end = img_start + usize::from(img.size.height);
                let cap_start = img.caption_hits.first().map(|(row, _)| band_start + *row);
                let cap_end = img
                    .caption_hits
                    .last()
                    .map(|(row, _)| band_start + *row + 1);
                let row_start = if img.size.height > 0 {
                    img_start
                } else {
                    cap_start.unwrap_or(img_start)
                };
                let row_end = img_end.max(cap_end.unwrap_or(img_end)).max(row_start + 1);
                targets.push(VisualDiagramTarget {
                    row_start,
                    row_end,
                    source: source.clone(),
                    digest: digest.clone(),
                });
            }
        }
    }
    targets
}

fn build_plan_visual_labels_layout(
    layout: &mut Layout,
    slots: &Slots,
    base: &Utf8Path,
    record: &crate::plan_visual_store::PlanVisualRecord,
    format: Format,
) -> Vec<VisualDiagramTarget> {
    use crate::plan_visual_store::PlanVisualImageSlot;

    let mut embed_ordinal = 0usize;
    for (slot_ordinal, item) in slots.embedded.iter().enumerate() {
        if item.ordinary {
            continue;
        }
        let slot = resolve_plan_visual_slot(record, embed_ordinal, &item.dest);
        embed_ordinal += 1;

        let placement = match slot {
            Some(PlanVisualImageSlot::Available(asset)) => {
                let original =
                    OriginalRef::plan_visual(base, record.id, &asset.filename, &asset.digest);
                Placement {
                    id: LabelId::Embedded(slot_ordinal),
                    at: item.after,
                    labels: item.labels.clone(),
                    label: None,
                    action: Action::Open(original, Some(asset.digest.clone())),
                    key: None,
                    size: ratatui::layout::Size::default(),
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
    targets
}
