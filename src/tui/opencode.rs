use super::*;
use crate::acp::sessions;
use anyhow::ensure;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Snapshot {
    path: String,
    range: Option<(usize, usize)>,
    bytes: usize,
    digest: String,
    id: Uuid,
    #[serde(skip)]
    text: String,
}

impl Snapshot {
    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn sample() -> Self {
        let text = "approved".to_string();
        Self {
            path: "sample.md".into(),
            range: None,
            bytes: text.len(),
            digest: crate::trust_store::sha256_hex(text.as_bytes()),
            id: Uuid::new_v4(),
            text,
        }
    }
    pub(super) fn label(&self) -> String {
        format!(
            "{}{} · {} B",
            self.path,
            self.range
                .map(|(a, b)| format!(":{a}-{b}"))
                .unwrap_or_default(),
            self.bytes
        )
    }
    pub(super) fn location(&self, base: &Utf8Path, ask: Option<AskKey>) -> Utf8PathBuf {
        ask.map(|k| k.dir(base))
            .unwrap_or_else(|| interactive_transcript_dir(base))
            .join("attachments")
            .join(self.id.to_string())
            .join("text.txt")
    }
    pub(super) fn copy_from_ask(&self, base: &Utf8Path, key: AskKey) -> Result<Self> {
        Ok(Self {
            text: self.load(base, Some(key))?,
            ..self.clone()
        })
    }

    pub(super) fn load(&self, base: &Utf8Path, ask: Option<AskKey>) -> Result<String> {
        let path = self.location(base, ask);
        let roots =
            crate::path_containment::ContainmentRoots::from_existing_dirs([(base, "workspace")])?;
        let resolved = roots
            .resolve_existing_file(base, &path, "OpenCode snapshot")
            .context("Missing OpenCode snapshot. Reattach the file before submitting.")?;
        if let Some(key) = ask {
            let dir = key.dir(base).join("attachments");
            crate::path_containment::ContainmentRoots::from_existing_dirs([(
                dir.as_path(),
                "Ask attachments",
            )])?
            .resolve_existing_file(base, &resolved, "OpenCode snapshot")?;
        }
        ensure!(
            fs::metadata(&resolved)?.len() == self.bytes as u64,
            "Attachment snapshot size changed"
        );
        let text = fs::read_to_string(resolved)?;
        ensure!(
            crate::trust_store::sha256_hex(text.as_bytes()) == self.digest,
            "Attachment snapshot changed"
        );
        Ok(text)
    }
}
pub(super) fn validate(files: &[Snapshot]) -> Result<()> {
    ensure!(
        files.len() <= 5
            && files.iter().all(|f| f.bytes <= 128 * 1024)
            && files.iter().map(|f| f.bytes).sum::<usize>() <= 256 * 1024,
        "Attach at most five files, 128 KiB each and 256 KiB total"
    );
    Ok(())
}
pub(super) fn persist(files: &mut [Snapshot], base: &Utf8Path, ask: Option<AskKey>) -> Result<()> {
    validate(files)?;
    for file in files {
        ensure!(
            crate::trust_store::sha256_hex(file.text.as_bytes()) == file.digest,
            "Missing approved text"
        );
        file.id = Uuid::new_v4();
        let path = file.location(base, ask);
        let roots =
            crate::path_containment::ContainmentRoots::from_existing_dirs([(base, "workspace")])?;
        roots.resolve_relative_or_missing(base, path.strip_prefix(base)?, "OpenCode attachment")?;
        ensure!(
            crate::artifacts::write_atomic_text_noclobber(&path, &file.text)?,
            "Attachment snapshot already exists"
        );
        file.text.clear();
    }
    Ok(())
}
pub(super) fn recover(files: &[Snapshot], base: &Utf8Path) -> Result<Vec<Snapshot>> {
    validate(files)?;
    files
        .iter()
        .map(|file| {
            Ok(Snapshot {
                text: file.load(base, None)?,
                ..file.clone()
            })
        })
        .collect()
}

pub(super) fn resources(
    files: &[Snapshot],
    base: &Utf8Path,
    ask: Option<AskKey>,
) -> Result<Vec<Value>> {
    validate(files)?;
    files.iter().map(|s|{
        let text=s.load(base,ask)?;
        let uri=s.path.bytes().map(|b|if b.is_ascii_alphanumeric()||b"-._/".contains(&b){(b as char).to_string()}else{format!("%{b:02X}")}).collect::<String>();
        Ok(json!({"type":"resource","resource":{"uri":format!("forgra:///{uri}"),"mimeType":"text/plain","text":text}}))
    }).collect()
}

fn eligible(root: &Utf8Path, p: &str) -> bool {
    let path = Utf8Path::new(p);
    !p.is_empty()
        && !p.contains([':', '\\'])
        && !p.chars().any(char::is_control)
        && path.is_relative()
        && path.components().all(|c| {
            matches!(c, camino::Utf8Component::Normal(_))
                && !matches!(c.as_str().to_lowercase().as_str(), ".git" | ".forgra")
        })
        && !crate::harness_adapters::sensitive_path_within_workspace(&root.join(path), root)
}
async fn candidates(root: &Utf8Path) -> Result<Vec<String>> {
    let output = tokio::process::Command::new("git")
        .kill_on_drop(true)
        .current_dir(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output()
        .await?;
    ensure!(output.status.success(), "Cannot enumerate workspace files");
    Ok(output
        .stdout
        .split(|b| *b == 0)
        .filter_map(|b| std::str::from_utf8(b).ok())
        .filter(|p| eligible(root, p))
        .map(str::to_owned)
        .collect())
}
async fn read_selection(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    range: Option<(usize, usize)>,
) -> Result<(Option<String>, usize)> {
    const LIMIT: usize = 128 * 1024;
    let (first, last) = range.unwrap_or((1, usize::MAX));
    ensure!(first > 0 && first <= last, "Invalid line range");
    let mut bytes = [0u8; 8192];
    let mut carry = 0;
    let mut lines = 0;
    let mut unfinished = false;
    let mut selected = Some(String::new());
    loop {
        let n = tokio::io::AsyncReadExt::read(&mut reader, &mut bytes[carry..]).await?;
        if n == 0 {
            ensure!(carry == 0, "Only UTF-8 text can be attached");
            break;
        }
        let end = carry + n;
        let chunk = match std::str::from_utf8(&bytes[..end]) {
            Ok(text) => text,
            Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()])?,
            Err(_) => anyhow::bail!("Only UTF-8 text can be attached"),
        };
        ensure!(!chunk.contains('\0'), "Binary content cannot be attached");
        for part in chunk.split_inclusive('\n') {
            if (first..=last).contains(&(lines + 1))
                && let Some(text) = &mut selected
            {
                if text.len() + part.len() <= LIMIT {
                    text.push_str(part);
                } else {
                    selected = None;
                }
            }
            unfinished = !part.ends_with('\n');
            if !unfinished {
                lines += 1;
            }
        }
        let valid = chunk.len();
        carry = end - valid;
        bytes.copy_within(valid..end, 0);
    }
    lines += usize::from(unfinished);
    ensure!(range.is_none() || last <= lines, "Invalid line range");
    Ok((selected, lines))
}

