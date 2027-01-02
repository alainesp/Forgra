//! Durable storage, isolated disposable workspace preparation/cleanup,
//! strict Markdown image ingestion, caching, and bounded retention for
//! Plan Visual Summaries under `.forgra/plan-visuals/<id>/`. All operations
//! here touch disk and must run on background workers, never on the TUI UI
//! thread.
use std::collections::BTreeSet;
use std::fs;
use std::ops::Range;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    plan_visual_dir, plan_visuals_root, read_json, write_atomic_bytes,
    write_atomic_bytes_noclobber, write_json,
};
use crate::git::GitRepo;
use crate::hashing::sha256_hex;
use crate::log_redaction::{redact_transcript_text, scrub_images};
use crate::ui_preview_store::UiPreviewUsageSummary;
use crate::ui_preview_types::valid_relative_path;

pub const PLAN_VISUAL_TIMEOUT_SECS: u64 = 10 * 60;
pub const PLAN_VISUAL_MAX_RETAINED: usize = 20;
pub const NO_VALID_IMAGES_WARNING: &str =
    "No valid diagram images were generated. Use [ Re-run ] to try again.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanVisualImageAsset {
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
pub enum PlanVisualImageSlot {
    Available(PlanVisualImageAsset),
    Unavailable {
        original_relative_path: String,
        caption: String,
        reason: String,
    },
}

