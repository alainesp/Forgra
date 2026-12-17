use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReviewTarget {
    Current,
    Base(String),
    Commit(String),
    Custom,
}

fn git(dir: &Utf8Path, args: &[&str]) -> Result<String> {
    let output = crate::git::run_git_raw_with_env_at(
        dir,
        args,
        [("GIT_OPTIONAL_LOCKS", "0"), ("GIT_NO_LAZY_FETCH", "1")],
    )
    .context("Cannot run Git. Check Git and the chat directory")?;
    if !output.success {
        bail!(
            "Git review unavailable. Check the repository and revision. {}",
            output.stderr.trim()
        )
    }
    Ok(output.stdout.trim_end().to_owned())
}

impl ReviewTarget {
    pub(super) fn description(&self) -> String {
        match self {
            Self::Current => "Review current changes".into(),
            Self::Base(name) => format!("Review against {name}"),
            Self::Commit(id) => format!("Review commit {id}"),
            Self::Custom => "Custom review instructions".into(),
        }
    }

    // Runs on the turn worker after the preceding turn is durable.
    pub(super) fn prepare(&self, dir: &Utf8Path, prompt: &mut String) -> Result<bool> {
        if self == &Self::Custom {
            return Ok(true);
        }
        let root = git(dir, &["rev-parse", "--show-toplevel"])?;
        let dir = Utf8Path::new(&root);
        let dirty = || -> Result<bool> {
            Ok(!git(dir, &["status", "--porcelain", "--untracked-files=all"])?.is_empty())
        };
        let instruction = match self {
            Self::Current => {
                if !dirty()? {
                    return Ok(false);
                }
                "Inspect all staged and unstaged changes and all non-ignored untracked files in the repository.".to_owned()
            }
            Self::Base(name) => {
                anyhow::ensure!(
                    name.starts_with("refs/heads/") || name.starts_with("refs/remotes/"),
                    "Select a local or cached remote branch"
                );
                let tip = git(dir, &["show-ref", "--verify", "--hash", name])
                    .context("Base branch unavailable. Choose another branch")?;
                let base = git(dir, &["merge-base", "HEAD", &tip])
                    .context("No merge base. Choose a branch sharing history with HEAD")?;
                let committed = git(
                    dir,
                    &["diff", "--no-ext-diff", "--name-only", &base, "HEAD", "--"],
                )?;
                if committed.is_empty() && !dirty()? {
                    return Ok(false);
                }
                format!(
                    "Inspect committed changes from merge base {base} to HEAD, plus all staged and unstaged changes and non-ignored untracked files in the repository."
                )
            }
            Self::Commit(id) => {
                anyhow::ensure!(
                    valid_hash(id),
                    "Enter a full or unique abbreviated commit hash"
                );
                let sha = git(
                    dir,
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{id}^{{commit}}"),
                    ],
                )
                .context("Unknown or ambiguous commit. Enter a longer commit hash")?;
                anyhow::ensure!(
                    sha.starts_with(&id.to_ascii_lowercase()),
                    "Enter a commit hash"
                );
                let changes = git(
                    dir,
                    &[
                        "diff-tree",
                        "--root",
                        "--diff-merges=first-parent",
                        "--no-commit-id",
                        "--name-only",
                        "-r",
                        &sha,
                        "--",
                    ],
                )?;
                if changes.is_empty() {
                    return Ok(false);
                }
                format!(
                    "Inspect only changes introduced by commit {sha} relative to its first parent (empty tree for a root commit). Exclude all local and later changes."
                )
            }
            Self::Custom => unreachable!(),
        };
        prompt.push_str("\n\nReview target: ");
        prompt.push_str(&instruction);
        Ok(true)
    }
}
fn valid_hash(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Main,
    Branch,
    Recovered,
    Commit,
}
#[derive(Clone)]
pub(super) struct ReviewRow(String, ReviewTarget, bool);

fn load_rows(dir: &Utf8Path, page: Page) -> Result<Vec<ReviewRow>> {
    if page == Page::Commit {
        return Ok(git(dir, &["log", "-50", "--format=%H %s"])?
            .lines()
            .filter_map(|line| {
                let (id, title) = line.split_once(' ').unwrap_or((line, ""));
                valid_hash(id).then(|| {
                    ReviewRow(
                        format!("{} {title}", &id[..12.min(id.len())]),
                        ReviewTarget::Commit(id.into()),
                        false,
                    )
                })
            })
            .collect());
    }
    let refs = git(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname) %(symref)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let default = refs
        .lines()
        .filter_map(|line| {
            let (name, target) = line.split_once(' ')?;
            (name.starts_with("refs/remotes/") && name.ends_with("/HEAD") && !target.is_empty())
                .then_some((name, target))
        })
        .min_by_key(|(name, _)| *name != "refs/remotes/origin/HEAD")
        .map(|(_, target)| target);
    let mut rows = Vec::new();
    for line in refs.lines() {
        let (name, link) = line.split_once(' ').unwrap_or((line, ""));
        if !link.is_empty() {
            continue;
        }
        let (kind, short) = if let Some(s) = name.strip_prefix("refs/heads/") {
            ("Local", s)
        } else if let Some(s) = name.strip_prefix("refs/remotes/") {
            ("Remote", s)
        } else {
            continue;
        };
        let preferred = default.map_or_else(|| short == "main" || short == "master", |d| name == d);
        rows.push(ReviewRow(
            format!("{kind}  {short}"),
            ReviewTarget::Base(name.into()),
            preferred,
        ));
    }
    Ok(rows)
}

