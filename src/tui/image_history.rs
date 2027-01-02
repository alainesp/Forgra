//! Durable assistant output. Never used as input attachments. All operations
//! that touch disk run on a bounded worker. Only provider/command workers wait
//! for receipts, so cancellation cannot race a pending read of a leased tree.
use std::collections::HashMap;
#[cfg(not(test))]
use std::fs;
use std::sync::{OnceLock, mpsc};

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, TranscriptEvent, task_root, write_atomic_bytes_noclobber, write_json,
};
use crate::hashing::sha256_hex;
use crate::tui::ask_chat::AskKey;
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::interactive_sessions::{
    InteractiveSessionRecord, interactive_session_dir, interactive_session_metadata_path,
    read_interactive_session,
};

mod codec;
pub(super) mod display;
pub(super) use reply::Metadata;
mod provider;
mod reply;
pub(crate) use provider::DirectImages;
mod markdown;
#[allow(unused_imports)] // Re-exported for crate consumers and facade boundary tests.
pub(crate) use markdown::Capture;
pub(super) use markdown::{has_image, image_link, json_image_field, supported};
pub(in crate::tui) mod source;
#[cfg(test)]
pub(crate) mod tests;
mod transfer;

// A late provider verification or offset correction can change a manifest
// without appending a transcript event. Wake the next in-memory projection.
static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn notify_revision() {
    REVISION.fetch_add(1, std::sync::atomic::Ordering::Release);
}
pub(super) fn revision() -> u64 {
    REVISION.load(std::sync::atomic::Ordering::Acquire)
}
use source::direct;

pub(crate) const METHOD: &str = "forgra/image";
const MAX_BYTES: u64 = 20 * 1024 * 1024;
pub(super) const MAX_REFERENCES: usize = 1024;
pub(super) const MARKUP_BUDGET: usize = 2 * 1024 * 1024;
const TOTAL: u64 = 100 * 1024 * 1024;
// Keep the existing prose allowance in addition to a full reply of base64.
pub(crate) const MAX_STREAM_BYTES: usize = 32 * 1024 * 1024 + (TOTAL as usize).div_ceil(3) * 4;

pub(crate) fn reference(event: &TranscriptEvent) -> Option<Uuid> {
    match event {
        TranscriptEvent::ToolOutput {
            method: Some(method),
            item_id: Some(id),
            name: None,
            command: None,
            status: None,
            body,
        } if method == METHOD && body.is_empty() => id.parse().ok(),
        _ => None,
    }
}