impl PlanVisualImageSlot {
    pub fn caption(&self) -> &str {
        match self {
            Self::Available(asset) => &asset.caption,
            Self::Unavailable { caption, .. } => caption,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanVisualRecord {
    pub version: u32,
    pub id: Uuid,
    pub created_at: OffsetDateTime,
    pub cache_key: String,
    pub plan_digest: String,
    pub prompt_hash: String,
    pub role_fingerprint: String,
    pub markdown: String,
    pub images: Vec<PlanVisualImageSlot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub usage: UiPreviewUsageSummary,
}

pub fn summary_record_path(base: &Utf8Path, visual_id: Uuid) -> Utf8PathBuf {
    plan_visual_dir(base, visual_id).join("summary.json")
}

pub fn summary_images_dir(base: &Utf8Path, visual_id: Uuid) -> Utf8PathBuf {
    plan_visual_dir(base, visual_id).join("images")
}

pub fn compute_cache_key(plan_digest: &str, prompt_hash: &str, role_fingerprint: &str) -> String {
    sha256_hex(format!("{plan_digest}\n{prompt_hash}\n{role_fingerprint}").as_bytes())
}

fn validate_summary_record(record: &PlanVisualRecord) -> Result<()> {
    ensure!(
        record.version == 1,
        "Unsupported plan visual summary version {}",
        record.version
    );
    ensure!(
        !record.markdown.trim().is_empty(),
        "Plan visual summary markdown must be non-empty"
    );
    for slot in &record.images {
        if let PlanVisualImageSlot::Available(asset) = slot {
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
                "Invalid plan visual image metadata {:?}",
                asset.filename
            );
        }
    }
    Ok(())
}

pub fn load_summary(base: &Utf8Path, visual_id: Uuid) -> Result<PlanVisualRecord> {
    let record: PlanVisualRecord = read_json(summary_record_path(base, visual_id))?;
    validate_summary_record(&record)?;
    ensure!(
        record.id == visual_id,
        "Plan visual record ID {} does not match directory {}",
        record.id,
        visual_id
    );
    Ok(record)
}

pub fn save_summary(base: &Utf8Path, record: &PlanVisualRecord) -> Result<()> {
    validate_summary_record(record)?;
    let dir = plan_visual_dir(base, record.id);
    fs::create_dir_all(&dir)?;
    write_json(summary_record_path(base, record.id), record)
}

pub fn summary_images_present(base: &Utf8Path, record: &PlanVisualRecord) -> bool {
    let images_dir = summary_images_dir(base, record.id);
    record.images.iter().all(|slot| match slot {
        PlanVisualImageSlot::Available(asset) => {
            let path = images_dir.join(&asset.filename);
            fs::symlink_metadata(&path)
                .is_ok_and(|meta| meta.is_file() && !crate::path_containment::redirected(&meta))
        }
        PlanVisualImageSlot::Unavailable { .. } => true,
    })
}

pub fn find_cached_summary(base: &Utf8Path, cache_key: &str) -> Option<PlanVisualRecord> {
    if cache_key.is_empty() {
        return None;
    }
    let root = plan_visuals_root(base);
    if !root.exists() {
        return None;
    }
    let mut best: Option<PlanVisualRecord> = None;
    for entry in fs::read_dir(&root).ok()? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let Ok(record) = load_summary(base, id) else {
            continue;
        };
        if record.cache_key != cache_key {
            continue;
        }
        if !summary_images_present(base, &record) {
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

pub struct PreparedPlanVisualWorkspace {
    base: Utf8PathBuf,
    pub visual_id: Uuid,
    pub workspace_root: Utf8PathBuf,
    pub plan_path: Utf8PathBuf,
    pub images_dir: Utf8PathBuf,
    cleaned: bool,
}

impl Drop for PreparedPlanVisualWorkspace {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup_inner();
        }
    }
}

impl PreparedPlanVisualWorkspace {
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
        let visual_dir = plan_visual_dir(&self.base, self.visual_id);
        if visual_dir.exists() && !summary_record_path(&self.base, self.visual_id).exists() {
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
/// `.forgra/plan-visuals/<visual_id>/workspace/` containing ONLY `./plan.md`
/// and an empty `./images/` directory.
pub fn prepare_workspace(
    base: &Utf8Path,
    visual_id: Uuid,
    plan_markdown: &str,
) -> Result<PreparedPlanVisualWorkspace> {
    ensure_forgra_excluded_for_base(base);
    let visual_dir = plan_visual_dir(base, visual_id);
    let workspace_root = visual_dir.join("workspace");
    if workspace_root.exists() {
        fs::remove_dir_all(&workspace_root)?;
    }
    let images_dir = workspace_root.join("images");
    fs::create_dir_all(&images_dir)
        .with_context(|| format!("creating isolated plan visual workspace at {workspace_root}"))?;
    let plan_path = workspace_root.join("plan.md");
    write_atomic_bytes(&plan_path, plan_markdown.as_bytes())
        .with_context(|| format!("staging plan markdown to {plan_path}"))?;
    Ok(PreparedPlanVisualWorkspace {
        base: base.to_owned(),
        visual_id,
        workspace_root,
        plan_path,
        images_dir,
        cleaned: false,
    })
}

/// Startup sweep (owning TUI only): remove leftover `workspace/` directories
/// and orphaned incomplete `<visual_id>/` directories lacking `summary.json`,
/// while preserving any IDs in `active_ids`.
pub fn cleanup_stale_workspaces(base: &Utf8Path, active_ids: &BTreeSet<Uuid>) -> Result<()> {
    let root = plan_visuals_root(base);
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
        let visual_dir = plan_visual_dir(base, id);
        let workspace = visual_dir.join("workspace");
        if workspace.exists() {
            let _ = fs::remove_dir_all(&workspace);
        }
        if !summary_record_path(base, id).exists() {
            let _ = fs::remove_dir_all(&visual_dir);
        }
    }
    Ok(())
}

pub struct IngestedPlanVisual {
    pub markdown: String,
    pub images: Vec<PlanVisualImageSlot>,
    pub warnings: Vec<String>,
}

struct RawEmbed {
    span: Range<usize>,
    dest_url: String,
    alt: String,
}

fn sanitize_caption(raw: &str) -> String {
    let collapsed = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let compact = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(160).collect()
}

fn escape_markdown_alt(caption: &str) -> String {
    let mut out = String::with_capacity(caption.len());
    for ch in caption.chars() {
        if matches!(ch, '\\' | '[' | ']') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Format an image destination so CommonMark always parses it back as an inline
/// image embed, even if the filename contains spaces, parentheses, or angle
/// brackets.
fn format_markdown_dest(dest: &str) -> String {
    if dest
        .bytes()
        .any(|b| b.is_ascii_whitespace() || matches!(b, b'(' | b')' | b'<' | b'>'))
    {
        let mut out = String::with_capacity(dest.len() + 2);
        out.push('<');
        for ch in dest.chars() {
            if matches!(ch, '\\' | '<' | '>') {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('>');
        out
    } else {
        dest.to_owned()
    }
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

fn ingest_one_embed(
    base: &Utf8Path,
    visual_id: Uuid,
    workspace_images_dir: &Utf8Path,
    raw_dest: &str,
    caption: String,
) -> PlanVisualImageSlot {
    let unavailable = |reason: String| PlanVisualImageSlot::Unavailable {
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
    let dest_dir = summary_images_dir(base, visual_id);
    if let Err(error) = fs::create_dir_all(&dest_dir) {
        return unavailable(format!("{error:#}"));
    }
    let dest = dest_dir.join(&validated.filename);
    match write_atomic_bytes_noclobber(&dest, &validated.bytes) {
        Ok(true) => {}
        Ok(false) => match fs::read(&dest) {
            Ok(existing) if sha256_hex(&existing) == validated.digest => {}
            _ => return unavailable("Stored visual summary image is corrupt".into()),
        },
        Err(error) => return unavailable(format!("{error:#}")),
    }
    PlanVisualImageSlot::Available(PlanVisualImageAsset {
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

/// Strictly parse Markdown image embeds (`![...](...)`), validate and
/// content-address each image referenced under `workspace/images/`, degrade
/// individual bad embeds to inline `Unavailable` slots, and never auto-append
/// unembedded files.
pub fn ingest_markdown_images(
    base: &Utf8Path,
    visual_id: Uuid,
    workspace_images_dir: &Utf8Path,
    raw_markdown: &str,
) -> IngestedPlanVisual {
    let mut embeds: Vec<RawEmbed> = Vec::new();
    let mut image_depth: usize = 0;
    let mut current: Option<RawEmbed> = None;

    let mut parser =
        Parser::new_ext(raw_markdown, crate::tui::markdown_options()).into_offset_iter();
    while let Some((event, span)) = parser.next() {
        match event {
            Event::Start(Tag::Image {
                dest_url,
                link_type,
                id,
                ..
            }) => {
                if image_depth == 0 {
                    let resolved_dest = crate::tui::windows_destination(
                        &raw_markdown[span.clone()],
                        link_type,
                        &dest_url,
                        || {
                            Some(
                                &raw_markdown
                                    [parser.reference_definitions().get(&id)?.span.clone()],
                            )
                        },
                    )
                    .map(str::to_owned)
                    .unwrap_or_else(|| dest_url.into_string());
                    current = Some(RawEmbed {
                        span,
                        dest_url: resolved_dest,
                        alt: String::new(),
                    });
                }
                image_depth += 1;
            }
            Event::End(TagEnd::Image) => {
                if image_depth > 0 {
                    image_depth -= 1;
                    if image_depth == 0
                        && let Some(embed) = current.take()
                    {
                        embeds.push(embed);
                    }
                }
            }
            Event::Text(text) | Event::Code(text) if image_depth > 0 => {
                if let Some(embed) = &mut current {
                    embed.alt.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak if image_depth > 0 => {
                if let Some(embed) = &mut current {
                    embed.alt.push(' ');
                }
            }
            _ => {}
        }
    }
    drop(parser);

    embeds.sort_by_key(|embed| embed.span.start);

    let mut images = Vec::with_capacity(embeds.len());
    let mut markdown = String::with_capacity(raw_markdown.len());
    let mut cursor = 0usize;

    for (idx, embed) in embeds.into_iter().enumerate() {
        if embed.span.start < cursor || embed.span.end > raw_markdown.len() {
            continue;
        }
        let prose = &raw_markdown[cursor..embed.span.start];
        let redacted_prose = redact_transcript_text(&scrub_images(prose));
        markdown.push_str(&redacted_prose);

        let caption = sanitize_caption(&redact_transcript_text(&embed.alt));
        let slot = ingest_one_embed(
            base,
            visual_id,
            workspace_images_dir,
            &embed.dest_url,
            caption,
        );
        let display_caption = match &slot {
            PlanVisualImageSlot::Available(asset) if asset.caption.is_empty() => asset
                .original_relative_path
                .rsplit('/')
                .next()
                .unwrap_or(&asset.filename),
            _ => slot.caption(),
        };
        let alt_text = escape_markdown_alt(display_caption);
        let dest = match &slot {
            PlanVisualImageSlot::Available(asset) => {
                format_markdown_dest(&asset.original_relative_path)
            }
            PlanVisualImageSlot::Unavailable { .. } => format!("plan-visual:unavailable/{idx}"),
        };
        markdown.push_str(&format!("![{alt_text}]({dest})"));
        images.push(slot);
        cursor = embed.span.end;
    }

    if cursor < raw_markdown.len() {
        let tail = redact_transcript_text(&scrub_images(&raw_markdown[cursor..]));
        markdown.push_str(&tail);
    }

    let mut warnings = Vec::new();
    if !images
        .iter()
        .any(|slot| matches!(slot, PlanVisualImageSlot::Available(_)))
    {
        warnings.push(NO_VALID_IMAGES_WARNING.to_owned());
    }

    IngestedPlanVisual {
        markdown,
        images,
        warnings,
    }
}

pub fn prune_old_summaries(
    base: &Utf8Path,
    keep_ids: &BTreeSet<Uuid>,
    max_retained: usize,
) -> Result<()> {
    let root = plan_visuals_root(base);
    if !root.exists() {
        return Ok(());
    }
    let mut records: Vec<PlanVisualRecord> = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        if let Ok(record) = load_summary(base, id) {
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
        let _ = fs::remove_dir_all(plan_visual_dir(base, record.id));
        remaining -= 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;
    use crate::workflows::types::HarnessKind;
    use std::io::Cursor;

    fn png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn sample_usage() -> UiPreviewUsageSummary {
        UiPreviewUsageSummary {
            harness: HarnessKind::Codex,
            requested_model: Some("gpt-test".into()),
            confirmed_model: Some("gpt-test".into()),
            requested_effort: Some("medium".into()),
            confirmed_effort: Some("medium".into()),
            input_tokens: Some(12),
            output_tokens: Some(34),
            cached_input_tokens: None,
            cost_usd: Some(0.02),
            elapsed_ms: 1_500,
        }
    }

    #[test]
    fn plan_visual_workspace_isolation_and_cleanup() {
        let (_temp, root) = temp_utf8_dir();
        let id = Uuid::new_v4();
        let plan_md = "# My Plan\n\nStep 1: isolate.\n";
        let prepared = prepare_workspace(&root, id, plan_md).unwrap();

        let mut entries: Vec<String> = fs::read_dir(&prepared.workspace_root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["images".to_owned(), "plan.md".to_owned()]);
        assert!(fs::read_dir(&prepared.images_dir).unwrap().next().is_none());
        assert_eq!(fs::read_to_string(&prepared.plan_path).unwrap(), plan_md);

        let workspace_path = prepared.workspace_root.clone();
        let visual_dir = plan_visual_dir(&root, id);
        prepared.cleanup();
        assert!(!workspace_path.exists());
        assert!(
            !visual_dir.exists(),
            "unsaved visual dir should be removed on cleanup"
        );

        // RAII Drop on panic removes workspace and orphaned dir.
        let panic_id = Uuid::new_v4();
        let panic_root = root.clone();
        let _ = std::panic::catch_unwind(move || {
            let _ws = prepare_workspace(&panic_root, panic_id, "# Replan\n").unwrap();
            assert!(
                plan_visual_dir(&panic_root, panic_id)
                    .join("workspace")
                    .exists()
            );
            panic!("simulated crash");
        });
        assert!(!plan_visual_dir(&root, panic_id).exists());

        // Startup stale workspace sweep:
        // - completed record with leftover workspace -> removes workspace, keeps summary.json
        // - orphaned incomplete dir -> removes entire dir
        // - active_ids entry -> preserved untouched
        let completed_id = Uuid::new_v4();
        let completed_ws = prepare_workspace(&root, completed_id, "# Completed\n").unwrap();
        let completed_record = PlanVisualRecord {
            version: 1,
            id: completed_id,
            created_at: OffsetDateTime::now_utc(),
            cache_key: "k-completed".into(),
            plan_digest: "p".into(),
            prompt_hash: "h".into(),
            role_fingerprint: "r".into(),
            markdown: "## TL;DR\nDone.".into(),
            images: Vec::new(),
            warnings: vec![NO_VALID_IMAGES_WARNING.into()],
            usage: sample_usage(),
        };
        save_summary(&root, &completed_record).unwrap();
        std::mem::forget(completed_ws);

        let orphan_id = Uuid::new_v4();
        let orphan_ws = prepare_workspace(&root, orphan_id, "# Orphan\n").unwrap();
        std::mem::forget(orphan_ws);

        let active_id = Uuid::new_v4();
        let active_ws = prepare_workspace(&root, active_id, "# Active\n").unwrap();

        let mut active = BTreeSet::new();
        active.insert(active_id);
        cleanup_stale_workspaces(&root, &active).unwrap();

        assert!(summary_record_path(&root, completed_id).is_file());
        assert!(
            !plan_visual_dir(&root, completed_id)
                .join("workspace")
                .exists()
        );
        assert!(!plan_visual_dir(&root, orphan_id).exists());
        assert!(active_ws.workspace_root.is_dir());
        active_ws.cleanup();
    }

    #[test]
    fn plan_visual_image_containment_and_validation() {
        let (_temp, root) = temp_utf8_dir();
        let id = Uuid::new_v4();
        let prepared = prepare_workspace(&root, id, "# Plan\n").unwrap();

        let red = png_bytes(16, 12, [220, 40, 40, 255]);
        let blue = png_bytes(20, 10, [40, 80, 220, 255]);
        fs::write(prepared.images_dir.join("arch.png"), &red).unwrap();
        fs::write(prepared.images_dir.join("flow.png"), &blue).unwrap();
        fs::write(prepared.images_dir.join("dup.png"), &red).unwrap();
        fs::write(prepared.images_dir.join("unembedded.png"), &blue).unwrap();
        fs::write(prepared.images_dir.join("corrupt.png"), b"not-a-valid-png").unwrap();

        // Hardlink outside images/ pointing into images/.
        let outside_secret = root.join("outside-secret.png");
        fs::write(&outside_secret, &red).unwrap();
        fs::hard_link(&outside_secret, prepared.images_dir.join("hardlinked.png")).unwrap();

        // Oversized file (> 20 MiB).
        {
            let big = fs::File::create(prepared.images_dir.join("too-big.png")).unwrap();
            big.set_len(20 * 1024 * 1024 + 1).unwrap();
        }

        // Oversized decode dimensions (> 64 MiB decoded memory: 5000x5000 RGBA = 100 MiB).
        {
            let huge = png_bytes(5000, 5000, [0, 0, 0, 255]);
            fs::write(prepared.images_dir.join("too-wide.png"), &huge).unwrap();
        }

        let secret = "ghp_1234567890abcdefghijklmnopqrstuvwxyzABCD";
        let raw_markdown = format!(
            "## TL;DR\nSummary with {secret}.\n\n\
             ```markdown\n![Code Example](images/unembedded.png)\n```\n\n\
             ![Architecture](images/arch.png)\n\n\
             ![Flow](./images/flow.png)\n\n\
             ![Duplicate](images/dup.png)\n\n\
             ![Traversal](../plan.md)\n\n\
             ![Outside](plan.md)\n\n\
             ![Abs](/abs/x.png)\n\n\
             ![Drive](C:/x.png)\n\n\
             ![Backslash](images\\arch.png)\n\n\
             ![Remote](https://example.com/a.png)\n\n\
             ![Corrupt](images/corrupt.png)\n\n\
             ![Hardlink](images/hardlinked.png)\n\n\
             ![Big](images/too-big.png)\n\n\
             ![Huge](images/too-wide.png)\n\n\
             ![Missing](images/missing-{secret}.png)\n"
        );

        let ingested = ingest_markdown_images(&root, id, &prepared.images_dir, &raw_markdown);

        assert!(
            !ingested.markdown.contains(secret),
            "secrets must be redacted from retained markdown"
        );
        assert!(
            ingested.warnings.is_empty(),
            "warnings should be empty when valid diagrams exist: {:?}",
            ingested.warnings
        );
        assert!(
            ingested
                .markdown
                .contains("![Code Example](images/unembedded.png)"),
            "code blocks must remain untouched"
        );
        // 3 valid + 11 rejected = 14 embeds total; unembedded.png must NOT be appended.
        assert_eq!(ingested.images.len(), 14);
        assert!(matches!(
            &ingested.images[0],
            PlanVisualImageSlot::Available(a)
                if a.original_relative_path == "images/arch.png"
                    && a.width == 16
                    && a.height == 12
                    && a.digest == sha256_hex(&red)
        ));
        assert!(matches!(
            &ingested.images[1],
            PlanVisualImageSlot::Available(a)
                if a.original_relative_path == "images/flow.png"
                    && a.width == 20
                    && a.height == 10
                    && a.digest == sha256_hex(&blue)
        ));
        // Duplicate digest shares the same file on disk.
        assert!(matches!(
            &ingested.images[2],
            PlanVisualImageSlot::Available(a)
                if a.original_relative_path == "images/dup.png"
                    && a.digest == sha256_hex(&red)
        ));
        let stored_files: Vec<_> = fs::read_dir(summary_images_dir(&root, id))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            stored_files.len(),
            2,
            "identical digests must deduplicate on disk"
        );

        // All 11 invalid embeds degraded cleanly to Unavailable with redacted reasons.
        for slot in &ingested.images[3..] {
            match slot {
                PlanVisualImageSlot::Unavailable {
                    original_relative_path,
                    reason,
                    ..
                } => {
                    assert!(!reason.is_empty());
                    assert!(!reason.contains(secret));
                    assert!(!original_relative_path.contains(secret));
                }
                PlanVisualImageSlot::Available(asset) => {
                    panic!("invalid embed should have been rejected: {asset:?}");
                }
            }
        }

        // Symlink test (when OS permissions allow creating symlinks).
        let symlink_path = prepared.images_dir.join("sym.png");
        #[cfg(unix)]
        let symlink_created = std::os::unix::fs::symlink(&outside_secret, &symlink_path).is_ok();
        #[cfg(windows)]
        let symlink_created =
            std::os::windows::fs::symlink_file(&outside_secret, &symlink_path).is_ok();
        if symlink_created {
            let sym_ingested = ingest_markdown_images(
                &root,
                Uuid::new_v4(),
                &prepared.images_dir,
                "![Sym](images/sym.png)",
            );
            assert!(matches!(
                sym_ingested.images.as_slice(),
                [PlanVisualImageSlot::Unavailable { .. }]
            ));
            assert_eq!(
                sym_ingested.warnings,
                vec![NO_VALID_IMAGES_WARNING.to_owned()]
            );
        }

        // 0-image prose succeeds with warning banner and does not auto-append unembedded files.
        let prose_only = ingest_markdown_images(
            &root,
            Uuid::new_v4(),
            &prepared.images_dir,
            "## TL;DR\nProse only, no embeds.\n",
        );
        assert!(prose_only.images.is_empty());
        assert_eq!(
            prose_only.warnings,
            vec![NO_VALID_IMAGES_WARNING.to_owned()]
        );

        // Destinations containing spaces and parentheses must angle-bracket so
        // CommonMark parses every retained embed back 1:1 without shifting ordinals,
        // and base64 data URIs are scrubbed in Unavailable slots.
        let spaced_name = "my flow (1).png";
        fs::write(prepared.images_dir.join(spaced_name), &red).unwrap();
        let spaced_id = Uuid::new_v4();
        let spaced_ingested = ingest_markdown_images(
            &root,
            spaced_id,
            &prepared.images_dir,
            "![Spaced](<images/my flow (1).png>)\n\n\
             ![Inline](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=)\n\n\
             ![Next](images/flow.png)\n",
        );
        assert_eq!(spaced_ingested.images.len(), 3);
        assert!(matches!(
            &spaced_ingested.images[0],
            PlanVisualImageSlot::Available(a) if a.original_relative_path == "images/my flow (1).png"
        ));
        assert!(matches!(
            &spaced_ingested.images[1],
            PlanVisualImageSlot::Unavailable { original_relative_path, .. }
                if !original_relative_path.contains("iVBORw0KGgo")
        ));
        assert!(matches!(
            &spaced_ingested.images[2],
            PlanVisualImageSlot::Available(a) if a.original_relative_path == "images/flow.png"
        ));
        let reparsed_dests: Vec<String> =
            Parser::new_ext(&spaced_ingested.markdown, crate::tui::markdown_options())
                .filter_map(|event| match event {
                    Event::Start(Tag::Image { dest_url, .. }) => Some(dest_url.into_string()),
                    _ => None,
                })
                .collect();
        assert_eq!(
            reparsed_dests,
            vec![
                "images/my flow (1).png".to_owned(),
                "plan-visual:unavailable/1".to_owned(),
                "images/flow.png".to_owned(),
            ]
        );

        prepared.cleanup();
    }

    #[test]
    fn plan_visual_caching_and_retention() {
        let (_temp, root) = temp_utf8_dir();
        let bytes = png_bytes(8, 8, [10, 200, 120, 255]);
        let digest = sha256_hex(&bytes);
        let filename = format!("{digest}.png");

        let cache_key = compute_cache_key("plan-a", "prompt-1", "codex|m1|medium");
        assert_ne!(
            cache_key,
            compute_cache_key("plan-b", "prompt-1", "codex|m1|medium")
        );
        assert_ne!(
            cache_key,
            compute_cache_key("plan-a", "prompt-2", "codex|m1|medium")
        );
        assert_ne!(
            cache_key,
            compute_cache_key("plan-a", "prompt-1", "codex|m2|high")
        );

        let id = Uuid::new_v4();
        let img_dir = summary_images_dir(&root, id);
        fs::create_dir_all(&img_dir).unwrap();
        fs::write(img_dir.join(&filename), &bytes).unwrap();
        let record = PlanVisualRecord {
            version: 1,
            id,
            created_at: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100),
            cache_key: cache_key.clone(),
            plan_digest: "plan-a".into(),
            prompt_hash: "prompt-1".into(),
            role_fingerprint: "codex|m1|medium".into(),
            markdown: "![Diagram](images/diagram.png)".into(),
            images: vec![PlanVisualImageSlot::Available(PlanVisualImageAsset {
                filename: filename.clone(),
                digest: digest.clone(),
                extension: "png".into(),
                width: 8,
                height: 8,
                size: bytes.len() as u64,
                previewable: true,
                caption: "Diagram".into(),
                original_relative_path: "images/diagram.png".into(),
            })],
            warnings: Vec::new(),
            usage: sample_usage(),
        };
        save_summary(&root, &record).unwrap();
        assert_eq!(find_cached_summary(&root, &cache_key).unwrap().id, id);

        // Missing image blob disqualifies the cached record.
        fs::remove_file(img_dir.join(&filename)).unwrap();
        assert!(find_cached_summary(&root, &cache_key).is_none());

        // Bounded retention: 25 records, keep oldest via keep_ids -> 20 retained + protected.
        let (_temp2, prune_root) = temp_utf8_dir();
        let mut ids = Vec::new();
        for i in 0..25 {
            let rid = Uuid::new_v4();
            ids.push(rid);
            let rec = PlanVisualRecord {
                version: 1,
                id: rid,
                created_at: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(i as i64),
                cache_key: format!("k-{i}"),
                plan_digest: format!("p-{i}"),
                prompt_hash: "h".into(),
                role_fingerprint: "r".into(),
                markdown: format!("## TL;DR\nEntry {i}"),
                images: Vec::new(),
                warnings: vec![NO_VALID_IMAGES_WARNING.into()],
                usage: sample_usage(),
            };
            save_summary(&prune_root, &rec).unwrap();
        }
        let mut keep = BTreeSet::new();
        keep.insert(ids[0]);
        prune_old_summaries(&prune_root, &keep, PLAN_VISUAL_MAX_RETAINED).unwrap();
        assert!(
            summary_record_path(&prune_root, ids[0]).is_file(),
            "protected keep_id must not be evicted"
        );
        for evicted in &ids[1..6] {
            assert!(
                !plan_visual_dir(&prune_root, *evicted).exists(),
                "older unprotected entry should be pruned"
            );
        }
        for retained in &ids[6..] {
            assert!(
                summary_record_path(&prune_root, *retained).is_file(),
                "newest entries should be retained"
            );
        }
    }
}
