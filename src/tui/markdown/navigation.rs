use super::*;
use crate::path_containment::ContainmentRoots;
use anyhow::{Result, bail, ensure};

#[cfg(windows)]
fn launch(url: &str) -> Result<()> {
    use std::ptr::null;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let target = url.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: target is NUL terminated and remains alive for the call.
    // A null verb uses the registered browser for the validated URL.
    let status = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            null(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    ensure!(status > 32, "Browser launch failed (Windows code {status})");
    Ok(())
}

#[cfg(not(windows))]
fn launch(url: &str) -> Result<()> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    use std::process::{Command, Stdio};
    let status = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(status.success(), "Browser launch failed ({status})");
    Ok(())
}

fn launch_background(
    url: &str,
    tx: Option<mpsc::UnboundedSender<TuiMessage>>,
    open: impl FnOnce(&str) -> Result<()> + Send + 'static,
) -> Result<()> {
    let url = url.to_owned();
    std::thread::Builder::new().spawn(move || {
        if let Err(e) = open(&url)
            && let Some(tx) = tx
        {
            let _ = tx.send(TuiMessage::LinkError(format!("Cannot open link: {e:#}")));
        }
    })?;
    Ok(())
}

fn external(dest: &str, open: impl FnOnce(&str) -> Result<()>) -> Result<bool> {
    if let Some((scheme, tail)) = dest.split_once(':')
        && !scheme.contains(['/', '\\'])
        && scheme.len() > 1
        && tail
            .split(':')
            .next()
            .is_none_or(|n| n.parse::<usize>().is_err())
    {
        ensure!(
            matches!(scheme.to_ascii_lowercase().as_str(), "https" | "http")
                && tail.starts_with("//"),
            "Unsupported link scheme"
        );
        let url = url::Url::parse(dest)?;
        ensure!(url.host().is_some(), "Invalid web link");
        open(url.as_str())?;
        return Ok(true);
    }
    Ok(false)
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

enum Surface {
    Chat,
    Report(Utf8PathBuf),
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
            while let DialogBodySelectionTarget::Rating(inner) = target {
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
                        Surface::Other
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
                    surface: if f.path.starts_with(self.state_dir.join(".forgra/reports"))
                        && is_markdown_path(&f.path)
                    {
                        Surface::Report(f.path.clone())
                    } else {
                        Surface::Other
                    },
                    id,
                    dest: doc.link_at(f.scroll + row, col)?,
                    anchor_row: None,
                    task: f
                        .link_task
                        .as_ref()
                        .map(|(id, step, _)| (*id, step.clone())),
                })
            }
            MainTabKind::BacklogDetail(t) => {
                let doc = &t.markdown_preview_cache.as_ref()?.preview;
                let dest = doc.link_at(t.scroll + row, col)?;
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

    pub(in crate::tui) fn activate_document_link(&mut self, x: u16, y: u16) -> bool {
        self.activate_document_link_with(x, y, launch)
    }

    pub(in crate::tui) fn activate_document_link_with(
        &mut self,
        x: u16,
        y: u16,
        open: fn(&str) -> Result<()>,
    ) -> bool {
        let Some(hit) = self.document_hit(x, y) else {
            return false;
        };
        if let Err(e) = self.follow_link(hit, open) {
            self.error_message = Some(format!("Cannot open link: {e:#}"));
        }
        true
    }

    fn follow_link(&mut self, hit: Hit, open: fn(&str) -> Result<()>) -> Result<()> {
        if external(&hit.dest, |url| {
            launch_background(url, self.runtime_tx.clone(), open)
        })? {
            return Ok(());
        }
        let (raw, anchor) = hit.dest.split_once('#').unwrap_or((&hit.dest, ""));
        let decoded = percent_encoding::percent_decode_str(raw).decode_utf8()?;
        let anchor = percent_encoding::percent_decode_str(anchor).decode_utf8()?;
        if raw.is_empty()
            && !anchor.is_empty()
            && !matches!(self.tab_by_id(hit.id).map(|t| &t.kind),
                Some(MainTabKind::File(f)) if f.transcript_max_scroll.is_none() && self.current_visible_modal_dialog().is_none())
        {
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
                    MainTabKind::BacklogDetail(t) => t.scroll = row,
                    _ => self.scroll_to_document_row(hit.id, row),
                }
            }
            return Ok(());
        }
        let (raw, line) = split_line(&decoded);
        if let Some(path) = self.report_destination(&hit.surface, Utf8Path::new(raw))? {
            if is_html(&path) {
                let mut url = url::Url::from_file_path(&path)
                    .map_err(|_| anyhow::anyhow!("Invalid local report path: {path}"))?;
                if !anchor.is_empty() {
                    url.set_fragment(Some(&anchor));
                }
                return launch_background(url.as_str(), self.runtime_tx.clone(), open);
            }
            let file = read_only_file_tab(&self.base_dir, path, 0, 0);
            return self.open_link_tab(hit.id, file, line, &anchor);
        }
        let mut root = self.git_base_dir().to_owned();
        let mut cwd = self.base_dir.clone();
        let mut current = false;
        let mut owner = None;
        let mut path = Utf8PathBuf::from(raw);
        if let Some((id, step)) = hit.task.clone() {
            let meta = ArtifactStore::find_from(&self.state_dir, id)?.read_metadata()?;
            cwd = meta.target.clone();
            let completed = matches!(
                meta.status,
                TaskStatus::Completed | TaskStatus::CompletedPendingDelivery
            );
            if let Some(tree) = meta
                .step(&step)
                .and_then(|s| s.worktree.as_ref())
                .or_else(|| meta.steps.iter().rev().find_map(|s| s.worktree.as_ref()))
            {
                let repo = crate::git::GitRepo::require(&meta.target)?;
                if tree.exists()
                    && (repo.owns_task_worktree(tree, id, "run")?
                        || repo.owns_task_worktree(tree, id, &step)?)
                {
                    cwd = tree.join(meta.target.strip_prefix(&repo.root)?);
                    root = tree.clone();
                    owner = Some((repo, id, step));
                } else if completed {
                    // Chained links store paths relative to the owning repository.
                    let checkout = repo.root.canonicalize_utf8()?;
                    let nested = checkout.strip_prefix(root.canonicalize_utf8()?)?;
                    ensure!(
                        !nested
                            .components()
                            .any(|c| c.as_str().eq_ignore_ascii_case(".forgra")),
                        "Internal workspace path"
                    );
                    root = checkout;
                }
            }
            if owner.is_none() {
                ensure!(completed && path.is_relative(), "Task worktree unavailable");
                current = true;
            }
            if let Some(MainTabKind::File(f)) = self.tab_by_id(hit.id).map(|t| &t.kind)
                && let Some((_, _, relative)) = &f.link_task
            {
                let document = root.join(relative);
                cwd = document.parent().unwrap_or(&root).to_owned();
                if raw.is_empty() {
                    path = document;
                }
            }
        } else if let Some(tab) = self.tab_by_id(hit.id) {
            match &tab.kind {
                MainTabKind::CodexSession(t) => cwd = t.cwd.clone(),
                MainTabKind::File(f) if f.transcript_max_scroll.is_some() => {
                    cwd = self
                        .interactive_sessions
                        .iter()
                        .find(|r| r.transcript_path.as_ref() == Some(&f.path))
                        .map(|record| record.cwd.as_path())
                        .or_else(|| f.path.parent())
                        .unwrap_or(&cwd)
                        .to_owned();
                }
                MainTabKind::File(f) => {
                    if path.as_str().is_empty() {
                        path = f.path.clone();
                    }
                    cwd = f.path.parent().unwrap_or(&cwd).to_owned();
                }
                _ => {}
            }
        }
        ensure!(!path.as_str().is_empty(), "Missing document path");
        let roots = ContainmentRoots::from_existing_dirs([(&*root, "link root")])?;
        let path = roots.resolve_existing_file(
            &cwd,
            &cwd.join(path).canonicalize_utf8()?,
            "linked file",
        )?;
        let canonical = path.canonicalize_utf8()?;
        let relative = canonical.strip_prefix(root.canonicalize_utf8()?)?;
        ensure!(
            !relative
                .components()
                .any(|c| c.as_str().eq_ignore_ascii_case(".forgra")),
            "Internal workspace path"
        );
        let mut file = read_only_file_tab(&self.base_dir, path, 0, 0);
        if let Some((repo, id, step)) = owner {
            // A lazy transcript reader could reopen this path after the lease ends.
            if file.transcript_max_scroll.take().is_some() {
                file.content = load_file_content(&file.path);
            }
            ensure!(
                repo.owns_task_worktree(&root, id, "run")?
                    || repo.owns_task_worktree(&root, id, &step)?,
                "Task worktree changed"
            );
        }
        if current {
            file.title.push_str(" (current checkout)");
        }
        file.link_task = hit.task.map(|(id, step)| (id, step, relative.to_owned()));
        self.open_link_tab(hit.id, file, line, &anchor)
    }

    fn report_destination(
        &self,
        surface: &Surface,
        path: &Utf8Path,
    ) -> Result<Option<Utf8PathBuf>> {
        let workspace = &self.state_dir;
        let path = path.strip_prefix(".").unwrap_or(path);
        let reports = workspace.join(".forgra/reports");
        let candidate = match surface {
            Surface::Other => return Ok(None),
            _ if path.starts_with(".forgra/reports") => workspace.join(path),
            Surface::Chat if path.is_absolute() => path.to_owned(),
            Surface::Chat => return Ok(None),
            Surface::Report(document) if path.as_str().is_empty() => document.clone(),
            Surface::Report(document) => document.parent().unwrap().join(path),
        };
        let Ok(relative) = candidate.strip_prefix(workspace) else {
            return Ok(None);
        };
        let mut normalized = workspace.clone();
        for component in relative.components() {
            match component {
                camino::Utf8Component::ParentDir => {
                    ensure!(normalized != *workspace, "Link escapes workspace");
                    normalized.pop();
                }
                camino::Utf8Component::CurDir => {}
                _ => normalized.push(component.as_str()),
            }
        }
        let task = normalized
            .strip_prefix(workspace.join(".forgra/tasks"))
            .ok();
        if let Ok(name) = normalized.strip_prefix(&reports) {
            ensure!(
                (is_markdown_path(name) || is_html(name))
                    && !name
                        .components()
                        .any(|c| c.as_str().eq_ignore_ascii_case(".forgra")),
                "Expected an HTML or Markdown report"
            );
        } else if task.is_none() || !matches!(surface, Surface::Report(_)) {
            return Ok(None);
        }
        let roots = ContainmentRoots::from_existing_dirs([(workspace.as_path(), "workspace")])?;
        let checked = |file: &Utf8Path| -> Result<()> {
            let resolved = roots.resolve_existing_file(workspace, file, "workspace link")?;
            ensure!(resolved == file, "Redirected workspace link: {file}");
            Ok(())
        };
        if let Surface::Report(document) = surface {
            checked(document)?;
        }
        checked(&normalized)?;
        if let Some(task) = task {
            let parts = task.iter().collect::<Vec<_>>();
            let Some((id, tail)) = parts.split_first() else {
                bail!("Missing task ID")
            };
            let uuid = Uuid::parse_str(id)?;
            ensure!(uuid.to_string() == *id, "Invalid task ID");
            checked(&crate::artifacts::task_root(workspace, uuid).join("task.json"))?;
            let metadata = ArtifactStore::open(workspace, uuid)?.read_metadata()?;
            let allowed = match tail {
                ["task.json"] => true,
                [dir, file] => metadata.step_executions.iter().any(|record| {
                    record.execution_dir == *dir
                        && metadata.step(&record.step_id).is_some()
                        && matches!(
                            (crate::artifacts::configuration_id(&record.step_id), *file),
                            ("plan", "plan.md" | "transcript.md")
                                | ("replan", "replan.md" | "transcript.md")
                                | ("implement", "transcript.md")
                                | ("review" | "tests", "output.json")
                        )
                }),
                _ => false,
            };
            ensure!(allowed, "Unsupported task file or execution: {task}");
        }
        Ok(Some(normalized))
    }

    fn open_link_tab(
        &mut self,
        origin: u64,
        mut file: FileTab,
        line: Option<usize>,
        anchor: &str,
    ) -> Result<()> {
        let Some(lines) = file.content.lines() else {
            bail!("File is unavailable or not text")
        };
        let target = if anchor.is_empty() {
            line
        } else {
            super::reference::source_line(anchor).and_then(|n| n.parse().ok())
        };
        if let Some(n) = target {
            ensure!(n > 0 && n <= lines.len(), "Invalid source line");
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

fn is_html(path: &Utf8Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))
}

