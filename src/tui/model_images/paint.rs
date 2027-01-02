use super::*;
use ratatui::buffer::{Cell, CellDiffOption};
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Default)]
pub(super) struct Graphics {
    dialog: Option<Projection>,
    last: Vec<(Rect, Preview, Option<u32>)>,
    hits: Vec<Hit>,
    pub(super) cleanup: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Press {
    rect: Rect,
    area: Rect,
    top: usize,
    index: Index,
    format: Format,
    id: LabelId,
    action: Action,
    dialog: bool,
}

struct Hit {
    target: Press,
    cells: Vec<Cell>,
    native: Option<(Preview, Arc<Prepared>)>,
}

struct HitTemplate<'a> {
    area: Rect,
    top: usize,
    index: &'a Index,
    format: Format,
    id: LabelId,
    action: Action,
    dialog: bool,
}

impl Graphics {
    pub(super) fn begin(&mut self) {
        self.hits.clear();
    }

    fn record_hit(
        &mut self,
        frame: &mut Frame<'_>,
        rect: Rect,
        tpl: &HitTemplate<'_>,
        native: Option<(Preview, Arc<Prepared>)>,
    ) {
        if rect.is_empty() || frame.area().intersection(rect) != rect {
            return;
        }
        let buffer = frame.buffer_mut();
        let cells = coordinates(rect).map(|pos| buffer[pos].clone()).collect();
        self.hits.push(Hit {
            target: Press {
                rect,
                area: tpl.area,
                top: tpl.top,
                index: tpl.index.clone(),
                format: tpl.format,
                id: tpl.id,
                action: tpl.action.clone(),
                dialog: tpl.dialog,
            },
            cells,
            native,
        });
    }

    fn record_label_hits(
        &mut self,
        frame: &mut Frame<'_>,
        layout: &Projection,
        labels: &[(usize, std::ops::Range<usize>)],
        bottom: usize,
        tpl: &HitTemplate<'_>,
    ) -> bool {
        let mut visible = false;
        for (line, cols) in labels {
            let line = layout.map(*line);
            if (tpl.top..bottom).contains(&line) && cols.end <= tpl.area.width as usize {
                visible = true;
                self.record_hit(
                    frame,
                    Rect::new(
                        tpl.area.x + cols.start as u16,
                        tpl.area.y + (line - tpl.top) as u16,
                        cols.len() as u16,
                        1,
                    ),
                    tpl,
                    None,
                );
            }
        }
        visible
    }
}

fn coordinates(rect: Rect) -> impl Iterator<Item = (u16, u16)> {
    (rect.top()..rect.bottom()).flat_map(move |y| (rect.left()..rect.right()).map(move |x| (x, y)))
}

fn blit_blocks(
    buffer: &mut ratatui::buffer::Buffer,
    rect: Rect,
    source_row_offset: usize,
    stride: usize,
    ascii: bool,
    blocks: &[([u8; 3], [u8; 3])],
) {
    let ch = if ascii { ' ' } else { '▀' };
    for (x, y) in coordinates(rect) {
        let offset =
            (source_row_offset + usize::from(y - rect.y)) * stride + usize::from(x - rect.x);
        if let Some(&([r, g, b], [br, bg, bb])) = blocks.get(offset) {
            buffer[(x, y)]
                .set_char(ch)
                .set_fg(Color::Rgb(r, g, b))
                .set_bg(Color::Rgb(br, bg, bb));
        }
    }
}

fn resolve_hit_action(action: &Action, layout: &Projection) -> Action {
    let mut resolved = action.clone();
    if let Action::Navigate(_, Some(anchor)) = &mut resolved {
        *anchor = layout.map(*anchor);
    }
    resolved
}

