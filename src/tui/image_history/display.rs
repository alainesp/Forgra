//! Read-only, worker-side access. Neither document text nor a receipt can
//! choose a history directory. Resolve those through the owning record.
use std::collections::HashSet;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, task_metadata_path, task_root, tasks_root};
use crate::explain_visual_store::record_images_dir;
use crate::hashing::sha256_hex;
use crate::log_redaction::redact_transcript_text;
use crate::plan_visual_store::summary_images_dir;
use crate::tui::ask_chat::AskKey;
use crate::ui_preview_store::preview_images_dir;

use super::{
    ImageStore, Metadata, Original, Owner, Provenance, Resolved, codec,
    source::{self, direct},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::tui) enum Scope {
    Session(Uuid, Option<AskKey>),
    Step(Uuid, String, Option<u32>),
    Artifact(Utf8PathBuf),
    UiPreview(Uuid),
    PlanVisual(Uuid),
    ExplainVisual(Uuid),
}

#[derive(Default, Debug)]
pub(in crate::tui) struct Catalog {
    pub entries: Vec<Metadata>,
    // Also remember retired IDs. A receipt outside this set is missing,
    // whereas one superseded by a correction must stay invisible.
    pub known: HashSet<Uuid>,
    pub failure: Option<String>,
    legacy: Option<ImageStore>,
    turns: Vec<(Option<u64>, ImageStore)>,
}

impl Scope {
    pub(in crate::tui) fn load(&self, base: &Utf8Path) -> Result<Catalog> {
        #[cfg(test)]
        crate::tui::guarded_fs::check();
        let mut catalog = Catalog::default();
        match self {
            Self::Session(session, ask) => {
                let record = if let Some(key) = ask {
                    direct(base, &key.dir(base).join("session.json"))?;
                    direct(base, &key.dir(base).join("muse.json"))?;
                    direct(base, &task_metadata_path(&task_root(base, key.task)))?;
                    let (store, meta) = key.validated_task(base)?;
                    if meta.is_user_ask() && key.sequence != 0 {
                        catalog.add(ImageStore::execution(&store, "ask", key.sequence)?)?;
                    }
                    // Viewing an answer does not require a saved continuation.
                    let Some(record) = key.load(base)? else {
                        return Ok(catalog);
                    };
                    record
                } else {
                    ImageStore::chat_record(base, *session)?
                };
                ensure!(record.id == *session, "Incorrect image session");
                if ask.is_none() {
                    for inherited in ImageStore::inherited(base, *session)? {
                        let index = inherited.index(&mut catalog.known);
                        catalog.add_turn(index);
                    }
                    // Persistent background output has no active turn to own
                    // its images; expose the chat-scoped background store.
                    let background = ImageStore::chat_background(base, *session);
                    let index = background.index(&mut catalog.known);
                    catalog.add_turn(index);
                }
                for turn in record.turns {
                    let store = ImageStore::turn(
                        base,
                        *session,
                        turn.index,
                        turn.turn_generation.unwrap_or_default(),
                        *ask,
                    );
                    if turn.turn_generation.is_some() {
                        // The validated record supplies both the turn and generation.
                        // Avoid rereading the entire session for every manifest.
                        // Opening bytes always checks the live owner again.
                        let dir = ImageStore::turn_directory(base, *session, turn.index, *ask);
                        let index = store.index_at(&dir, &mut catalog.known);
                        catalog.add_turn(index);
                    }
                    catalog.turns.push((turn.turn_generation, store));
                }
            }
            Self::Step(task, step, seq) => {
                direct(base, &task_metadata_path(&task_root(base, *task)))?;
                let store = ArtifactStore::open(base, *task)?;
                let sequence = match seq {
                    Some(number) => *number,
                    None => {
                        store
                            .read_metadata()?
                            .latest_step_execution(step)
                            .context("Missing image execution")?
                            .sequence
                    }
                };
                catalog.add(ImageStore::execution(&store, step, sequence)?)?;
            }
            Self::Artifact(path) => {
                let root = tasks_root(base);
                let task = path
                    .strip_prefix(&root)?
                    .iter()
                    .next()
                    .context("Missing task")?
                    .parse()?;
                direct(base, &task_metadata_path(&task_root(base, task)))?;
                let store = ArtifactStore::open(base, task)?;
                let metadata = store.read_metadata()?;
                let execution = metadata
                    .step_executions
                    .iter()
                    .find(|e| Some(store.root().join(&e.execution_dir).as_path()) == path.parent())
                    .context("Unknown execution path")?;
                catalog.add(ImageStore::execution(
                    &store,
                    &execution.step_id,
                    execution.sequence,
                )?)?;
            }
            Self::UiPreview(_) | Self::PlanVisual(_) | Self::ExplainVisual(_) => {}
        }
        Ok(catalog)
    }
}