async fn snapshot(root: &Utf8Path, path: &str, range: Option<(usize, usize)>) -> Result<View> {
    ensure!(
        eligible(root, path) && candidates(root).await?.iter().any(|v| v == path),
        "Ineligible workspace path"
    );
    let status = tokio::process::Command::new("git")
        .kill_on_drop(true)
        .current_dir(root)
        .args(["check-ignore", "--no-index", "-q", "--", path])
        .status()
        .await?;
    ensure!(status.code() == Some(1), "Ignored or unverifiable path");
    let roots =
        crate::path_containment::ContainmentRoots::from_existing_dirs([(root, "workspace")])?;
    let resolved = roots.resolve_existing_file(root, &root.join(path), "text attachment")?;
    ensure!(
        root.join(path).canonicalize_utf8()? == root.canonicalize_utf8()?.join(path),
        "Linked files cannot be attached"
    );
    let (selected, lines) = read_selection(tokio::fs::File::open(resolved).await?, range).await?;
    let Some(selected) = selected else {
        return Ok(View::Range(path.into(), String::new(), lines));
    };
    let text = crate::log_redaction::redact_secrets(&selected);
    let redacted = text != selected;
    Ok(View::Preview(
        Snapshot {
            path: path.into(),
            range,
            bytes: text.len(),
            digest: crate::trust_store::sha256_hex(text.as_bytes()),
            id: Uuid::new_v4(),
            text,
        },
        redacted,
        0,
    ))
}

type Tx = mpsc::UnboundedSender<TuiMessage>;
pub(super) struct FilePicker {
    paths: Vec<String>,
    normalized: Vec<String>,
    matches: Vec<usize>,
    query: String,
    selected: usize,
}
impl FilePicker {
    pub(super) fn new(paths: Vec<String>, query: String) -> Self {
        let normalized = paths.iter().map(|s| s.to_lowercase()).collect();
        let mut picker = Self {
            paths,
            normalized,
            matches: Vec::new(),
            query,
            selected: 0,
        };
        picker.search();
        picker
    }
    fn search(&mut self) {
        let q = self.query.to_lowercase();
        self.matches.clear();
        self.matches.extend(
            self.normalized
                .iter()
                .enumerate()
                .filter_map(|(i, path)| path.contains(&q).then_some(i)),
        );
        self.selected = 0;
    }
    fn visible(&self, height: usize) -> String {
        let mut lines = vec![format!("Search  {}", self.query)];
        lines.extend(
            self.matches
                .iter()
                .enumerate()
                .skip(self.selected.saturating_sub(5))
                .take(height)
                .map(|(i, &index)| {
                    format!(
                        "{} {}",
                        if i == self.selected { "›" } else { " " },
                        self.paths[index]
                    )
                }),
        );
        lines.join("\n")
    }
}
pub(super) enum View {
    Loading(Uuid),
    Agent(Vec<String>, String, usize, String),
    Files(FilePicker),
    Range(String, String, usize),
    Preview(Snapshot, bool, u16),
    Trust(Box<Trust>, usize),
    AskTrust(Box<AskTrust>),
    ReviewTrust(Box<ReviewTrust>),
    Forked(Box<InteractiveSessionRecord>),
}
pub(super) enum AskAction {
    Manage,
    Backlog(Uuid),
    ForEach(String),
    Audit(String),
    Batch(Box<ForEachResolvedBatch>),
    AuditBatch(Box<AuditCodebaseBatch>),
    Workflow {
        input: Box<WorkflowInput>,
        tab_id: Option<u64>,
        options: Box<TaskOptions>,
        logs: mpsc::UnboundedSender<TaskEvent>,
    },
    Continue(AskKey, Option<String>, String, SubmissionIntent),
}

pub(super) struct ReviewTrust {
    pub(super) scope: ReviewScope,
    pub(super) key: String,
    skill: Option<String>,
    prompt: String,
    intent: SubmissionIntent,
    confirm: bool,
    visible: bool,
}

pub(super) struct AskTrust {
    scope: crate::opencode_trust::ask::Scope,
    action: AskAction,
    confirm: bool,
    pub(super) visible: bool,
}

pub(super) use crate::opencode_trust::chat::Scope as ChatScope;

#[derive(Clone, Copy)]
pub(super) enum Decision {
    Cancel,
    Regular,
    Full,
    Forget,
}
pub(super) type Confirmation<'a> = (&'a Trust, Decision);

pub(super) struct Trust {
    scope: ChatScope,
    choices: Vec<(String, Decision)>,
    visible: bool,
    hits: Vec<Rect>,
    action: TrustAction,
    key: String,
    requested: ApprovalPolicy,
}

pub(super) fn draft_key(c: &ComposerState, launch: &impl std::fmt::Debug) -> String {
    let state = (
        &c.prompt,
        &c.collapsed_pastes,
        &c.text_files,
        c.image_attachments
            .iter()
            .map(|image| {
                (
                    &image.name,
                    image.width,
                    image.height,
                    image.size_bytes,
                    crate::trust_store::sha256_hex(&image.png_bytes),
                )
            })
            .collect::<Vec<_>>(),
        &c.ask_implementation,
        c.active_target_config(),
        c.chat_approval,
        c.opencode_approval,
        c.interactive_harness,
        c.interactive_preset,
    );
    crate::trust_store::sha256_hex(format!("{state:?} {launch:?}").as_bytes())
}

impl Trust {
    fn render(&mut self, frame: &mut Frame<'_>, selected: &mut usize) {
        let area = frame.area();
        let forget = matches!(self.action, TrustAction::Forget);
        let title = if forget {
            "Forget OpenCode Full Access"
        } else if !self.scope.repository {
            "OpenCode Repository Trust"
        } else {
            "OpenCode Full Access"
        };
        let profile = &self.scope.profile;
        let agent = profile
            .agent
            .as_ref()
            .map_or_else(|| "Provider default".into(), |id| format!("{id:?}"));
        let mut body = vec![
            format!("Repository  {}", profile.root),
            format!("Agent       {agent}"),
            String::new(),
        ];
        if forget {
            body.push("Remove this chat grant and switch to Ask User.".into());
            body.push("Profile grants from Settings or the CLI remain valid.".into());
        } else {
            if !self.scope.repository {
                body.push("Trust enables repository configuration and plugins.".into());
            }
            body.push("Full Access allows actions without tool prompts.".into());
            body.push("Full Access is remembered for writable chats with this agent.".into());
            body.push(
                "Local OpenCode permissions may allow actions without consulting Forgra.".into(),
            );
        }
        if profile.agent.is_none() {
            body.push("Provider default follows OpenCode's configured default.".into());
        }
        body.push(String::new());
        let width = body
            .iter()
            .map(|s| shared::display_width(s))
            .chain(
                self.choices
                    .iter()
                    .map(|(s, _)| shared::display_width(s) + 2),
            )
            .max()
            .unwrap()
            .max(shared::display_width(title) + 2);
        let width = (width + 4).min(80).min(area.width as usize) as u16;
        let inner = width.saturating_sub(4).max(1);
        let mut lines: Vec<_> = body
            .into_iter()
            .flat_map(|s| shared::soft_wrap_line(&Line::from(s), inner))
            .collect();
        self.hits.clear();
        for (i, (choice, _)) in self.choices.iter().enumerate() {
            let start = lines.len();
            for (j, mut row) in
                shared::soft_wrap_line(&Line::from(choice.clone()), inner.saturating_sub(2).max(1))
                    .into_iter()
                    .enumerate()
            {
                row.spans.insert(
                    0,
                    Span::raw(if i == *selected && j == 0 {
                        "› "
                    } else {
                        "  "
                    }),
                );
                lines.push(row);
            }
            self.hits.push(Rect::new(
                1,
                (start as u16).saturating_add(1),
                width.saturating_sub(2),
                (lines.len() - start) as u16,
            ));
        }
        self.visible = lines.len() + 2 <= area.height as usize
            && width as usize >= shared::display_width(title) + 4;
        if !self.visible {
            *selected = 0;
            self.hits.clear();
            lines = shared::soft_wrap_line(&Line::from("Resize to confirm · Esc cancels"), inner);
        }
        let rect = centered_rect(
            width,
            ((lines.len() + 2).min(area.height as usize)) as u16,
            area,
        );
        for hit in &mut self.hits {
            hit.x += rect.x;
            hit.y += rect.y;
        }
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .padding(ratatui::widgets::Padding::horizontal(1))
                    .title(title),
            ),
            rect,
        );
    }
}

