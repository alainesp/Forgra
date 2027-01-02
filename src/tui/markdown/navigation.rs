use super::*;
use crate::path_containment::ContainmentRoots;
use anyhow::{Context, Result, bail, ensure};

mod launch;
pub(in crate::tui) mod resolve;
use launch::Action;
pub(in crate::tui) use launch::Request;
pub(in crate::tui) use resolve::Scope;

fn decode(raw: &str) -> Result<String> {
    for (index, _) in raw.match_indices('%') {
        ensure!(
            raw.as_bytes()
                .get(index + 1..index + 3)
                .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)),
            "Invalid percent escape"
        );
    }
    let text = percent_encoding::percent_decode_str(raw).decode_utf8()?;
    ensure!(!text.contains(char::is_control), "Invalid link character");
    Ok(text.into_owned())
}

struct Local {
    path: Utf8PathBuf,
    anchor: String,
    line: Option<usize>,
    end: Option<usize>,
}

pub(in crate::tui) fn is_rooted_windows_drive_path(raw: &str) -> bool {
    cfg!(windows)
        && matches!(
            raw.as_bytes(),
            [b'/', drive, b':', b'/', ..] if drive.is_ascii_alphabetic()
        )
}

fn decoded_local_path(raw: &str) -> Result<String> {
    let rooted_drive = is_rooted_windows_drive_path(raw);
    let file = raw
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:"));
    let raw = if file {
        ensure!(
            raw[5..].starts_with("///") && !raw.contains('?'),
            "Expected local file URL"
        );
        &raw[7..]
    } else {
        raw
    };
    let mut decoded = decode(raw)?.replace('\\', "/");
    ensure!(!decoded.starts_with("//"), "Remote path");
    if (file || rooted_drive) && decoded.as_bytes().get(2) == Some(&b':') {
        decoded.remove(0);
    }
    let drive = decoded.as_bytes().get(1) == Some(&b':');
    ensure!(
        !decoded.starts_with('/') || cfg!(unix),
        "Ambiguous rooted path"
    );
    if drive {
        ensure!(
            decoded.as_bytes()[0].is_ascii_alphabetic() && decoded[2..].starts_with('/'),
            "Invalid drive path"
        );
    }
    ensure!(
        !(file || drive) || Utf8Path::new(&decoded).is_absolute(),
        "Invalid local path"
    );
    Ok(decoded)
}

fn local(dest: &str) -> Result<Local> {
    let (raw, fragment) = dest.split_once('#').unwrap_or((dest, ""));
    let decoded = decoded_local_path(raw)?;
    let anchor = decode(fragment)?;
    let drive = decoded.as_bytes().get(1) == Some(&b':');
    let (path, line, end) = super::reference::location(&decoded, &anchor)?;
    ensure!(
        !(path[if drive { 2 } else { 0 }..].contains(':')
            || line.is_some()
                && matches!(
                    path.to_ascii_lowercase().as_str(),
                    "javascript"
                        | "data"
                        | "mailto"
                        | "tel"
                        | "sms"
                        | "urn"
                        | "http"
                        | "https"
                        | "file"
                )),
        "Unsupported link scheme or location"
    );
    let path = Utf8PathBuf::from(path);
    ensure!(
        !path.as_str().is_empty() || !anchor.is_empty(),
        "Empty link"
    );
    Ok(Local {
        path,
        line: line.map(str::parse).transpose()?,
        anchor,
        end,
    })
}

fn body_link(
    body: &SelectableTextBody,
    area: Rect,
    scroll: usize,
    x: u16,
    y: u16,
) -> Option<(String, Option<usize>)> {
    let pos = body.position_at(area, scroll, x, y)?;
    body.documents.iter().find_map(|(base, doc)| {
        let dest = doc.link_at(pos.row.checked_sub(*base)?, pos.column)?;
        let row = doc.anchor_row(*base, &dest);
        Some((dest, row))
    })
}

fn parse_external_web_url(raw: &str) -> Result<String> {
    ensure!(!raw.contains(char::is_control), "Invalid link character");
    let Some((scheme, tail)) = raw.split_once(':') else {
        bail!("Invalid web link");
    };
    ensure!(
        matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") && tail.starts_with("//"),
        "Invalid web link"
    );
    let url = url::Url::parse(raw)?;
    ensure!(url.host().is_some(), "Invalid web link");
    Ok(url.into())
}

