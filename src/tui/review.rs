use super::*;

use crate::harness_config::profile_name_for_role_or_default;
use crate::runtime_config::load_validated_forgra_config;
use crate::trust_store::{lock_trust, sha256_hex};

const ROLE: HarnessRole = HarnessRole::ReviewHigh;

pub(super) fn requested_review_policy(
    config: &crate::harness_config::ForgraConfig,
) -> ApprovalPolicy {
    profile_for_role_or_default(config, ROLE)
        .approval_policy
        .unwrap_or(ApprovalPolicy::AskUser)
}

fn review_path(root: &Utf8Path) -> Result<Utf8PathBuf> {
    crate::review_trust::review_path(root)
}

pub(super) fn revoke_review(root: &Utf8Path) -> Result<()> {
    let Some(repo) = crate::git::GitRepo::discover(root)? else {
        return Ok(());
    };
    let path = review_path(&repo.root)?;
    let _lock = lock_trust(&path, "Review")?;
    // Revocation clears all grants, even when the previous record is unreadable.
    if path.try_exists()? {
        crate::artifacts::write_json(
            &path,
            &serde_json::json!({"version": 2, "fingerprints": {}}),
        )?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ReviewScope {
    pub root: Utf8PathBuf,
    pub harness: InteractiveHarness,
    pub agent: Option<String>,
    pub profile: String,
    pub(super) fingerprint: String,
    path: Utf8PathBuf,
}

impl ReviewScope {
    pub fn load(
        cwd: &Utf8Path,
        harness: InteractiveHarness,
        agent: Option<String>,
    ) -> Result<Self> {
        let (root, common) = GitRepo::verified_chat_location(cwd)?;
        let common = common.context("Review Full Access requires a Git repository")?;
        let config = load_validated_forgra_config(&root)?;
        Self::from_verified(&root, &common, &config, harness, agent)
    }

    pub(super) fn from_verified(
        root: &Utf8Path,
        common: &Utf8Path,
        config: &crate::harness_config::ForgraConfig,
        harness: InteractiveHarness,
        agent: Option<String>,
    ) -> Result<Self> {
        let path = review_path(root)?;
        Self::from_verified_with_trust_path(root, common, config, harness, agent, path)
    }

    pub(super) fn from_verified_with_trust_path(
        root: &Utf8Path,
        common: &Utf8Path,
        config: &crate::harness_config::ForgraConfig,
        harness: InteractiveHarness,
        agent: Option<String>,
        path: Utf8PathBuf,
    ) -> Result<Self> {
        anyhow::ensure!(
            requested_review_policy(config) == ApprovalPolicy::FullAccess,
            "Review approval changed"
        );
        let profile = profile_name_for_role_or_default(config, ROLE);
        let roles: Vec<_> = config
            .roles
            .iter()
            .filter(|(_, name)| **name == profile)
            .collect();
        let identity = serde_json::json!({
            "repository": common,
            "review_high": profile,
            "roles": roles,
            "settings": profile_for_role_or_default(config, ROLE),
            "selected": harness.harness_kind(),
            "agent": agent,
        });
        Ok(Self {
            path,
            root: root.to_owned(),
            harness,
            agent,
            profile,
            fingerprint: sha256_hex(identity.to_string().as_bytes()),
        })
    }

    // Provider grants cover only privileged settings. Review-specific
    // grants are bound to the complete Review scope.
    pub(super) fn trusted_fingerprint(
        &self,
        config: crate::harness_config::ForgraConfig,
    ) -> Result<Option<String>> {
        if self.harness == InteractiveHarness::OpenCode {
            let trust = self.path.with_file_name("forgra-opencode-trust.json");
            let Some(agent) = crate::opencode_trust::AgentScope::for_config_at(
                &self.root,
                &trust,
                ROLE,
                self.agent.as_deref(),
                config,
            )?
            else {
                return Ok(None);
            };
            if let Some(fingerprint) = agent.trusted_fingerprint() {
                return Ok(Some(fingerprint.to_owned()));
            }
        } else if self.harness == InteractiveHarness::Codex {
            let trust = self.path.with_file_name("forgra-codex-trust.json");
            if let Some(fingerprint) =
                crate::codex_trust::trusted_role_fingerprint_at(&trust, &config, ROLE)?
            {
                return Ok(Some(fingerprint));
            }
        }
        let repository_revoked = match self.harness {
            InteractiveHarness::Codex => {
                crate::codex_trust::repository_explicitly_revoked(&self.root)?
            }
            InteractiveHarness::OpenCode => {
                crate::opencode_trust::repository_explicitly_revoked(&self.root)?
            }
            _ => false,
        };
        if repository_revoked {
            return Ok(None);
        }
        Ok(crate::review_trust::load(&self.root)?
            .trusted(&self.fingerprint, self.harness.id())
            .then(|| self.fingerprint.clone()))
    }

    pub fn grant(&self, cwd: &Utf8Path) -> Result<()> {
        anyhow::ensure!(
            Self::load(cwd, self.harness, self.agent.clone())? == *self,
            "Review settings or repository changed. Retry the review."
        );
        // Validate the shared Review store before mutating provider trust.
        let _ = crate::review_trust::load(&self.root)?;
        if self.harness == InteractiveHarness::OpenCode {
            crate::opencode_trust::trust_opencode_repository_only(&self.root)?;
        } else if self.harness == InteractiveHarness::Codex {
            let config = load_validated_forgra_config(&self.root)?;
            crate::codex_trust::update_codex_scope(
                &self.root,
                &config,
                crate::codex_trust::CodexTrustAction::Grant,
                crate::codex_trust::CodexTrustScope::Repository,
            )?;
        }
        crate::review_trust::grant(&self.root, &self.fingerprint, self.harness.harness_kind())?;
        Ok(())
    }
}

impl TuiApp {
    pub(super) fn chat_launch_cwd(&self) -> Result<Utf8PathBuf> {
        match self.focused_chat() {
            Some(chat) => Ok(chat.cwd.clone()),
            None => codex_session_launch_dir(&self.target_input, &self.base_dir),
        }
    }
}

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
    pub(super) fn prepare(
        &self,
        dir: &Utf8Path,
        prompt: &mut String,
        harness: InteractiveHarness,
    ) -> Result<bool> {
        use crate::git::ReviewComparison;
        if self == &Self::Custom {
            if harness == InteractiveHarness::Copilot {
                ReviewComparison::Worktree.append_to(dir, prompt)?;
            }
            return Ok(true);
        }
        let root = git(dir, &["rev-parse", "--show-toplevel"])?;
        let dir = Utf8Path::new(&root);
        let dirty = || -> Result<bool> {
            Ok(!git(dir, &["status", "--porcelain", "--untracked-files=all"])?.is_empty())
        };
        let (instruction, comparison) = match self {
            Self::Current => {
                if !dirty()? {
                    return Ok(false);
                }
                (
                    "Inspect all staged and unstaged changes and all non-ignored untracked files in the repository.".to_owned(),
                    ReviewComparison::Worktree,
                )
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
                let instruction = format!(
                    "Inspect committed changes from merge base {base} to HEAD, plus all staged and unstaged changes and non-ignored untracked files in the repository."
                );
                (instruction, ReviewComparison::FromBase(base))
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
                let instruction = format!(
                    "Inspect only changes introduced by commit {sha} relative to its first parent (empty tree for a root commit). Exclude all local and later changes."
                );
                (instruction, ReviewComparison::Commit(sha))
            }
            Self::Custom => unreachable!(),
        };
        prompt.push_str("\n\nReview target: ");
        prompt.push_str(&instruction);
        if harness == InteractiveHarness::Copilot {
            comparison.append_to(dir, prompt)?;
        }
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

impl FailedChatInput {
    pub(super) fn remember_turn(&mut self, options: &InteractiveLaunchOptions) {
        self.preset = options.preset;
        self.review = options
            .review
            .clone()
            .filter(|target| *target != ReviewTarget::Custom);
    }
}

impl TuiApp {
    pub(super) fn show_recovered_review(&mut self, session: Uuid) {
        if self
            .focused_chat()
            .is_some_and(|chat| chat.session_id == session)
            && let Some(target) = self.composer.recovered_review.take()
        {
            self.recover_review_target(session, target);
        }
    }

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
                            self.error_message = None;
                            let result = self.submit_interactive_launch(
                                None,
                                &target.description(),
                                tx,
                                SubmissionIntent::Review(target),
                            );
                            if result.is_err()
                                || self.error_message.is_some()
                                || self.opencode_view.is_some()
                            {
                                self.review_picker = Some(p);
                            }
                            return result;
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
        let shell_warning = match self.composer.interactive_harness {
            InteractiveHarness::Muse => {
                Some("In Git, Muse shell commands may change files without a dialog.")
            }
            InteractiveHarness::Claude => {
                Some("Trusted Claude shell commands may change files in this checkout.")
            }
            _ => None,
        };
        let preview =
            self.permission_preview(self.composer.interactive_harness, InteractivePreset::Review);
        let idle = self
            .focused_chat()
            .is_some_and(|tab| !tab.status.is_running());
        let Some(p) = &mut self.review_picker else {
            return;
        };
        p.hits.clear();
        let outer = centered_rect(
            88,
            if p.page == Page::Main {
                6 + u16::from(shell_warning.is_some()) + u16::from(preview.detail.is_some())
            } else {
                15
            },
            area,
        );
        frame.render_widget(Clear, outer);
        let title = match p.page {
            Page::Main => "Review",
            Page::Branch => "Base branch",
            Page::Recovered => "Recovered review",
            Page::Commit => "Commit",
        };
        let heading = format!("{title} · {}", preview.label);
        let available = usize::from(outer.width.saturating_sub(4));
        // The idle header shows this same Review preview. On narrow screens
        // it can be the only visible label, unless the picker covers it.
        let header_visible = idle
            && self
                .layout
                .composer_access
                .is_some_and(|rect| !outer.intersects(rect));
        let heading_visible = outer.height > 1 && display_width(&heading) <= available;
        if self.opencode_view.is_none()
            && (heading_visible || header_visible)
            && preview.displayed.is_some()
        {
            self.composer.displayed_permissions = preview.displayed;
        }
        frame.render_widget(panel_block(heading, self.palette), outer);
        let mut inner = inner_panel_rect(outer);
        if inner.height == 0 {
            return;
        }
        let rows = p.matches();
        if let Some(detail) = preview.detail
            && inner.height > 1
        {
            frame.render_widget(
                Paragraph::new(detail).style(Style::default().fg(self.palette.warning)),
                Rect { height: 1, ..inner },
            );
            inner.y += 1;
            inner.height -= 1;
        }
        if let Some(warning) = shell_warning
            && p.page == Page::Main
            && inner.height > 1
        {
            frame.render_widget(
                Paragraph::new(warning).style(Style::default().fg(self.palette.error)),
                Rect { height: 1, ..inner },
            );
            inner.y += 1;
            inner.height -= 1;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_git_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(tmp.path()).unwrap();
        let mut prompt = String::new();
        ReviewTarget::Custom
            .prepare(dir, &mut prompt, InteractiveHarness::Codex)
            .unwrap();
        assert!(
            ReviewTarget::Current
                .prepare(dir, &mut prompt, InteractiveHarness::Codex)
                .is_err()
        );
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
            assert!(
                !target
                    .prepare(dir, &mut prompt, InteractiveHarness::Codex)
                    .unwrap()
            );
        }
        fs::write(dir.join("new"), "untracked").unwrap();
        for target in [&ReviewTarget::Current, &rows[1].1] {
            prompt = "Override without a placeholder".into();
            assert!(
                target
                    .prepare(dir, &mut prompt, InteractiveHarness::Codex)
                    .unwrap()
            );
            assert!(prompt.contains("untracked files"));
        }
        git(dir, &["add", "new"]).unwrap();
        fs::write(dir.join("file"), "changed").unwrap();
        ReviewTarget::Current
            .prepare(dir, &mut prompt, InteractiveHarness::Codex)
            .unwrap();
        commit("second");
        rows[1]
            .1
            .prepare(dir, &mut prompt, InteractiveHarness::Codex)
            .unwrap();
        let commits = load_rows(dir, Page::Commit).unwrap();
        assert_eq!(commits.len(), 2);
        assert!(commits[0].0.contains("second"));
        for row in &commits {
            row.1
                .prepare(dir, &mut prompt, InteractiveHarness::Codex)
                .unwrap();
        }
        let mut comparison = String::new();
        commits[1]
            .1
            .prepare(dir, &mut comparison, InteractiveHarness::Copilot)
            .unwrap();
        assert!(comparison.contains("+base"));
        assert!(!comparison.contains("+untracked"));
        for id in ["HEAD", "deadbeef"] {
            assert!(
                ReviewTarget::Commit(id.into())
                    .prepare(dir, &mut prompt, InteractiveHarness::Codex)
                    .is_err()
            );
        }
    }
}
