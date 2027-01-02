//! Durable storage, isolated disposable workspace preparation/cleanup,
//! strict single-diagram PNG ingestion, caching, and bounded retention for
//! Question Explain visuals under `.forgra/explain-visuals/<id>/`. All
//! operations here touch disk and must run on background workers, never on
//! the TUI UI thread.
use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    explain_visual_dir, explain_visuals_root, read_json, write_atomic_bytes,
    write_atomic_bytes_noclobber, write_json,
};
use crate::git::GitRepo;
use crate::hashing::sha256_hex;
use crate::log_redaction::{redact_transcript_text, scrub_images};
use crate::ui_preview_types::valid_relative_path;

pub const EXPLAIN_VISUAL_TIMEOUT_SECS: u64 = 5 * 60;
pub const EXPLAIN_VISUAL_MAX_RETAINED: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplainDiagramAsset {
    pub filename: String,
    pub digest: String,
    pub extension: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    pub previewable: bool,
    pub caption: String,
    pub original_relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExplainDiagramSlot {
    Available(ExplainDiagramAsset),
    Unavailable {
        original_relative_path: String,
        caption: String,
        reason: String,
    },
}

impl ExplainDiagramSlot {
    pub fn caption(&self) -> &str {
        match self {
            Self::Available(asset) => &asset.caption,
            Self::Unavailable { caption, .. } => caption,
        }
    }

    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplainVisualRecord {
    pub version: u32,
    pub id: Uuid,
    pub created_at: OffsetDateTime,
    pub cache_key: String,
    pub context_digest: String,
    pub prompt_hash: String,
    pub role_fingerprint: String,
    pub text: String,
    pub cost: String,
    pub diagram: ExplainDiagramSlot,
}

pub fn record_path(base: &Utf8Path, visual_id: Uuid) -> Utf8PathBuf {
    explain_visual_dir(base, visual_id).join("explanation.json")
}

pub fn record_images_dir(base: &Utf8Path, visual_id: Uuid) -> Utf8PathBuf {
    explain_visual_dir(base, visual_id).join("images")
}

pub fn compute_cache_key(
    context_digest: &str,
    prompt_hash: &str,
    role_fingerprint: &str,
) -> String {
    sha256_hex(format!("{context_digest}\n{prompt_hash}\n{role_fingerprint}").as_bytes())
}

fn validate_record(record: &ExplainVisualRecord) -> Result<()> {
    ensure!(
        record.version == 1,
        "Unsupported explain visual version {}",
        record.version
    );
    ensure!(
        !record.text.trim().is_empty(),
        "Explain visual text must be non-empty"
    );
    if let ExplainDiagramSlot::Available(asset) = &record.diagram {
        ensure!(
            asset.digest.len() == 64
                && asset
                    .digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && asset.filename == format!("{}.{}", asset.digest, asset.extension)
                && matches!(
                    asset.extension.as_str(),
                    "png" | "jpg" | "webp" | "gif" | "bmp"
                )
                && asset.width > 0
                && asset.height > 0
                && asset.previewable
                && valid_relative_path(&asset.original_relative_path)
                && asset.original_relative_path.starts_with("images/"),
            "Invalid explain visual image metadata {:?}",
            asset.filename
        );
    }
    Ok(())
}

pub fn load_record(base: &Utf8Path, visual_id: Uuid) -> Result<ExplainVisualRecord> {
    let record: ExplainVisualRecord = read_json(record_path(base, visual_id))?;
    validate_record(&record)?;
    ensure!(
        record.id == visual_id,
        "Explain visual record ID {} does not match directory {}",
        record.id,
        visual_id
    );
    Ok(record)
}

pub fn save_record(base: &Utf8Path, record: &ExplainVisualRecord) -> Result<()> {
    validate_record(record)?;
    let dir = explain_visual_dir(base, record.id);
    fs::create_dir_all(&dir)?;
    write_json(record_path(base, record.id), record)
}

/// Returns `true` only when the record carries an `Available` diagram whose
/// content-addressed image file is present, non-redirected from `base`,
/// decodable, and matches its recorded SHA-256 digest.
pub fn record_diagram_present(base: &Utf8Path, record: &ExplainVisualRecord) -> bool {
    let ExplainDiagramSlot::Available(asset) = &record.diagram else {
        return false;
    };
    let path = record_images_dir(base, record.id).join(&asset.filename);
    crate::tui::image_history::read_and_validate_image(base, &path)
        .is_ok_and(|validated| validated.digest == asset.digest && validated.preview)
}

/// Look up the newest valid cached explanation whose diagram is `Available`
/// and verified on disk. Degraded/no-diagram or missing-image records are
/// bypassed so subsequent requests can generate a fresh diagram.
pub fn find_cached_record(base: &Utf8Path, cache_key: &str) -> Option<ExplainVisualRecord> {
    if cache_key.is_empty() {
        return None;
    }
    let root = explain_visuals_root(base);
    if !root.exists() {
        return None;
    }
    let mut best: Option<ExplainVisualRecord> = None;
    for entry in fs::read_dir(&root).ok()? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let Ok(record) = load_record(base, id) else {
            continue;
        };
        if record.cache_key != cache_key {
            continue;
        }
        if !record_diagram_present(base, &record) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|current| (record.created_at, record.id) > (current.created_at, current.id))
        {
            best = Some(record);
        }
    }
    best
}