fn verify_backlog_attachment(
    state_dir: &Utf8Path,
    item_id: Uuid,
    path: &Utf8Path,
) -> Result<Utf8PathBuf> {
    let forgra_root = crate::artifacts::forgra_root(state_dir);
    let root = crate::tui::backlog::backlog_attachment_dir(state_dir, item_id);
    let root_meta = std::fs::symlink_metadata(&root)
        .with_context(|| format!("reading backlog attachment directory {root}"))?;
    ensure!(
        !crate::path_containment::redirected(&root_meta),
        "redirected backlog attachment directory"
    );
    let forgra_roots =
        ContainmentRoots::from_existing_dirs([(forgra_root.as_path(), "forgra root")])?;
    let canonical_root =
        forgra_roots.resolve_existing_dir(&root, "backlog attachment directory")?;
    let roots =
        ContainmentRoots::from_existing_dirs([(canonical_root.as_path(), "backlog attachments")])?;
    let normalized = crate::path_containment::normalize_untrusted_path_allowing_absolute(path)
        .with_context(|| format!("invalid backlog attachment path: {path}"))?;
    let candidate = if normalized.is_absolute() {
        normalized
    } else {
        root.join(normalized)
    };
    let meta = std::fs::symlink_metadata(&candidate)
        .with_context(|| format!("reading backlog attachment {candidate}"))?;
    ensure!(
        !crate::path_containment::redirected(&meta),
        "redirected backlog attachment"
    );
    let canonical = roots.resolve_existing_file(&root, path, "backlog attachment")?;
    let extension = canonical
        .extension()
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        matches!(
            extension.as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "bmp"
                | "avif"
                | "ico"
                | "tif"
                | "tiff"
                | "heic"
                | "heif"
        ),
        "unsupported attachment type"
    );
    ensure!(
        !launch::unsafe_format(&canonical)?,
        "unsafe attachment format"
    );
    Ok(canonical)
}

enum Surface {
    Chat,
    Document,
    Other,
}

struct Hit {
    surface: Surface,
    id: u64,
    dest: String,
    anchor_row: Option<usize>,
    task: Option<(Uuid, String)>,
}