pub(super) struct ReviewPicker {
    session: Uuid,
    request: Uuid,
    page: Page,
    rows: Vec<ReviewRow>,
    query: String,
    selected: usize,
    notice: Option<String>,
    hits: Vec<(Rect, usize)>,
}

impl ReviewPicker {
    fn main(session: Uuid) -> Self {
        Self {
            session,
            request: Uuid::new_v4(),
            page: Page::Main,
            rows: vec![
                ReviewRow(
                    "Review current changes".into(),
                    ReviewTarget::Current,
                    false,
                ),
                ReviewRow(
                    "Review against a base branch".into(),
                    ReviewTarget::Base(String::new()),
                    false,
                ),
                ReviewRow(
                    "Review a specific commit".into(),
                    ReviewTarget::Commit(String::new()),
                    false,
                ),
                ReviewRow(
                    "Custom review instructions".into(),
                    ReviewTarget::Custom,
                    false,
                ),
            ],
            query: String::new(),
            selected: 0,
            notice: None,
            hits: vec![],
        }
    }
    fn matches(&self) -> Vec<ReviewRow> {
        let q = self.query.trim().to_lowercase();
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|r| {
                r.0.to_lowercase().contains(&q)
                    || matches!(&r.1,ReviewTarget::Commit(id) if id.starts_with(&q))
            })
            .cloned()
            .collect();
        if self.page == Page::Commit && valid_hash(&q) {
            rows.insert(
                0,
                ReviewRow(format!("Commit {q}"), ReviewTarget::Commit(q), false),
            );
        }
        rows
    }
    pub(super) fn filter(&mut self, text: &str) {
        if self.page != Page::Main {
            self.query.push_str(text);
            self.selected = 0;
            self.hits.clear();
        }
    }
}

impl TuiApp {
    pub(super) fn recover_review_target(&mut self, session: Uuid, target: ReviewTarget) {
        let mut picker = ReviewPicker::main(session);
        picker.page = Page::Recovered;
        picker.rows = vec![ReviewRow(target.description(), target, false)];
        self.review_picker = Some(picker);
    }