pub struct PreparedExplainVisualWorkspace {
    base: Utf8PathBuf,
    pub visual_id: Uuid,
    pub workspace_root: Utf8PathBuf,
    pub question_path: Utf8PathBuf,
    pub images_dir: Utf8PathBuf,
    cleaned: bool,
}

impl Drop for PreparedExplainVisualWorkspace {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup_inner();
        }
    }
}

impl PreparedExplainVisualWorkspace {
    pub fn cleanup(mut self) {
        let _ = self.cleanup_inner();
    }

    fn cleanup_inner(&mut self) -> Result<()> {
        if self.cleaned {
            return Ok(());
        }
        self.cleaned = true;
        if self.workspace_root.exists() {
            fs::remove_dir_all(&self.workspace_root)?;
        }
        let visual_dir = explain_visual_dir(&self.base, self.visual_id);
        if visual_dir.exists() && !record_path(&self.base, self.visual_id).exists() {
            let _ = fs::remove_dir_all(&visual_dir);
        }
        Ok(())
    }
}

fn ensure_forgra_excluded_for_base(base: &Utf8Path) {
    if let Some(repo) = GitRepo::discover(base).ok().flatten() {
        let _ = repo.ensure_forgra_excluded();
    }
}

/// Prepare a strictly isolated disposable workspace under
/// `.forgra/explain-visuals/<visual_id>/workspace/` containing ONLY
/// `./question.json` and an empty `./images/` directory.
pub fn prepare_workspace(
    base: &Utf8Path,
    visual_id: Uuid,
    context_json: &str,
) -> Result<PreparedExplainVisualWorkspace> {
    ensure_forgra_excluded_for_base(base);
    let visual_dir = explain_visual_dir(base, visual_id);
    let workspace_root = visual_dir.join("workspace");
    if workspace_root.exists() {
        fs::remove_dir_all(&workspace_root)?;
    }
    let images_dir = workspace_root.join("images");
    fs::create_dir_all(&images_dir).with_context(|| {
        format!("creating isolated explain visual workspace at {workspace_root}")
    })?;
    let question_path = workspace_root.join("question.json");
    let prepared = PreparedExplainVisualWorkspace {
        base: base.to_owned(),
        visual_id,
        workspace_root,
        question_path: question_path.clone(),
        images_dir,
        cleaned: false,
    };
    write_atomic_bytes(&question_path, context_json.as_bytes())
        .with_context(|| format!("staging question context to {question_path}"))?;
    Ok(prepared)
}