pub(super) enum TrustAction {
    Chat {
        skill: Option<String>,
        prompt: String,
        intent: SubmissionIntent,
    },
    Plan(PlanOrigin, PlanChoice, bool),
    Forget,
}

fn filter(items: &[String], q: &str) -> Vec<String> {
    let q = q.to_lowercase();
    items
        .iter()
        .filter(|s| s.to_lowercase().contains(&q))
        .cloned()
        .collect()
}
fn choices(items: &[String], q: &str, selected: usize) -> String {
    let mut lines = vec![format!("Search  {q}")];
    lines.extend(
        items
            .iter()
            .enumerate()
            .skip(selected.saturating_sub(5))
            .map(|(i, s)| format!("{} {s}", if selected == i { "›" } else { " " })),
    );
    lines.join("\n")
}
fn render_trust_confirmation(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    body: Text<'static>,
) -> bool {
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    let wrapped = soft_wrap_text(&body, inner.width);
    let visible = body
        .lines
        .iter()
        .take(2)
        .all(|line| line.width() <= usize::from(inner.width))
        && wrapped.height() <= usize::from(inner.height);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    if visible {
        frame.render_widget(Paragraph::new(wrapped), inner);
    } else {
        frame.render_widget(
            Paragraph::new("Resize to confirm · Esc cancels").wrap(Wrap { trim: false }),
            inner,
        );
    }
    visible
}

impl View {
    pub(super) fn review(
        scope: ReviewScope,
        skill: Option<String>,
        prompt: &str,
        intent: SubmissionIntent,
        key: String,
    ) -> Self {
        Self::ReviewTrust(Box::new(ReviewTrust {
            scope,
            key,
            skill,
            prompt: prompt.into(),
            intent,
            confirm: false,
            visible: false,
        }))
    }

    pub(super) fn trust(
        scope: ChatScope,
        action: TrustAction,
        key: String,
        policy: Option<ApprovalPolicy>,
    ) -> Self {
        use Decision::*;
        let requested = policy.unwrap_or(ApprovalPolicy::AskUser);
        let cancel = ("Cancel".into(), Cancel);
        let choices = if matches!(action, TrustAction::Forget) {
            vec![cancel, ("Forget Full Access for this agent".into(), Forget)]
        } else if !scope.repository {
            let regular = match requested {
                ApprovalPolicy::Auto | ApprovalPolicy::ProviderAuto => requested.display_label(),
                _ => "Ask User",
            };
            vec![
                cancel,
                (format!("Trust Repository & Send with {regular}"), Regular),
                ("Trust Repository & Send with Full Access".into(), Full),
            ]
        } else {
            vec![
                ("Ask User".into(), Regular),
                ("Trust Full Access for this agent".into(), Full),
                cancel,
            ]
        };
        Self::Trust(
            Box::new(Trust {
                scope,
                choices,
                visible: false,
                hits: vec![],
                action,
                key,
                requested,
            }),
            0,
        )
    }
    pub(super) fn render(&mut self, frame: &mut Frame<'_>) {
        let root = frame.area();
        let area = Rect::new(
            root.width / 10,
            root.height / 8,
            root.width * 4 / 5,
            root.height * 3 / 4,
        );
        let (title, body, scroll) = match self {
            Self::Loading(_) => ("OpenCode", "Loading…".into(), 0),
            Self::Agent(ids, q, i, state) => (
                "Primary agent · Enter select · Ctrl+Enter use unverified ID",
                format!("{state}\n{}", choices(&filter(ids, q), q, *i)),
                0,
            ),
            Self::Files(picker) => (
                "Text files · Enter preview · Ctrl+L select lines · Delete remove",
                picker.visible(usize::from(area.height)),
                0,
            ),
            Self::Range(path, q, count) => (
                "Choose lines · first-last",
                format!("{path} · {count} lines\n{q}"),
                0,
            ),
            Self::Preview(s, redacted, n) => (
                if *redacted {
                    "Potential secrets redacted · Enter approve redacted snapshot"
                } else {
                    "Enter attach · Ctrl+L choose lines"
                },
                format!("{}\n{}", s.label(), s.text),
                *n,
            ),
            Self::ReviewTrust(t) => {
                let scope = &t.scope;
                let extra = if scope.harness == InteractiveHarness::OpenCode {
                    format!(
                        "\nThis also trusts OpenCode repository configuration and plugins. Primary agent {}",
                        scope.agent.as_deref().unwrap_or("default")
                    )
                } else {
                    String::new()
                };
                let body = Text::from(format!(
                    "{} Cancel\n{} Trust Review Full Access\n\n{} can modify the actual checkout without tool prompts. This choice persists for Review profile {} in {}.{}",
                    if t.confirm { " " } else { ">" },
                    if t.confirm { ">" } else { " " },
                    scope.harness.label(),
                    scope.profile,
                    scope.root,
                    extra
                ));
                t.visible =
                    render_trust_confirmation(frame, area, "Trust Review Full Access", body);
                if !t.visible {
                    t.confirm = false;
                }
                return;
            }
            Self::AskTrust(t) => {
                let body = Text::from(format!(
                    "{}  Cancel\n{}  Trust Full Access\n\nContinue runs in the actual checkout, including Plan replies.\nShell commands can modify files despite the forgra-readonly agent.\nAsk runs in an isolated worktree.\n\nAsk profile {} · configured agent {}\n{}",
                    if t.confirm { " " } else { "›" },
                    if t.confirm { "›" } else { " " },
                    t.scope.profile,
                    t.scope.agent.as_deref().unwrap_or("provider default"),
                    t.scope.root,
                ));
                t.visible = render_trust_confirmation(
                    frame,
                    area,
                    "OpenCode Full Access · Ask and Continue",
                    body,
                );
                if !t.visible {
                    t.confirm = false;
                }
                return;
            }
            Self::Trust(t, i) => return t.render(frame, i),
            Self::Forked(_) => return,
        };
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(body)
                .block(Block::default().borders(Borders::ALL).title(title))
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0)),
            area,
        );
    }
}
impl TuiApp {
    pub(super) fn refresh_ask_trust(&mut self) {
        self.invalidate_pending_project_refresh();
        self.opencode_ask_trusted =
            crate::opencode_trust::ask::workflow_trusted(&self.state_dir, &self.forgra_config);
    }