impl Catalog {
    pub(in crate::tui) fn direct_offsets(
        &self,
        scope: &Scope,
    ) -> impl Iterator<Item = (Uuid, usize)> {
        self.entries
            .iter()
            .filter(move |m| {
                m.direct
                    && m.preferred
                    && m.placement.start > 0
                    && !(m.ask_answer() && matches!(scope, Scope::Session(..)))
            })
            .map(|m| (m.id, m.placement.start))
    }

    fn add_turn(&mut self, index: Result<Vec<Metadata>>) {
        match index {
            Ok(entries) => self.entries.extend(entries),
            Err(error) => {
                self.failure = Some(redact_transcript_text(&error.to_string()));
            }
        }
    }

    fn add(&mut self, store: ImageStore) -> Result<()> {
        self.entries.extend(store.index(&mut self.known)?);
        self.legacy = Some(store);
        Ok(())
    }

    // A download link can select a saved generation only when the provider
    // verified that destination for this exact turn or execution.
    pub(in crate::tui) fn generation(
        &self,
        source: &OriginalRef,
        path: &Utf8Path,
    ) -> Option<&Metadata> {
        self.entries.iter().rev().find(|entry| {
            entry.direct
                && entry.owner() == &source.owner
                && entry.generation_path.as_deref() == Some(path)
        })
    }

    pub(in crate::tui) fn legacy(
        &self,
        path: &str,
        generation: Option<u64>,
        answer: bool,
    ) -> Option<OriginalRef> {
        let store = if answer || self.turns.is_empty() {
            self.legacy.as_ref()?
        } else {
            // Old sessions can lack a generation, or start a page after its prompt.
            &self
                .turns
                .iter()
                .rev()
                .find(|(g, _)| *g == generation)
                .or_else(|| self.turns.iter().find(|(g, _)| g.is_none()))
                .or_else(|| self.turns.last().filter(|_| generation.is_none()))?
                .1
        };
        Some(OriginalRef::new(store, Reference::Current(path.to_owned())))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Reference {
    Current(String),
    Saved(Uuid, usize, Option<String>),
    UiPreviewFile { filename: String, digest: String },
    PlanVisualFile { filename: String, digest: String },
    ExplainVisualFile { filename: String, digest: String },
}

// Preview keys need the immutable read identity only. The store's shared
// completion receipt belongs to writers and must not travel with cache keys.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in crate::tui) struct OriginalRef {
    base: Utf8PathBuf,
    owner: Owner,
    source: Reference,
}

impl Metadata {
    pub(in crate::tui) fn owner(&self) -> &Owner {
        &self.store.owner
    }
    pub(in crate::tui) fn original_ref(&self) -> OriginalRef {
        OriginalRef::new(
            &self.store,
            Reference::Saved(self.id, self.revision, self.digest.clone()),
        )
    }
    pub(in crate::tui) fn ask_answer(&self) -> bool {
        matches!(&self.store.owner, Owner::Execution{step,..} if step=="ask")
    }
}

impl OriginalRef {
    fn new(store: &ImageStore, source: Reference) -> Self {
        Self {
            base: store.base.clone(),
            owner: store.owner.clone(),
            source,
        }
    }

    /// Content-addressed UI preview image under
    /// `.forgra/ui-previews/<preview_id>/images/<filename>`. Reads go through
    /// `source::read`, enforcing containment, symlink/reparse rejection,
    /// no hard links, size caps, and the SHA-256 digest recorded at ingest.
    pub(in crate::tui) fn ui_preview(
        base: &Utf8Path,
        preview_id: Uuid,
        filename: &str,
        digest: &str,
    ) -> Self {
        Self {
            base: base.to_owned(),
            owner: Owner::UiPreview { preview_id },
            source: Reference::UiPreviewFile {
                filename: filename.to_owned(),
                digest: digest.to_owned(),
            },
        }
    }

    /// Content-addressed Plan Visual Summary image under
    /// `.forgra/plan-visuals/<visual_id>/images/<filename>`. Reads go through
    /// `source::read`, enforcing containment, symlink/reparse rejection,
    /// no hard links, size caps, and the SHA-256 digest recorded at ingest.
    pub(in crate::tui) fn plan_visual(
        base: &Utf8Path,
        visual_id: Uuid,
        filename: &str,
        digest: &str,
    ) -> Self {
        Self {
            base: base.to_owned(),
            owner: Owner::PlanVisual { visual_id },
            source: Reference::PlanVisualFile {
                filename: filename.to_owned(),
                digest: digest.to_owned(),
            },
        }
    }

    /// Content-addressed Question Explain diagram image under
    /// `.forgra/explain-visuals/<visual_id>/images/<filename>`. Reads go through
    /// `source::read`, enforcing containment, symlink/reparse rejection,
    /// no hard links, size caps, and the SHA-256 digest recorded at ingest.
    pub(in crate::tui) fn explain_visual(
        base: &Utf8Path,
        visual_id: Uuid,
        filename: &str,
        digest: &str,
    ) -> Self {
        Self {
            base: base.to_owned(),
            owner: Owner::ExplainVisual { visual_id },
            source: Reference::ExplainVisualFile {
                filename: filename.to_owned(),
                digest: digest.to_owned(),
            },
        }
    }