/// Startup sweep (owning TUI only): remove leftover `workspace/` directories
/// and orphaned incomplete `<visual_id>/` directories lacking
/// `explanation.json`, while preserving any IDs in `active_ids`.
pub fn cleanup_stale_workspaces(base: &Utf8Path, active_ids: &BTreeSet<Uuid>) -> Result<()> {
    let root = explain_visuals_root(base);
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        if active_ids.contains(&id) {
            continue;
        }
        let visual_dir = explain_visual_dir(base, id);
        let workspace = visual_dir.join("workspace");
        if workspace.exists() {
            let _ = fs::remove_dir_all(&workspace);
        }
        if !record_path(base, id).exists() {
            let _ = fs::remove_dir_all(&visual_dir);
        }
    }
    Ok(())
}

fn sanitize_caption(raw: &str) -> String {
    let collapsed = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let compact = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(160).collect()
}

fn truncate_reason(reason: &str) -> String {
    let one_line = reason.replace(['\n', '\r'], " ");
    if one_line.chars().count() <= 300 {
        one_line
    } else {
        one_line.chars().take(300).collect()
    }
}

fn normalize_workspace_image_dest(raw_dest: &str) -> Result<(String, String)> {
    let trimmed = raw_dest.trim();
    ensure!(!trimmed.is_empty(), "Empty image path");
    ensure!(
        !trimmed.contains("://")
            && !trimmed
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:")),
        "Remote or inline image URLs are not allowed"
    );
    ensure!(
        !trimmed.contains('\\'),
        "Image path must use forward slashes under images/"
    );
    let stripped = trimmed.strip_prefix("./").unwrap_or(trimmed);
    ensure!(valid_relative_path(stripped), "Invalid relative image path");
    let Some(subpath) = stripped.strip_prefix("images/") else {
        bail!("Image path must stay inside images/");
    };
    ensure!(
        valid_relative_path(subpath),
        "Invalid relative image path inside images/"
    );
    Ok((stripped.to_owned(), subpath.to_owned()))
}

/// Strictly validate and content-address a single generated diagram under
/// `workspace_images_dir`. Missing or invalid diagrams degrade gracefully to
/// `ExplainDiagramSlot::Unavailable` with redacted reasons and captions.
pub fn ingest_diagram(
    base: &Utf8Path,
    visual_id: Uuid,
    workspace_images_dir: &Utf8Path,
    raw: Option<(&str, &str)>,
) -> ExplainDiagramSlot {
    let Some((raw_dest, raw_caption)) = raw else {
        return ExplainDiagramSlot::Unavailable {
            original_relative_path: String::new(),
            caption: String::new(),
            reason: "No diagram was generated".into(),
        };
    };
    let caption = sanitize_caption(&redact_transcript_text(&scrub_images(raw_caption)));
    let unavailable = |reason: String| ExplainDiagramSlot::Unavailable {
        original_relative_path: truncate_reason(&redact_transcript_text(&scrub_images(
            raw_dest.trim(),
        ))),
        caption: caption.clone(),
        reason: truncate_reason(&redact_transcript_text(&reason)),
    };
    let (normalized, subpath) = match normalize_workspace_image_dest(raw_dest) {
        Ok(pair) => pair,
        Err(error) => return unavailable(format!("{error:#}")),
    };
    let resolved = workspace_images_dir.join(&subpath);
    let validated =
        match crate::tui::image_history::read_and_validate_image(workspace_images_dir, &resolved) {
            Ok(validated) => validated,
            Err(error) => return unavailable(format!("{error:#}")),
        };
    if !validated.preview {
        return unavailable("Image exceeds decoding limits".into());
    }
    let dest_dir = record_images_dir(base, visual_id);
    if let Err(error) = fs::create_dir_all(&dest_dir) {
        return unavailable(format!("{error:#}"));
    }
    let dest = dest_dir.join(&validated.filename);
    match write_atomic_bytes_noclobber(&dest, &validated.bytes) {
        Ok(true) => {}
        Ok(false) => {
            if !crate::tui::image_history::read_and_validate_image(base, &dest)
                .is_ok_and(|existing| existing.digest == validated.digest && existing.preview)
            {
                return unavailable("Stored explain diagram image is corrupt".into());
            }
        }
        Err(error) => return unavailable(format!("{error:#}")),
    }
    ExplainDiagramSlot::Available(ExplainDiagramAsset {
        filename: validated.filename,
        digest: validated.digest,
        extension: validated.extension,
        width: validated.width,
        height: validated.height,
        size: validated.size,
        previewable: validated.preview,
        caption,
        original_relative_path: normalized,
    })
}