    pub(super) fn confirm_ask_trust(
        &mut self,
        scope: crate::opencode_trust::ask::Scope,
        action: AskAction,
    ) {
        self.opencode_view = Some(View::AskTrust(Box::new(AskTrust {
            scope,
            action,
            confirm: false,
            visible: false,
        })));
    }

    pub(super) fn ask_launch_consent(
        &self,
        target: &Utf8Path,
        options: &TaskOptions,
    ) -> Result<Option<crate::opencode_trust::ask::Scope>> {
        if let Some(scope) = crate::opencode_trust::ask::Scope::for_launch(target, options)?
            && !scope.trusted(false)?
        {
            return Ok(Some(scope));
        }
        Ok(None)
    }

    // Once an extractor finishes there is no composer draft to return to.
    pub(super) fn restore_ask_batch(&mut self, action: AskAction) {
        self.confirmation = Some(match action {
            AskAction::Batch(batch) => (
                format!(
                    "/for-each resolved {} items. Queue all item tasks?",
                    batch.items.len()
                ),
                ConfirmAction::RunForEachBatch { batch },
            ),
            AskAction::AuditBatch(batch) => (
                audit_codebase_confirmation_message(
                    &batch,
                    audit_codebase_generated_task_count(&batch),
                ),
                ConfirmAction::RunAuditCodebaseFanout { batch },
            ),
            _ => return,
        });
    }

