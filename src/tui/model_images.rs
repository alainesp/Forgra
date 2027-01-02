//! Model output is projected onto source-mapped rows. The UI owns scheduling,
//! layout and eviction. Workers never hold a lock needed by a frame.
use super::*;
use image_history::display::{Catalog, OriginalRef, Scope};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{SyncSender, sync_channel};
mod layout;
mod paint;
mod prepare;
#[cfg(test)]
mod tests;
pub(super) use layout::{Action, LabelId, Layout as Projection, Slots, VisualDiagramTarget};
use paint::Graphics;
pub(super) use paint::Press;
pub(super) use prepare::Protocol;
use prepare::{FitMode, Format, Prepared};

const LIMIT: usize = 64 * 1024 * 1024;
const MAX_CACHED_CATALOGS: usize = 64;
const MAX_CACHED_FAILURES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Index {
    scope: Scope,
    revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Preview {
    source: OriginalRef,
    format: Format,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Job {
    Index(Index),
    Preview(Preview),
}

enum Output {
    Index(Catalog),
    Preview(Prepared),
}

pub(super) struct Publication {
    worker: usize,
    generation: u64,
    job: Job,
    result: Result<Output, String>,
}

#[derive(Default)]
struct Queue {
    workers: Vec<SyncSender<(u64, Job)>>,
    generation: u64,
    running: HashSet<Job>,
    pending: VecDeque<Job>,
    wanted: HashSet<Job>,
    idle: Vec<usize>,
}

impl Queue {
    fn start(&mut self, base: &Utf8Path, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.workers.is_empty() {
            return;
        }
        for worker in 0..2 {
            let (send, recv) = sync_channel::<(u64, Job)>(1);
            let tx = tx.clone();
            let base = base.to_owned();
            let started = thread::Builder::new()
                .name(format!("model-image-{worker}"))
                .spawn(move || {
                    while let Ok((generation, job)) = recv.recv() {
                        let result = std::panic::catch_unwind(|| match &job {
                            Job::Index(key) => key.scope.load(&base).map(Output::Index),
                            Job::Preview(key) => {
                                Prepared::new(&key.source, key.format).map(Output::Preview)
                            }
                        })
                        .unwrap_or_else(|_| Err(anyhow!("Image preparation failed")))
                        .map_err(|e| crate::log_redaction::redact_transcript_text(&e.to_string()));
                        if tx
                            .send(TuiMessage::ModelImage(Box::new(Publication {
                                worker,
                                generation,
                                job,
                                result,
                            })))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            if started.is_err() {
                break;
            }
            self.workers.push(send);
            self.idle.push(worker);
        }
    }
    fn request(&mut self, job: Job, visible: bool) {
        self.wanted.insert(job.clone());
        if self.running.contains(&job) {
            return;
        }
        if let Some(index) = self.pending.iter().position(|other| other == &job) {
            if !visible {
                return;
            }
            self.pending.remove(index);
        }
        if visible {
            self.pending.push_front(job);
            self.pending.truncate(8);
        } else if self.pending.len() < 8 {
            self.pending.push_back(job)
        }
    }
    fn dispatch(&mut self) {
        while !self.pending.is_empty() && !self.idle.is_empty() {
            let worker = self.idle.pop().unwrap();
            let job = self.pending.pop_front().unwrap();
            if self.workers[worker]
                .try_send((self.generation, job.clone()))
                .is_ok()
            {
                self.running.insert(job);
            }
        }
    }
}

#[derive(Default)]
struct Cache {
    used: usize,
    tick: u64,
    items: HashMap<Preview, (u64, Arc<Prepared>)>,
}
impl Cache {
    fn get(&mut self, key: &Preview) -> Option<Arc<Prepared>> {
        let (age, p) = self.items.get_mut(key)?;
        self.tick += 1;
        *age = self.tick;
        Some(p.clone())
    }
    fn insert(&mut self, key: Preview, preview: Prepared) {
        let bytes = preview.bytes();
        if bytes > LIMIT {
            return;
        }
        if let Some((_, old)) = self.items.remove(&key) {
            self.used -= old.bytes()
        }
        while self.used + bytes > LIMIT {
            let oldest = self
                .items
                .iter()
                .min_by_key(|(_, v)| v.0)
                .unwrap()
                .0
                .clone();
            self.used -= self.items.remove(&oldest).unwrap().1.bytes();
        }
        self.tick += 1;
        self.used += bytes;
        self.items.insert(key, (self.tick, Arc::new(preview)));
    }
}

pub(super) struct Images {
    pub mode: ModelImages,
    pub native: Option<Protocol>,
    pub cell: (u16, u16),
    ascii: bool,
    queue: Queue,
    cache: Cache,
    catalogs: HashMap<Index, Result<Arc<Catalog>, String>>,
    catalog_recency: HashMap<Index, u64>,
    catalog_tick: u64,
    failures: HashMap<Preview, String>,
    failure_recency: HashMap<Preview, u64>,
    failure_tick: u64,
    epoch: u64,
    history_revision: u64,
    graphics: Graphics,
    pub dialog: Option<Projection>,
    #[cfg(test)]
    pub test_viewer: Option<std::sync::mpsc::Sender<markdown::navigation::Request>>,
}

impl Default for Images {
    fn default() -> Self {
        Self::new(ModelImages::default())
    }
}

impl Images {
    pub fn new(mode: ModelImages) -> Self {
        Self {
            mode,
            native: None,
            cell: (8, 16),
            ascii: false,
            queue: Default::default(),
            cache: Default::default(),
            catalogs: Default::default(),
            catalog_recency: Default::default(),
            catalog_tick: 0,
            failures: Default::default(),
            failure_recency: Default::default(),
            failure_tick: 0,
            epoch: 0,
            history_revision: image_history::revision(),
            graphics: Default::default(),
            dialog: None,
            #[cfg(test)]
            test_viewer: None,
        }
    }
    fn format(&self, area: Rect) -> Format {
        Format {
            mode: self.mode,
            native: self.native,
            cell: self.cell,
            width: area.width,
            height: area.height,
            ascii: self.ascii,
            fit_mode: FitMode::Inline,
        }
    }
    fn visual_summary_format(&self, area: Rect) -> Format {
        Format {
            fit_mode: FitMode::VisualSummary,
            ..self.format(area)
        }
    }
    fn fill_format(&self, area: Rect) -> Format {
        Format {
            fit_mode: FitMode::Fill,
            ..self.format(area)
        }
    }
    #[cfg(test)]
    pub(crate) fn take_kitty_cleanup(&mut self) -> String {
        std::mem::take(&mut self.graphics.cleanup)
    }
    pub fn start_pending(
        &mut self,
        base: &Utf8Path,
        tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        if let Some(tx) = tx
            && !self.queue.pending.is_empty()
        {
            self.queue.start(base, tx);
            self.queue.dispatch();
        }
    }
    pub fn begin(&mut self, icons: IconMode) {
        let revision = image_history::revision();
        if revision != self.history_revision {
            self.history_revision = revision;
            self.invalidate();
        }
        self.ascii = icons == IconMode::Ascii;
        self.queue.wanted.clear();
        self.queue.pending.clear();
        self.graphics.begin();
    }
    pub fn publish(&mut self, publication: Publication) {
        let Publication {
            worker,
            generation,
            job,
            result,
        } = publication;
        self.queue.running.remove(&job);
        self.queue.idle.push(worker);
        self.queue.dispatch();
        if generation != self.queue.generation || !self.queue.wanted.contains(&job) {
            return;
        }
        match (job, result) {
            (Job::Index(index), result) => {
                let result = result.map(|v| match v {
                    Output::Index(c) => Arc::new(c),
                    _ => unreachable!(),
                });
                self.catalog_tick = self.catalog_tick.wrapping_add(1);
                self.catalog_recency
                    .insert(index.clone(), self.catalog_tick);
                self.catalogs.insert(index, result);
            }
            (Job::Preview(key), Ok(Output::Preview(preview))) => {
                let reflow = preview.current_file;
                self.cache.insert(key, preview);
                if !reflow {
                    return;
                }
            }
            (Job::Preview(key), Err(error)) => {
                self.failure_tick = self.failure_tick.wrapping_add(1);
                self.failure_recency.insert(key.clone(), self.failure_tick);
                self.failures.insert(key, error);
            }
            _ => unreachable!(),
        }
        self.epoch += 1;
    }
    pub fn retry_failed_preview(&mut self, source: &OriginalRef) -> bool {
        let before = self.failures.len();
        self.failures.retain(|key, _| &key.source != source);
        self.failure_recency.retain(|key, _| &key.source != source);
        if self.failures.len() != before {
            self.epoch += 1;
            true
        } else {
            false
        }
    }
    pub fn has_catalog_for(&self, slots: &Slots, scope: Scope) -> bool {
        self.catalogs.contains_key(&slots.index(scope))
    }
    pub fn request_layout_catalog(&mut self, layout: &Projection) {
        if let Some((index, _, _)) = &layout.stamp
            && !self.catalogs.contains_key(index)
        {
            self.queue.request(Job::Index(index.clone()), true);
        }
    }
    pub fn remove_scope(&mut self, scope: &Scope) {
        self.catalogs.retain(|index, _| &index.scope != scope);
        self.catalog_recency
            .retain(|index, _| &index.scope != scope);
    }
    pub fn invalidate(&mut self) {
        self.epoch += 1;
        self.queue.generation += 1;
        self.graphics.begin();
        self.queue.pending.clear();
        self.queue.wanted.clear();
        self.catalogs.clear();
        self.catalog_recency.clear();
        self.failures.clear();
        self.failure_recency.clear();
        self.cache = Cache::default();
    }
}