fn split_line(path: &str) -> (&str, Option<usize>) {
    if let Some((base, n)) = path.rsplit_once(':')
        && let Ok(n) = n.parse()
    {
        if let Some((base, row)) = base.rsplit_once(':')
            && let Ok(row) = row.parse()
        {
            return (base, Some(row));
        }
        return (base, Some(n));
    }
    (path, None)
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

    fn anchor_row(&self, base: usize, dest: &str) -> Option<usize> {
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
        launch_background("https://example.org", Some(tx), move |url| {
            assert_ne!(input, std::thread::current().id());
            assert_eq!(url, "https://example.org");
            bail!("handler failed")
        })
        .unwrap();
        assert!(
            matches!(rx.blocking_recv(), Some(TuiMessage::LinkError(e)) if e.contains("handler failed"))
        );
    }

    #[test]
    fn markdown_destinations() {
        assert!(
            external("https://example.org/a?x=1&b=2", |s| {
                assert_eq!(s, "https://example.org/a?x=1&b=2");
                Ok(())
            })
            .unwrap()
        );
        assert!(external("javascript:alert(1)", |_| panic!()).is_err());
        assert!(external("http://example.org", |_| bail!("Browser failed")).is_err());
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
        assert_eq!(split_line("src/main.rs:32:2"), ("src/main.rs", Some(32)));
        assert_eq!(
            heading(&["# Hello **World**".into()], "hello-world"),
            Some(0)
        );
    }
}