    pub(super) fn publish_catalog(
        &mut self,
        mut catalog: HarnessCatalog,
        mut fresh: Vec<HarnessKind>,
        outcome: Option<(u64, crate::harness_catalog::MuseDiscovery)>,
    ) {
        let muse = HarnessKind::Muse;
        let previous = self
            .model_catalog
            .harnesses
            .get(&muse)
            .and_then(|e| e.generation);
        let incoming = catalog.harnesses.get(&muse).and_then(|e| e.generation);
        let older = incoming < previous
            || outcome.is_some_and(|(stamp, _)| {
                Some(stamp) < previous.max(self.muse_discovery.map(|v| v.0))
            });
        if older {
            fresh.retain(|kind| *kind != muse);
            if let Some(entry) = self.model_catalog.harnesses.get(&muse) {
                catalog.harnesses.insert(muse, entry.clone());
            }
        } else if outcome.is_some() {
            self.muse_discovery = outcome;
        }
        let picker = self.muse_picker_values();
        fresh.retain(|kind| {
            self.model_catalog
                .harnesses
                .get(kind)
                .and_then(|e| e.generation)
                <= catalog.harnesses.get(kind).and_then(|e| e.generation)
        });
        self.observe_catalog(&catalog, &fresh);
        for (kind, entry) in &self.model_catalog.harnesses {
            if *kind == HarnessKind::OpenCode {
                let incoming = catalog.harnesses.entry(*kind).or_default();
                let mut merged = entry.clone();
                merged.publish(std::mem::take(incoming));
                *incoming = merged;
            } else if entry.generation > catalog.harnesses.get(kind).and_then(|e| e.generation) {
                catalog.harnesses.insert(*kind, entry.clone());
            }
        }
        if older && self.fresh_catalogs.contains(&muse) {
            fresh.push(muse);
        }
        self.fresh_catalogs = fresh;
        self.model_catalog = catalog;
        if let Some(before) = picker {
            self.reconcile_muse_picker(before);
        }
    }
    pub(super) fn probe_opencode_model(&mut self, model: &str) {
        let catalog = self.model_catalog.harnesses.get(&HarnessKind::OpenCode);
        if model.is_empty()
            || !self.owns_workspace()
            || catalog.is_some_and(|entry| entry.discovered_effort_models.contains(model))
        {
            return;
        }
        let Some(tx) = self.runtime_tx.clone() else {
            return;
        };
        if tokio::runtime::Handle::try_current().is_err()
            || !self.model_probes.insert(model.to_owned())
        {
            return;
        }
        let root = self.state_dir.clone();
        let model = model.to_owned();
        let list_generation = catalog.and_then(|entry| entry.generation);
        tokio::spawn(async move {
            let result = crate::harness_catalog::probe_selected_opencode_model(
                &root,
                model.clone(),
                list_generation,
            )
            .await;
            let _ = tx.send(TuiMessage::Efforts(model, Box::new(result)));
        });
    }
    pub(super) fn copy_login(&mut self) {
        match clipboard::set_clipboard_text("opencode auth login") {
            Ok(()) => self.status_message = Some("Copied opencode auth login".into()),
            Err(e) => self.error_message = Some(e.to_string()),
        }
    }
    pub(super) fn check_opencode(&mut self, tx: &Tx) {
        self.invalidate_opencode_limits();
        self.start_model_catalog_refresh(tx);
        let tx = tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(TuiMessage::DoctorFinished(run_doctor()));
        });
    }
    pub(super) fn pick_agent(&mut self) {
        let mut ids = self
            .model_catalog
            .harness(HarnessKind::OpenCode)
            .opencode_agents;
        if let Some(session) = self.focused_acp_settings() {
            ids = crate::acp::opencode::agents(&session.config);
        }
        let state = if self.model_catalog_pending {
            "Loading"
        } else if self
            .model_catalog_warning
            .as_ref()
            .is_some_and(|warnings| warnings.split("; ").any(|w| w.starts_with("OpenCode")))
        {
            "Discovery failed · cached"
        } else if self.fresh_catalogs.contains(&HarnessKind::OpenCode) {
            "Fresh"
        } else {
            "Cached"
        };
        let state =
            if ids.is_empty() && state != "Loading" && !state.starts_with("Discovery failed") {
                "Default only · other IDs unverified"
            } else {
                state
            };
        ids.insert(0, "Provider default".into());
        ids.insert(0, "Inherit role".into());
        self.opencode_view = Some(View::Agent(ids, String::new(), 0, state.into()));
    }
    fn oc_job(
        &mut self,
        tx: &Tx,
        fork: bool,
        job: impl std::future::Future<Output = Result<View>> + Send + 'static,
    ) {
        let id = Uuid::new_v4();
        if let Some(token) = self.opencode_read.take() {
            token.cancel();
        }
        self.opencode_view = Some(View::Loading(id));
        let tx = tx.clone();
        if fork {
            let handle = tokio::spawn(async move {
                let result = job.await;
                // Shutdown can drop the message receiver before publication finishes.
                let status = result.as_ref().map(|_| ()).map_err(|e| anyhow!("{e:#}"));
                let _ = tx.send(TuiMessage::OpenCode(id, Box::new(result)));
                status
            });
            self.opencode_fork = Some((id, handle));
        } else {
            let token = tokio_util::sync::CancellationToken::new();
            self.opencode_read = Some(token.clone());
            tokio::spawn(async move {
                tokio::select! {
                    _=token.cancelled()=>{},
                    result=job=>{let _=tx.send(TuiMessage::OpenCode(id,Box::new(result)));}
                }
            });
        }
    }
    pub(super) async fn drain_opencode_fork(&mut self) -> Result<()> {
        if let Some((_, handle)) = self.opencode_fork.take() {
            handle.await.context("Chat fork worker stopped")??;
            eprintln!("Chat fork saved to Dashboard");
        }
        Ok(())
    }
    pub(super) fn opencode_result(&mut self, id: Uuid, result: Result<View>) {
        let visible = matches!(self.opencode_view,Some(View::Loading(current)) if current==id);
        if matches!(self.opencode_fork, Some((current, _)) if current == id) {
            self.opencode_fork = None;
        } else if !visible {
            return;
        } else {
            self.opencode_read = None;
        }
        if visible {
            self.opencode_view = None;
        }
        match result {
            Err(error) => self.error_message = Some(format!("{error:#}")),
            Ok(View::Forked(record)) => {
                if visible && record.linked_session.is_some() {
                    self.composer.set_prompt(String::new());
                }
                self.interactive_sessions.push(*record.clone());
                self.invalidate_session_usage(record.id);
                if !visible {
                    self.invalidate_task_dashboard_projection(None);
                    self.status_message = Some("Fork saved to Dashboard".into());
                    return;
                }
                if let Err(e) = self.reopen_acp_session(&record) {
                    self.error_message = Some(e.to_string());
                }
            }
            Ok(v) => self.opencode_view = Some(v),
        }
    }
    fn oc_root(&self) -> Utf8PathBuf {
        self.focused_chat()
            .map(|tab| tab.cwd.clone())
            .unwrap_or_else(|| self.state_dir.clone())
    }
    pub(super) fn pick_attachment(&mut self, query: &str, tx: &Tx) {
        let root = self.oc_root();
        let query = query.to_owned();
        let attached = self
            .composer
            .text_files
            .iter()
            .map(|s| s.path.clone())
            .collect::<Vec<_>>();
        self.oc_job(tx, false, async move {
            let mut files = candidates(&root).await?;
            // A deleted or newly ignored file must still be removable.
            for path in attached {
                if !files.contains(&path) {
                    files.push(path);
                }
            }
            Ok(View::Files(FilePicker::new(files, query)))
        });
    }
    fn preview_text(&mut self, path: String, range: Option<(usize, usize)>, tx: &Tx) {
        let root = self.oc_root();
        self.oc_job(
            tx,
            false,
            async move { snapshot(&root, &path, range).await },
        );
    }
    pub(super) fn invalidate_chat_dialog(&mut self, reset: bool) {
        if let Some(View::Trust(t, i)) = &mut self.opencode_view {
            t.visible = false;
            t.hits.clear();
            if reset {
                *i = 0;
            }
        }
    }
    pub(super) fn chat_dialog_mouse(&mut self, mouse: MouseEvent, tx: &Tx) -> Result<()> {
        if let Some(View::Trust(t, i)) = &mut self.opencode_view
            && t.visible
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && let Some(hit) = t
                .hits
                .iter()
                .position(|r| point_in_rect(mouse.column, mouse.row, *r))
        {
            *i = hit;
            self.opencode_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), tx)?;
        }
        Ok(())
    }
    pub(super) fn chat_confirmation_key(&self, options: &impl std::fmt::Debug) -> String {
        draft_key(
            &self.composer,
            &(
                self.focused_chat().map(|c| {
                    (
                        c.session_id,
                        &c.cwd,
                        c.turn_generation,
                        c.active_turn_generation,
                        c.is_draft,
                        &c.acp_edits,
                        c.resolve_acp_defaults,
                        c.harness,
                    )
                }),
                options,
            ),
        )
    }
    pub(super) fn apply_chat_decision(
        &mut self,
        scope: &ChatScope,
        key: &str,
        (t, d): Confirmation<'_>,
    ) -> Result<Option<ApprovalPolicy>> {
        ensure!(
            scope.launch_id() == t.scope.launch_id() && key == t.key,
            "OpenCode repository, draft, profile or agent changed. Retry submission."
        );
        self.permission_previews.invalidate();
        let full = matches!(d, Decision::Full);
        if matches!(d, Decision::Forget) {
            let changed = t.scope.forget()?;
            self.status_message = Some(format!(
                "{}. Using Ask User. {}",
                if changed {
                    "Chat grant removed"
                } else {
                    "No chat grant existed"
                },
                if scope.profile.trusted() {
                    "An independent profile grant remains valid."
                } else {
                    ""
                }
            ));
            return Ok(None);
        }
        t.scope.grant(full)?;
        if !scope.repository {
            self.invalidate_pending_project_refresh();
            self.opencode_trust_evaluation = crate::opencode_trust::evaluate_opencode_trust(
                &self.state_dir,
                &self.forgra_config,
            )
            .ok();
            self.invalidate_opencode_limits();
        }
        Ok(if full {
            Some(ApprovalPolicy::FullAccess)
        } else if t.requested == ApprovalPolicy::FullAccess {
            Some(ApprovalPolicy::AskUser)
        } else {
            None
        })
    }
    fn forget_scope(&self) -> Result<(ChatScope, String)> {
        let cwd = self.chat_launch_cwd()?;
        let preset = InteractivePreset::Default;
        let opts = self.interactive_harness_options_for_launch(
            &cwd,
            InteractiveHarness::OpenCode,
            preset,
        )?;
        Ok((
            ChatScope::load(
                &cwd,
                composer::interactive_preset_role(preset),
                opts.opencode_agent.as_deref(),
            )?,
            self.chat_confirmation_key(&opts),
        ))
    }
    pub(super) fn forget_chat_access(&mut self) {
        match self.forget_scope() {
            Ok((scope, key)) => {
                self.opencode_view = Some(View::trust(scope, TrustAction::Forget, key, None))
            }
            Err(e) => self.error_message = Some(format!("{e:#}")),
        }
    }
    fn confirm_chat(&mut self, t: &Trust, i: usize, tx: &Tx) -> Result<()> {
        let decision = t.choices[i].1;
        if matches!(decision, Decision::Cancel)
            || !self.ensure_workspace_owner("confirm OpenCode trust")
        {
            return Ok(());
        }
        let confirmation = (t, decision);
        if let TrustAction::Plan(origin, choice, foreground) = t.action {
            return self.perform_plan_choice(origin, choice, foreground, Some(confirmation), tx);
        }
        ensure!(
            self.composer.interactive_harness == InteractiveHarness::OpenCode
                && self.focused_ask().is_none(),
            "OpenCode chat changed. Retry submission."
        );
        if let Some(tab) = self.focused_chat() {
            ensure!(
                !tab.transcript_only
                    && !tab.awaiting_validation()
                    && tab.harness == InteractiveHarness::OpenCode
                    && (tab.is_draft
                        || self
                            .interactive_sessions
                            .iter()
                            .any(|r| r.id == tab.session_id)),
                "OpenCode chat changed or is unavailable. Retry submission."
            );
            chat_tree::check_launch(&self.state_dir, tab.session_id, &tab.cwd)?;
        }
        match &t.action {
            TrustAction::Chat {
                skill,
                prompt,
                intent,
            } => {
                if *intent == SubmissionIntent::ProviderCommand {
                    let name = prompt
                        .strip_prefix("/provider ")
                        .unwrap_or_default()
                        .split_whitespace()
                        .next()
                        .unwrap_or_default();
                    ensure!(
                        self.focused_acp_session()
                            .and_then(|s| s.acp_settings.as_ref())
                            .is_some_and(|s| s.available_commands().iter().any(|(n, _)| n == name)),
                        "Provider command unavailable. Retry submission."
                    );
                }
                self.submit_scoped_launch(
                    skill.clone(),
                    prompt,
                    tx,
                    intent.clone(),
                    LaunchConfirmation {
                        chat: Some(confirmation),
                        review: None,
                    },
                )
            }
            TrustAction::Forget => {
                ensure!(
                    self.chat_approval_available(),
                    "Chat changed. Retry revocation."
                );
                let (scope, key) = self.forget_scope()?;
                self.apply_chat_decision(&scope, &key, confirmation)?;
                self.composer.opencode_approval = Some(ApprovalPolicy::AskUser);
                if let Some(chat) = self.focused_chat().filter(|c| !c.is_draft) {
                    self.persist_chat_selection(chat.session_id, false, false);
                    if let Some(warning) = &self.interactive_session_warning {
                        self.error_message = Some(format!(
                            "Chat grant is absent. Ask User is active in memory. {warning}"
                        ));
                    }
                }
                Ok(())
            }
            TrustAction::Plan(..) => unreachable!(),
        }
    }
    pub(super) fn opencode_key(&mut self, key: KeyEvent, tx: &Tx) -> Result<()> {
        let mut view = self.opencode_view.take().unwrap();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Esc {
            if matches!(view, View::Loading(_))
                && let Some(token) = self.opencode_read.take()
            {
                token.cancel();
            }
            if let View::AskTrust(t) = view {
                self.restore_ask_batch(t.action);
            }
            return Ok(());
        }
        match &mut view {
            View::AskTrust(t) => match key.code {
                KeyCode::Enter if !t.visible => {}
                KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab => {
                    t.confirm = t.visible && !t.confirm
                }
                KeyCode::Enter => {
                    let action = std::mem::replace(&mut t.action, AskAction::Manage);
                    if !t.confirm || !self.ensure_workspace_owner("trust OpenCode Ask") {
                        self.restore_ask_batch(action);
                        return Ok(());
                    }
                    if let Err(error) = t.scope.set(true) {
                        self.restore_ask_batch(action);
                        return Err(error);
                    }
                    self.refresh_ask_trust();
                    self.status_message =
                        Some("Trusted OpenCode Full Access for Ask and Continue".into());
                    match action {
                        AskAction::Manage => {}
                        AskAction::Backlog(id) => self.queue_backlog_item_by_id(id, tx),
                        AskAction::ForEach(args) => self.submit_for_each_command(&args, tx)?,
                        AskAction::Audit(args) => self.submit_audit_codebase_command(&args, tx)?,
                        AskAction::Batch(batch) => self.start_for_each_batch(*batch, Some(tx))?,
                        AskAction::AuditBatch(batch) => {
                            self.start_audit_codebase_batch(*batch, Some(tx))?
                        }
                        AskAction::Workflow {
                            input,
                            tab_id,
                            options,
                            logs,
                        } => {
                            self.launch_start_run(
                                "ask".into(),
                                *input,
                                tab_id,
                                *options,
                                tx,
                                &logs,
                            );
                        }
                        AskAction::Continue(key, skill, prompt, intent) => {
                            ensure!(
                                self.focused_ask() == Some(key),
                                "Reopen the original Ask conversation"
                            );
                            self.submit_interactive_launch(skill, &prompt, tx, intent)?;
                        }
                    }
                    return Ok(());
                }
                _ => {}
            },
            View::ReviewTrust(t) => match key.code {
                KeyCode::Enter if !t.visible => {}
                KeyCode::Down | KeyCode::Right => t.confirm = t.visible,
                KeyCode::Up | KeyCode::Left => t.confirm = false,
                KeyCode::Enter if !t.confirm => return Ok(()),
                KeyCode::Enter => {
                    let result = self.submit_scoped_launch(
                        t.skill.clone(),
                        &t.prompt,
                        tx,
                        t.intent.clone(),
                        LaunchConfirmation {
                            chat: None,
                            review: Some(t),
                        },
                    );
                    if result.is_ok() && self.error_message.is_none() {
                        self.review_picker = None;
                    }
                    return result;
                }
                _ => {}
            },
            View::Trust(t, i) if t.visible => match key.code {
                KeyCode::Down | KeyCode::Tab => *i = (*i + 1) % t.choices.len(),
                KeyCode::Up | KeyCode::BackTab => *i = (*i + t.choices.len() - 1) % t.choices.len(),
                KeyCode::Enter => return self.confirm_chat(t, *i, tx),
                _ => {}
            },
            View::Trust(..) => {}
            View::Range(path, q, _) => match key.code {
                KeyCode::Char(c) if c.is_ascii_digit() || c == '-' => q.push(c),
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Enter => {
                    let (a, b) = q.split_once('-').context("Use first-last")?;
                    self.preview_text(path.clone(), Some((a.parse()?, b.parse()?)), tx);
                    return Ok(());
                }
                _ => {}
            },
            View::Preview(s, _, _) if key.code == KeyCode::Enter => {
                let mut files = self.composer.text_files.clone();
                files.retain(|v| v.path != s.path);
                files.push(s.clone());
                validate(&files)?;
                self.composer.text_files = files;
                self.composer.set_prompt(String::new());
                self.status_message = Some(format!("Attached {}", s.label()));
                return Ok(());
            }
            View::Preview(s, _, _) if ctrl && key.code == KeyCode::Char('l') => {
                view = View::Range(s.path.clone(), String::new(), s.text.lines().count())
            }
            View::Preview(_, _, n) => match key.code {
                KeyCode::Up => *n = n.saturating_sub(1),
                KeyCode::Down => *n = n.saturating_add(1),
                KeyCode::PageDown => *n = n.saturating_add(10),
                KeyCode::PageUp => *n = n.saturating_sub(10),
                _ => {}
            },
            View::Agent(ids, q, i, _) if key.code == KeyCode::Enter => {
                let value = if ctrl {
                    q.trim().to_owned()
                } else {
                    filter(ids, q)
                        .get(*i)
                        .cloned()
                        .context("No matching agent")?
                };
                ensure!(
                    !value.is_empty()
                        && value != "forgra-readonly"
                        && !value.chars().any(char::is_control),
                    "Invalid primary agent"
                );
                let inherit = value == "Inherit role";
                let agent = (!inherit && (ctrl || value != "Provider default")).then_some(value);
                self.composer.active_target_config_mut().agent_selection = if inherit {
                    AgentSelection::Inherit
                } else {
                    agent
                        .clone()
                        .map(AgentSelection::Explicit)
                        .unwrap_or(AgentSelection::ProviderDefault)
                };
                if let Some(tab) = self.focused_acp_session_mut() {
                    tab.acp_edits.opencode_agent = agent.clone();
                }
                self.composer.set_prompt(String::new());
                if self.focused_acp_session().is_some_and(|tab| !tab.is_draft) {
                    self.persist_composer_config();
                }
                self.status_message = Some(format!(
                    "OpenCode agent {}{}",
                    agent.as_deref().unwrap_or("Default"),
                    if ctrl { " · Unverified" } else { "" }
                ));
                return Ok(());
            }
            View::Files(picker)
                if matches!(key.code, KeyCode::Enter | KeyCode::Delete)
                    || (ctrl && key.code == KeyCode::Char('l')) =>
            {
                let path = picker
                    .matches
                    .get(picker.selected)
                    .map(|&i| picker.paths[i].clone())
                    .context("No matching file")?;
                if key.code == KeyCode::Delete {
                    self.composer.text_files.retain(|v| v.path != path);
                    self.composer.set_prompt(String::new());
                } else {
                    self.preview_text(path, None, tx);
                }
                return Ok(());
            }
            View::Files(picker) => match key.code {
                KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
                KeyCode::Down => {
                    picker.selected =
                        (picker.selected + 1).min(picker.matches.len().saturating_sub(1))
                }
                KeyCode::Backspace => {
                    if picker.query.pop().is_some() {
                        picker.search();
                    }
                }
                KeyCode::Char(c) if !ctrl => {
                    picker.query.push(c);
                    picker.search();
                }
                _ => {}
            },
            View::Agent(_, q, i, _) => match key.code {
                KeyCode::Up => *i = i.saturating_sub(1),
                KeyCode::Down => *i = i.saturating_add(1),
                KeyCode::Backspace => {
                    q.pop();
                    *i = 0;
                }
                KeyCode::Char(c) if !ctrl => {
                    q.push(c);
                    *i = 0;
                }
                _ => {}
            },
            _ => {}
        }
        self.opencode_view = Some(view);
        Ok(())
    }
}

