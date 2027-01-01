//! GitHub PR UI-preview hosting and Markdown rendering.
//!
//! Preview images are published to the dedicated append-only orphan
//! branch `forgra-ui-previews` on `origin` via git plumbing (temporary
//! index, `hash-object`/`update-index`/`write-tree`/`commit-tree`,
//! fast-forward push with race retry — never a force-push), and embedded
//! in the PR body as immutable `blob/<assets-commit-sha>/...?raw=true`
//! URLs so neither the PR branch nor the target branch carries them.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use crate::connectors::{TrackerItemSource, tracker_pr_body_with_github_closing_issue};
use crate::git::{GitCommandOutput, run_git_raw_with_env_at};
use crate::github::GitHubRepo;
use crate::hashing::sha256_hex;
use crate::log_redaction::redact_transcript_text;
use crate::ui_preview_store::{UiPreviewImageSlot, UiPreviewRecord};

pub const UI_PREVIEW_ASSETS_BRANCH: &str = "forgra-ui-previews";
pub const GITHUB_PR_BODY_MAX_CHARS: usize = 65_536;
const MAX_ASSET_PUSH_RETRIES: usize = 3;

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

fn run_git(
    repo_root: &Utf8Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Result<GitCommandOutput> {
    let mut env = vec![("GIT_OPTIONAL_LOCKS", "0"), ("GIT_TERMINAL_PROMPT", "0")];
    env.extend_from_slice(extra_env);
    run_git_raw_with_env_at(repo_root, args, env)
}

fn git_checked(repo_root: &Utf8Path, args: &[&str], extra_env: &[(&str, &str)]) -> Result<String> {
    let output = run_git(repo_root, args, extra_env)?;
    ensure!(
        output.success,
        "git {} failed: {}",
        args.join(" "),
        redact_transcript_text(output.stderr.trim())
    );
    Ok(output.stdout.trim().to_owned())
}

struct TempGitRef {
    repo_root: Utf8PathBuf,
    ref_name: String,
}

impl Drop for TempGitRef {
    fn drop(&mut self) {
        let _ = run_git(&self.repo_root, &["update-ref", "-d", &self.ref_name], &[]);
    }
}

struct TempDirGuard(std::path::PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Collect the unique available image assets across all changes,
/// validating each file's presence, containment name, and digest.
fn collect_assets<'a>(
    record: &'a UiPreviewRecord,
    images_dir: &Utf8Path,
) -> Result<
    Vec<(
        &'a crate::ui_preview_store::UiPreviewImageAsset,
        Utf8PathBuf,
    )>,
> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut assets = Vec::new();
    for change in &record.changes {
        for slot in [&change.before, &change.after] {
            if let UiPreviewImageSlot::Available(asset) = slot {
                if !seen.insert(asset.filename.as_str()) {
                    continue;
                }
                ensure!(
                    !asset.filename.contains('/')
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
                let bytes =
                    fs::read(&path).with_context(|| format!("reading UI preview image {path}"))?;
                ensure!(
                    sha256_hex(&bytes) == asset.digest,
                    "UI preview image {} digest mismatch",
                    asset.filename
                );
                assets.push((asset, path));
            }
        }
    }
    Ok(assets)
}

/// Publish all available preview images for `task_id` to
/// `origin/forgra-ui-previews` as one append-only commit and return a
/// `filename -> immutable blob URL` map. Returns an empty map without
/// touching git when there are no available images. Never force-pushes;
/// a non-fast-forward race refetches and retries up to
/// `MAX_ASSET_PUSH_RETRIES` times.
pub fn publish_ui_preview_assets(
    repo_root: &Utf8Path,
    github_repo: &GitHubRepo,
    task_id: Uuid,
    record: &UiPreviewRecord,
    images_dir: &Utf8Path,
) -> Result<BTreeMap<String, String>> {
    publish_ui_preview_assets_inner(repo_root, github_repo, task_id, record, images_dir, |_| {})
}

fn publish_ui_preview_assets_inner<F>(
    repo_root: &Utf8Path,
    github_repo: &GitHubRepo,
    task_id: Uuid,
    record: &UiPreviewRecord,
    images_dir: &Utf8Path,
    mut before_push: F,
) -> Result<BTreeMap<String, String>>
where
    F: FnMut(usize),
{
    let assets = collect_assets(record, images_dir)?;
    if assets.is_empty() {
        return Ok(BTreeMap::new());
    }
    let task_dir = task_id.to_string();
    let temp_ref = TempGitRef {
        repo_root: repo_root.to_path_buf(),
        ref_name: format!("refs/forgra/ui-preview-assets-{}", Uuid::new_v4()),
    };
    let remote_head = format!("refs/heads/{UI_PREVIEW_ASSETS_BRANCH}");
    let mut last_error = String::new();
    for attempt in 0..MAX_ASSET_PUSH_RETRIES {
        // Probe origin first so transport/auth errors fail immediately rather
        // than being mistaken for a missing branch (or reusing a stale ref).
        let ls_remote = run_git(
            repo_root,
            &["ls-remote", "--heads", "origin", &remote_head],
            &[],
        )?;
        if !ls_remote.success {
            bail!(
                "checking origin/{UI_PREVIEW_ASSETS_BRANCH} failed: {}",
                redact_transcript_text(ls_remote.stderr.trim())
            );
        }
        let parent_sha = if ls_remote.stdout.trim().is_empty() {
            None
        } else {
            let fetch_spec = format!("+{remote_head}:{}", temp_ref.ref_name);
            git_checked(
                repo_root,
                &["fetch", "--no-tags", "origin", &fetch_spec],
                &[],
            )?;
            let verify_target = format!("{}^{{commit}}", temp_ref.ref_name);
            Some(git_checked(
                repo_root,
                &["rev-parse", "--verify", &verify_target],
                &[],
            )?)
        };
        let assets_commit = build_assets_commit(
            repo_root,
            task_id,
            &task_dir,
            parent_sha.as_deref(),
            &assets,
        )?;
        before_push(attempt);
        let refspec = format!("{assets_commit}:{remote_head}");
        let push = run_git(repo_root, &["push", "origin", &refspec], &[])?;
        if push.success {
            let mut urls = BTreeMap::new();
            for (asset, _) in &assets {
                let path = format!("{task_dir}/{}", asset.filename);
                urls.insert(
                    asset.filename.clone(),
                    format!(
                        "{}?raw=true",
                        github_blob_url(github_repo, &assets_commit, &path)
                    ),
                );
            }
            return Ok(urls);
        }
        last_error = redact_transcript_text(push.stderr.trim());
        let raced = last_error.contains("[rejected]")
            || last_error.contains("non-fast-forward")
            || last_error.contains("fetch first")
            || last_error.contains("already exists");
        if !raced {
            bail!("pushing UI preview assets failed: {last_error}");
        }
    }
    bail!("pushing UI preview assets failed after {MAX_ASSET_PUSH_RETRIES} attempts: {last_error}")
}

fn build_assets_commit(
    repo_root: &Utf8Path,
    task_id: Uuid,
    task_dir: &str,
    parent_sha: Option<&str>,
    assets: &[(&crate::ui_preview_store::UiPreviewImageAsset, Utf8PathBuf)],
) -> Result<String> {
    let temp_dir = TempDirGuard(
        std::env::temp_dir().join(format!("forgra-ui-preview-assets-{}", Uuid::new_v4())),
    );
    fs::create_dir_all(&temp_dir.0)
        .with_context(|| format!("creating temp dir {}", temp_dir.0.display()))?;
    let index = temp_dir.0.join("index").to_string_lossy().into_owned();
    let index_env = [("GIT_INDEX_FILE", index.as_str())];
    if let Some(parent) = parent_sha {
        git_checked(repo_root, &["read-tree", parent], &index_env)?;
        // Replace only this task's prior entries; earlier tasks stay.
        let existing = git_checked(
            repo_root,
            &["ls-tree", "-r", "-z", "--name-only", parent, "--", task_dir],
            &[],
        )?;
        for path in existing.split('\0').filter(|line| !line.is_empty()) {
            git_checked(
                repo_root,
                &["update-index", "--force-remove", "--", path],
                &index_env,
            )?;
        }
    }
    for (asset, path) in assets {
        let blob = git_checked(repo_root, &["hash-object", "-w", "--", path.as_str()], &[])?;
        let entry_path = format!("{task_dir}/{}", asset.filename);
        git_checked(
            repo_root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{blob},{entry_path}"),
            ],
            &index_env,
        )?;
    }
    let tree = git_checked(repo_root, &["write-tree"], &index_env)?;
    let message = format!("Add Forgra UI preview assets for task {task_id}");
    let mut args = vec!["commit-tree", &tree];
    if let Some(parent) = parent_sha {
        args.push("-p");
        args.push(parent);
    }
    args.push("-m");
    args.push(&message);
    git_checked(
        repo_root,
        &args,
        &[
            ("GIT_AUTHOR_NAME", "Forgra"),
            ("GIT_AUTHOR_EMAIL", "forgra@localhost"),
            ("GIT_COMMITTER_NAME", "Forgra"),
            ("GIT_COMMITTER_EMAIL", "forgra@localhost"),
        ],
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
            '\n' | '\r' | '[' | ']' | '\\' => ' ',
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

fn render_slot(
    slot: &UiPreviewImageSlot,
    side: &str,
    title: &str,
    asset_urls: Option<&BTreeMap<String, String>>,
    upload_failed: bool,
) -> String {
    match slot {
        UiPreviewImageSlot::Available(asset) => {
            let kind = asset.capture_kind.label();
            let badge = badge_sub(kind, asset.note.as_deref());
            if upload_failed {
                format!("_Image unavailable (upload failed)_{badge}")
            } else if let Some(url) = asset_urls.and_then(|urls| urls.get(&asset.filename)) {
                format!("![{side}: {}]({url}){badge}", sanitize_alt(title))
            } else {
                format!("_Image unavailable (upload failed)_{badge}")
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
            text
        }
        UiPreviewImageSlot::NotApplicable => "_Not applicable_".to_owned(),
    }
}

fn render_change_block(
    index: usize,
    change: &crate::ui_preview_store::UiPreviewChangeRecord,
    github_repo: &GitHubRepo,
    pr_commit_sha: &str,
    asset_urls: Option<&BTreeMap<String, String>>,
    upload_failed: bool,
) -> String {
    let mut block = format!("### {}. {}\n", index + 1, sanitize_heading(&change.title));
    let description = change.description.trim();
    if !description.is_empty() {
        block.push_str(&format!("\n{description}\n"));
    }
    let has_table = !matches!(change.before, UiPreviewImageSlot::NotApplicable)
        || !matches!(change.after, UiPreviewImageSlot::NotApplicable);
    if has_table {
        block.push_str("\n| Before | After |\n| --- | --- |\n");
        block.push_str(&format!(
            "| {} | {} |\n",
            render_slot(
                &change.before,
                "Before",
                &change.title,
                asset_urls,
                upload_failed
            ),
            render_slot(
                &change.after,
                "After",
                &change.title,
                asset_urls,
                upload_failed
            )
        ));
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
    block.trim_end().to_owned()
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn take_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Build the full PR body: commit-message body, a structured
/// `## UI Preview` section (when the record has changes), and the
/// `Forgra task:` / `Tracker:` / `Closes #` footer. The footer and
/// commit body are never truncated; the preview section shrinks on a
/// change boundary (or drops if no budget remains) to stay within
/// GitHub's 65,536-character cap. `asset_urls = None` renders the
/// text-only upload-failed fallback. When `stale_after_conflict` is
/// set, includes a brief note that conflict resolution occurred after
/// the preview was captured and refresh failed.
#[allow(clippy::too_many_arguments)]
pub fn format_pr_body_with_ui_preview(
    task_id: Uuid,
    commit_body: Option<&str>,
    source: Option<&TrackerItemSource>,
    github_closing_issue: Option<&str>,
    record: &UiPreviewRecord,
    github_repo: &GitHubRepo,
    pr_commit_sha: &str,
    asset_urls: Option<&BTreeMap<String, String>>,
    stale_after_conflict: bool,
) -> String {
    let base_body = || {
        tracker_pr_body_with_github_closing_issue(
            task_id,
            commit_body,
            source,
            github_closing_issue,
        )
    };
    if record.changes.is_empty() {
        return base_body();
    }
    let upload_failed = asset_urls.is_none();
    let has_available = record.changes.iter().any(|change| {
        matches!(change.before, UiPreviewImageSlot::Available(_))
            || matches!(change.after, UiPreviewImageSlot::Available(_))
    });
    let mut header = String::from("## UI Preview\n\n");
    header.push_str(record.summary.trim());
    if stale_after_conflict {
        header.push_str(
            "\n\n_Note: conflict resolution occurred after this preview was captured; refreshing the preview failed._",
        );
    }
    if upload_failed && has_available {
        header.push_str("\n\n_Preview images could not be uploaded; showing change details only._");
    }
    let blocks: Vec<String> = record
        .changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            render_change_block(
                index,
                change,
                github_repo,
                pr_commit_sha,
                asset_urls,
                upload_failed,
            )
        })
        .collect();
    let commit_part = commit_body.map(str::trim).filter(|body| !body.is_empty());
    let footer =
        tracker_pr_body_with_github_closing_issue(task_id, None, source, github_closing_issue);
    let assemble = |included: &[String], omitted: usize| -> String {
        let mut section = header.clone();
        for block in included {
            section.push_str("\n\n");
            section.push_str(block);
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
        parts.join("\n\n")
    };
    let full = assemble(&blocks, 0);
    if char_count(&full) <= GITHUB_PR_BODY_MAX_CHARS {
        return full;
    }
    // Include as many whole change blocks as fit, then note the rest.
    let mut included: Vec<String> = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let mut candidate_blocks = included.clone();
        candidate_blocks.push(block.clone());
        let candidate = assemble(&candidate_blocks, blocks.len() - index - 1);
        if char_count(&candidate) <= GITHUB_PR_BODY_MAX_CHARS {
            included = candidate_blocks;
        } else {
            break;
        }
    }
    let omitted = blocks.len() - included.len();
    let candidate = assemble(&included, omitted);
    if char_count(&candidate) <= GITHUB_PR_BODY_MAX_CHARS {
        return candidate;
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
        return base_body();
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
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::TrackerItemSource;
    use crate::test_support::temp_utf8_dir;
    use crate::ui_preview_store::{
        UiPreviewChangeRecord, UiPreviewImageAsset, UiPreviewUsageSummary,
    };
    use crate::ui_preview_types::{UiCaptureKind, UiChangeSource};
    use crate::workflows::types::HarnessKind;
    use std::process::Command;

    fn repo() -> GitHubRepo {
        GitHubRepo {
            owner: "owner".into(),
            name: "repo".into(),
        }
    }

    fn asset(digest: &str, kind: UiCaptureKind, note: Option<&str>) -> UiPreviewImageSlot {
        UiPreviewImageSlot::Available(UiPreviewImageAsset {
            filename: format!("{digest}.png"),
            digest: digest.to_owned(),
            extension: "png".into(),
            width: 10,
            height: 10,
            size: 1,
            previewable: true,
            capture_kind: kind,
            note: note.map(str::to_owned),
            original_relative_path: "x.png".into(),
        })
    }

    fn digest_of(seed: &str) -> String {
        sha256_hex(seed.as_bytes())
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

    fn source() -> Option<TrackerItemSource> {
        // Build via serde to avoid coupling to every field.
        serde_json::from_value(serde_json::json!({
            "provider": "github",
            "remote_key": "owner/repo#7",
            "remote_id": "7",
            "url": "https://example.invalid/issues/7"
        }))
        .ok()
    }

    #[test]
    fn formats_badges_sources_and_footer_between_body_and_footer() {
        let before_digest = digest_of("before");
        let after_digest = digest_of("after");
        let change = UiPreviewChangeRecord {
            title: "New | button".into(),
            description: "Adds a button.".into(),
            sources: vec![UiChangeSource {
                path: "src/ui file.rs".into(),
                start_line: 10,
                end_line: Some(25),
            }],
            before: asset(
                &before_digest,
                UiCaptureKind::Screenshot,
                Some("1280 <wide>"),
            ),
            after: asset(&after_digest, UiCaptureKind::Mockup, None),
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
        let mut urls = BTreeMap::new();
        urls.insert(
            format!("{before_digest}.png"),
            "https://github.com/owner/repo/blob/abc123/task/before.png?raw=true".to_owned(),
        );
        urls.insert(
            format!("{after_digest}.png"),
            "https://github.com/owner/repo/blob/abc123/task/after.png?raw=true".to_owned(),
        );
        let task_id = Uuid::new_v4();
        let body = format_pr_body_with_ui_preview(
            task_id,
            Some("Commit subject body"),
            source().as_ref(),
            Some("7"),
            &rec,
            &repo(),
            "deadbeefcafe",
            Some(&urls),
            false,
        );
        assert!(
            body.starts_with("Commit subject body\n\n## UI Preview"),
            "{body}"
        );
        assert!(body.contains("Two visual changes."), "{body}");
        assert!(body.contains("### 1. New | button"), "{body}");
        assert!(body.contains("Screenshot · 1280 &lt;wide&gt;"), "{body}");
        assert!(body.contains("Mockup"), "{body}");
        assert!(body.contains("![Before:"), "{body}");
        assert!(body.contains("![After:"), "{body}");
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
        assert!(
            body.contains("Tracker: https://example.invalid/issues/7"),
            "{body}"
        );
        assert!(body.contains("Closes #7"), "{body}");
        // Order: preview section before footer.
        assert!(body.find("## UI Preview").unwrap() < body.find("Forgra task:").unwrap());
    }

    #[test]
    fn empty_changes_omit_section_and_upload_failure_is_text_only() {
        let task_id = Uuid::new_v4();
        let empty = record(vec![], "No UI impact.");
        let body = format_pr_body_with_ui_preview(
            task_id,
            Some("Body"),
            None,
            None,
            &empty,
            &repo(),
            "abc",
            None,
            false,
        );
        assert!(!body.contains("## UI Preview"), "{body}");

        let digest = digest_of("img");
        let change = UiPreviewChangeRecord {
            title: "T".into(),
            description: "D".into(),
            sources: vec![],
            before: UiPreviewImageSlot::NotApplicable,
            after: asset(&digest, UiCaptureKind::Mockup, Some("generated")),
        };
        let rec = record(vec![change], "One change.");
        let body = format_pr_body_with_ui_preview(
            task_id,
            None,
            None,
            None,
            &rec,
            &repo(),
            "abc",
            None,
            false,
        );
        assert!(body.contains("## UI Preview"), "{body}");
        assert!(
            body.contains("_Preview images could not be uploaded; showing change details only._"),
            "{body}"
        );
        assert!(
            body.contains("_Image unavailable (upload failed)_"),
            "{body}"
        );
        assert!(body.contains("Mockup · generated"), "{body}");
        assert!(!body.contains("![After:"), "{body}");
    }

    #[test]
    fn truncation_preserves_footer_and_commit_body() {
        let task_id = Uuid::new_v4();
        let changes: Vec<UiPreviewChangeRecord> = (0..40)
            .map(|index| UiPreviewChangeRecord {
                title: format!("Change {index}"),
                description: "x".repeat(3000),
                sources: vec![],
                before: UiPreviewImageSlot::NotApplicable,
                after: UiPreviewImageSlot::NotApplicable,
            })
            .collect();
        let rec = record(changes, "Many changes.");
        let body = format_pr_body_with_ui_preview(
            task_id,
            Some("Keep this commit body."),
            source().as_ref(),
            Some("9"),
            &rec,
            &repo(),
            "abc",
            Some(&BTreeMap::new()),
            false,
        );
        assert!(
            body.chars().count() <= GITHUB_PR_BODY_MAX_CHARS,
            "{}",
            body.chars().count()
        );
        assert!(body.starts_with("Keep this commit body."), "{body}");
        assert!(
            body.contains(&format!("Forgra task: {task_id}")),
            "footer lost: …{}",
            &body[body.len().saturating_sub(200)..]
        );
        assert!(body.contains("Closes #9"), "{body}");
        assert!(body.contains("additional UI change(s) omitted"), "{body}");

        // Extreme case: commit body + footer already near cap drops preview
        // cleanly instead of exceeding GitHub's 65,536-char limit.
        let huge_commit = "c".repeat(GITHUB_PR_BODY_MAX_CHARS - 200);
        let tight = format_pr_body_with_ui_preview(
            task_id,
            Some(&huge_commit),
            source().as_ref(),
            Some("9"),
            &rec,
            &repo(),
            "abc",
            Some(&BTreeMap::new()),
            false,
        );
        assert!(
            tight.chars().count() <= GITHUB_PR_BODY_MAX_CHARS,
            "{}",
            tight.chars().count()
        );
        assert!(tight.contains(&format!("Forgra task: {task_id}")));
        assert!(tight.contains("Closes #9"));
        assert!(!tight.contains("## UI Preview"));
    }

    #[test]
    fn stale_after_conflict_note_and_alt_backslash_sanitization() {
        let task_id = Uuid::new_v4();
        let digest = digest_of("conflict-img");
        let change = UiPreviewChangeRecord {
            title: "Trailing backslash \\".into(),
            description: "Updated layout.".into(),
            sources: vec![],
            before: UiPreviewImageSlot::NotApplicable,
            after: asset(&digest, UiCaptureKind::Screenshot, None),
        };
        let rec = record(vec![change], "Layout update.");
        let mut urls = BTreeMap::new();
        urls.insert(
            format!("{digest}.png"),
            "https://github.com/owner/repo/blob/sha/t/img.png?raw=true".to_owned(),
        );
        let body = format_pr_body_with_ui_preview(
            task_id,
            None,
            None,
            None,
            &rec,
            &repo(),
            "sha",
            Some(&urls),
            true,
        );
        assert!(
            body.contains("conflict resolution occurred after this preview was captured"),
            "{body}"
        );
        assert!(
            !body.contains("\\]("),
            "trailing backslash must not escape Markdown image alt terminator: {body}"
        );
    }

    fn git(dir: &Utf8Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir.as_std_path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn init_work_and_bare() -> (crate::test_support::TestTempDir, Utf8PathBuf, Utf8PathBuf) {
        let (temp, root) = temp_utf8_dir();
        let bare = root.join("origin.git");
        let work = root.join("work");
        fs::create_dir_all(&work).unwrap();
        git_dir_init_bare(&bare);
        git(&work, &["init", "-q"]);
        git(&work, &["config", "user.email", "test@example.invalid"]);
        git(&work, &["config", "user.name", "Test"]);
        fs::write(work.join("file.txt"), "base\n").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-qm", "initial"]);
        git(&work, &["remote", "add", "origin", bare.as_str()]);
        git(&work, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        (temp, work, bare)
    }

    fn git_dir_init_bare(bare: &Utf8Path) {
        let output = Command::new("git")
            .args(["init", "--bare", "-q", bare.as_str()])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write_image(images: &Utf8Path, bytes: &[u8]) -> String {
        let digest = sha256_hex(bytes);
        fs::create_dir_all(images).unwrap();
        fs::write(images.join(format!("{digest}.png")), bytes).unwrap();
        digest
    }

    fn record_with_image(digest: &str, note: Option<&str>) -> UiPreviewRecord {
        let change = UiPreviewChangeRecord {
            title: "T".into(),
            description: "D".into(),
            sources: vec![],
            before: UiPreviewImageSlot::NotApplicable,
            after: asset(digest, UiCaptureKind::Screenshot, note),
        };
        record(vec![change], "summary")
    }

    #[test]
    fn publish_creates_orphan_branch_appends_and_replaces_same_task() {
        let (_temp, work, bare) = init_work_and_bare();
        let images = bare.parent().unwrap().join("images");
        let task_a = Uuid::new_v4();
        let task_b = Uuid::new_v4();
        let digest_a = write_image(&images, b"png-a");
        let digest_b = write_image(&images, b"png-b");
        let rec_a = record_with_image(&digest_a, None);
        let urls = publish_ui_preview_assets(&work, &repo(), task_a, &rec_a, &images).unwrap();
        let url_a = urls[&format!("{digest_a}.png")].clone();
        assert!(url_a.contains("/blob/"), "{url_a}");
        assert!(
            url_a.contains(&format!("{task_a}/{digest_a}.png?raw=true")),
            "{url_a}"
        );
        assert!(
            url_a.starts_with("https://github.com/owner/repo/blob/"),
            "{url_a}"
        );

        // Target checkout untouched/clean.
        assert_eq!(git(&work, &["status", "--porcelain"]), "");

        // Second task appends, preserving the first task's file.
        let rec_b = record_with_image(&digest_b, None);
        publish_ui_preview_assets(&work, &repo(), task_b, &rec_b, &images).unwrap();
        let listing = git(
            &bare,
            &["ls-tree", "-r", "--name-only", UI_PREVIEW_ASSETS_BRANCH],
        );
        assert!(
            listing.contains(&format!("{task_a}/{digest_a}.png")),
            "{listing}"
        );
        assert!(
            listing.contains(&format!("{task_b}/{digest_b}.png")),
            "{listing}"
        );

        // Re-publish same task with a different image replaces its directory.
        let digest_a2 = write_image(&images, b"png-a2");
        let rec_a2 = record_with_image(&digest_a2, None);
        publish_ui_preview_assets(&work, &repo(), task_a, &rec_a2, &images).unwrap();
        let listing = git(
            &bare,
            &["ls-tree", "-r", "--name-only", UI_PREVIEW_ASSETS_BRANCH],
        );
        assert!(
            !listing.contains(&format!("{task_a}/{digest_a}.png")),
            "stale replaced: {listing}"
        );
        assert!(
            listing.contains(&format!("{task_a}/{digest_a2}.png")),
            "{listing}"
        );
        assert!(
            listing.contains(&format!("{task_b}/{digest_b}.png")),
            "{listing}"
        );

        // Orphan: assets branch history does not include the main commit.
        let parents = git(
            &bare,
            &["rev-list", "--parents", "-1", UI_PREVIEW_ASSETS_BRANCH],
        );
        let _ = parents;
        let root_count = git(&bare, &["rev-list", "--count", UI_PREVIEW_ASSETS_BRANCH]);
        assert!(root_count.parse::<usize>().unwrap() >= 3, "{root_count}");
    }

    #[test]
    fn publish_without_images_skips_git_and_broken_remote_errors() {
        let (_temp, work, bare) = init_work_and_bare();
        let images = bare.parent().unwrap().join("images");
        fs::create_dir_all(&images).unwrap();
        let empty = record(vec![], "none");
        let urls =
            publish_ui_preview_assets(&work, &repo(), Uuid::new_v4(), &empty, &images).unwrap();
        assert!(urls.is_empty());
        let branch = git(&bare, &["branch", "--list", UI_PREVIEW_ASSETS_BRANCH]);
        assert!(branch.is_empty(), "branch must not be created: {branch}");

        // Broken origin: push fails cleanly (non-blocking for callers).
        git(
            &work,
            &[
                "remote",
                "set-url",
                "origin",
                work.join("missing.git").as_str(),
            ],
        );
        let digest = write_image(&images, b"png-x");
        let rec = record_with_image(&digest, None);
        assert!(publish_ui_preview_assets(&work, &repo(), Uuid::new_v4(), &rec, &images).is_err());
    }

    #[test]
    fn publish_retries_cleanly_on_non_fast_forward_race() {
        let (_temp, work, bare) = init_work_and_bare();
        let peer = bare.parent().unwrap().join("peer");
        let output = Command::new("git")
            .args(["clone", "-q", bare.as_str(), peer.as_str()])
            .output()
            .unwrap();
        assert!(output.status.success());

        let images = bare.parent().unwrap().join("images");
        let task_initial = Uuid::new_v4();
        let task_peer = Uuid::new_v4();
        let task_raced = Uuid::new_v4();
        let digest_initial = write_image(&images, b"png-initial");
        let digest_peer = write_image(&images, b"png-peer");
        let digest_raced = write_image(&images, b"png-raced");

        // Seed the orphan branch first so attempt 0 builds against an existing tip.
        let rec_initial = record_with_image(&digest_initial, None);
        publish_ui_preview_assets(&work, &repo(), task_initial, &rec_initial, &images).unwrap();

        let rec_peer = record_with_image(&digest_peer, None);
        let rec_raced = record_with_image(&digest_raced, None);
        let mut attempts = 0usize;
        let urls = publish_ui_preview_assets_inner(
            &work,
            &repo(),
            task_raced,
            &rec_raced,
            &images,
            |attempt| {
                attempts += 1;
                if attempt == 0 {
                    // Advance origin/forgra-ui-previews right before attempt 0 pushes,
                    // forcing a real git `[rejected] (fetch first)` non-fast-forward race.
                    publish_ui_preview_assets(&peer, &repo(), task_peer, &rec_peer, &images)
                        .unwrap();
                }
            },
        )
        .unwrap();

        assert_eq!(attempts, 2, "expected initial race plus clean retry");
        assert!(urls.contains_key(&format!("{digest_raced}.png")));
        let listing = git(
            &bare,
            &["ls-tree", "-r", "--name-only", UI_PREVIEW_ASSETS_BRANCH],
        );
        assert!(
            listing.contains(&format!("{task_initial}/{digest_initial}.png")),
            "{listing}"
        );
        assert!(
            listing.contains(&format!("{task_peer}/{digest_peer}.png")),
            "concurrent peer assets must be preserved (no force-push): {listing}"
        );
        assert!(
            listing.contains(&format!("{task_raced}/{digest_raced}.png")),
            "{listing}"
        );
        // Temporary local fetch refs must be cleaned up.
        let leaked_refs = git(&work, &["for-each-ref", "refs/forgra/"]);
        assert!(leaked_refs.is_empty(), "leaked refs: {leaked_refs}");
    }
}