pub fn prune_old_records(
    base: &Utf8Path,
    keep_ids: &BTreeSet<Uuid>,
    max_retained: usize,
) -> Result<()> {
    let root = explain_visuals_root(base);
    if !root.exists() {
        return Ok(());
    }
    let mut records: Vec<ExplainVisualRecord> = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        if let Ok(record) = load_record(base, id) {
            records.push(record);
        }
    }
    records.sort_by_key(|record| (record.created_at, record.id));
    let mut remaining = records.len();
    for record in &records {
        if remaining <= max_retained {
            break;
        }
        if keep_ids.contains(&record.id) {
            continue;
        }
        let _ = fs::remove_dir_all(explain_visual_dir(base, record.id));
        remaining -= 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;
    use std::io::Cursor;

    fn png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn make_record(
        id: Uuid,
        created_at: OffsetDateTime,
        cache_key: &str,
        diagram: ExplainDiagramSlot,
    ) -> ExplainVisualRecord {
        ExplainVisualRecord {
            version: 1,
            id,
            created_at,
            cache_key: cache_key.to_owned(),
            context_digest: "ctx".into(),
            prompt_hash: "prompt".into(),
            role_fingerprint: "role".into(),
            text: "Overview text.\n\nAlpha — First option.".into(),
            cost: "$0.01".into(),
            diagram,
        }
    }

    #[test]
    fn explain_visual_workspace_isolation_cleanup_and_stale_sweep() {
        let (_temp, root) = temp_utf8_dir();
        let id = Uuid::new_v4();
        let context = r#"{"question":"Which cache?"}"#;
        let prepared = prepare_workspace(&root, id, context).unwrap();

        let mut entries: Vec<String> = fs::read_dir(&prepared.workspace_root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            vec!["images".to_owned(), "question.json".to_owned()]
        );
        assert!(fs::read_dir(&prepared.images_dir).unwrap().next().is_none());
        assert_eq!(
            fs::read_to_string(&prepared.question_path).unwrap(),
            context
        );

        let workspace_path = prepared.workspace_root.clone();
        let visual_dir = explain_visual_dir(&root, id);
        prepared.cleanup();
        assert!(!workspace_path.exists());
        assert!(!visual_dir.exists());

        // RAII Drop on panic removes workspace and unsaved visual directory.
        let panic_id = Uuid::new_v4();
        let panic_root = root.clone();
        let _ = std::panic::catch_unwind(move || {
            let _ws = prepare_workspace(&panic_root, panic_id, "{}").unwrap();
            assert!(
                explain_visual_dir(&panic_root, panic_id)
                    .join("workspace")
                    .exists()
            );
            panic!("simulated crash");
        });
        assert!(!explain_visual_dir(&root, panic_id).exists());

        // Startup stale sweep cleans leftover workspace/ on completed records,
        // removes orphaned incomplete dirs, and preserves active_ids.
        let completed_id = Uuid::new_v4();
        let completed_ws = prepare_workspace(&root, completed_id, "{}").unwrap();
        let completed = make_record(
            completed_id,
            OffsetDateTime::now_utc(),
            "k-completed",
            ExplainDiagramSlot::Unavailable {
                original_relative_path: String::new(),
                caption: String::new(),
                reason: "none".into(),
            },
        );
        save_record(&root, &completed).unwrap();
        std::mem::forget(completed_ws);

        let orphan_id = Uuid::new_v4();
        let orphan_ws = prepare_workspace(&root, orphan_id, "{}").unwrap();
        std::mem::forget(orphan_ws);

        let active_id = Uuid::new_v4();
        let active_ws = prepare_workspace(&root, active_id, "{}").unwrap();

        let mut active = BTreeSet::new();
        active.insert(active_id);
        cleanup_stale_workspaces(&root, &active).unwrap();

        assert!(record_path(&root, completed_id).is_file());
        assert!(
            !explain_visual_dir(&root, completed_id)
                .join("workspace")
                .exists()
        );
        assert!(!explain_visual_dir(&root, orphan_id).exists());
        assert!(active_ws.workspace_root.is_dir());
        active_ws.cleanup();
    }

    #[test]
    fn explain_visual_diagram_containment_validation_and_redaction() {
        let (_temp, root) = temp_utf8_dir();
        let id = Uuid::new_v4();
        let prepared = prepare_workspace(&root, id, "{}").unwrap();

        let red = png_bytes(16, 12, [220, 40, 40, 255]);
        fs::write(prepared.images_dir.join("diagram.png"), &red).unwrap();
        fs::write(prepared.images_dir.join("corrupt.png"), b"not-a-png").unwrap();

        let outside = root.join("outside.png");
        fs::write(&outside, &red).unwrap();
        fs::hard_link(&outside, prepared.images_dir.join("hardlinked.png")).unwrap();

        {
            let big = fs::File::create(prepared.images_dir.join("too-big.png")).unwrap();
            big.set_len(20 * 1024 * 1024 + 1).unwrap();
        }
        {
            let huge = png_bytes(5000, 5000, [0, 0, 0, 255]);
            fs::write(prepared.images_dir.join("too-wide.png"), &huge).unwrap();
        }

        // Valid relative path and ./images/ prefix.
        let secret = "ghp_1234567890abcdefghijklmnopqrstuvwxyzABCD";
        let slot = ingest_diagram(
            &root,
            id,
            &prepared.images_dir,
            Some(("./images/diagram.png", &format!("Decision map {secret}"))),
        );
        match &slot {
            ExplainDiagramSlot::Available(asset) => {
                assert_eq!(asset.original_relative_path, "images/diagram.png");
                assert_eq!(asset.digest, sha256_hex(&red));
                assert_eq!(asset.filename, format!("{}.png", asset.digest));
                assert_eq!(asset.width, 16);
                assert_eq!(asset.height, 12);
                assert!(asset.previewable);
                assert!(!asset.caption.contains(secret));
                assert!(record_images_dir(&root, id).join(&asset.filename).is_file());
            }
            other => panic!("expected available diagram, got {other:?}"),
        }

        // None degrades gracefully.
        let missing = ingest_diagram(&root, id, &prepared.images_dir, None);
        assert!(matches!(missing, ExplainDiagramSlot::Unavailable { .. }));

        // All invalid / unsafe paths degrade cleanly with redacted reasons.
        for bad in [
            "",
            "../question.json",
            "question.json",
            "/abs/x.png",
            "C:/x.png",
            "images\\diagram.png",
            "https://example.com/a.png",
            "data:image/png;base64,AAAA",
            "images/corrupt.png",
            "images/hardlinked.png",
            "images/too-big.png",
            "images/too-wide.png",
            &format!("images/missing-{secret}.png"),
        ] {
            let slot = ingest_diagram(
                &root,
                id,
                &prepared.images_dir,
                Some((bad, &format!("Caption {secret}"))),
            );
            match slot {
                ExplainDiagramSlot::Unavailable {
                    original_relative_path,
                    caption,
                    reason,
                } => {
                    assert!(!original_relative_path.contains(secret), "{bad}");
                    assert!(!caption.contains(secret), "{bad}");
                    assert!(!reason.contains(secret), "{bad}");
                    assert!(!reason.is_empty(), "{bad}");
                }
                ExplainDiagramSlot::Available(_) => {
                    panic!("unsafe or invalid path must not ingest: {bad}");
                }
            }
        }

        prepared.cleanup();
    }

    #[test]
    fn explain_visual_cache_lookup_and_pruning() {
        let (_temp, root) = temp_utf8_dir();
        let key_a = compute_cache_key("ctx-a", "prompt-1", "codex|gpt|high|auto");
        let key_b = compute_cache_key("ctx-b", "prompt-1", "codex|gpt|high|auto");
        assert_ne!(key_a, key_b);
        assert_ne!(
            key_a,
            compute_cache_key("ctx-a", "prompt-2", "codex|gpt|high|auto")
        );
        assert_ne!(
            key_a,
            compute_cache_key("ctx-a", "prompt-1", "codex|gpt|high|full_access")
        );

        let png = png_bytes(16, 12, [40, 120, 220, 255]);

        // Degraded Unavailable record is never returned as a disk cache hit.
        let degraded_id = Uuid::new_v4();
        let degraded = make_record(
            degraded_id,
            OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100),
            &key_a,
            ExplainDiagramSlot::Unavailable {
                original_relative_path: String::new(),
                caption: String::new(),
                reason: "No diagram".into(),
            },
        );
        save_record(&root, &degraded).unwrap();
        assert!(find_cached_record(&root, &key_a).is_none());

        // Valid record with present PNG hits cache.
        let valid_id = Uuid::new_v4();
        let ws = prepare_workspace(&root, valid_id, "{}").unwrap();
        fs::write(ws.images_dir.join("diagram.png"), &png).unwrap();
        let diagram = ingest_diagram(
            &root,
            valid_id,
            &ws.images_dir,
            Some(("images/diagram.png", "Trade-offs")),
        );
        let asset_filename = match &diagram {
            ExplainDiagramSlot::Available(asset) => asset.filename.clone(),
            _ => panic!("expected available diagram"),
        };
        let valid = make_record(
            valid_id,
            OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(50),
            &key_a,
            diagram,
        );
        save_record(&root, &valid).unwrap();
        ws.cleanup();

        let hit = find_cached_record(&root, &key_a).expect("expected disk cache hit");
        assert_eq!(hit.id, valid_id);
        assert!(find_cached_record(&root, &key_b).is_none());

        // Corrupting the stored PNG causes cache lookup to bypass it.
        let stored_png = record_images_dir(&root, valid_id).join(&asset_filename);
        fs::write(&stored_png, b"corrupted").unwrap();
        assert!(find_cached_record(&root, &key_a).is_none());

        // Deleting the stored PNG also bypasses cache.
        fs::remove_file(&stored_png).unwrap();
        assert!(find_cached_record(&root, &key_a).is_none());

        // Pruning retains newest EXPLAIN_VISUAL_MAX_RETAINED while preserving keep_ids.
        let (_prune_temp, prune_root) = temp_utf8_dir();
        let mut ids = Vec::new();
        for i in 0..25u64 {
            let id = Uuid::new_v4();
            let rec = make_record(
                id,
                OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(i as i64),
                &format!("k-{i}"),
                ExplainDiagramSlot::Unavailable {
                    original_relative_path: String::new(),
                    caption: String::new(),
                    reason: "none".into(),
                },
            );
            save_record(&prune_root, &rec).unwrap();
            ids.push(id);
        }
        let protected = ids[0];
        let mut keep = BTreeSet::new();
        keep.insert(protected);
        prune_old_records(&prune_root, &keep, EXPLAIN_VISUAL_MAX_RETAINED).unwrap();

        assert!(
            record_path(&prune_root, protected).is_file(),
            "protected oldest ID must be kept"
        );
        let remaining_count = fs::read_dir(explain_visuals_root(&prune_root))
            .unwrap()
            .count();
        assert_eq!(remaining_count, EXPLAIN_VISUAL_MAX_RETAINED);
        assert!(!record_path(&prune_root, ids[1]).exists());
        assert!(record_path(&prune_root, ids[24]).is_file());
    }
}