impl TuiApp {
    fn document_hit(&self, x: u16, y: u16) -> Option<Hit> {
        if self.current_visible_modal_dialog().is_some() {
            let (mut target, body, area, scroll, _) = self.active_dialog_body_model()?;
            while let DialogBodySelectionTarget::Rating(inner)
            | DialogBodySelectionTarget::VisualSummary(inner) = target
            {
                target = *inner;
            }
            let task = match target {
                DialogBodySelectionTarget::Approval { task_id, step_id }
                | DialogBodySelectionTarget::StepFailure { task_id, step_id }
                | DialogBodySelectionTarget::CompletionResult { task_id, step_id } => {
                    Some((task_id, step_id))
                }
                _ => None,
            };
            let (dest, anchor_row) = body_link(&body, area, scroll, x, y)?;
            return Some(Hit {
                surface: Surface::Other,
                id: self.active_tab_id()?,
                dest,
                anchor_row,
                task,
            });
        }
        if let Some(hit) = self.codex_session_transcript_body_hit_at(x, y) {
            let (body, area, scroll, _) =
                self.codex_session_transcript_model_for_tab(hit.tab_id)?;
            let (dest, anchor_row) = body_link(&body, area, scroll, x, y)?;
            return Some(Hit {
                surface: Surface::Chat,
                id: hit.tab_id,
                dest,
                anchor_row,
                task: match &self.tab_by_id(hit.tab_id)?.kind {
                    MainTabKind::CodexSession(tab) => {
                        tab.ask.as_ref().map(|a| (a.task, "ask".to_owned()))
                    }
                    _ => None,
                },
            });
        }
        if let Some(hit) = self
            .layout
            .task_link_hits
            .iter()
            .find(|h| h.area.contains((x, y).into()))
        {
            return Some(Hit {
                surface: Surface::Other,
                id: hit.tab,
                dest: hit.link.destination.clone(),
                anchor_row: hit.anchor_row,
                task: Some(hit.task.clone()),
            });
        }
        let pane = self.layout.pane_hits.iter().find(|p| {
            x > p.content.x
                && y > p.content.y
                && x.saturating_add(1) < p.content.right()
                && y.saturating_add(1) < p.content.bottom()
        })?;
        let id = pane.tab_id?;
        let row = usize::from(y - pane.content.y - 1);
        let col = usize::from(x - pane.content.x - 1);
        match &self.tab_by_id(id)?.kind {
            MainTabKind::File(f) if f.transcript_max_scroll.is_some() => {
                let scroll = f.scroll.min(f.transcript_max_scroll?);
                let cache = self.task_artifact_preview_cache.get(&id)?;
                let link = cache
                    .links
                    .iter()
                    .find(|l| l.row == row + scroll && l.columns.contains(&col))?;
                let session = self
                    .interactive_sessions
                    .iter()
                    .find(|r| r.transcript_path.as_ref() == Some(&f.path));
                let task = session
                    .and_then(|r| r.ask.as_ref())
                    .map(|a| (a.key.task, "ask".to_owned()));
                Some(Hit {
                    surface: if session.is_some() {
                        Surface::Chat
                    } else {
                        Surface::Document
                    },
                    id,
                    dest: link.link.destination.clone(),
                    anchor_row: link.anchor_row,
                    task,
                })
            }
            MainTabKind::File(f) if f.view_mode == FileViewMode::Preview => {
                let doc = &f.markdown_preview_cache.as_ref()?.preview;
                Some(Hit {
                    surface: Surface::Document,
                    id,
                    dest: doc.link_at(f.scroll + row, col)?,
                    anchor_row: None,
                    task: None,
                })
            }
            MainTabKind::BacklogDetail(t) => {
                let body = t.layout.body_area?;
                if x < body.x || y < body.y || x >= body.right() || y >= body.bottom() {
                    return None;
                }
                let doc = &t.markdown_preview_cache.as_ref()?.preview;
                let body_row = usize::from(y - body.y);
                let body_col = usize::from(x - body.x);
                if t.scroll + body_row >= t.layout.prompt_line_count {
                    return None;
                }
                let dest = doc.link_at(t.scroll + body_row, body_col)?;
                Some(Hit {
                    surface: Surface::Other,
                    id,
                    anchor_row: doc.anchor_row(0, &dest),
                    dest,
                    task: None,
                })
            }
            _ => None,
        }
    }

    pub(in crate::tui) fn open_registered_image(
        &mut self,
        source: image_history::display::OriginalRef,
        expected: Option<String>,
    ) {
        #[cfg(test)]
        if let Some(tx) = self.images.test_viewer.clone() {
            self.open_registered_image_with(source, expected, move |request| {
                tx.send(request.clone())?;
                Ok(())
            });
            return;
        }
        self.open_registered_image_with(source, expected, launch::system);
    }

    fn open_registered_image_with(
        &mut self,
        source: image_history::display::OriginalRef,
        expected: Option<String>,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) {
        let retried_failure = self.images.retry_failed_preview(&source);
        if retried_failure && !source.current_file() && expected.is_none() {
            // Clicking a failed UI preview image retries decoding in place
            // instead of launching the OS viewer on an unreadable image.
            return;
        }
        let tx = self.runtime_tx.clone();
        let started = std::thread::Builder::new()
            .name("forgra-image-viewer".into())
            .spawn(move || {
                let message = match source.viewer_path(expected.as_deref()) {
                    Ok(Some(path)) => match open(&Request::Registered(path)) {
                        Ok(()) => return,
                        Err(error) => TuiMessage::LinkError(format!("Cannot open image: {error}")),
                    },
                    Ok(None) => TuiMessage::CurrentImageChanged(None),
                    Err(error) if source.current_file() => {
                        TuiMessage::CurrentImageChanged(Some(error.to_string()))
                    }
                    Err(error) => TuiMessage::LinkStatus(format!("Image unavailable: {error}")),
                };
                if let Some(tx) = tx {
                    let _ = tx.send(message);
                }
            });
        if let Err(error) = started {
            self.error_message = Some(format!("Cannot open image: {error}"));
        }
    }