    pub(super) fn open_review(&mut self) {
        if let Some(chat) = self.focused_chat().filter(|t| t.ask.is_none()) {
            self.review_picker = Some(ReviewPicker::main(chat.session_id));
            self.composer.set_prompt("/review".into());
            self.composer.slash_completion = None;
            self.focus_pane = FocusPane::Composer;
            self.composer.focus = ComposerFocus::Prompt;
        }
    }
    pub(super) fn publish_review_rows(&mut self, id: Uuid, result: Result<Vec<ReviewRow>, String>) {
        if let Some(p) = &mut self.review_picker
            && p.request == id
        {
            match result {
                Ok(rows) => {
                    p.rows = rows;
                    p.notice = None;
                    if p.query.is_empty() {
                        p.selected = p.rows.iter().position(|r| r.2).unwrap_or(0)
                    }
                }
                Err(error) => p.notice = Some(error),
            }
        }
    }
    pub(super) fn review_key(
        &mut self,
        key: KeyEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(mut p) = self.review_picker.take() else {
            return Ok(());
        };
        let Some(chat) = self.focused_chat().filter(|t| t.session_id == p.session) else {
            return Ok(());
        };
        match key.code {
            KeyCode::Esc if p.page == Page::Main => {
                self.composer.clear_prompt();
                return Ok(());
            }
            KeyCode::Esc => {
                p = ReviewPicker::main(p.session);
            }
            KeyCode::Backspace => {
                p.query.pop();
                p.filter("");
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                p.filter(&c.to_string())
            }
            KeyCode::Up => p.selected = previous_index(p.selected, p.matches().len().max(1)),
            KeyCode::Down => p.selected = (p.selected + 1) % p.matches().len().max(1),
            KeyCode::Home => p.selected = 0,
            KeyCode::End => p.selected = p.matches().len().saturating_sub(1),
            KeyCode::Enter => {
                if let Some(ReviewRow(_, target, _)) = p.matches().get(p.selected).cloned() {
                    match target {
                        ReviewTarget::Custom => {
                            self.composer.set_prompt("/review ".into());
                            return Ok(());
                        }
                        ReviewTarget::Base(_) | ReviewTarget::Commit(_) if p.page == Page::Main => {
                            let page = if matches!(target, ReviewTarget::Base(_)) {
                                Page::Branch
                            } else {
                                Page::Commit
                            };
                            let cwd = chat.cwd.clone();
                            let tx = tx.clone();
                            let request = Uuid::new_v4();
                            p.request = request;
                            p.page = page;
                            p.rows.clear();
                            p.hits.clear();
                            p.selected = 0;
                            p.notice = Some("Loading...".into());
                            thread::spawn(move || {
                                let rows = load_rows(&cwd, page).map_err(|e| format!("{e:#}"));
                                let _ = tx.send(TuiMessage::ReviewRows(request, rows));
                            });
                        }
                        _ => {
                            return self.submit_interactive_launch(
                                None,
                                &target.description(),
                                tx,
                                SubmissionIntent::Review(target),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        self.review_picker = Some(p);
        Ok(())
    }
    pub(super) fn review_mouse(
        &mut self,
        m: MouseEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(p) = &mut self.review_picker else {
            return Ok(());
        };
        let code = match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some((_, i)) = p
                    .hits
                    .iter()
                    .find(|(rect, _)| rect.contains(Position::new(m.column, m.row)))
                else {
                    return Ok(());
                };
                p.selected = *i;
                KeyCode::Enter
            }
            MouseEventKind::ScrollDown => KeyCode::Down,
            MouseEventKind::ScrollUp => KeyCode::Up,
            _ => return Ok(()),
        };
        self.review_key(KeyEvent::new(code, KeyModifiers::NONE), tx)
    }
    pub(super) fn render_review(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(p) = &mut self.review_picker else {
            return;
        };
        p.hits.clear();
        let outer = centered_rect(74, if p.page == Page::Main { 6 } else { 15 }, area);
        frame.render_widget(Clear, outer);
        frame.render_widget(
            panel_block(
                match p.page {
                    Page::Main => "Review",
                    Page::Branch => "Base branch",
                    Page::Recovered => "Recovered review",
                    Page::Commit => "Commit",
                },
                self.palette,
            ),
            outer,
        );
        let mut inner = inner_panel_rect(outer);
        if inner.height == 0 {
            return;
        }
        let rows = p.matches();
        if p.page != Page::Main {
            let hint = if rows.is_empty() {
                p.notice
                    .clone()
                    .unwrap_or_else(|| format!("No matches for {}", p.query))
            } else {
                format!("Filter: {}", p.query)
            };
            frame.render_widget(
                Paragraph::new(hint).style(Style::default().fg(self.palette.muted)),
                Rect { height: 1, ..inner },
            );
            inner.y += 1;
            inner.height -= 1;
        }
        let cap = usize::from(inner.height);
        let start = (p.selected + 1).saturating_sub(cap);
        for (i, row) in rows.iter().enumerate().skip(start).take(cap) {
            let rect = Rect {
                y: inner.y + (i - start) as u16,
                height: 1,
                ..inner
            };
            let style = if i == p.selected {
                Style::default().bg(self.palette.accent).fg(Color::Black)
            } else {
                Style::default().fg(self.palette.text)
            };
            frame.render_widget(
                Paragraph::new(format!(
                    " {}{}",
                    row.0,
                    if row.2 { " (default)" } else { "" }
                ))
                .style(style),
                rect,
            );
            p.hits.push((rect, i));
        }
    }
}

#[cfg(all(test, feature = "tui-harness-tests"))]
mod tests {
    use super::*;
    #[test]
    fn review_git_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(tmp.path()).unwrap();
        let mut prompt = String::new();
        ReviewTarget::Custom.prepare(dir, &mut prompt).unwrap();
        assert!(ReviewTarget::Current.prepare(dir, &mut prompt).is_err());
        git(dir, &["init", "-b", "main"]).unwrap();
        fs::write(dir.join("file"), "base").unwrap();
        git(dir, &["add", "file"]).unwrap();
        let commit = |msg: &str| {
            git(
                dir,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "commit",
                    "-m",
                    msg,
                ],
            )
            .unwrap()
        };
        commit("initial");
        git(
            dir,
            &["update-ref", "refs/remotes/upstream/develop", "HEAD"],
        )
        .unwrap();
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/upstream/HEAD",
                "refs/remotes/upstream/develop",
            ],
        )
        .unwrap();
        let rows = load_rows(dir, Page::Branch).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[1].2);
        for target in [&ReviewTarget::Current, &rows[1].1] {
            assert!(!target.prepare(dir, &mut prompt).unwrap());
        }
        fs::write(dir.join("new"), "untracked").unwrap();
        for target in [&ReviewTarget::Current, &rows[1].1] {
            prompt = "Override without a placeholder".into();
            assert!(target.prepare(dir, &mut prompt).unwrap());
            assert!(prompt.contains("untracked files"));
        }
        git(dir, &["add", "new"]).unwrap();
        fs::write(dir.join("file"), "changed").unwrap();
        ReviewTarget::Current.prepare(dir, &mut prompt).unwrap();
        commit("second");
        rows[1].1.prepare(dir, &mut prompt).unwrap();
        let commits = load_rows(dir, Page::Commit).unwrap();
        assert_eq!(commits.len(), 2);
        assert!(commits[0].0.contains("second"));
        for row in commits {
            row.1.prepare(dir, &mut prompt).unwrap();
        }
        for id in ["HEAD", "deadbeef"] {
            assert!(
                ReviewTarget::Commit(id.into())
                    .prepare(dir, &mut prompt)
                    .is_err()
            );
        }
    }
}