    pub(in crate::tui) fn preview_scope(&self) -> Scope {
        match self.owner {
            Owner::UiPreview { preview_id } => Scope::UiPreview(preview_id),
            Owner::PlanVisual { visual_id } => Scope::PlanVisual(visual_id),
            Owner::ExplainVisual { visual_id } => Scope::ExplainVisual(visual_id),
            _ => Scope::UiPreview(Uuid::nil()),
        }
    }

    pub(in crate::tui) fn external(&self, path: &Utf8Path) -> bool {
        path.is_absolute()
            && !path.starts_with(&self.base)
            && !path
                .iter()
                .any(|part| part.eq_ignore_ascii_case("generated_images"))
    }

    pub(in crate::tui) fn current_file(&self) -> bool {
        matches!(self.source, Reference::Current(_))
    }

    fn read(&self) -> Result<Resolved> {
        #[cfg(test)]
        crate::tui::guarded_fs::check();
        let store = ImageStore {
            base: self.base.clone(),
            owner: self.owner.clone(),
            last: Default::default(),
        };
        match &self.source {
            Reference::UiPreviewFile { filename, digest } => {
                let Owner::UiPreview { preview_id } = self.owner else {
                    bail!("Invalid UI preview image owner");
                };
                read_content_addressed_image(
                    &self.base,
                    &preview_images_dir(&self.base, preview_id),
                    filename,
                    digest,
                    "UI preview",
                )
            }
            Reference::PlanVisualFile { filename, digest } => {
                let Owner::PlanVisual { visual_id } = self.owner else {
                    bail!("Invalid plan visual image owner");
                };
                read_content_addressed_image(
                    &self.base,
                    &summary_images_dir(&self.base, visual_id),
                    filename,
                    digest,
                    "plan visual",
                )
            }
            Reference::ExplainVisualFile { filename, digest } => {
                let Owner::ExplainVisual { visual_id } = self.owner else {
                    bail!("Invalid explain visual image owner");
                };
                read_content_addressed_image(
                    &self.base,
                    &record_images_dir(&self.base, visual_id),
                    filename,
                    digest,
                    "explain visual",
                )
            }
            Reference::Current(path) => store.current_file(path),
            Reference::Saved(id, revision, digest) => {
                if let Owner::Inherited { session, .. } = store.owner {
                    ImageStore::chat_record(&store.base, session)?;
                }
                let dir = store.directory()?;
                let manifest = store.manifest(&dir)?;
                let entry = manifest
                    .current()
                    .find(|e| e.id == *id)
                    .context("Image no longer current")?;
                ensure!(
                    manifest.current.get(&entry.message).map_or(0, |r| r.number) == *revision
                        && entry.digest() == digest.as_deref(),
                    "Image changed"
                );
                store.original(entry)
            }
        }
    }

    pub(in crate::tui) fn decode(&self) -> Result<(image::DynamicImage, String, Provenance)> {
        let resolved = self.read()?;
        let (meta, frame) = codec::decode(&resolved.bytes)?;
        if self.current_file() {
            check_extension(&resolved.path, &meta)?;
        }
        Ok((
            frame.context("Too large to preview")?,
            meta.digest,
            resolved.provenance,
        ))
    }

    pub(in crate::tui) fn viewer_path(
        &self,
        expected: Option<&str>,
    ) -> Result<Option<Utf8PathBuf>> {
        let Resolved { path, bytes, .. } = self.read()?;
        if expected.is_some_and(|d| sha256_hex(&bytes) != d) {
            return Ok(None);
        }
        let meta = codec::inspect(&bytes)?;
        check_extension(&path, &meta)?;
        ensure!(
            !self.current_file() || meta.preview,
            "Image exceeds decoding limits"
        );
        Ok(Some(path))
    }
}

fn read_content_addressed_image(
    base: &Utf8Path,
    images_dir: &Utf8Path,
    filename: &str,
    digest: &str,
    kind: &str,
) -> Result<Resolved> {
    ensure!(
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            && filename.split_once('.').is_some_and(|(stem, ext)| {
                stem == digest && matches!(ext, "png" | "jpg" | "bmp" | "gif" | "webp")
            }),
        "Invalid {kind} image reference"
    );
    let path = images_dir.join(filename);
    let bytes = source::read(base, &path)?;
    ensure!(sha256_hex(&bytes) == digest, "Stored {kind} image changed");
    Ok(Resolved {
        path,
        bytes,
        provenance: Provenance::Saved,
    })
}

fn check_extension(path: &Utf8Path, meta: &Original) -> Result<()> {
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    ensure!(
        ext == meta.extension || (ext == "jpeg" && meta.extension == "jpg"),
        "Image content does not match file extension"
    );
    Ok(())
}
