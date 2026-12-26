use super::*;
use ratatui::buffer::{Cell, CellDiffOption};
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Default)]
pub(super) struct Graphics {
    dialog: Option<Projection>,
    candidates: Vec<Candidate>,
    last: Vec<(Rect, Preview, Option<u32>)>,
    hits: Vec<(Rect, Scope, Action, bool)>,
    pub(super) cleanup: String,
}

struct Candidate {
    rect: Rect,
    key: Preview,
    image: Arc<Prepared>,
    cells: Vec<Cell>,
}

impl Graphics {
    pub(super) fn begin(&mut self) {
        self.hits.clear();
        self.candidates.clear();
    }
}

fn coordinates(rect: Rect) -> impl Iterator<Item = (u16, u16)> {
    (rect.top()..rect.bottom()).flat_map(move |y| (rect.left()..rect.right()).map(move |x| (x, y)))
}

fn delete_kitty(cleanup: &mut String, id: u32) {
    cleanup.push_str(&format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"));
}

impl Images {
    pub fn hit(&self, x: u16, y: u16, modal: bool) -> Option<(Scope, Action)> {
        self.graphics
            .hits
            .iter()
            .rev()
            .find(|(rect, _, _, dialog)| modal == *dialog && rect.contains((x, y).into()))
            .map(|(_, s, a, _)| (s.clone(), a.clone()))
    }
    pub fn paint(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        top: usize,
        layout: &Projection,
        dialog: bool,
    ) {
        let Some((index, _, _)) = &layout.stamp else {
            return;
        };
        if dialog {
            self.graphics.dialog = Some(layout.clone())
        }
        self.queue.wanted.insert(Job::Index(index.clone()));
        let bottom = top + area.height as usize;
        let mut shift = 0;
        let mut prefetch = vec![];
        for p in &layout.placements {
            let mut row = p.at + shift;
            let mut hit = |rect| {
                let mut action = p.action.clone();
                if let Action::Navigate(_, Some(anchor)) = &mut action {
                    *anchor = layout.map(*anchor);
                }
                self.graphics
                    .hits
                    .push((rect, index.scope.clone(), action, dialog))
            };
            for (line, cols) in &p.labels {
                let line = layout.map(*line);
                if (top..bottom).contains(&line) && cols.end <= area.width as usize {
                    hit(Rect::new(
                        area.x + cols.start as u16,
                        area.y + (line - top) as u16,
                        cols.len() as u16,
                        1,
                    ));
                }
            }
            if let Some(label) = &p.label {
                if (top..bottom).contains(&row) {
                    hit(Rect::new(
                        area.x,
                        area.y + (row - top) as u16,
                        Line::raw(label.as_str()).width() as u16,
                        1,
                    ));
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
            if height == 0 && (row > bottom || row < top || !key.source.current_file()) {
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
            hit(rect);
            let buffer = frame.buffer_mut();
            for (x, y) in coordinates(rect) {
                let offset = (start - row + usize::from(y - rect.y)) * usize::from(p.size.width)
                    + usize::from(x - rect.x);
                if let Some(&([r, g, b], [br, bg, bb])) = image.blocks.get(offset) {
                    buffer[(x, y)]
                        .set_char(if key.format.ascii { ' ' } else { '▀' })
                        .set_fg(Color::Rgb(r, g, b))
                        .set_bg(Color::Rgb(br, bg, bb));
                }
            }
            if height == usize::from(rect.height)
                && p.size.width == rect.width
                && image.native.is_some()
            {
                let cells = coordinates(rect).map(|pos| buffer[pos].clone()).collect();
                self.graphics.candidates.push(Candidate {
                    rect,
                    cells,
                    image,
                    key: key.clone(),
                });
            }
        }
        for key in prefetch {
            self.queue.request(Job::Preview(key), false)
        }
    }

    // Draw blocks first. The final buffer tells us which cells an overlay,
    // pinned header or floating control actually covered, including split panes.
    pub fn finish(&mut self, frame: &mut Frame<'_>) {
        let g = &mut self.graphics;
        let buffer = frame.buffer_mut();
        let mut current = vec![];
        for candidate in g.candidates.drain(..) {
            let Candidate {
                rect,
                key,
                cells,
                image,
            } = candidate;
            if coordinates(rect)
                .zip(cells)
                .any(|(pos, c)| buffer[pos] != c)
            {
                continue;
            }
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
        self.catalogs
            .retain(|index, _| self.queue.wanted.contains(&Job::Index(index.clone())));
        self.failures
            .retain(|key, _| self.queue.wanted.contains(&Job::Preview(key.clone())));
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
