//! A view owns its publication slot. While busy, the current view state
//! represents the latest pending request, sampled again on the next paint.
use super::*;
use std::sync::{Arc, Mutex, OnceLock, mpsc};

pub(super) const INLINE: u64 = 256 * 1024;

type Work = Box<dyn FnOnce() + Send>;

pub(super) fn spawn_blocking(work: impl FnOnce() + Send + 'static) {
    let work: Work = Box::new(work);
    if let Err(work) = try_enqueue(work) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(work);
        } else {
            std::thread::spawn(work);
        }
    }
}

fn enqueue(work: Work) -> bool {
    try_enqueue(work).is_ok()
}

fn try_enqueue(work: Work) -> std::result::Result<(), Work> {
    static POOL: OnceLock<mpsc::SyncSender<Work>> = OnceLock::new();
    let pool = POOL.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Work>(8);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..2 {
            let rx = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let Ok(work) = rx.lock().unwrap().recv() else {
                        break;
                    };
                    work();
                }
            });
        }
        tx
    });
    match pool.try_send(work) {
        Ok(()) => Ok(()),
        Err(mpsc::TrySendError::Full(work) | mpsc::TrySendError::Disconnected(work)) => Err(work),
    }
}

#[derive(Debug, Clone)]
pub(super) struct Job<K, T> {
    key: Option<K>,
    result: Arc<Mutex<Option<Result<T, ()>>>>,
    worker: std::sync::Weak<()>,
    pub failed: bool,
    pub loading: bool,
}

impl<K, T> Default for Job<K, T> {
    fn default() -> Self {
        Self {
            key: None,
            result: Default::default(),
            worker: Default::default(),
            failed: false,
            loading: false,
        }
    }
}

impl<K: PartialEq, T: Send + 'static> Job<K, T> {
    // Detach the publication slot immediately, even if this view never paints
    // again. The worker's lifetime still gates submission of its replacement.
    pub fn use_cached(&mut self) {
        self.loading = false;
        if self.key.take().is_some() {
            self.result = Default::default();
        }
        self.failed = false;
    }

    pub fn ready(&self) -> bool {
        self.loading
            && ((self.key.is_none() && !self.busy())
                || self.result.try_lock().is_ok_and(|slot| slot.is_some()))
    }

    pub fn busy(&self) -> bool {
        self.worker.strong_count() != 0
    }

    pub fn request(&mut self, key: K, build: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        if let Some(active) = &self.key {
            if self.failed && active == &key {
                return None;
            }
            if !self.failed {
                self.loading = true;
                let result = self.result.try_lock().ok()?.take()?;
                if active == &key {
                    self.loading = false;
                    match result {
                        Ok(value) => {
                            self.key = None;
                            return Some(value);
                        }
                        Err(()) => {
                            self.failed = true;
                            return None;
                        }
                    }
                }
            }
        }
        self.failed = false;
        self.loading = true;
        self.key = None;
        if self.busy() {
            return None;
        }
        let worker = Arc::new(());
        self.worker = Arc::downgrade(&worker);
        let slot = Arc::downgrade(&self.result);
        if enqueue(Box::new(move || {
            let _worker = worker;
            if slot.strong_count() == 0 {
                return;
            }
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(build)).map_err(|_| ());
            if let Some(slot) = slot.upgrade() {
                *slot.lock().unwrap() = Some(result);
            }
            super::terminal::wake_active_event_loop();
        })) {
            self.key = Some(key);
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Navigation {
    destination: Option<usize>,
    pub delta: isize,
}

impl Navigation {
    pub fn edge(&mut self, end: bool) {
        self.go_to(if end { usize::MAX } else { 0 });
    }
    pub fn go_to(&mut self, row: usize) {
        self.destination = Some(row);
        self.delta = 0;
    }
    pub fn take_destination(&mut self) -> Option<usize> {
        self.destination.take()
    }
    pub fn pending(&self) -> bool {
        self.destination.is_some() || self.delta != 0
    }
    pub fn shift(&mut self, direction: isize, amount: usize) {
        self.delta = self
            .delta
            .saturating_add(direction.signum() * amount as isize);
    }
    pub fn apply(&mut self, current: usize, max: usize) -> usize {
        let start = self.destination.take().unwrap_or(current).min(max);
        start
            .saturating_add_signed(std::mem::take(&mut self.delta))
            .min(max)
    }

    pub fn apply_transcript(&mut self, current: usize, max: usize) -> usize {
        // End follows future output until the user scrolls away from the tail.
        if self.destination.unwrap_or(current) == usize::MAX && self.delta == 0 {
            self.destination = None;
            usize::MAX
        } else {
            self.apply(current, max)
        }
    }
}

pub(super) type ArtifactJob =
    Job<TaskArtifactPreviewCacheKey, (TaskArtifactPreviewCache, TranscriptFoldState)>;

impl TuiApp {
    pub(super) fn layouts_loading(&self) -> bool {
        self.layout
            .pane_hits
            .iter()
            .filter_map(|p| p.tab_id)
            .any(|id| {
                self.artifact_jobs.get(&id).is_some_and(|j| j.loading)
                    || self
                        .tabs
                        .iter()
                        .find(|t| t.id == id)
                        .is_some_and(|t| match &t.kind {
                            MainTabKind::File(f) => f.layout.job.loading,
                            MainTabKind::GitDiff(d) => d.preparing(),
                            _ => false,
                        })
            })
    }

    pub(super) fn retain_layouts(&mut self) {
        let visible: Vec<_> = self
            .layout
            .pane_hits
            .iter()
            .filter_map(|p| p.tab_id)
            .collect();
        self.artifact_jobs
            .retain(|id, _| self.tabs.iter().any(|t| t.id == *id));
        self.layout_recency
            .retain(|id| !visible.contains(id) && self.tabs.iter().any(|t| t.id == *id));
        for &id in &visible {
            if self.artifact_jobs.contains_key(&id)
                || self
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .is_some_and(|t| match &t.kind {
                        MainTabKind::File(f) => matches!(f.content, FileContent::Large(_)),
                        MainTabKind::GitDiff(d) => d.large(),
                        _ => false,
                    })
            {
                self.layout_recency.push(id);
            }
        }
        let hidden = self
            .layout_recency
            .iter()
            .filter(|id| !visible.contains(id))
            .count();
        for id in self.layout_recency.drain(..hidden.saturating_sub(2)) {
            if let Some(job) = self.artifact_jobs.get_mut(&id) {
                job.use_cached();
                self.task_artifact_preview_cache.remove(&id);
            }
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                match &mut tab.kind {
                    MainTabKind::File(f) => f.evict_layout(),
                    MainTabKind::GitDiff(d) => d.evict_layout(),
                    _ => {}
                }
            }
        }
    }
}

#[test]
fn large_preview_delayed_job_discards_obsolete_result() {
    let mut job = Job::default();
    let (started, running) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let obsolete = Arc::downgrade(&job.result);
    assert_eq!(
        job.request(1, move || {
            started.send(()).unwrap();
            rx.recv().unwrap();
            1
        }),
        None
    );
    running.recv().unwrap();
    job.use_cached();
    assert!(obsolete.upgrade().is_none());
    assert!(!job.loading);
    assert_eq!(job.request(2, || panic!("superseded")), None);
    assert!(job.loading);
    assert_eq!(job.key, None);
    tx.send(()).unwrap();
    let start = std::time::Instant::now();
    loop {
        if let Some(value) = job.request(3, || 3) {
            assert_eq!(value, 3);
            break;
        }
        assert!(start.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