fn delete_kitty(cleanup: &mut String, id: u32) {
    cleanup.push_str(&format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"));
}

impl Images {
    pub fn hit(&self, x: u16, y: u16, modal: bool) -> Option<(Scope, Action)> {
        let hit = self.press(x, y, modal)?;
        Some((hit.index.scope.clone(), hit.action.clone()))
    }

    pub fn press(&self, x: u16, y: u16, modal: bool) -> Option<&Press> {
        self.graphics.hits.iter().rev().find_map(|item| {
            let hit = &item.target;
            (modal == hit.dialog && hit.rect.contains((x, y).into())).then_some(hit)
        })
    }
    pub fn paint(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        top: usize,
        layout: &Projection,
        dialog: bool,
    ) {
        self.paint_inner(frame, area, top, layout, dialog, dialog);
    }

    /// Paint an inline modal region (such as the Plan Visual Summary section)
    /// registering modal hits (`dialog = true`) without overwriting
    /// `self.graphics.dialog`, which remains owned by the Plan body.
    pub fn paint_secondary_dialog(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        top: usize,
        layout: &Projection,
    ) {
        self.paint_inner(frame, area, top, layout, true, false);
    }

    fn paint_inner(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        top: usize,
        layout: &Projection,
        dialog: bool,
        record_dialog_projection: bool,
    ) {
        let Some((index, _, format)) = &layout.stamp else {
            return;
        };
        if record_dialog_projection {
            self.graphics.dialog = Some(layout.clone())
        }
        if !matches!(index.scope, Scope::PlanVisual(_) | Scope::ExplainVisual(_)) {
            self.queue.wanted.insert(Job::Index(index.clone()));
        }
        let bottom = top + area.height as usize;
        let mut prefetch = vec![];
        if !layout.visual_bands.is_empty() {
            let mut shift: isize = 0;
            for band in &layout.visual_bands {
                let band_start = (band.replace.start as isize + shift).max(0) as usize;
                shift += band.rows.len() as isize - band.replace.len() as isize;
                for img in &band.images {
                    let tpl = HitTemplate {
                        area,
                        top,
                        index,
                        format: img.key.as_ref().map_or(*format, |k| k.format),
                        id: img.id,
                        action: resolve_hit_action(&img.action, layout),
                        dialog,
                    };
                    self.graphics
                        .record_label_hits(frame, layout, &img.label_hits, bottom, &tpl);
                    for (cap_row_offset, cols) in &img.caption_hits {
                        let line = band_start + *cap_row_offset;
                        if (top..bottom).contains(&line) && cols.start < area.width as usize {
                            let end = cols.end.min(area.width as usize);
                            if end > cols.start {
                                self.graphics.record_hit(
                                    frame,
                                    Rect::new(
                                        area.x + cols.start as u16,
                                        area.y + (line - top) as u16,
                                        (end - cols.start) as u16,
                                        1,
                                    ),
                                    &tpl,
                                    None,
                                );
                            }
                        }
                    }
                    let Some(key) = &img.key else { continue };
                    self.queue.wanted.insert(Job::Preview(key.clone()));
                    if self.failures.contains_key(key) {
                        continue;
                    }
                    let height = usize::from(img.size.height);
                    if height == 0 || img.size.width == 0 {
                        continue;
                    }
                    let row = band_start + img.row_offset;
                    let start = top.max(row);
                    let end = bottom.min(row + height);
                    if start >= end {
                        if row.abs_diff(bottom) < area.height as usize
                            && !self.cache.items.contains_key(key)
                        {
                            prefetch.push(key.clone());
                        }
                        continue;
                    }
                    let Some(image) = self.cache.get(key) else {
                        self.queue.request(Job::Preview(key.clone()), true);
                        continue;
                    };
                    let draw_w = img.size.width.min(area.width.saturating_sub(img.x_offset));
                    if draw_w == 0 {
                        continue;
                    }
                    let rect = Rect::new(
                        area.x + img.x_offset,
                        area.y + (start - top) as u16,
                        draw_w,
                        (end - start) as u16,
                    );
                    if rect.is_empty() || frame.area().intersection(rect) != rect {
                        continue;
                    }
                    blit_blocks(
                        frame.buffer_mut(),
                        rect,
                        start - row,
                        usize::from(img.size.width),
                        key.format.ascii,
                        &image.blocks,
                    );
                    let native = (height == usize::from(rect.height)
                        && img.size.width == rect.width
                        && image.native.is_some())
                    .then(|| (key.clone(), image));
                    self.graphics.record_hit(frame, rect, &tpl, native);
                }
            }
            for key in prefetch {
                self.queue.request(Job::Preview(key), false);
            }
            return;
        }
        let mut shift = 0;
        for p in &layout.placements {
            let mut row = p.at + shift;
            let tpl = HitTemplate {
                area,
                top,
                index,
                format: *format,
                id: p.id,
                action: resolve_hit_action(&p.action, layout),
                dialog,
            };
            let visible_link = self
                .graphics
                .record_label_hits(frame, layout, &p.labels, bottom, &tpl);
            if let Some(label) = &p.label {
                if (top..bottom).contains(&row) {
                    self.graphics.record_hit(
                        frame,
                        Rect::new(
                            area.x,
                            area.y + (row - top) as u16,
                            Line::raw(label.as_str()).width() as u16,
                            1,
                        ),
                        &tpl,
                        None,
                    );
                }
                row += 1;
                shift += 1;
            }
            let height = p.size.height as usize;
            shift += height;
            let Some(key) = &p.key else { continue };
            self.queue.wanted.insert(Job::Preview(key.clone()));
            if self.failures.contains_key(key) {
                continue;
            }
            let start = top.max(row);
            let end = bottom.min(row + height);
            if start >= end && height != 0 {
                if row.abs_diff(bottom) < area.height as usize
                    && !self.cache.items.contains_key(key)
                {
                    prefetch.push(key.clone())
                }
                continue;
            }
            if height == 0
                && (!key.source.current_file() || (!visible_link && (row > bottom || row < top)))
            {
                continue;
            }
            let Some(image) = self.cache.get(key) else {
                self.queue.request(Job::Preview(key.clone()), true);
                continue;
            };
            if start >= end {
                continue;
            }
            let rect = Rect::new(
                area.x,
                area.y + (start - top) as u16,
                p.size.width.min(area.width),
                (end - start) as u16,
            );
            if rect.is_empty() || frame.area().intersection(rect) != rect {
                continue;
            }
            blit_blocks(
                frame.buffer_mut(),
                rect,
                start - row,
                usize::from(p.size.width),
                key.format.ascii,
                &image.blocks,
            );
            let native = (height == usize::from(rect.height)
                && p.size.width == rect.width
                && image.native.is_some())
            .then(|| (key.clone(), image));
            self.graphics.record_hit(frame, rect, &tpl, native);
        }
        for key in prefetch {
            self.queue.request(Job::Preview(key), false)
        }
    }

    /// Paint one image fitted into `area` (UI preview before/after panels).
    /// Cache misses enqueue background work and render a placeholder; the UI
    /// thread never touches disk. Clicks resolve through `hit()`/`press()`
    /// to `Action::Open`, launching the external viewer off-thread.
    pub fn paint_box(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        source: OriginalRef,
        label: &str,
    ) {
        if area.is_empty() || frame.area().intersection(area) != area {
            return;
        }
        let format = self.fill_format(area);
        let key = Preview {
            source: source.clone(),
            format,
        };
        let index = Index {
            scope: source.preview_scope(),
            revision: 0,
        };
        let centered_text = |frame: &mut Frame<'_>, text: &str| {
            let y = area.y + area.height / 2;
            let row = Rect::new(area.x, y, area.width, 1);
            let line = Line::from(text.to_owned());
            let w = (line.width() as u16).min(area.width);
            frame.render_widget(Paragraph::new(line).alignment(Alignment::Center), row);
            Rect::new(area.x + area.width.saturating_sub(w) / 2, y, w, 1)
        };
        let register_hit = |images: &mut Images,
                            frame: &mut Frame<'_>,
                            rect: Rect,
                            action: Action,
                            native: Option<(Preview, Arc<Prepared>)>| {
            let tpl = HitTemplate {
                area,
                top: 0,
                index: &index,
                format,
                id: LabelId::Embedded(usize::MAX),
                action,
                dialog: false,
            };
            images.graphics.record_hit(frame, rect, &tpl, native);
        };
        if self.mode == ModelImages::Labels {
            let text = format!("[ Open image in viewer ] {label}");
            let rect = centered_text(frame, &text);
            register_hit(self, frame, rect, Action::Open(source, None), None);
            return;
        }
        self.queue.wanted.insert(Job::Preview(key.clone()));
        if let Some(reason) = self.failures.get(&key).cloned() {
            let text = format!("Image unavailable: {reason} (click to retry)");
            let rect = centered_text(frame, &text);
            register_hit(self, frame, rect, Action::Open(source, None), None);
            return;
        }
        let Some(image) = self.cache.get(&key) else {
            self.queue.request(Job::Preview(key.clone()), true);
            let rect = centered_text(frame, "Loading image…");
            register_hit(self, frame, rect, Action::Open(source, None), None);
            return;
        };
        let Some(fit) = format.fit(image.dimensions) else {
            let rect = centered_text(frame, "Loading image…");
            register_hit(self, frame, rect, Action::Open(source, None), None);
            return;
        };
        let fitted_w = fit.size.width.min(area.width);
        let fitted_h = fit.size.height.min(area.height);
        if fitted_w == 0 || fitted_h == 0 {
            return;
        }
        let rect = Rect::new(
            area.x + area.width.saturating_sub(fitted_w) / 2,
            area.y + area.height.saturating_sub(fitted_h) / 2,
            fitted_w,
            fitted_h,
        );
        blit_blocks(
            frame.buffer_mut(),
            rect,
            0,
            usize::from(fit.size.width),
            format.ascii,
            &image.blocks,
        );
        let native =
            (fitted_w == fit.size.width && fitted_h == fit.size.height && image.native.is_some())
                .then(|| (key.clone(), Arc::clone(&image)));
        let digest = image.digest.clone();
        register_hit(
            self,
            frame,
            rect,
            Action::Open(source, Some(digest)),
            native,
        );
    }

    // Draw blocks first. The final buffer tells us which cells an overlay,
    // pinned header or floating control actually covered, including split panes.
    pub fn finish(&mut self, frame: &mut Frame<'_>) {
        let g = &mut self.graphics;
        let buffer = frame.buffer_mut();
        // Discard covered targets before native graphics replace their cells.
        g.hits.retain_mut(|hit| {
            coordinates(hit.target.rect)
                .zip(std::mem::take(&mut hit.cells))
                .all(|(pos, cell)| buffer[pos] == cell)
        });
        let mut current = vec![];
        for hit in &mut g.hits {
            let Some((key, image)) = hit.native.take() else {
                continue;
            };
            let rect = hit.target.rect;
            let Some(native) = &image.native else {
                continue;
            };
            for pos in coordinates(rect) {
                buffer[pos].set_diff_option(CellDiffOption::Skip);
            }
            let origin = &mut buffer[(rect.x, rect.y)];
            origin.reset();
            origin.set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
            let kitty = if native.kitty {
                static NEXT: AtomicU32 = AtomicU32::new(0x46500000);
                let id = g
                    .last
                    .iter()
                    .find(|(area, previous, _)| *area == rect && *previous == key)
                    .and_then(|(_, _, id)| *id)
                    .unwrap_or_else(|| NEXT.fetch_add(1, Ordering::Relaxed));
                origin.set_symbol(&native.data.replacen("{id}", &id.to_string(), 1));
                Some(id)
            } else {
                origin.set_symbol(&native.data);
                None
            };
            current.push((rect, key, kitty));
        }
        for old in g.last.drain(..) {
            if current.contains(&old) {
                continue;
            }
            if let Some(id) = old.2 {
                delete_kitty(&mut g.cleanup, id);
            }
            for pos in coordinates(old.0.intersection(buffer.area)) {
                if !current.iter().any(|(r, _, _)| r.contains(pos.into())) {
                    buffer[pos].set_diff_option(CellDiffOption::AlwaysUpdate);
                }
            }
        }
        g.last = current;
        self.dialog = g.dialog.take();
        // Retain catalogs and failure records across hidden open tabs so switching
        // to Dashboard and back never forces a disk reload or image-less flash,
        // while keeping both maps bounded by LRU eviction.
        for job in &self.queue.wanted {
            match job {
                Job::Index(index) if self.catalogs.contains_key(index) => {
                    self.catalog_tick = self.catalog_tick.wrapping_add(1);
                    self.catalog_recency
                        .insert(index.clone(), self.catalog_tick);
                }
                Job::Preview(key) if self.failures.contains_key(key) => {
                    self.failure_tick = self.failure_tick.wrapping_add(1);
                    self.failure_recency.insert(key.clone(), self.failure_tick);
                }
                _ => {}
            }
        }
        self.catalog_recency
            .retain(|index, _| self.catalogs.contains_key(index));
        while self.catalogs.len() > MAX_CACHED_CATALOGS {
            let Some(oldest) = self
                .catalogs
                .keys()
                .filter(|index| !self.queue.wanted.contains(&Job::Index((*index).clone())))
                .min_by_key(|index| self.catalog_recency.get(*index).copied().unwrap_or(0))
                .cloned()
            else {
                break;
            };
            self.catalogs.remove(&oldest);
            self.catalog_recency.remove(&oldest);
        }
        self.failure_recency
            .retain(|key, _| self.failures.contains_key(key));
        while self.failures.len() > MAX_CACHED_FAILURES {
            let Some(oldest) = self
                .failures
                .keys()
                .filter(|key| !self.queue.wanted.contains(&Job::Preview((*key).clone())))
                .min_by_key(|key| self.failure_recency.get(*key).copied().unwrap_or(0))
                .cloned()
            else {
                break;
            };
            self.failures.remove(&oldest);
            self.failure_recency.remove(&oldest);
        }
    }

    pub fn clear_native(&mut self) {
        for (_, _, id) in self.graphics.last.drain(..) {
            if let Some(id) = id {
                delete_kitty(&mut self.graphics.cleanup, id);
            }
        }
        self.flush_cleanup();
    }
    pub fn flush_cleanup(&mut self) {
        if !self.graphics.cleanup.is_empty() {
            let mut out = io::stdout().lock();
            let _ = out.write_all(self.graphics.cleanup.as_bytes());
            let _ = out.flush();
            self.graphics.cleanup.clear();
        }
    }
}