    pub(in crate::tui) fn open_external_url(&mut self, raw_url: &str) {
        let url = match parse_external_web_url(raw_url) {
            Ok(url) => url,
            Err(error) => {
                self.error_message = Some(format!("Cannot open link: {error:#}"));
                return;
            }
        };
        let request = Request::Web(url);
        #[cfg(test)]
        let launched = if let Some(tx) = self.images.test_viewer.clone() {
            launch::background(
                request,
                None,
                self.runtime_tx.clone(),
                move |request: &Request| {
                    tx.send(request.clone())?;
                    Ok(())
                },
            )
        } else {
            launch::background(request, None, self.runtime_tx.clone(), launch::system)
        };
        #[cfg(not(test))]
        let launched = launch::background(request, None, self.runtime_tx.clone(), launch::system);
        if let Err(error) = launched {
            self.error_message = Some(format!("Cannot open link: {error:#}"));
        }
    }

    pub(in crate::tui) fn open_backlog_attachment(&mut self, item_id: Uuid, path: Utf8PathBuf) {
        let state_dir = self.state_dir.clone();
        let runtime_tx = self.runtime_tx.clone();
        #[cfg(test)]
        let test_viewer = self.images.test_viewer.clone();
        let started = std::thread::Builder::new()
            .name("forgra-link".into())
            .spawn(move || {
                let message = match verify_backlog_attachment(&state_dir, item_id, &path) {
                    Err(error) => TuiMessage::LinkError(format!("Cannot open image: {error:#}")),
                    Ok(canonical) => {
                        let request = Request::Registered(canonical);
                        #[cfg(test)]
                        let opened = if let Some(tx) = &test_viewer {
                            tx.send(request.clone())
                                .map_err(|error| anyhow::anyhow!("{error}"))
                        } else {
                            launch::system(&request)
                        };
                        #[cfg(not(test))]
                        let opened = launch::system(&request);
                        match opened {
                            Ok(()) => return,
                            Err(error) => {
                                TuiMessage::LinkError(format!("Cannot open image: {error:#}"))
                            }
                        }
                    }
                };
                if let Some(tx) = runtime_tx {
                    let _ = tx.send(message);
                }
            });
        if let Err(error) = started {
            self.error_message = Some(format!("Cannot open image: {error}"));
        }
    }

    pub(in crate::tui) fn activate_document_link(&mut self, x: u16, y: u16) -> bool {
        #[cfg(test)]
        if let Some(tx) = self.images.test_viewer.clone() {
            return self.activate_document_link_with(x, y, move |request| {
                tx.send(request.clone())?;
                Ok(())
            });
        }
        self.activate_document_link_with(x, y, launch::system)
    }

    pub(in crate::tui) fn activate_document_link_with(
        &mut self,
        x: u16,
        y: u16,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) -> bool {
        let modal = self.current_visible_modal_dialog().is_some();
        if let Some((scope, action)) = self.images.hit(x, y, modal) {
            use image_history::display::Scope as ImageScope;
            use model_images::Action as ImageAction;
            match action {
                ImageAction::Open(source, expected) => {
                    self.open_registered_image_with(source, expected, open);
                }
                ImageAction::Notice(reason) => {
                    self.status_message = Some(format!("Image unavailable: {reason}"));
                }
                ImageAction::Navigate(dest, anchor_row) => {
                    let task = match &scope {
                        ImageScope::Session(_, ask) => ask.map(|key| (key.task, "ask".to_owned())),
                        ImageScope::Step(id, step, _) => Some((*id, step.clone())),
                        ImageScope::UiPreview(_)
                        | ImageScope::PlanVisual(_)
                        | ImageScope::ExplainVisual(_) => None,
                        ImageScope::Artifact(path) => self.recent_tasks.iter().find_map(|r| {
                            let e = r.metadata.step_executions.iter().find(|e| {
                                Some(r.task_dir.join(&e.execution_dir).as_path()) == path.parent()
                            })?;
                            Some((r.metadata.id, e.step_id.clone()))
                        }),
                    };
                    let id = self
                        .layout
                        .pane_hits
                        .iter()
                        .find(|p| !modal && p.content.contains((x, y).into()))
                        .and_then(|p| p.tab_id)
                        .or_else(|| self.active_tab_id());
                    if let Some(id) = id {
                        let hit = Hit {
                            surface: if matches!(scope, ImageScope::Session(..)) {
                                Surface::Chat
                            } else {
                                Surface::Other
                            },
                            id,
                            dest,
                            anchor_row,
                            task,
                        };
                        if let Err(error) = self.follow_link(hit, open) {
                            self.error_message = Some(format!("Cannot open link: {error:#}"));
                        }
                    }
                }
            }
            return true;
        }
        let Some(hit) = self.document_hit(x, y) else {
            return false;
        };
        if let Err(e) = self.follow_link(hit, open) {
            self.error_message = Some(format!("Cannot open link: {e:#}"));
        }
        true
    }