impl TuiApp {
    pub(super) fn fork_chat(&mut self, tx: &Tx) -> Result<()> {
        anyhow::ensure!(
            !self
                .focused_chat()
                .is_some_and(|c| self.in_chat_tree(c.session_id)),
            "Return to root before /fork"
        );
        let tab = self
            .focused_chat()
            .context("Open a saved OpenCode or Muse chat first")?;
        ensure!(
            tab.ask.is_none()
                && matches!(
                    tab.harness,
                    InteractiveHarness::OpenCode | InteractiveHarness::Muse
                )
                && !tab.status.is_running()
                && !tab.is_draft
                && tab.active_turn_generation.is_none(),
            "Fork requires an idle standalone OpenCode or Muse chat"
        );
        let parent = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == tab.session_id)
            .context("Missing saved conversation")?;
        let path = self.chat_paths(parent)?.0;
        self.start_fork(
            tab.harness,
            tab.thread_id.clone().context("No provider session")?,
            parent.title.clone(),
            (parent.id, path),
            tx,
        )
    }
    fn start_fork(
        &mut self,
        harness: InteractiveHarness,
        id: String,
        title: String,
        parent: (Uuid, Utf8PathBuf),
        tx: &Tx,
    ) -> Result<()> {
        ensure!(self.owns_workspace(), "Fork requires the workspace owner");
        let state = self.state_dir.clone();
        let root = self.oc_root();
        let settings = (
            self.composer.interactive_preset,
            self.composer.chat_selections(),
        );
        let selection = self.composer.active_target_config().agent_selection;
        let default_agent = self
            .focused_acp_settings()
            .and_then(|settings| settings.writable_agent.clone());
        let original = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == parent.0)
            .cloned();
        ensure!(
            self.opencode_fork.is_none(),
            "A fork is already in progress"
        );
        self.oc_job(tx,true, async move {
            let catalog = crate::prompt_catalog::PromptCatalog::load_from_owner(&root)?
                .snapshot_for_interactive();
            let paths = codex_session::codex_session_log_paths(&state)?;
            let mut record = InteractiveSessionRecord::with_snapshot(
                harness,
                format!("Fork of {title}"),
                root.clone(),
                (Some(paths.markdown.clone()), vec![paths.jsonl]),
                vec![],
                0,
                Box::new(catalog),
            );
            record.live_tab_id = None;
            record.linked_session = Some(parent.0);
            record.agent_selection = (harness == InteractiveHarness::OpenCode).then_some(selection);
            record.composer_settings = Some(settings);
            record.mark_terminal(InteractiveSessionStatus::Completed);
            let mut events =
                crate::artifacts::decode_transcript_events(&fs::read_to_string(parent.1)?)?
                    .context("Unsupported transcript")?;
            if let Some(original) = original {
                original.replay_steering(&mut events);
            }
            if harness == InteractiveHarness::Muse {
                let source = interactive_session_dir(&state, parent.0).join("muse.json");
                let dest = interactive_session_dir(&state, record.id).join("muse.json");
                let path = record.transcript_path.as_deref().context("Missing Muse transcript path")?;
                crate::muse::fork(&source, &dest, &root, &id).await?;
                publish_with_images(&state, parent.0, record.id, events, |events| {
                    let history = fork_history(&title, &id, events)?;
                    ensure!(
                        crate::artifacts::write_atomic_text_noclobber(path, &history)?,
                        "Fork transcript already exists"
                    );
                    save_interactive_session(&state, &record)
                })?;
                return Ok(View::Forked(Box::new(record)));
            }
            let mut session = sessions::fork(&root, &id).await?;
            session.writable_agent = default_agent;
            publish_with_images(&state, parent.0, record.id, events, |events| {
                publish_fork(&state, &record, &session, &fork_history(&title, &id, events)?)
            })
                .with_context(||format!("OpenCode created fork {} but Forgra could not save it. Check OpenCode directly before trying again.",session.session_id))?;
            Ok(View::Forked(Box::new(record)))
        });
        Ok(())
    }
}

