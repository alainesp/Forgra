use std::collections::HashMap;

use anyhow::{Result, anyhow, bail, ensure};
use camino::Utf8PathBuf;
use ratatui::layout::Rect;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::tui::TuiApp;
use crate::tui::explorer::{
    FileTarget, load_file_content, read_only_file_tab, source_scroll_for_line,
};
use crate::tui::image_history::display::{OriginalRef, Scope as DisplayImageScope};
use crate::tui::markdown::{
    MarkdownPreviewText, is_markdown_path, markdown_preview_text_with_source_map,
};
use crate::tui::messages::TuiMessage;
use crate::tui::model_images::Action as ImageAction;
use crate::tui::selectable_text::SelectableTextBody;
use crate::tui::shell::DialogBodySelectionTarget;
use crate::tui::state::FocusPane;
use crate::tui::tabs::{BacklogDetailFocus, FileContent, FileTab, FileViewMode, MainTabKind};

pub(in crate::tui) mod controller;
mod launch;
pub(in crate::tui) mod resolve;

use self::controller::{ChatLinkOrigin, LinkHit, LinkSurface, ResolveContext};
pub(in crate::tui) use self::controller::{
    LinkNavigationCommand, LinkNavigationOutcome, Request, Scope,
};
pub(in crate::tui) use self::resolve::is_rooted_windows_drive_path;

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

fn outcome_to_tui_message(outcome: LinkNavigationOutcome) -> TuiMessage {
    match outcome {
        LinkNavigationOutcome::Status(status) => TuiMessage::LinkStatus(status),
        LinkNavigationOutcome::Error(error) => TuiMessage::LinkError(error),
        LinkNavigationOutcome::CurrentImageChanged(error) => TuiMessage::CurrentImageChanged(error),
    }
}

fn runtime_outcome_callback(
    tx: Option<mpsc::UnboundedSender<TuiMessage>>,
) -> impl FnOnce(LinkNavigationOutcome) + Send + 'static {
    move |outcome| {
        if let Some(tx) = tx {
            let _ = tx.send(outcome_to_tui_message(outcome));
        }
    }
}

impl TuiApp {
    fn apply_sync_navigation_outcome(&mut self, outcome: LinkNavigationOutcome) {
        match outcome {
            LinkNavigationOutcome::Status(status) => self.status_message = Some(status),
            LinkNavigationOutcome::Error(error) => self.error_message = Some(error),
            LinkNavigationOutcome::CurrentImageChanged(error) => {
                self.images.invalidate();
                self.status_message = Some(error.map_or_else(
                    || "Image changed. Refreshing preview. Click again to open.".into(),
                    |reason| format!("Image unavailable: {reason}"),
                ));
            }
        }
    }