type Job = Box<dyn FnOnce() + Send>;
fn background<T: Send + 'static>(job: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    #[cfg(test)]
    crate::tui::guarded_fs::check();
    static QUEUE: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<Job>(4);
        let _worker = std::thread::Builder::new()
            .name("image-history".into())
            .spawn(move || {
                for job in receive {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                }
            });
        send
    });
    let (send, receive) = mpsc::sync_channel(1);
    queue
        .send(Box::new(move || {
            let _ = send.send(job());
        }))
        .map_err(|_| anyhow::anyhow!("Image worker unavailable"))?;
    receive.recv().context("Image worker failed")?
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Owner {
    Chat {
        session: Uuid,
        turn: u32,
        generation: u64,
    },
    ChatBackground {
        session: Uuid,
    },
    Ask {
        key: AskKey,
        session: Uuid,
        turn: u32,
        generation: u64,
    },
    Execution {
        task: Uuid,
        step: String,
        sequence: u32,
    },
    Inherited {
        session: Uuid,
        group: Uuid,
    },
    UiPreview {
        preview_id: Uuid,
    },
    PlanVisual {
        visual_id: Uuid,
    },
    ExplainVisual {
        visual_id: Uuid,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct ImageStore {
    base: Utf8PathBuf,
    owner: Owner,
    // The adapter and runner may both see the final answer. Reuse the
    // completion receipt only at handoff, never between assistant messages.
    last: std::sync::Arc<std::sync::Mutex<Option<Receipt>>>,
}

#[derive(Debug)]
enum Receipt {
    Markdown { original: String, retained: String },
    Prepared,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    owner: Owner,
    entries: Vec<Entry>,
    // Only the index changes on a correction. Prior receipts remain resolvable.
    #[serde(default)]
    current: HashMap<String, Revision>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    number: usize,
    ids: Vec<Uuid>,
    // References keep their original IDs when surrounding prose moves.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    moved: HashMap<Uuid, Placement>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Placement {
    span: std::ops::Range<usize>,
    block: Option<std::ops::Range<usize>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: Uuid,
    message: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    block: Option<std::ops::Range<usize>>,
    #[serde(default)]
    direct: bool,
    start: usize,
    end: usize,
    alt: String,
    link: Option<String>,
    source: Source,
    outcome: Outcome,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Source {
    Local(String),
    Inline,
    Provider(String),
    CompletedGeneration {
        home: Utf8PathBuf,
        thread: Uuid,
        turn: String,
        item: String,
        path: Utf8PathBuf,
    },
    Copy {
        owner: Owner,
        reference: Uuid,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Outcome {
    Saved(Original),
    Unavailable(String),
}
#[derive(Debug, Clone)]
pub(crate) struct ValidatedImage {
    pub(crate) bytes: Vec<u8>,
    pub(crate) filename: String,
    pub(crate) digest: String,
    pub(crate) extension: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) size: u64,
    pub(crate) preview: bool,
}

/// Read an image strictly contained under `root` through `source::read`
/// (rejecting symlinks, reparse points, hard links, and files > 20 MiB) and
/// decode/validate it through `codec::decode` (enforcing WebP/JPEG/GIF
/// memory and dimension guards).
pub(crate) fn read_and_validate_image(root: &Utf8Path, path: &Utf8Path) -> Result<ValidatedImage> {
    let bytes = source::read(root, path)?;
    let (meta, _) = codec::decode(&bytes)?;
    let filename = meta.filename()?;
    Ok(ValidatedImage {
        bytes,
        filename,
        digest: meta.digest,
        extension: meta.extension,
        width: meta.width,
        height: meta.height,
        size: meta.size,
        preview: meta.preview,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Original {
    digest: String,
    extension: String,
    width: u32,
    height: u32,
    size: u64,
    preview: bool,
}
impl Original {
    fn filename(&self) -> Result<String> {
        ensure!(
            self.size <= MAX_BYTES
                && self.digest.len() == 64
                && self.digest.bytes().all(|b| b.is_ascii_hexdigit())
                && matches!(
                    self.extension.as_str(),
                    "png" | "jpg" | "bmp" | "gif" | "webp"
                ),
            "Invalid image manifest"
        );
        Ok(format!("{}.{}", self.digest, self.extension))
    }
}
impl Entry {
    fn new(message: String, source: Source) -> Self {
        Self {
            id: Uuid::new_v4(),
            message,
            token: None,
            block: None,
            direct: false,
            start: 0,
            end: 0,
            alt: String::new(),
            link: None,
            source,
            outcome: Outcome::Unavailable("Not captured".into()),
        }
    }
    fn placement(&self) -> Placement {
        Placement {
            span: self.start..self.end,
            block: self.block.clone(),
        }
    }

    fn event(&self) -> TranscriptEvent {
        TranscriptEvent::tool_output(Some(METHOD.into()), None, "")
            .with_item_id(Some(self.id.to_string()))
    }
}

impl ImageStore {
    // A completed Muse checkpoint can outlive the adapter that emitted the
    // references. Only restore IDs belonging to this exact execution.
    pub(crate) fn recovered_events(&self, ids: Vec<Uuid>) -> Result<Vec<TranscriptEvent>> {
        let store = self.clone();
        background(move || {
            let manifest = store.manifest(&store.directory()?)?;
            let by_id: HashMap<_, _> = manifest.current().map(|e| (e.id, e)).collect();
            Ok(ids
                .into_iter()
                .filter_map(|id| by_id.get(&id).map(|e| e.event()))
                .collect())
        })
    }

    pub(super) fn turn(
        base: &Utf8Path,
        session: Uuid,
        turn: u32,
        generation: u64,
        ask: Option<AskKey>,
    ) -> Self {
        Self {
            base: base.to_owned(),
            last: Default::default(),
            owner: match ask {
                Some(key) => Owner::Ask {
                    key,
                    session,
                    turn,
                    generation,
                },
                None => Owner::Chat {
                    session,
                    turn,
                    generation,
                },
            },
        }
    }
    /// Chat-scoped store for persistent background output, which has no
    /// active user turn whose image store could own it.
    pub(crate) fn chat_background(base: &Utf8Path, session: Uuid) -> Self {
        Self {
            base: base.to_owned(),
            last: Default::default(),
            owner: Owner::ChatBackground { session },
        }
    }
    pub(crate) fn execution(store: &ArtifactStore, step: &str, sequence: u32) -> Result<Self> {
        crate::id_validation::validate_step_id(step)?;
        Ok(Self {
            base: store.storage_base()?,
            last: Default::default(),
            owner: Owner::Execution {
                task: store.task_id(),
                step: step.into(),
                sequence,
            },
        })
    }
    fn chat_record(base: &Utf8Path, session: Uuid) -> Result<InteractiveSessionRecord> {
        let path = interactive_session_metadata_path(base, session);
        direct(base, &path)?;
        // The session reader also validates any provider sidecars.
        for name in ["muse.json", "acp.json"] {
            direct(base, &path.with_file_name(name))?;
        }
        read_interactive_session(&path)
    }

    fn session(&self) -> Result<InteractiveSessionRecord> {
        self.checked_session(false)
    }

    fn checked_session(&self, legacy: bool) -> Result<InteractiveSessionRecord> {
        let base = &self.base;
        let (id, record) = match self.owner {
            Owner::Chat { session, .. } | Owner::ChatBackground { session } => {
                (session, Self::chat_record(base, session)?)
            }
            Owner::Ask { key, session, .. } => {
                direct(base, &key.dir(base).join("session.json"))?;
                direct(base, &key.dir(base).join("muse.json"))?;
                direct(
                    base,
                    &crate::artifacts::task_metadata_path(&task_root(base, key.task)),
                )?;
                key.validated_task(base)?;
                (session, key.load(base)?.context("Missing Ask chat")?)
            }
            _ => bail!("Not a chat"),
        };
        ensure!(record.id == id, "Incorrect image session");
        if let Owner::Chat {
            turn, generation, ..
        }
        | Owner::Ask {
            turn, generation, ..
        } = self.owner
        {
            ensure!(
                record.turns.iter().any(|t| t.index == turn
                    && (t.turn_generation == Some(generation)
                        || (legacy && t.turn_generation.is_none()))),
                "Stale image turn"
            );
        }
        Ok(record)
    }
    fn turn_directory(
        base: &Utf8Path,
        session: Uuid,
        turn: u32,
        ask: Option<AskKey>,
    ) -> Utf8PathBuf {
        let root = ask.map_or_else(
            || interactive_session_dir(base, session),
            |key| key.dir(base),
        );
        root.join("images").join(turn.to_string())
    }

    fn directory(&self) -> Result<Utf8PathBuf> {
        let base = &self.base;
        let dir = match &self.owner {
            Owner::Execution {
                task,
                step,
                sequence,
            } => {
                direct(
                    base,
                    &crate::artifacts::task_metadata_path(&task_root(base, *task)),
                )?;
                let store = ArtifactStore::open(base, *task)?;
                let meta = store.read_metadata()?;
                let execution = meta
                    .execution(*sequence)
                    .context("Unknown image execution")?;
                ensure!(
                    meta.id == *task && execution.step_id == *step,
                    "Invalid image execution"
                );
                store.root().join(&execution.execution_dir).join("images")
            }
            Owner::Chat { session, turn, .. } => {
                self.session()?;
                Self::turn_directory(base, *session, *turn, None)
            }
            Owner::ChatBackground { session } => {
                self.session()?;
                interactive_session_dir(base, *session)
                    .join("images")
                    .join("background")
            }
            Owner::Ask {
                key, session, turn, ..
            } => {
                self.session()?;
                Self::turn_directory(base, *session, *turn, Some(*key))
            }
            Owner::Inherited { session, group } => interactive_session_dir(base, *session)
                .join("images")
                .join(group.to_string()),
            Owner::UiPreview { preview_id } => {
                crate::ui_preview_store::preview_images_dir(base, *preview_id)
            }
            Owner::PlanVisual { visual_id } => {
                crate::plan_visual_store::summary_images_dir(base, *visual_id)
            }
            Owner::ExplainVisual { visual_id } => {
                crate::explain_visual_store::record_images_dir(base, *visual_id)
            }
        };
        direct(base, &dir)?;
        Ok(dir)
    }
    fn manifest(&self, dir: &Utf8Path) -> Result<Manifest> {
        let path = dir.join("manifest.json");
        direct(&self.base, &path)?;
        if !path.try_exists()? {
            return Ok(Manifest {
                owner: self.owner.clone(),
                entries: vec![],
                current: HashMap::new(),
            });
        }
        let manifest: Manifest = crate::artifacts::read_json(path)?;
        ensure!(manifest.owner == self.owner, "Foreign image manifest");
        Ok(manifest)
    }
    // Load one original at a time and publish all references for a message
    // in one manifest write. Failed blobs do not consume the remaining quota.
    fn save_entries(
        &self,
        entries: impl IntoIterator<Item = (Entry, Result<Vec<u8>>)>,
    ) -> Result<Vec<Entry>> {
        self.publish(entries.into_iter().map(|(e, b)| (e, Some(b))), |_, _| {})
    }

    fn publish(
        &self,
        entries: impl IntoIterator<Item = (Entry, Option<Result<Vec<u8>>>)>,
        finalize: impl FnOnce(&mut Manifest, usize),
    ) -> Result<Vec<Entry>> {
        let dir = self.directory()?;
        fs::create_dir_all(&dir)?;
        let lock = dir.join("writer.lock");
        direct(&self.base, &lock)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)?;
        file.try_lock().context("Image store busy")?;
        let mut manifest = self.manifest(&dir)?;
        let mut unique = HashMap::new();
        for previous in &manifest.entries {
            if let Outcome::Saved(meta) = &previous.outcome {
                unique.insert(meta.filename()?, meta.size);
            }
        }
        // The exclusive writer lock covers both atomic stages. A crash can
        // leave a staged file, or a published blob without a manifest entry.
        for file in fs::read_dir(&dir)? {
            let file = file?;
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            let staged = name.starts_with(".forgra-write-") && name.ends_with(".tmp");
            let orphan = name.split_once('.').is_some_and(|(hash, ext)| {
                hash.len() == 64
                    && hash.bytes().all(|b| b.is_ascii_hexdigit())
                    && matches!(ext, "jpg" | "gif" | "bmp" | "webp" | "png")
                    && !unique.contains_key(name)
            });
            if (staged || orphan) && file.file_type()?.is_file() {
                fs::remove_file(file.path())?;
            }
        }
        let mut total = unique.values().sum::<u64>();
        let mut persist = |bytes: Vec<u8>| -> Result<Original> {
            let original = codec::inspect(&bytes)?;
            let name = original.filename()?;
            let additional = if unique.contains_key(&name) {
                0
            } else {
                original.size
            };
            ensure!(total + additional <= TOTAL, "Image history exceeds 100 MiB");
            let path = dir.join(&name);
            direct(&self.base, &path)?;
            if path.try_exists()? || !write_atomic_bytes_noclobber(&path, &bytes)? {
                ensure!(
                    sha256_hex(&source::read(&self.base, &path)?) == original.digest,
                    "Corrupt saved original"
                );
            }
            total += additional;
            unique.insert(name, original.size);
            Ok(original)
        };
        let first = manifest.entries.len();
        for (mut entry, bytes) in entries {
            if let Some(bytes) = bytes {
                entry.outcome = match bytes.and_then(&mut persist) {
                    Ok(original) => Outcome::Saved(original),
                    Err(e) => {
                        Outcome::Unavailable(crate::log_redaction::redact_secrets(&e.to_string()))
                    }
                };
            }
            manifest.entries.push(entry);
        }
        // Commit the retained positions and the receipts in the same write.
        finalize(&mut manifest, first);
        direct(&self.base, &dir.join("manifest.json"))?;
        write_json(dir.join("manifest.json"), &manifest)?;
        Ok(manifest.entries.split_off(first))
    }
    fn original(&self, entry: &Entry) -> Result<Resolved> {
        let meta = match &entry.outcome {
            Outcome::Saved(m) => m,
            Outcome::Unavailable(reason) => bail!("{reason}"),
        };
        let path = self.directory()?.join(meta.filename()?);
        if let Ok(bytes) = source::read(&self.base, &path)
            && sha256_hex(&bytes) == meta.digest
        {
            return Ok(Resolved {
                path,
                bytes,
                provenance: Provenance::Saved,
            });
        }
        let (path, bytes) = match &entry.source {
            Source::Local(path) => self.local_file(path, source::Access::Fallback)?,
            // A persisted completion is descriptive only. The initialized
            // provider and its live thread binding are gone on replay.
            _ => bail!("Saved image missing or corrupt"),
        };
        ensure!(
            sha256_hex(&bytes) == meta.digest,
            "Current image differs from history"
        );
        Ok(Resolved {
            path,
            bytes,
            provenance: Provenance::MatchingSource,
        })
    }

    fn current_file(&self, dest: &str) -> Result<Resolved> {
        let (path, bytes) = self.local_file(dest, source::Access::Current)?;
        Ok(Resolved {
            path,
            bytes,
            provenance: Provenance::LegacyCurrentFile,
        })
    }
}

// The viewer and the preview worker must agree on which original was used.
#[derive(Debug, PartialEq)]
pub(crate) enum Provenance {
    Saved,
    MatchingSource,
    LegacyCurrentFile,
}
pub(crate) struct Resolved {
    path: Utf8PathBuf,
    pub bytes: Vec<u8>,
    pub provenance: Provenance,
}
#[cfg(test)]
impl ImageStore {
    pub(crate) fn resolve(&self, id: Uuid) -> Result<Resolved> {
        let store = self.clone();
        background(move || {
            let manifest = store.manifest(&store.directory()?)?;
            store.original(
                manifest
                    .entries
                    .iter()
                    .find(|e| e.id == id)
                    .context("Unknown image reference")?,
            )
        })
    }
    pub(crate) fn legacy(&self, path: String) -> Result<Resolved> {
        let store = self.clone();
        background(move || {
            let resolved = store.current_file(&path)?;
            codec::inspect(&resolved.bytes)?;
            Ok(resolved)
        })
    }
}

pub(super) fn cleanup(base: &Utf8Path, session: Uuid) -> Result<()> {
    let dir = interactive_session_dir(base, session).join("images");
    direct(base, &dir)?;
    if dir.try_exists()? {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}