fn publish_with_images(
    state: &Utf8Path,
    parent: Uuid,
    child: Uuid,
    events: Vec<crate::artifacts::TranscriptEvent>,
    publish: impl FnOnce(Vec<crate::artifacts::TranscriptEvent>) -> Result<()>,
) -> Result<()> {
    let dir = interactive_session_dir(state, child).join("images");
    ensure!(!dir.try_exists()?, "Fork images already exist");
    if let Err(error) = image_history::ImageStore::fork(state, parent, child, &events)
        .and_then(|()| publish(events))
    {
        image_history::cleanup(state, child)
            .with_context(|| format!("Cleaning up fork images after {error:#}"))?;
        return Err(error);
    }
    Ok(())
}

// Publish metadata last. A partial fork must never appear as a usable chat.
fn publish_fork(
    state: &Utf8Path,
    record: &InteractiveSessionRecord,
    session: &crate::acp::Session,
    history: &str,
) -> Result<()> {
    let dir = interactive_session_dir(state, record.id);
    crate::artifacts::write_json(dir.join("acp.json"), session)?;
    let path = record
        .transcript_path
        .as_deref()
        .context("Missing fork transcript path")?;
    ensure!(
        crate::artifacts::write_atomic_text_noclobber(path, history)?,
        "Fork transcript already exists"
    );
    save_interactive_session(state, record)
}