    fn follow_link(
        &mut self,
        hit: Hit,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        ensure!(
            !hit.dest.contains(char::is_control),
            "Invalid link character"
        );
        if let Some((scheme, _)) = hit.dest.split_once(':')
            && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        {
            let url = parse_external_web_url(&hit.dest)?;
            return launch::background(Request::Web(url), None, self.runtime_tx.clone(), open);
        }
        let Local {
            path,
            anchor,
            line,
            end,
        } = local(&hit.dest)?;
        if path.as_str().is_empty() {
            // Resolve a fragment against the displayed snapshot, even after slot reuse.
            if matches!(hit.surface, Surface::Document)
                && let Some(MainTabKind::File(file)) = self.tab_by_id(hit.id).map(|t| &t.kind)
                && file.transcript_max_scroll.is_none()
            {
                let mut snapshot = file.clone();
                snapshot.layout = Default::default();
                snapshot.scroll = 0;
                snapshot.horizontal_scroll = 0;
                return self.open_link_tab(hit.id, snapshot, line, end, &anchor);
            }
            let row = hit
                .anchor_row
                .ok_or_else(|| anyhow::anyhow!("Heading unavailable"))?;
            if self.current_visible_modal_dialog().is_some() {
                self.scroll_to_dialog_heading(row);
            } else if let Some(tab) = self.tab_mut_by_id(hit.id) {
                match &mut tab.kind {
                    MainTabKind::CodexSession(t) => {
                        t.pending_fold_reveal = None;
                        t.follow_tail = false;
                        t.scroll = row;
                    }
                    MainTabKind::File(f) => f.scroll = row,
                    MainTabKind::BacklogDetail(t) => {
                        t.focus = BacklogDetailFocus::Prompt;
                        t.scroll = row;
                    }
                    _ => self.scroll_to_document_row(hit.id, row),
                }
            }
            return Ok(());
        }

        let target = self.resolve_link(&hit, &path)?;
        let action = launch::select(&target, line, &anchor)?;
        let source = match action {
            Action::External(request) => {
                return launch::background(request, Some(target), self.runtime_tx.clone(), open);
            }
            Action::Preview => None,
            Action::Source(n) => Some(n),
        };
        let mut file = read_only_file_tab(&self.base_dir, target.path.clone(), 0, 0);
        if (target.scope.leased() || source.is_some())
            && file.transcript_max_scroll.take().is_some()
        {
            file.replace_content(load_file_content(&file.path));
        }
        target.verify()?;
        if matches!(file.content, FileContent::Binary | FileContent::TooLarge(_))
            && source.is_none()
            && anchor.is_empty()
            && !target.privileged
        {
            let request = launch::reveal(&target)?;
            return launch::background(request, Some(target), self.runtime_tx.clone(), open);
        }
        if target.scope.current() {
            file.title.push_str(" (current checkout)");
        }
        file.link_scope = Some(Box::new((target.scope, target.relative)));
        self.open_link_tab(hit.id, file, source, end, &anchor)
    }

    fn open_link_tab(
        &mut self,
        origin: u64,
        mut file: FileTab,
        line: Option<usize>,
        end: Option<usize>,
        anchor: &str,
    ) -> Result<()> {
        let Some(lines) = file.content.lines() else {
            bail!("File is unavailable or not text")
        };
        if let Some(n) = line {
            ensure!(
                n > 0 && end.unwrap_or(n) <= lines.len(),
                "Invalid source line"
            );
            file.view_mode = FileViewMode::Source;
            let width = self
                .markdown_preview_options_for_tab(origin)
                .max_width
                .unwrap_or(80)
                .min(u16::MAX as usize) as u16;
            file.scroll =
                super::super::explorer::source_scroll_for_line(&mut file, n, width, self.palette);
        } else if !anchor.is_empty() {
            ensure!(is_markdown_path(&file.path), "Expected Markdown heading");
            if matches!(file.content, FileContent::Large(_)) {
                file.layout.target = Some(FileTarget::Heading(anchor.to_owned()));
            } else {
                let preview = markdown_preview_text_with_source_map(
                    lines,
                    self.palette,
                    self.markdown_preview_options_for_tab(origin),
                );
                file.scroll = preview
                    .heading_row(anchor)
                    .ok_or_else(|| anyhow::anyhow!("Heading unavailable"))?;
            }
            file.view_mode = FileViewMode::Preview;
        }
        file.link_origin = Some(origin);
        self.activate_tab_by_id(origin);
        self.push_tab(MainTabKind::File(file));
        self.focus_pane = FocusPane::Main;
        Ok(())
    }
}