    fn document_hit(&self, x: u16, y: u16) -> Option<LinkHit> {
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
            let (destination, anchor_row) = body_link(&body, area, scroll, x, y)?;
            return Some(LinkHit {
                surface: LinkSurface::Other,
                origin: self.active_tab_id()?,
                destination,
                anchor_row,
                task,
            });
        }
        if let Some(hit) = self.codex_session_transcript_body_hit_at(x, y) {
            let (body, area, scroll, _) =
                self.codex_session_transcript_model_for_tab(hit.tab_id)?;
            let (destination, anchor_row) = body_link(&body, area, scroll, x, y)?;
            return Some(LinkHit {
                surface: LinkSurface::Chat,
                origin: hit.tab_id,
                destination,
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
            return Some(LinkHit {
                surface: LinkSurface::Other,
                origin: hit.tab,
                destination: hit.link.destination.clone(),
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
        let origin = pane.tab_id?;
        let row = usize::from(y - pane.content.y - 1);
        let col = usize::from(x - pane.content.x - 1);
        match &self.tab_by_id(origin)?.kind {
            MainTabKind::File(f) if f.transcript_max_scroll.is_some() => {
                let scroll = f.scroll.min(f.transcript_max_scroll?);
                let cache = self.task_artifact_preview_cache.get(&origin)?;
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
                Some(LinkHit {
                    surface: if session.is_some() {
                        LinkSurface::Chat
                    } else {
                        LinkSurface::Document
                    },
                    origin,
                    destination: link.link.destination.clone(),
                    anchor_row: link.anchor_row,
                    task,
                })
            }
            MainTabKind::File(f) if f.view_mode == FileViewMode::Preview => {
                let doc = &f.markdown_preview_cache.as_ref()?.preview;
                Some(LinkHit {
                    surface: LinkSurface::Document,
                    origin,
                    destination: doc.link_at(f.scroll + row, col)?,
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
                let destination = doc.link_at(t.scroll + body_row, body_col)?;
                Some(LinkHit {
                    surface: LinkSurface::Other,
                    origin,
                    anchor_row: doc.anchor_row(0, &destination),
                    destination,
                    task: None,
                })
            }
            _ => None,
        }
    }

    fn build_resolve_context<'a>(&'a self, hit: &'a LinkHit) -> (ResolveContext<'a>, bool) {
        let kind = self.tab_by_id(hit.origin).map(|t| &t.kind);
        let file = match kind {
            Some(MainTabKind::File(f)) if matches!(hit.surface, LinkSurface::Document) => Some(f),
            _ => None,
        };
        let document = file.map(|f| f.path.as_path());
        let link_scope = file.and_then(|f| f.link_scope.as_deref());
        let chat = match kind {
            Some(MainTabKind::CodexSession(t)) if matches!(hit.surface, LinkSurface::Chat) => {
                Some(ChatLinkOrigin {
                    session_id: t.session_id,
                    cwd: t.cwd.as_path(),
                    ask: t.ask,
                })
            }
            Some(MainTabKind::File(f)) if matches!(hit.surface, LinkSurface::Chat) => self
                .interactive_sessions
                .iter()
                .find(|r| r.transcript_path.as_ref() == Some(&f.path))
                .map(|r| ChatLinkOrigin {
                    session_id: r.id,
                    cwd: r.cwd.as_path(),
                    ask: r.ask.as_ref().map(|a| a.key),
                }),
            _ => None,
        };
        let can_open_document_snapshot = file.is_some_and(|f| f.transcript_max_scroll.is_none());
        let ctx = ResolveContext {
            workspace: self.state_dir.as_path(),
            checkout: self.git_base_dir(),
            base_dir: self.base_dir.as_path(),
            document,
            link_scope,
            chat,
            task: hit.task.as_ref().map(|(id, step)| (*id, step.as_str())),
        };
        (ctx, can_open_document_snapshot)
    }

    fn default_link_opener(&self) -> impl Fn(&Request) -> Result<()> + Send + 'static {
        #[cfg(test)]
        let test_viewer = self.images.test_viewer.clone();
        move |request: &Request| {
            #[cfg(test)]
            if let Some(tx) = &test_viewer {
                tx.send(request.clone())?;
                return Ok(());
            }
            controller::system_open(request)
        }
    }

    pub(in crate::tui) fn open_registered_image(
        &mut self,
        source: OriginalRef,
        expected: Option<String>,
    ) {
        let open = self.default_link_opener();
        self.open_registered_image_with(source, expected, open);
    }

    fn open_registered_image_with(
        &mut self,
        source: OriginalRef,
        expected: Option<String>,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) {
        let retried_failure = self.images.retry_failed_preview(&source);
        if retried_failure && !source.current_file() && expected.is_none() {
            // Clicking a failed UI preview image retries decoding in place
            // instead of launching the OS viewer on an unreadable image.
            return;
        }
        let started = controller::launch_registered_image(
            source,
            expected,
            open,
            runtime_outcome_callback(self.runtime_tx.clone()),
        );
        if let Err(error) = started {
            self.apply_sync_navigation_outcome(LinkNavigationOutcome::Error(format!(
                "Cannot open image: {error}"
            )));
        }
    }

    pub(in crate::tui) fn open_external_url(&mut self, raw_url: &str) {
        let command = match controller::plan_external_url(raw_url) {
            Ok(command) => command,
            Err(error) => {
                self.apply_sync_navigation_outcome(LinkNavigationOutcome::Error(format!(
                    "Cannot open link: {error:#}"
                )));
                return;
            }
        };
        let open = self.default_link_opener();
        if let Err(error) = self.dispatch_navigation_command(None, command, open) {
            self.apply_sync_navigation_outcome(LinkNavigationOutcome::Error(format!(
                "Cannot open link: {error:#}"
            )));
        }
    }

    pub(in crate::tui) fn open_backlog_attachment(&mut self, item_id: Uuid, path: Utf8PathBuf) {
        let open = self.default_link_opener();
        let started = controller::launch_backlog_attachment(
            self.state_dir.clone(),
            item_id,
            path,
            open,
            runtime_outcome_callback(self.runtime_tx.clone()),
        );
        if let Err(error) = started {
            self.apply_sync_navigation_outcome(LinkNavigationOutcome::Error(format!(
                "Cannot open image: {error}"
            )));
        }
    }

    pub(in crate::tui) fn activate_document_link(&mut self, x: u16, y: u16) -> bool {
        let open = self.default_link_opener();
        self.activate_document_link_with(x, y, open)
    }

    pub(in crate::tui) fn activate_document_link_with(
        &mut self,
        x: u16,
        y: u16,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) -> bool {
        let modal = self.current_visible_modal_dialog().is_some();
        if let Some((scope, action)) = self.images.hit(x, y, modal) {
            match action {
                ImageAction::Open(source, expected) => {
                    self.open_registered_image_with(source, expected, open);
                }
                ImageAction::Notice(reason) => {
                    self.apply_sync_navigation_outcome(LinkNavigationOutcome::Status(format!(
                        "Image unavailable: {reason}"
                    )));
                }
                ImageAction::Navigate(destination, anchor_row) => {
                    let task = match &scope {
                        DisplayImageScope::Session(_, ask) => {
                            ask.map(|key| (key.task, "ask".to_owned()))
                        }
                        DisplayImageScope::Step(id, step, _) => Some((*id, step.clone())),
                        DisplayImageScope::UiPreview(_)
                        | DisplayImageScope::PlanVisual(_)
                        | DisplayImageScope::ExplainVisual(_) => None,
                        DisplayImageScope::Artifact(path) => {
                            self.recent_tasks.iter().find_map(|r| {
                                let e = r.metadata.step_executions.iter().find(|e| {
                                    Some(r.task_dir.join(&e.execution_dir).as_path())
                                        == path.parent()
                                })?;
                                Some((r.metadata.id, e.step_id.clone()))
                            })
                        }
                    };
                    let origin = self
                        .layout
                        .pane_hits
                        .iter()
                        .find(|p| !modal && p.content.contains((x, y).into()))
                        .and_then(|p| p.tab_id)
                        .or_else(|| self.active_tab_id());
                    if let Some(origin) = origin {
                        let hit = LinkHit {
                            surface: if matches!(scope, DisplayImageScope::Session(..)) {
                                LinkSurface::Chat
                            } else {
                                LinkSurface::Other
                            },
                            origin,
                            destination,
                            anchor_row,
                            task,
                        };
                        if let Err(error) = self.follow_link(hit, open) {
                            self.apply_sync_navigation_outcome(LinkNavigationOutcome::Error(
                                format!("Cannot open link: {error:#}"),
                            ));
                        }
                    }
                }
            }
            return true;
        }
        let Some(hit) = self.document_hit(x, y) else {
            return false;
        };
        if let Err(error) = self.follow_link(hit, open) {
            self.apply_sync_navigation_outcome(LinkNavigationOutcome::Error(format!(
                "Cannot open link: {error:#}"
            )));
        }
        true
    }

    fn follow_link(
        &mut self,
        hit: LinkHit,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let origin = hit.origin;
        let command = {
            let (ctx, can_open_document_snapshot) = self.build_resolve_context(&hit);
            controller::plan_navigation(&hit, &ctx, can_open_document_snapshot)?
        };
        self.dispatch_navigation_command(Some(origin), command, open)
    }

    fn dispatch_navigation_command(
        &mut self,
        origin: Option<u64>,
        command: LinkNavigationCommand,
        open: impl Fn(&Request) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        match command {
            LinkNavigationCommand::OpenExternalUrl(url) => controller::launch_background(
                Request::Web(url),
                None,
                open,
                runtime_outcome_callback(self.runtime_tx.clone()),
            ),
            LinkNavigationCommand::LaunchBackground { request, target } => {
                controller::launch_background(
                    request,
                    target,
                    open,
                    runtime_outcome_callback(self.runtime_tx.clone()),
                )
            }
            LinkNavigationCommand::OpenDocumentSnapshot { line, end, anchor } => {
                // Resolve a fragment against the displayed snapshot, even after slot reuse.
                let Some(origin) = origin else {
                    bail!("File is unavailable or not text");
                };
                let Some(MainTabKind::File(file)) = self.tab_by_id(origin).map(|t| &t.kind) else {
                    bail!("File is unavailable or not text");
                };
                ensure!(
                    file.transcript_max_scroll.is_none(),
                    "File is unavailable or not text"
                );
                let mut snapshot = file.clone();
                snapshot.layout = Default::default();
                snapshot.scroll = 0;
                snapshot.horizontal_scroll = 0;
                self.open_link_tab(origin, snapshot, line, end, &anchor)
            }
            LinkNavigationCommand::ScrollToAnchor { row } => {
                if self.current_visible_modal_dialog().is_some() {
                    self.scroll_to_dialog_heading(row);
                } else if let Some(origin) = origin
                    && let Some(tab) = self.tab_mut_by_id(origin)
                {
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
                        _ => self.scroll_to_document_row(origin, row),
                    }
                }
                Ok(())
            }
            LinkNavigationCommand::OpenLocalFile {
                target,
                line,
                end,
                anchor,
                allow_reveal_fallback,
            } => {
                let mut file = read_only_file_tab(&self.base_dir, target.path.clone(), 0, 0);
                if (target.scope.leased() || line.is_some())
                    && file.transcript_max_scroll.take().is_some()
                {
                    file.replace_content(load_file_content(&file.path));
                }
                target.verify()?;
                if allow_reveal_fallback
                    && matches!(file.content, FileContent::Binary | FileContent::TooLarge(_))
                {
                    let fallback = controller::reveal_fallback_command(target)?;
                    return self.dispatch_navigation_command(origin, fallback, open);
                }
                let origin = origin.ok_or_else(|| anyhow!("Missing link origin"))?;
                if target.scope.current() {
                    file.title.push_str(" (current checkout)");
                }
                file.link_scope = Some(Box::new((target.scope, target.relative)));
                self.open_link_tab(origin, file, line, end, &anchor)
            }
        }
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
            file.scroll = source_scroll_for_line(&mut file, n, width, self.palette);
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
                    .ok_or_else(|| anyhow!("Heading unavailable"))?;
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
        let row = controller::heading(&self.source_lines, anchor)?;
        self.line_source_spans
            .iter()
            .position(|s| s.is_some_and(|s| s.start == row))
    }

    pub(super) fn heading_rows(&self, base: usize) -> HashMap<String, usize> {
        let mut rows = HashMap::new();
        for (row, span) in self.line_source_spans.iter().enumerate() {
            if let Some(s) = span {
                rows.entry(s.start).or_insert(base + row);
            }
        }
        controller::headings(&self.source_lines)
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

#[cfg(test)]
mod tests {
    use anyhow::bail;
    #[cfg(windows)]
    use camino::Utf8PathBuf;
    use tokio::sync::mpsc;

    #[cfg(windows)]
    use super::{LinkHit, LinkSurface};
    use super::{Request, controller, runtime_outcome_callback};
    #[cfg(windows)]
    use crate::tui::TuiApp;
    #[cfg(windows)]
    use crate::tui::guarded_fs as fs;
    use crate::tui::messages::TuiMessage;
    #[cfg(windows)]
    use crate::tui::tabs::{FileViewMode, MainTabKind};
    #[cfg(windows)]
    use crate::tui::tasks::canonical_file_manager_dir;

    #[test]
    fn markdown_browser_launcher_reports_failure_off_input_thread() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let input = std::thread::current().id();
        controller::launch_background(
            Request::Web("https://example.org".into()),
            None,
            move |url| {
                assert_ne!(input, std::thread::current().id());
                assert_eq!(url, &Request::Web("https://example.org".into()));
                bail!("handler failed")
            },
            runtime_outcome_callback(Some(tx)),
        )
        .unwrap();
        assert!(
            matches!(rx.blocking_recv(), Some(TuiMessage::LinkError(e)) if e.contains("handler failed"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn rooted_windows_drive_markdown_links_open_files_and_folders() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        let file = src.join("catalog.rs");
        fs::write(&file, "fn one() {}\nfn two() {}\nfn three() {}\n").unwrap();
        let mut app = TuiApp::new(root).unwrap();
        let origin = app.active_tab_id().unwrap();

        let file_dest = format!("/{}#L2", file.as_str().replace('\\', "/"));
        app.follow_link(
            LinkHit {
                surface: LinkSurface::Other,
                origin,
                destination: file_dest,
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
            canonical_file_manager_dir(&src).unwrap().join("catalog.rs")
        );

        let slash_src = src.as_str().replace('\\', "/");
        let lower_dir_dest = format!(
            "/{}{}",
            slash_src[..1].to_ascii_lowercase(),
            &slash_src[1..]
        );
        let (tx, rx) = std::sync::mpsc::channel();
        app.follow_link(
            LinkHit {
                surface: LinkSurface::Other,
                origin,
                destination: lower_dir_dest,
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
            Request::Directory(canonical_file_manager_dir(&src).unwrap())
        );

        let err = app
            .follow_link(
                LinkHit {
                    surface: LinkSurface::Other,
                    origin,
                    destination: "/etc/passwd".into(),
                    anchor_row: None,
                    task: None,
                },
                |_| unreachable!("rejected path must not launch"),
            )
            .unwrap_err();
        assert!(err.to_string().contains("Ambiguous rooted path"), "{err:#}");
    }
}
