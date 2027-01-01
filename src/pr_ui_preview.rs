//! GitHub PR UI-preview Markdown rendering and `gh --attach` staging.
//!
//! The `## UI Preview` section lives in the PR description body between
//! the commit-message body and the `Forgra task:`/`Tracker:`/`Closes #`
//! footer. Attachable images are staged as local `./<digest>.<ext>`
//! files for `gh pr create --attach` / `gh pr edit --attach`, which
//! upload them to GitHub's asset CDN and rewrite the inline Markdown
//! references in place. A text-only fallback body is always available
//! for `gh api` publication when attachment upload is unavailable.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;

use anyhow::{Context, Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use crate::connectors::{TrackerItemSource, tracker_pr_body_with_github_closing_issue};
use crate::github::{GitHubPullRequestAttachments, GitHubRepo};
use crate::hashing::sha256_hex;
use crate::ui_preview_store::{UiPreviewImageSlot, UiPreviewRecord};

pub type StagedPrAttachment = crate::github::GitHubPullRequestAttachment;

pub const GITHUB_PR_BODY_MAX_CHARS: usize = 65_536;
pub const MAX_GH_PR_ATTACHMENTS: usize = 50;
pub const URL_EXPANSION_HEADROOM_PER_IMAGE: usize = 160;

fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn github_blob_url(repo: &GitHubRepo, sha: &str, path: &str) -> String {
    format!(
        "https://github.com/{}/{}/blob/{}/{}",
        encode_segment(&repo.owner),
        encode_segment(&repo.name),
        encode_segment(sha),
        encode_path(path)
    )
}

/// Sanitize untrusted model text for a Markdown table cell / `<sub>`:
/// single line, pipes escaped, HTML escaped.
fn sanitize_cell(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\n' | '\r' => out.push(' '),
            '|' => out.push_str("\\|"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out.trim().to_owned()
}

fn sanitize_alt(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\n' | '\r' | '[' | ']' | '\\' | '#' => ' ',
            '|' => '/',
            _ => ch,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn sanitize_heading(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn badge_sub(kind_label: &str, note: Option<&str>) -> String {
    match note.map(str::trim).filter(|note| !note.is_empty()) {
        Some(note) => format!("<br><sub>{kind_label} · {}</sub>", sanitize_cell(note)),
        None => format!("<br><sub>{kind_label}</sub>"),
    }
}

fn attach_alt(side: &str, title: &str) -> String {
    sanitize_alt(&format!("{side}: {title}"))
}

#[derive(Debug, Clone)]
enum SlotDisposition {
    Attachable { staged_filename: String },
    Overflow,
    Failed,
}

#[derive(Debug, Clone)]
struct ClassifiedAsset {
    source_path: Utf8PathBuf,
    extension: String,
}

#[derive(Debug)]
pub struct PreparedPrUiPreviewUpload {
    pub body: String,
    pub fallback_body: String,
    pub attachments: Vec<StagedPrAttachment>,
    pub warnings: Vec<String>,
    staging_dir: Option<Utf8PathBuf>,
}

impl PreparedPrUiPreviewUpload {
    pub fn working_dir(&self) -> Option<&Utf8Path> {
        self.staging_dir.as_ref().map(|dir| dir.as_path())
    }

    pub fn github_attachments(&self) -> Option<GitHubPullRequestAttachments> {
        if self.attachments.is_empty() {
            return None;
        }
        self.working_dir().map(|dir| GitHubPullRequestAttachments {
            working_dir: dir.to_path_buf(),
            fallback_body: self.fallback_body.clone(),
            files: self.attachments.clone(),
        })
    }
}

impl Drop for PreparedPrUiPreviewUpload {
    fn drop(&mut self) {
        if let Some(dir) = &self.staging_dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn render_slot(
    slot: &UiPreviewImageSlot,
    side: &str,
    title: &str,
    dispositions: Option<&BTreeMap<String, SlotDisposition>>,
    fallback: bool,
) -> (String, usize) {
    match slot {
        UiPreviewImageSlot::Available(asset) => {
            let kind = asset.capture_kind.label();
            let badge = badge_sub(kind, asset.note.as_deref());
            if fallback {
                (format!("_Image unavailable (upload failed)_{badge}"), 0)
            } else {
                match dispositions.and_then(|map| map.get(&asset.filename)) {
                    Some(SlotDisposition::Attachable { staged_filename }) => (
                        format!(
                            "![{}](./{}){badge}",
                            attach_alt(side, title),
                            staged_filename
                        ),
                        1,
                    ),
                    Some(SlotDisposition::Overflow) => (
                        format!("_Image unavailable (PR attachment limit reached)_{badge}"),
                        0,
                    ),
                    _ => (format!("_Image unavailable (upload failed)_{badge}"), 0),
                }
            }
        }
        UiPreviewImageSlot::Unavailable {
            reason,
            capture_kind,
            note,
        } => {
            let mut text = format!("_Unavailable ({})_", sanitize_cell(reason));
            if let Some(kind) = capture_kind {
                text.push_str(&badge_sub(kind.label(), note.as_deref()));
            } else if let Some(note) = note.as_deref().filter(|n| !n.trim().is_empty()) {
                text.push_str(&format!("<br><sub>{}</sub>", sanitize_cell(note)));
            }
            (text, 0)
        }
        UiPreviewImageSlot::NotApplicable => ("_Not applicable_".to_owned(), 0),
    }
}

struct RenderedBlock {
    text: String,
    local_refs: usize,
}

fn render_change_block(
    index: usize,
    change: &crate::ui_preview_store::UiPreviewChangeRecord,
    github_repo: &GitHubRepo,
    pr_commit_sha: &str,
    dispositions: Option<&BTreeMap<String, SlotDisposition>>,
    fallback: bool,
) -> RenderedBlock {
    let mut block = format!("### {}. {}\n", index + 1, sanitize_heading(&change.title));
    let description = change.description.trim();
    if !description.is_empty() {
        block.push_str(&format!("\n{description}\n"));
    }
    let has_table = !matches!(change.before, UiPreviewImageSlot::NotApplicable)
        || !matches!(change.after, UiPreviewImageSlot::NotApplicable);
    let mut local_refs = 0usize;
    if has_table {
        let (before_cell, before_refs) = render_slot(
            &change.before,
            "Before",
            &change.title,
            dispositions,
            fallback,
        );
        let (after_cell, after_refs) = render_slot(
            &change.after,
            "After",
            &change.title,
            dispositions,
            fallback,
        );
        local_refs = before_refs + after_refs;
        block.push_str("\n| Before | After |\n| --- | --- |\n");
        block.push_str(&format!("| {before_cell} | {after_cell} |\n"));
    }
    if !change.sources.is_empty() {
        let links: Vec<String> = change
            .sources
            .iter()
            .map(|source| {
                let end = source.end_line.unwrap_or(source.start_line);
                let (display, anchor) = if end > source.start_line {
                    (
                        format!("{}:{}-{}", source.path, source.start_line, end),
                        format!("#L{}-L{}", source.start_line, end),
                    )
                } else {
                    (
                        format!("{}:{}", source.path, source.start_line),
                        format!("#L{}", source.start_line),
                    )
                };
                format!(
                    "[`{display}`]({}{anchor})",
                    github_blob_url(github_repo, pr_commit_sha, &source.path)
                )
            })
            .collect();
        block.push_str(&format!("\n**Sources:** {}\n", links.join(", ")));
    }
    RenderedBlock {
        text: block.trim_end().to_owned(),
        local_refs,
    }
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn take_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

struct BodyParams<'a> {
    task_id: Uuid,
    commit_body: Option<&'a str>,
    source: Option<&'a TrackerItemSource>,
    github_closing_issue: Option<&'a str>,
    record: &'a UiPreviewRecord,
    github_repo: &'a GitHubRepo,
    pr_commit_sha: &'a str,
    stale_after_conflict: bool,
}

struct RenderedBody {
    body: String,
    included_indexes: Vec<usize>,
}

/// Render the full PR body in either attach mode (local `./<file>`
/// references) or text-only fallback mode. The preview section shrinks
/// on a change boundary to stay within GitHub's 65,536-character cap;
/// in attach mode each local reference reserves
/// `URL_EXPANSION_HEADROOM_PER_IMAGE` extra characters for GitHub's
/// rewritten CDN URL. The commit body and footer are never truncated.
fn render_pr_body(
    params: &BodyParams<'_>,
    dispositions: Option<&BTreeMap<String, SlotDisposition>>,
    fallback: bool,
) -> RenderedBody {
    let record = params.record;
    let base_body = || {
        tracker_pr_body_with_github_closing_issue(
            params.task_id,
            params.commit_body,
            params.source,
            params.github_closing_issue,
        )
    };
    if record.changes.is_empty() {
        return RenderedBody {
            body: base_body(),
            included_indexes: Vec::new(),
        };
    }
    let has_available = record.changes.iter().any(|change| {
        matches!(change.before, UiPreviewImageSlot::Available(_))
            || matches!(change.after, UiPreviewImageSlot::Available(_))
    });
    let mut header = String::from("## UI Preview\n\n");
    header.push_str(record.summary.trim());
    if params.stale_after_conflict {
        header.push_str(
            "\n\n_Note: conflict resolution occurred after this preview was captured; refreshing the preview failed._",
        );
    }
    if fallback && has_available {
        header.push_str("\n\n_Preview images could not be uploaded; showing change details only._");
    }
    let blocks: Vec<RenderedBlock> = record
        .changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            render_change_block(
                index,
                change,
                params.github_repo,
                params.pr_commit_sha,
                dispositions,
                fallback,
            )
        })
        .collect();
    let commit_part = params
        .commit_body
        .map(str::trim)
        .filter(|body| !body.is_empty());
    let footer = tracker_pr_body_with_github_closing_issue(
        params.task_id,
        None,
        params.source,
        params.github_closing_issue,
    );
    let assemble = |included_count: usize, omitted: usize| -> (String, usize) {
        let mut section = header.clone();
        let mut local_refs = 0usize;
        for block in &blocks[..included_count] {
            section.push_str("\n\n");
            section.push_str(&block.text);
            local_refs += block.local_refs;
        }
        if omitted > 0 {
            section.push_str(&format!(
                "\n\n_… {omitted} additional UI change(s) omitted to stay within GitHub's PR description limit._"
            ));
        }
        let mut parts: Vec<&str> = Vec::new();
        if let Some(commit) = commit_part {
            parts.push(commit);
        }
        parts.push(&section);
        parts.push(&footer);
        (parts.join("\n\n"), local_refs)
    };
    let effective_len = |text: &str, local_refs: usize| -> usize {
        char_count(text) + local_refs * URL_EXPANSION_HEADROOM_PER_IMAGE
    };
    let (full, full_refs) = assemble(blocks.len(), 0);
    if effective_len(&full, full_refs) <= GITHUB_PR_BODY_MAX_CHARS {
        return RenderedBody {
            body: full,
            included_indexes: (0..blocks.len()).collect(),
        };
    }
    let mut included_count = 0usize;
    for count in 1..blocks.len() {
        let (candidate, refs) = assemble(count, blocks.len() - count);
        if effective_len(&candidate, refs) <= GITHUB_PR_BODY_MAX_CHARS {
            included_count = count;
        } else {
            break;
        }
    }
    let omitted = blocks.len() - included_count;
    let (candidate, refs) = assemble(included_count, omitted);
    if effective_len(&candidate, refs) <= GITHUB_PR_BODY_MAX_CHARS {
        return RenderedBody {
            body: candidate,
            included_indexes: (0..included_count).collect(),
        };
    }
    // Even the header alone overflows: reserve commit body + footer and
    // truncate the section itself (or drop it if no room remains), always
    // keeping the footer intact.
    let reserved = commit_part.map(char_count).unwrap_or(0)
        + if commit_part.is_some() { 2 } else { 0 }
        + 2
        + char_count(&footer);
    let omitted_note = format!(
        "_… {omitted} additional UI change(s) omitted to stay within GitHub's PR description limit._"
    );
    let min_section = char_count(&omitted_note);
    if reserved + min_section > GITHUB_PR_BODY_MAX_CHARS {
        return RenderedBody {
            body: base_body(),
            included_indexes: Vec::new(),
        };
    }
    let section = if reserved + min_section + 2 < GITHUB_PR_BODY_MAX_CHARS {
        let section_budget = GITHUB_PR_BODY_MAX_CHARS - reserved - min_section - 2;
        format!("{}\n\n{omitted_note}", take_chars(&header, section_budget))
    } else {
        omitted_note
    };
    let mut parts: Vec<&str> = Vec::new();
    if let Some(commit) = commit_part {
        parts.push(commit);
    }
    parts.push(&section);
    parts.push(&footer);
    let body = parts.join("\n\n");
    if char_count(&body) <= GITHUB_PR_BODY_MAX_CHARS {
        RenderedBody {
            body,
            included_indexes: Vec::new(),
        }
    } else {
        RenderedBody {
            body: base_body(),
            included_indexes: Vec::new(),
        }
    }
}

fn validate_asset(
    asset: &crate::ui_preview_store::UiPreviewImageAsset,
    images_dir: &Utf8Path,
) -> Result<Utf8PathBuf> {
    ensure!(
        asset.digest.len() == 64
            && asset.digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            && matches!(
                asset.extension.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
            )
            && !asset.filename.contains('/')
            && !asset.filename.contains('\\')
            && asset.filename == format!("{}.{}", asset.digest, asset.extension),
        "invalid UI preview asset filename {:?}",
        asset.filename
    );
    let path = images_dir.join(&asset.filename);
    ensure!(
        path.is_file(),
        "UI preview image {} is missing",
        asset.filename
    );
    let bytes = fs::read(&path).with_context(|| format!("reading UI preview image {path}"))?;
    ensure!(
        sha256_hex(&bytes) == asset.digest,
        "UI preview image {} digest mismatch",
        asset.filename
    );
    Ok(path)
}

fn transcode_bmp_to_png(bytes: &[u8]) -> Result<Vec<u8>> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp)
        .or_else(|_| image::load_from_memory(bytes))
        .context("decoding BMP UI preview image")?;
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .context("encoding BMP UI preview image as PNG")?;
    Ok(out)
}

struct SurvivingAttachment {
    original_filename: String,
    attachment: StagedPrAttachment,
}

fn stage_one_attachment(
    staging_dir: &Utf8Path,
    staged_filename: &str,
    original_filename: &str,
    sources: &BTreeMap<String, ClassifiedAsset>,
) -> Result<()> {
    let source = sources
        .get(original_filename)
        .with_context(|| format!("staged UI preview source {original_filename} is missing"))?;
    let dest = staging_dir.join(staged_filename);
    if source.extension == "bmp" {
        let bytes = fs::read(&source.source_path)
            .with_context(|| format!("reading UI preview image {}", source.source_path))?;
        let png = transcode_bmp_to_png(&bytes)?;
        fs::write(&dest, png).with_context(|| format!("writing staged UI preview image {dest}"))?;
    } else {
        fs::copy(&source.source_path, &dest)
            .with_context(|| format!("copying UI preview image to {dest}"))?;
    }
    Ok(())
}

/// Prepare the PR body plus local staging for `gh --attach` publication.
///
/// Returns a `PreparedPrUiPreviewUpload` whose `body` references staged
/// images as `./<filename>`, whose `fallback_body` is the text-only
/// rendering for the `gh api` path, and whose staging directory (when
/// attachments survive) holds the copied/transcoded images plus
/// `body.md`. The staging directory is removed on drop.
#[allow(clippy::too_many_arguments)]
pub fn prepare_pr_ui_preview_upload(
    repo_root: &Utf8Path,
    task_id: Uuid,
    commit_body: Option<&str>,
    source: Option<&TrackerItemSource>,
    github_closing_issue: Option<&str>,
    record: &UiPreviewRecord,
    images_dir: &Utf8Path,
    github_repo: &GitHubRepo,
    pr_commit_sha: &str,
    stale_after_conflict: bool,
) -> PreparedPrUiPreviewUpload {
    let params = BodyParams {
        task_id,
        commit_body,
        source,
        github_closing_issue,
        record,
        github_repo,
        pr_commit_sha,
        stale_after_conflict,
    };
    if record.changes.is_empty() {
        let body = tracker_pr_body_with_github_closing_issue(
            task_id,
            commit_body,
            source,
            github_closing_issue,
        );
        return PreparedPrUiPreviewUpload {
            body: body.clone(),
            fallback_body: body,
            attachments: Vec::new(),
            warnings: Vec::new(),
            staging_dir: None,
        };
    }
    let fallback_body = render_pr_body(&params, None, true).body;

    // Classify every Available slot in change/slot order.
    let mut warnings: Vec<String> = Vec::new();
    let mut dispositions: BTreeMap<String, SlotDisposition> = BTreeMap::new();
    let mut sources: BTreeMap<String, ClassifiedAsset> = BTreeMap::new();
    let mut attachable_staged_names: BTreeSet<String> = BTreeSet::new();
    let mut had_asset_failure = false;
    for change in &record.changes {
        for slot in [&change.before, &change.after] {
            let UiPreviewImageSlot::Available(asset) = slot else {
                continue;
            };
            if dispositions.contains_key(&asset.filename) {
                continue;
            }
            match validate_asset(asset, images_dir) {
                Ok(path) => {
                    let staged_extension = if asset.extension == "bmp" {
                        "png"
                    } else {
                        asset.extension.as_str()
                    };
                    let staged_filename = format!("{}.{staged_extension}", asset.digest);
                    if attachable_staged_names.contains(&staged_filename)
                        || attachable_staged_names.len() < MAX_GH_PR_ATTACHMENTS
                    {
                        attachable_staged_names.insert(staged_filename.clone());
                        dispositions.insert(
                            asset.filename.clone(),
                            SlotDisposition::Attachable { staged_filename },
                        );
                        sources.insert(
                            asset.filename.clone(),
                            ClassifiedAsset {
                                source_path: path,
                                extension: asset.extension.clone(),
                            },
                        );
                    } else {
                        dispositions.insert(asset.filename.clone(), SlotDisposition::Overflow);
                    }
                }
                Err(error) => {
                    had_asset_failure = true;
                    warnings.push(format!(
                        "UI preview images could not be uploaded: {} ({error:#})",
                        asset.filename
                    ));
                    dispositions.insert(asset.filename.clone(), SlotDisposition::Failed);
                }
            }
        }
    }

    let mut staging_dir: Option<Utf8PathBuf> = None;
    let mut staged_files: BTreeSet<String> = BTreeSet::new();
    let mut staging_failed = false;
    let mut final_body: Option<String> = None;
    let mut attachments: Vec<StagedPrAttachment> = Vec::new();
    let mut overflow_in_surviving: bool;
    loop {
        let rendered = render_pr_body(&params, Some(&dispositions), false);
        let mut seen_staged: BTreeSet<String> = BTreeSet::new();
        let mut surviving: Vec<SurvivingAttachment> = Vec::new();
        let mut overflow = false;
        for &index in &rendered.included_indexes {
            let change = &record.changes[index];
            for (slot, side) in [(&change.before, "Before"), (&change.after, "After")] {
                let UiPreviewImageSlot::Available(asset) = slot else {
                    continue;
                };
                match dispositions.get(&asset.filename) {
                    Some(SlotDisposition::Attachable { staged_filename })
                        if seen_staged.insert(staged_filename.clone()) =>
                    {
                        surviving.push(SurvivingAttachment {
                            original_filename: asset.filename.clone(),
                            attachment: StagedPrAttachment {
                                filename: staged_filename.clone(),
                                alt: attach_alt(side, &change.title),
                            },
                        });
                    }
                    Some(SlotDisposition::Overflow) => overflow = true,
                    _ => {}
                }
            }
        }
        overflow_in_surviving = overflow;
        if surviving.is_empty() {
            if let Some(dir) = staging_dir.take() {
                let _ = fs::remove_dir_all(dir);
            }
            final_body = Some(rendered.body);
            break;
        }
        let dir = match staging_dir.as_ref() {
            Some(dir) => dir.clone(),
            None => {
                let candidate = crate::artifacts::ui_previews_root(repo_root)
                    .join(format!("pr-upload-{}", Uuid::new_v4()));
                if let Err(error) = fs::create_dir_all(&candidate) {
                    warnings.push(format!(
                        "UI preview images could not be uploaded: failed to create staging directory ({error:#})"
                    ));
                    staging_failed = true;
                    break;
                }
                staging_dir = Some(candidate.clone());
                candidate
            }
        };
        let mut any_failed = false;
        for item in &surviving {
            if staged_files.contains(&item.attachment.filename) {
                continue;
            }
            match stage_one_attachment(
                &dir,
                &item.attachment.filename,
                &item.original_filename,
                &sources,
            ) {
                Ok(()) => {
                    staged_files.insert(item.attachment.filename.clone());
                }
                Err(error) => {
                    warnings.push(format!(
                        "UI preview images could not be uploaded: {} ({error:#})",
                        item.original_filename
                    ));
                    dispositions.insert(item.original_filename.clone(), SlotDisposition::Failed);
                    had_asset_failure = true;
                    any_failed = true;
                }
            }
        }
        if any_failed {
            continue;
        }
        let surviving_names: BTreeSet<&str> = surviving
            .iter()
            .map(|item| item.attachment.filename.as_str())
            .collect();
        for stale in staged_files
            .iter()
            .filter(|name| !surviving_names.contains(name.as_str()))
            .cloned()
            .collect::<Vec<_>>()
        {
            let _ = fs::remove_file(dir.join(&stale));
            staged_files.remove(&stale);
        }
        if let Err(error) = fs::write(dir.join("body.md"), &rendered.body) {
            warnings.push(format!(
                "UI preview images could not be uploaded: failed to write PR body file ({error:#})"
            ));
            if let Some(dir) = staging_dir.take() {
                let _ = fs::remove_dir_all(dir);
            }
            staging_failed = true;
            break;
        }
        final_body = Some(rendered.body);
        attachments = surviving.into_iter().map(|item| item.attachment).collect();
        break;
    }

    if overflow_in_surviving && !attachments.is_empty() {
        warnings.push(
            "UI preview images exceed the 50-attachment GitHub PR limit; additional images were not attached"
                .to_owned(),
        );
    }
    let body = if attachments.is_empty() {
        if let Some(dir) = staging_dir.take() {
            let _ = fs::remove_dir_all(dir);
        }
        if staging_failed || had_asset_failure {
            fallback_body.clone()
        } else {
            final_body.unwrap_or_else(|| fallback_body.clone())
        }
    } else {
        final_body.unwrap_or_else(|| fallback_body.clone())
    };
    PreparedPrUiPreviewUpload {
        body,
        fallback_body,
        attachments,
        warnings,
        staging_dir,
    }
}

/// Replace un-rewritten local `./<filename>` Markdown image references
/// for the staged files with `_Image unavailable (upload failed)_`,
/// leaving rewritten CDN URLs and trailing badges untouched. Returns
/// the cleaned body only when at least one reference was replaced.
pub fn replace_unrewritten_pr_preview_images(
    live_body: &str,
    staged_filenames: &[&str],
) -> Option<String> {
    if staged_filenames.is_empty() {
        return None;
    }
    let staged: BTreeSet<&str> = staged_filenames.iter().copied().collect();
    let mut out = String::with_capacity(live_body.len());
    let mut rest = live_body;
    let mut replaced = false;
    loop {
        let Some(start) = rest.find("![") else {
            out.push_str(rest);
            break;
        };
        let after_open = &rest[start + 2..];
        let Some(alt_end) = after_open.find(']') else {
            out.push_str(rest);
            break;
        };
        let alt = &after_open[..alt_end];
        if alt.contains(['\n', '\r']) || !after_open[alt_end..].starts_with("](") {
            out.push_str(&rest[..start + 2]);
            rest = &rest[start + 2..];
            continue;
        }
        let after_paren = &after_open[alt_end + 2..];
        let Some(target_end) = after_paren.find(')') else {
            out.push_str(rest);
            break;
        };
        let target = &after_paren[..target_end];
        let candidate = target.trim();
        let candidate = candidate.strip_prefix("./").unwrap_or(candidate);
        let candidate = candidate.split_whitespace().next().unwrap_or(candidate);
        if !target.contains(['\n', '\r']) && staged.contains(candidate) {
            out.push_str(&rest[..start]);
            out.push_str("_Image unavailable (upload failed)_");
            replaced = true;
            rest = &after_paren[target_end + 1..];
        } else {
            out.push_str(&rest[..start + 2]);
            rest = &rest[start + 2..];
        }
    }
    replaced.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;
    use crate::ui_preview_store::{
        UiPreviewChangeRecord, UiPreviewImageAsset, UiPreviewUsageSummary,
    };
    use crate::ui_preview_types::{UiCaptureKind, UiChangeSource};
    use crate::workflows::types::HarnessKind;

    fn repo() -> GitHubRepo {
        GitHubRepo {
            owner: "owner".into(),
            name: "repo".into(),
        }
    }

    fn asset(
        digest: &str,
        extension: &str,
        kind: UiCaptureKind,
        note: Option<&str>,
    ) -> UiPreviewImageSlot {
        UiPreviewImageSlot::Available(UiPreviewImageAsset {
            filename: format!("{digest}.{extension}"),
            digest: digest.to_owned(),
            extension: extension.into(),
            width: 10,
            height: 10,
            size: 1,
            previewable: true,
            capture_kind: kind,
            note: note.map(str::to_owned),
            original_relative_path: "x.png".into(),
        })
    }

    fn png_asset(digest: &str, kind: UiCaptureKind, note: Option<&str>) -> UiPreviewImageSlot {
        asset(digest, "png", kind, note)
    }

    fn record(changes: Vec<UiPreviewChangeRecord>, summary: &str) -> UiPreviewRecord {
        UiPreviewRecord {
            version: 1,
            id: Uuid::new_v4(),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            cache_key: "key".into(),
            source: crate::ui_preview_store::UiPreviewSourceSpec::CurrentChanges {
                repo_root: Utf8PathBuf::from("."),
                custom_instructions: None,
            },
            title: "UI Preview".into(),
            target_label: "Current".into(),
            changed_files: vec![],
            summary: summary.into(),
            changes,
            usage: UiPreviewUsageSummary {
                harness: HarnessKind::Codex,
                requested_model: None,
                confirmed_model: None,
                requested_effort: None,
                confirmed_effort: None,
                input_tokens: None,
                output_tokens: None,
                cached_input_tokens: None,
                cost_usd: None,
                elapsed_ms: 1,
            },
            warnings: vec![],
            diff_digest: String::new(),
            prompt_hash: String::new(),
            role_fingerprint: String::new(),
        }
    }

    fn write_image(images: &Utf8Path, bytes: &[u8], extension: &str) -> String {
        let digest = sha256_hex(bytes);
        fs::create_dir_all(images).unwrap();
        fs::write(images.join(format!("{digest}.{extension}")), bytes).unwrap();
        digest
    }

    fn png_bytes(rgb: [u8; 3]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn prepare(
        root: &Utf8Path,
        images: &Utf8Path,
        task_id: Uuid,
        record: &UiPreviewRecord,
        stale: bool,
    ) -> PreparedPrUiPreviewUpload {
        prepare_pr_ui_preview_upload(
            root,
            task_id,
            Some("Commit subject body"),
            None,
            Some("7"),
            record,
            images,
            &repo(),
            "deadbeefcafe",
            stale,
        )
    }

    #[test]
    fn formats_local_links_badges_sources_and_footer() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let before_digest = write_image(&images, &png_bytes([1, 1, 1]), "png");
        let after_digest = write_image(&images, &png_bytes([2, 2, 2]), "png");
        let change = UiPreviewChangeRecord {
            title: "New | button".into(),
            description: "Adds a button.".into(),
            sources: vec![UiChangeSource {
                path: "src/ui file.rs".into(),
                start_line: 10,
                end_line: Some(25),
            }],
            before: png_asset(
                &before_digest,
                UiCaptureKind::Screenshot,
                Some("1280 <wide>"),
            ),
            after: png_asset(&after_digest, UiCaptureKind::Mockup, None),
        };
        let second = UiPreviewChangeRecord {
            title: "Removed panel".into(),
            description: "Panel gone.".into(),
            sources: vec![],
            before: UiPreviewImageSlot::Unavailable {
                reason: "no capture | tool".into(),
                capture_kind: Some(UiCaptureKind::Screenshot),
                note: Some("headless failed".into()),
            },
            after: UiPreviewImageSlot::NotApplicable,
        };
        let rec = record(vec![change, second], "Two visual changes.");
        let task_id = Uuid::new_v4();
        let prepared = prepare(&root, &images, task_id, &rec, false);
        let body = &prepared.body;
        assert!(
            body.starts_with("Commit subject body\n\n## UI Preview"),
            "{body}"
        );
        assert!(body.contains("Two visual changes."), "{body}");
        assert!(body.contains("### 1. New | button"), "{body}");
        assert!(body.contains("Screenshot · 1280 &lt;wide&gt;"), "{body}");
        assert!(body.contains("Mockup"), "{body}");
        assert!(
            body.contains(&format!("![Before: New / button](./{before_digest}.png)")),
            "{body}"
        );
        assert!(
            body.contains(&format!("![After: New / button](./{after_digest}.png)")),
            "{body}"
        );
        assert!(body.contains("| Before | After |"), "{body}");
        assert!(
            body.contains(
                "https://github.com/owner/repo/blob/deadbeefcafe/src/ui%20file.rs#L10-L25"
            ),
            "{body}"
        );
        assert!(body.contains("`src/ui file.rs:10-25`"), "{body}");
        assert!(
            body.contains("_Unavailable (no capture \\| tool)_"),
            "{body}"
        );
        assert!(body.contains("_Not applicable_"), "{body}");
        assert!(body.contains(&format!("Forgra task: {task_id}")), "{body}");
        assert!(body.contains("Closes #7"), "{body}");
        assert!(body.find("## UI Preview").unwrap() < body.find("Forgra task:").unwrap());
        assert_eq!(prepared.attachments.len(), 2);
        assert_eq!(
            prepared.attachments[0].filename,
            format!("{before_digest}.png")
        );
        assert_eq!(prepared.attachments[0].alt, "Before: New / button");
        let work = prepared.working_dir().expect("staging dir");
        assert!(work.join(format!("{before_digest}.png")).is_file());
        assert_eq!(
            fs::read_to_string(work.join("body.md")).unwrap(),
            prepared.body
        );
        assert!(prepared.warnings.is_empty(), "{:?}", prepared.warnings);
    }

    #[test]
    fn empty_changes_and_text_only_and_corrupt_degrade_to_fallback() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        let task_id = Uuid::new_v4();
        let empty = record(vec![], "No UI impact.");
        let prepared = prepare(&root, &images, task_id, &empty, false);
        assert!(
            !prepared.body.contains("## UI Preview"),
            "{}",
            prepared.body
        );
        assert!(prepared.attachments.is_empty());
        assert!(prepared.working_dir().is_none());

        // All slots unavailable: text-only body, no attachments, no warning.
        let text_only = record(
            vec![UiPreviewChangeRecord {
                title: "Backend".into(),
                description: "No visuals.".into(),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: UiPreviewImageSlot::Unavailable {
                    reason: "headless".into(),
                    capture_kind: None,
                    note: None,
                },
            }],
            "Backend only.",
        );
        let prepared = prepare(&root, &images, task_id, &text_only, false);
        assert!(prepared.body.contains("## UI Preview"), "{}", prepared.body);
        assert!(
            !prepared.body.contains("could not be uploaded"),
            "{}",
            prepared.body
        );
        assert!(prepared.attachments.is_empty());
        assert!(prepared.working_dir().is_none());

        // Corrupt image: digest mismatch degrades to fallback body.
        let digest = write_image(&images, &png_bytes([3, 3, 3]), "png");
        fs::write(images.join(format!("{digest}.png")), b"corrupt").unwrap();
        let corrupt = record(
            vec![UiPreviewChangeRecord {
                title: "T".into(),
                description: "D".into(),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: png_asset(&digest, UiCaptureKind::Mockup, Some("generated")),
            }],
            "One change.",
        );
        let prepared = prepare(&root, &images, task_id, &corrupt, true);
        assert_eq!(prepared.body, prepared.fallback_body);
        assert!(
            prepared
                .body
                .contains("_Preview images could not be uploaded; showing change details only._"),
            "{}",
            prepared.body
        );
        assert!(
            prepared
                .body
                .contains("_Image unavailable (upload failed)_"),
            "{}",
            prepared.body
        );
        assert!(
            prepared.body.contains("Mockup · generated"),
            "{}",
            prepared.body
        );
        assert!(
            prepared.body.contains("conflict resolution occurred"),
            "{}",
            prepared.body
        );
        assert!(!prepared.body.contains("![After:"), "{}", prepared.body);
        assert!(prepared.attachments.is_empty());
        assert!(prepared.working_dir().is_none());
        assert!(
            prepared
                .warnings
                .iter()
                .any(|w| w.contains("UI preview images could not be uploaded")),
            "{:?}",
            prepared.warnings
        );
    }

    #[test]
    fn deduplicates_repeated_digests_across_slots() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let digest = write_image(&images, &png_bytes([7, 7, 7]), "png");
        let mk = |title: &str| UiPreviewChangeRecord {
            title: title.into(),
            description: "D".into(),
            sources: vec![],
            before: png_asset(&digest, UiCaptureKind::Screenshot, None),
            after: png_asset(&digest, UiCaptureKind::Screenshot, None),
        };
        let rec = record(vec![mk("First"), mk("Second")], "Dupes.");
        let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
        assert_eq!(prepared.attachments.len(), 1);
        assert_eq!(prepared.attachments[0].filename, format!("{digest}.png"));
        assert_eq!(prepared.attachments[0].alt, "Before: First");
        assert_eq!(
            prepared.body.matches(&format!("](./{digest}.png)")).count(),
            4,
            "{}",
            prepared.body
        );
    }

    #[test]
    fn transcodes_bmp_to_png_without_mutating_snapshot() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let bmp_image = image::RgbaImage::from_pixel(2, 2, image::Rgba([9, 8, 7, 255]));
        let mut bmp_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(bmp_image)
            .write_to(&mut Cursor::new(&mut bmp_bytes), image::ImageFormat::Bmp)
            .unwrap();
        let digest = write_image(&images, &bmp_bytes, "bmp");
        let rec = record(
            vec![UiPreviewChangeRecord {
                title: "Bmp panel".into(),
                description: "D".into(),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: asset(&digest, "bmp", UiCaptureKind::Screenshot, None),
            }],
            "Bmp.",
        );
        let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
        assert_eq!(prepared.attachments.len(), 1, "{:?}", prepared.warnings);
        assert_eq!(prepared.attachments[0].filename, format!("{digest}.png"));
        assert!(
            prepared.body.contains(&format!("](./{digest}.png)")),
            "{}",
            prepared.body
        );
        let work = prepared.working_dir().expect("staging dir");
        let staged = fs::read(work.join(format!("{digest}.png"))).unwrap();
        assert_eq!(
            &staged[..8],
            b"\x89PNG\r\n\x1a\n",
            "staged file must be PNG"
        );
        // Source snapshot untouched.
        assert_eq!(
            fs::read(images.join(format!("{digest}.bmp"))).unwrap(),
            bmp_bytes
        );
    }

    #[test]
    fn enforces_fifty_attachment_cap() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let mut changes = Vec::new();
        let mut digests = Vec::new();
        for index in 0..51u8 {
            let digest = write_image(
                &images,
                &png_bytes([index, index.wrapping_mul(7), 255 - index]),
                "png",
            );
            digests.push(digest.clone());
            changes.push(UiPreviewChangeRecord {
                title: format!("Change {index}"),
                description: "D".into(),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: png_asset(&digest, UiCaptureKind::Screenshot, None),
            });
        }
        let rec = record(changes, "Many.");
        let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
        assert_eq!(prepared.attachments.len(), 50);
        assert_eq!(
            prepared.attachments[0].filename,
            format!("{}.png", digests[0])
        );
        assert_eq!(
            prepared.attachments[49].filename,
            format!("{}.png", digests[49])
        );
        assert!(
            prepared
                .body
                .contains("_Image unavailable (PR attachment limit reached)_"),
            "{}",
            prepared.body
        );
        assert!(
            prepared.body.contains("### 51. Change 50"),
            "{}",
            prepared.body
        );
        assert!(
            !prepared.body.contains(&format!("](./{}.png)", digests[50])),
            "{}",
            prepared.body
        );
        assert!(
            prepared.warnings.iter().any(|w| w.contains("50")),
            "{:?}",
            prepared.warnings
        );
    }

    #[test]
    fn truncation_omits_attachments_from_dropped_blocks_with_headroom() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let mut changes = Vec::new();
        let mut digests = Vec::new();
        for index in 0..30u8 {
            let digest = write_image(&images, &png_bytes([index, 100, 200]), "png");
            digests.push(digest.clone());
            changes.push(UiPreviewChangeRecord {
                title: format!("Change {index}"),
                description: "x".repeat(3000),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: png_asset(&digest, UiCaptureKind::Screenshot, None),
            });
        }
        let rec = record(changes, "Many changes.");
        let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
        let refs = prepared.body.matches("](./").count();
        let effective = prepared.body.chars().count() + refs * URL_EXPANSION_HEADROOM_PER_IMAGE;
        assert!(
            effective <= GITHUB_PR_BODY_MAX_CHARS,
            "effective {effective} > cap; body {} chars, {refs} refs",
            prepared.body.chars().count()
        );
        assert!(
            prepared.body.contains("additional UI change(s) omitted"),
            "{}",
            prepared.body
        );
        assert!(!prepared.attachments.is_empty());
        for attachment in &prepared.attachments {
            assert!(
                prepared
                    .body
                    .contains(&format!("](./{})", attachment.filename)),
                "attachment {} not referenced in surviving body",
                attachment.filename
            );
        }
        // Later digests belong to dropped blocks and must not be attached.
        let last = format!("{}.png", digests[29]);
        assert!(
            !prepared.attachments.iter().any(|a| a.filename == last),
            "dropped block attachment leaked into --attach list"
        );
    }

    #[test]
    fn replace_unrewritten_only_replaces_local_staged_refs() {
        let live = "![Before: A](https://github.com/user-attachments/assets/aaa.png)<br><sub>Screenshot</sub> | ![After: A](./bbb.png)<br><sub>Mockup</sub> | ![Other](./ccc.png) ![Bare](bbb.png)";
        let cleaned = replace_unrewritten_pr_preview_images(live, &["aaa.png", "bbb.png"])
            .expect("should clean");
        assert!(
            cleaned.contains(
                "![Before: A](https://github.com/user-attachments/assets/aaa.png)<br><sub>Screenshot</sub>"
            ),
            "{cleaned}"
        );
        assert!(
            cleaned.contains("_Image unavailable (upload failed)_<br><sub>Mockup</sub>"),
            "{cleaned}"
        );
        assert!(cleaned.contains("![Other](./ccc.png)"), "{cleaned}");
        assert_eq!(
            cleaned
                .matches("_Image unavailable (upload failed)_")
                .count(),
            2,
            "{cleaned}"
        );

        // All rewritten => None.
        let done = "![Before: A](https://github.com/user-attachments/assets/aaa.png)";
        assert_eq!(
            replace_unrewritten_pr_preview_images(done, &["aaa.png"]),
            None
        );
        assert_eq!(replace_unrewritten_pr_preview_images(live, &[]), None);

        // Preceding `![...]` without `(` or malformed `![...](...` must not swallow or skip a real local link.
        let with_brackets = "note ![not an image] then ![After: A](./bbb.png)<br><sub>Mockup</sub>";
        assert_eq!(
            replace_unrewritten_pr_preview_images(with_brackets, &["bbb.png"]).as_deref(),
            Some(
                "note ![not an image] then _Image unavailable (upload failed)_<br><sub>Mockup</sub>"
            )
        );
        let with_malformed = "![foo](bar ![After: A](./bbb.png)";
        assert_eq!(
            replace_unrewritten_pr_preview_images(with_malformed, &["bbb.png"]).as_deref(),
            Some("![foo](bar _Image unavailable (upload failed)_")
        );
    }

    #[test]
    fn corrupt_bmp_and_unsupported_extension_degrade_cleanly_without_looping() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let good_digest = write_image(&images, &png_bytes([4, 5, 6]), "png");
        let bad_bytes = b"not a valid bmp image";
        let bad_bmp_digest = write_image(&images, bad_bytes, "bmp");
        // Same bytes also written with `.png` to guard against staged_filename collision loops.
        let bad_png_digest = write_image(&images, bad_bytes, "png");
        let svg_digest = write_image(&images, b"<svg/>", "svg");
        let rec = record(
            vec![
                UiPreviewChangeRecord {
                    title: "Mixed".into(),
                    description: "Good PNG + bad BMP.".into(),
                    sources: vec![],
                    before: png_asset(&good_digest, UiCaptureKind::Screenshot, None),
                    after: asset(&bad_bmp_digest, "bmp", UiCaptureKind::Screenshot, None),
                },
                UiPreviewChangeRecord {
                    title: "Same digest png + unsupported svg".into(),
                    description: "Edge case.".into(),
                    sources: vec![],
                    before: png_asset(&bad_png_digest, UiCaptureKind::Screenshot, None),
                    after: asset(&svg_digest, "svg", UiCaptureKind::Mockup, None),
                },
            ],
            "Edge cases.",
        );
        let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
        assert_eq!(prepared.attachments.len(), 2, "{:?}", prepared.attachments);
        assert!(
            prepared
                .body
                .contains(&format!("![Before: Mixed](./{good_digest}.png)")),
            "{}",
            prepared.body
        );
        assert!(
            prepared
                .body
                .contains("_Image unavailable (upload failed)_"),
            "{}",
            prepared.body
        );
        assert!(
            prepared
                .warnings
                .iter()
                .any(|w| w.contains(&format!("{bad_bmp_digest}.bmp"))),
            "{:?}",
            prepared.warnings
        );
        assert!(
            prepared
                .warnings
                .iter()
                .any(|w| w.contains(&format!("{svg_digest}.svg"))),
            "{:?}",
            prepared.warnings
        );
    }

    #[test]
    fn truncated_valid_images_do_not_claim_upload_failed_and_ignore_non_preview_links() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let digest = write_image(&images, &png_bytes([8, 8, 8]), "png");
        let rec = record(
            vec![
                UiPreviewChangeRecord {
                    title: "Huge text change".into(),
                    description: format!(
                        "{} {}",
                        "[doc](./README.md) ".repeat(100),
                        "a".repeat(62_500)
                    ),
                    sources: vec![],
                    before: UiPreviewImageSlot::NotApplicable,
                    after: UiPreviewImageSlot::Unavailable {
                        reason: "headless".into(),
                        capture_kind: None,
                        note: None,
                    },
                },
                UiPreviewChangeRecord {
                    title: "Dropped visual change".into(),
                    description: "b".repeat(5_000),
                    sources: vec![],
                    before: UiPreviewImageSlot::NotApplicable,
                    after: png_asset(&digest, UiCaptureKind::Screenshot, None),
                },
            ],
            "Truncated valid images.",
        );
        let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
        assert!(prepared.attachments.is_empty());
        assert!(prepared.working_dir().is_none());
        assert!(prepared.warnings.is_empty(), "{:?}", prepared.warnings);
        assert!(
            prepared.body.contains("### 1. Huge text change"),
            "{}",
            prepared.body
        );
        assert!(
            prepared.body.contains("additional UI change(s) omitted"),
            "{}",
            prepared.body
        );
        assert!(
            !prepared
                .body
                .contains("Preview images could not be uploaded"),
            "{}",
            prepared.body
        );
    }

    #[test]
    fn staging_directory_removed_on_drop() {
        let (_temp, root) = temp_utf8_dir();
        let images = root.join("images");
        let digest = write_image(&images, &png_bytes([5, 5, 5]), "png");
        let rec = record(
            vec![UiPreviewChangeRecord {
                title: "T".into(),
                description: "D".into(),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: png_asset(&digest, UiCaptureKind::Screenshot, None),
            }],
            "S.",
        );
        let dir = {
            let prepared = prepare(&root, &images, Uuid::new_v4(), &rec, false);
            let dir = prepared.working_dir().expect("staging dir").to_path_buf();
            assert!(dir.is_dir());
            dir
        };
        assert!(!dir.exists(), "staging dir must be removed on drop: {dir}");
    }
}