impl MarkdownPreviewText {
    pub(in crate::tui) fn heading_row(&self, anchor: &str) -> Option<usize> {
        let row = heading(&self.source_lines, anchor)?;
        self.line_source_spans
            .iter()
            .position(|s| s.is_some_and(|s| s.start == row))
    }

    pub(super) fn heading_rows(&self, base: usize) -> std::collections::HashMap<String, usize> {
        let mut rows = std::collections::HashMap::new();
        for (row, span) in self.line_source_spans.iter().enumerate() {
            if let Some(s) = span {
                rows.entry(s.start).or_insert(base + row);
            }
        }
        headings(&self.source_lines)
            .into_iter()
            .filter_map(|(name, line)| Some((name, *rows.get(&line)?)))
            .collect()
    }

    pub(in crate::tui) fn anchor_row(&self, base: usize, dest: &str) -> Option<usize> {
        let anchor = percent_encoding::percent_decode_str(dest.strip_prefix('#')?)
            .decode_utf8()
            .ok()?;
        self.heading_rows(base).get(anchor.as_ref()).copied()
    }
}

fn heading(lines: &[String], anchor: &str) -> Option<usize> {
    headings(lines).get(anchor).copied()
}

fn headings(lines: &[String]) -> std::collections::HashMap<String, usize> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let text = lines.join("\n");
    let mut title = String::new();
    let mut slugs = std::collections::HashMap::new();
    let mut suffixes = std::collections::HashMap::new();
    let mut line = 0;
    let mut offset = 0;
    for (event, range) in Parser::new_ext(&text, pulldown_cmark::Options::ENABLE_HEADING_ATTRIBUTES)
        .into_offset_iter()
    {
        match event {
            Event::Start(Tag::Heading { id, .. }) => {
                line += text[offset..range.start]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count();
                offset = range.start;
                if let Some(id) = id {
                    slugs.entry(id.to_string()).or_insert(line);
                }
                title.clear();
            }
            Event::Text(t) | Event::Code(t) => title.push_str(&t),
            Event::End(TagEnd::Heading(_)) => {
                let slug = title
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
                    .collect::<String>()
                    .replace(' ', "-");
                let mut unique = slug.clone();
                while slugs.contains_key(&unique) {
                    let suffix = suffixes.entry(slug.clone()).or_insert(0usize);
                    *suffix += 1;
                    unique = format!("{slug}-{suffix}");
                }
                slugs.insert(unique, line);
            }
            _ => {}
        }
    }
    slugs
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_browser_launcher_reports_failure_off_input_thread() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let input = std::thread::current().id();
        launch::background(
            Request::Web("https://example.org".into()),
            None,
            Some(tx),
            move |url| {
                assert_ne!(input, std::thread::current().id());
                assert_eq!(url, &Request::Web("https://example.org".into()));
                bail!("handler failed")
            },
        )
        .unwrap();
        assert!(
            matches!(rx.blocking_recv(), Some(TuiMessage::LinkError(e)) if e.contains("handler failed"))
        );
    }

    #[test]
    fn markdown_destinations() {
        for bad in [
            "javascript:alert(1)",
            "file://server/a",
            "file:////server/share",
            "%5C%5Cserver%5Cshare",
            "file:///%FF",
            "main.rs:2:0",
            "main.rs#L3-L2",
            "main.rs:2#L3",
            "C:foo",
            "a.md#L0",
            "a%GG",
            "a%00",
            "a.md#L1-L0",
            "a.md:9999999999999999999999999",
        ] {
            assert!(local(bad).is_err(), "{bad}");
        }
        assert_eq!(local("src/main.rs:32:2").unwrap().line, Some(32));
        let encoded = local("docs/a%2523%23b.md#topic%2520").unwrap();
        assert_eq!(encoded.path, Utf8Path::new("docs/a%23#b.md"));
        assert_eq!(encoded.anchor, "topic%20");
        #[cfg(windows)]
        for raw in [
            r"C:\docs\a.md:2",
            "C:/docs/a.md#l2",
            "file:///C:/docs/a.md#L2",
        ] {
            let link = local(raw).unwrap();
            assert_eq!(link.path, Utf8Path::new("C:/docs/a.md"));
            assert_eq!(link.line, Some(2));
        }
        #[cfg(windows)]
        {
            for (raw, path, line) in [
                ("/C:/docs/a.md#L2", "C:/docs/a.md", Some(2)),
                ("/c:/docs/a.md:2", "c:/docs/a.md", Some(2)),
                ("/C:/docs/a%20b.md", "C:/docs/a b.md", None),
            ] {
                let link = local(raw).unwrap();
                assert_eq!(link.path, Utf8Path::new(path), "{raw}");
                assert_eq!(link.line, line, "{raw}");
            }
            for raw in [
                "/etc/passwd",
                "/ui-diff/a.png",
                "/C:relative.md",
                r"\C:\docs\a.md",
                r"/C:\docs\a.md",
                "%2FC:/docs/a.md",
                "/C%3A/docs/a.md",
                "/%43:/docs/a.md",
                "/C:%2Fdocs/a.md",
                "//C:/docs/a.md",
                "/C:/docs/a.md:ads",
            ] {
                assert!(local(raw).is_err(), "{raw}");
            }
        }
        #[cfg(unix)]
        {
            assert!(!is_rooted_windows_drive_path("/C:/docs/a.md"));
            assert_eq!(
                decoded_local_path("/C:/docs/a.md").unwrap(),
                "/C:/docs/a.md"
            );
        }
        assert_eq!(
            heading(&["# Title".into(), "## Title".into()], "title-1"),
            Some(1)
        );
        let mut repeated = vec!["# Title".to_owned(); 1000];
        repeated[1] = "# Other {#title-1}".into();
        let rows = headings(&repeated);
        assert_eq!(rows["title-1"], 1);
        assert_eq!(rows["title-2"], 2);
        assert_eq!(rows["title-999"], 999);

        assert_eq!(
            heading(&["# Hello **World**".into()], "hello-world"),
            Some(0)
        );
    }

    #[cfg(windows)]
    #[test]
    fn rooted_windows_drive_markdown_links_open_files_and_folders() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let file = src.join("catalog.rs");
        std::fs::write(&file, "fn one() {}\nfn two() {}\nfn three() {}\n").unwrap();
        let mut app = TuiApp::new(root).unwrap();
        let origin = app.active_tab_id().unwrap();

        let file_dest = format!("/{}#L2", file.as_str().replace('\\', "/"));
        app.follow_link(
            Hit {
                surface: Surface::Other,
                id: origin,
                dest: file_dest,
                anchor_row: None,
                task: None,
            },
            |_| unreachable!("source file should open in a TUI tab"),
        )
        .unwrap();
        let active = app.active_tab_id().unwrap();
        assert_ne!(active, origin);
        let MainTabKind::File(opened) = &app.tab_by_id(active).unwrap().kind else {
            panic!("Expected opened file tab");
        };
        assert_eq!(opened.view_mode, FileViewMode::Source);
        assert_eq!(
            opened.path,
            tasks::canonical_file_manager_dir(&src)
                .unwrap()
                .join("catalog.rs")
        );

        let slash_src = src.as_str().replace('\\', "/");
        let lower_dir_dest = format!(
            "/{}{}",
            slash_src[..1].to_ascii_lowercase(),
            &slash_src[1..]
        );
        let (tx, rx) = std::sync::mpsc::channel();
        app.follow_link(
            Hit {
                surface: Surface::Other,
                id: origin,
                dest: lower_dir_dest,
                anchor_row: None,
                task: None,
            },
            move |req| {
                tx.send(req.clone()).unwrap();
                Ok(())
            },
        )
        .unwrap();
        let request = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(
            request,
            Request::Directory(tasks::canonical_file_manager_dir(&src).unwrap())
        );

        let err = app
            .follow_link(
                Hit {
                    surface: Surface::Other,
                    id: origin,
                    dest: "/etc/passwd".into(),
                    anchor_row: None,
                    task: None,
                },
                |_| unreachable!("rejected path must not launch"),
            )
            .unwrap_err();
        assert!(err.to_string().contains("Ambiguous rooted path"), "{err:#}");
    }
}