// The prefix is part of the fork's own append-only v3 log. Namespace item IDs
// so a new turn cannot merge with a tool update or correction from the parent.
fn fork_history(
    title: &str,
    id: &str,
    events: Vec<crate::artifacts::TranscriptEvent>,
) -> Result<String> {
    use crate::artifacts::{TranscriptEvent, encode_transcript_event};
    let marker = |method: &str| {
        TranscriptEvent::tool_output(
            Some(method.into()),
            Some(format!("Forked from {title} · same workspace")),
            String::new(),
        )
        .with_item_id(Some(format!("fork/{id}")))
    };
    let mut log = encode_transcript_event(&marker("forgra/fork"))?;
    for event in events {
        if matches!(&event,TranscriptEvent::ToolOutput{method:Some(m),..} if matches!(m.as_str(),"forgra/fork"|"forgra/fork-end"|"usage_update"))
        {
            continue;
        }
        let key = event.item_id().map(|key| {
            if image_history::reference(&event).is_some() {
                key.to_owned()
            } else {
                format!("inherited/{key}")
            }
        });
        log.push_str(&encode_transcript_event(&event.with_item_id(key))?);
    }
    log.push_str(&encode_transcript_event(&marker("forgra/fork-end"))?);
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_history_failed_fork_publication_removes_only_child_images() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let mut parent = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "original".into(),
            root.clone(),
            None,
            vec![],
            vec![],
            1,
        );
        let turn = parent.push_running_turn(None, None);
        parent.mark_turn_running(Some(turn), 7);
        save_interactive_session(&root, &parent)?;
        let images = image_history::ImageStore::turn(&root, parent.id, turn, 7, None);
        let mut png = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(2, 1).write_to(&mut png, image::ImageFormat::Png)?;
        fs::write(root.join("plot"), png.get_ref())?;
        let capture = images.markdown("original".into(), "![plot](plot)");
        let id = image_history::reference(&capture.events[0]).unwrap();
        let child = Uuid::new_v4();
        let dir = interactive_session_dir(&root, child).join("images");
        let result = publish_with_images(&root, parent.id, child, capture.events, |_| {
            assert!(dir.is_dir());
            anyhow::bail!("publication failed")
        });
        assert_eq!(result.unwrap_err().to_string(), "publication failed");
        assert!(!dir.exists());
        assert_eq!(images.resolve(id)?.bytes, *png.get_ref());
        Ok(())
    }

    #[test]
    fn opencode_interrupted_fork_does_not_publish_incomplete_history() {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let path = codex_session::codex_session_log_paths(&root)
            .unwrap()
            .markdown;
        fs::write(&path, "existing history").unwrap();
        let record = InteractiveSessionRecord::new(
            InteractiveHarness::OpenCode,
            "Fork".into(),
            root.clone(),
            Some(path.clone()),
            vec![],
            vec![],
            0,
        );
        let session = crate::acp::Session {
            provider: Some(HarnessKind::OpenCode),
            session_id: "child".into(),
            completed_compaction_ids: Default::default(),
            last_session_usd: None,
            opencode_context: None,
            cwd: root.clone(),
            config: Value::Null,
            commands: Value::Null,
            images: None,
            copilot: None,
            writable_agent: None,
        };
        assert!(publish_fork(&root, &record, &session, "snapshot").is_err());
        assert!(load_interactive_sessions(&root).unwrap().is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), "existing history");
    }

    #[test]
    fn opencode_fork_history_pages_only_when_expanded() {
        let (_dir, base) = crate::test_support::temp_utf8_dir();
        let path = base.join("history.md");
        let mut events = Vec::new();
        for i in 0..300 {
            events.push(codex_session_prompt_marker_event(i, "parent prompt").unwrap());
            events.push(crate::artifacts::TranscriptEvent::agent(format!(
                "answer {i}"
            )));
        }
        let mut log = fork_history("parent", "id", events).unwrap();
        log.push_str(
            &crate::artifacts::encode_transcript_event(&crate::artifacts::TranscriptEvent::agent(
                "after",
            ))
            .unwrap(),
        );
        fs::write(&path, &log).unwrap();
        let mut folds = TranscriptFoldState::default();
        let load = |folds: &TranscriptFoldState| {
            tasks::indexed_session_history(&path, folds, false, Some(log.len() as u64), 0, None)
                .unwrap()
                .unwrap()
        };
        let closed = load(&folds);
        assert!(closed.events.iter().all(|e| !e.body().contains("answer")));
        assert!(closed.events.iter().any(|e| e.body() == "after"));
        folds.toggle(FoldId::Call(0));
        let opened = load(&folds);
        assert!(opened.page_counts.contains_key(&usize::MAX));
        assert!(opened.events.iter().any(|e| e.body() == "answer 299"));
        folds.section = Some(0);
        assert!(load(&folds).events.iter().any(|e| e.body() == "answer 0"));
    }

    #[tokio::test]
    async fn streamed_ranges_and_large_picker() {
        let text = format!("{}€\r\n{}\nlast", "a".repeat(8191), "b".repeat(200_000));
        assert_eq!(
            read_selection(text.as_bytes(), None).await.unwrap(),
            (None, 3)
        );
        assert_eq!(
            read_selection(text.as_bytes(), Some((3, 3))).await.unwrap(),
            (Some("last".into()), 3)
        );
        for bad in [b"ok\n\xff".as_slice(), b"ok\n\0", b"ok\n\xc2"] {
            assert!(read_selection(bad, Some((1, 1))).await.is_err());
        }
        let mut picker = FilePicker::new(
            (0..50000).map(|i| format!("File-{i}")).collect(),
            String::new(),
        );
        assert_eq!(picker.visible(12).lines().count(), 13);
        picker.query = "file-49999".into();
        picker.search();
        assert_eq!(picker.matches, [49999]);
    }

    #[tokio::test]
    async fn opencode_text_snapshot_bounds_and_containment() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        fs::write(root.join("sample.md"), "first\nsecond\nthird").unwrap();
        let View::Preview(file, false, _) =
            snapshot(&root, "sample.md", Some((2, 2))).await.unwrap()
        else {
            panic!()
        };
        fs::write(root.join("sample.md"), "changed").unwrap();
        let mut file = file;
        persist(std::slice::from_mut(&mut file), &root, None).unwrap();
        let blocks = resources(std::slice::from_ref(&file), &root, None).unwrap();
        let mut missing = file.clone();
        missing.id = Uuid::new_v4();
        assert!(resources(&[missing], &root, None).is_err());
        assert_eq!(blocks[0]["resource"]["text"], "second\n");
        assert!(validate(&vec![file; 6]).is_err());
        assert!(!eligible(&root, ".git/config"));
        assert!(!eligible(&root, ".forgra/config.json"));
        assert!(!eligible(&root, "../secret.txt"));
        assert!(!eligible(&root, ".env"));
        fs::write(root.join("large.md"), "a".repeat(131073)).unwrap();
        assert!(matches!(
            snapshot(&root, "large.md", None).await,
            Ok(View::Range(..))
        ));
        fs::write(root.join("binary"), b"x\0y").unwrap();
        assert!(snapshot(&root, "binary", None).await.is_err());
        fs::write(root.join(".gitignore"), "sample.md\n").unwrap();
        assert!(snapshot(&root, "sample.md", None).await.is_err());
    }
}
