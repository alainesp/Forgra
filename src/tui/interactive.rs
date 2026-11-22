use super::*;

pub(super) const INTERACTIVE_SCROLLBACK_LIMIT: usize = PTY_SCROLLBACK_LIMIT;
const INITIAL_INTERACTIVE_INPUT_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum InteractiveHarness {
    Codex,
    Claude,
    Antigravity,
    #[serde(rename = "opencode")]
    OpenCode,
}

#[derive(Debug, Clone, Copy)]
struct InteractiveHarnessInfo {
    harness: InteractiveHarness,
    kind: HarnessKind,
}

const INTERACTIVE_AGENT_INFOS: &[InteractiveHarnessInfo] = &[
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Codex,
        kind: HarnessKind::Codex,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Claude,
        kind: HarnessKind::Claude,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Antigravity,
        kind: HarnessKind::Antigravity,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::OpenCode,
        kind: HarnessKind::OpenCode,
    },
];

impl InteractiveHarness {
    pub(super) fn all() -> impl Iterator<Item = Self> {
        INTERACTIVE_AGENT_INFOS.iter().map(|info| info.harness)
    }

    #[cfg(test)]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        match id {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "antigravity" | "agy" => Some(Self::Antigravity),
            "opencode" => Some(Self::OpenCode),
            _ => None,
        }
    }

    pub(super) fn id(self) -> &'static str {
        self.harness_kind().harness_id()
    }

    pub(super) fn command(self) -> &'static str {
        self.harness_kind().command_name()
    }

    pub(super) fn label(self) -> &'static str {
        self.harness_kind().display_name()
    }

    pub(super) fn harness_kind(self) -> HarnessKind {
        self.info().kind
    }

    pub(super) fn uses_native_chat(self) -> bool {
        matches!(self, Self::Codex | Self::Antigravity)
    }

    fn info(self) -> &'static InteractiveHarnessInfo {
        INTERACTIVE_AGENT_INFOS
            .iter()
            .find(|info| info.harness == self)
            .expect("all interactive harnesses have metadata")
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InteractivePreset {
    #[default]
    Default,
    Plan,
    Review,
}

#[derive(Debug, Clone, Copy)]
struct InteractivePresetInfo {
    preset: InteractivePreset,
    id: &'static str,
    label: &'static str,
}

const INTERACTIVE_PRESET_INFOS: &[InteractivePresetInfo] = &[
    InteractivePresetInfo {
        preset: InteractivePreset::Default,
        id: "default",
        label: "Default",
    },
    InteractivePresetInfo {
        preset: InteractivePreset::Plan,
        id: "plan",
        label: "Plan",
    },
    InteractivePresetInfo {
        preset: InteractivePreset::Review,
        id: "review",
        label: "Review",
    },
];

impl InteractivePreset {
    pub(super) fn all() -> impl Iterator<Item = Self> {
        INTERACTIVE_PRESET_INFOS.iter().map(|info| info.preset)
    }

    #[cfg(test)]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        INTERACTIVE_PRESET_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.preset))
    }

    pub(super) fn id(self) -> &'static str {
        self.info().id
    }

    pub(super) fn label(self) -> &'static str {
        self.info().label
    }

    pub(super) fn read_only_intent(self) -> bool {
        matches!(self, Self::Plan | Self::Review)
    }

    fn info(self) -> &'static InteractivePresetInfo {
        INTERACTIVE_PRESET_INFOS
            .iter()
            .find(|info| info.preset == self)
            .expect("all interactive presets have metadata")
    }
}

#[derive(Debug, Clone)]
pub(super) struct AvailableInteractiveHarness {
    pub(super) harness: InteractiveHarness,
    pub(super) command_path: PathBuf,
}

#[derive(Debug, Clone)]
pub(super) struct InteractiveHarnessPicker {
    pub(super) harnesses: Vec<AvailableInteractiveHarness>,
    pub(super) selected: usize,
}

pub(super) struct InteractiveTab {
    pub(super) session_id: Uuid,
    pub(super) harness: InteractiveHarness,
    pub(super) cwd: Utf8PathBuf,
    pub(super) transcript_path: Utf8PathBuf,
    pub(super) output_buffer: SharedOutputBuffer,
    pub(super) parser: vt100::Parser,
    pub(super) writer: Option<PtyWriter>,
    pub(super) killer: Option<PtyKiller>,
    pub(super) master: Option<PtyMaster>,
    pub(super) status: PtyStatus,
    pub(super) drain_state: PtyDrainState,
    pub(super) scrollback: usize,
    pub(super) size: PtySize,
}

impl std::fmt::Debug for InteractiveTab {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InteractiveTab")
            .field("harness", &self.harness)
            .field("cwd", &self.cwd)
            .field("transcript_path", &self.transcript_path)
            .field("status", &self.status)
            .field("scrollback", &self.scrollback)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl InteractiveTab {
    pub(super) fn is_running(&self) -> bool {
        self.status.is_running()
    }
}

impl TuiApp {
    pub(super) fn render_interactive_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let palette = self.palette;
        let Some(tab) = self.interactive_tab_mut_by_id(tab_id) else {
            return;
        };

        let show_status = !tab.is_running() && area.height >= 5;
        let (terminal_area, status_area) = if show_status {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(3), Constraint::Length(2)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };

        let title = interactive_title(tab);
        let terminal_size = PtySize {
            rows: if tab.is_running() {
                terminal_area.height.max(1)
            } else {
                terminal_area.height.saturating_sub(2).max(1)
            },
            cols: if tab.is_running() {
                terminal_area.width.max(1)
            } else {
                terminal_area.width.saturating_sub(2).max(1)
            },
            pixel_width: 0,
            pixel_height: 0,
        };
        if terminal_size.rows != tab.size.rows || terminal_size.cols != tab.size.cols {
            tab.parser
                .screen_mut()
                .set_size(terminal_size.rows, terminal_size.cols);
            if let Some(master) = &tab.master {
                let _ = master.resize(terminal_size);
            }
            tab.size = terminal_size;
        }
        tab.parser.screen_mut().set_scrollback(tab.scrollback);

        if tab.is_running() {
            frame.render_widget(PseudoTerminal::new(tab.parser.screen()), terminal_area);
        } else {
            let block = focused_panel_block(title, pane_focused, palette);
            frame.render_widget(
                PseudoTerminal::new(tab.parser.screen()).block(block),
                terminal_area,
            );
        }

        if let Some(status_area) = status_area {
            frame.render_widget(
                Paragraph::new(interactive_status_line(tab))
                    .style(palette.muted_style())
                    .wrap(Wrap { trim: false }),
                status_area,
            );
        }
    }

    pub(super) fn render_interactive_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(picker) = self.interactive_picker.clone() else {
            return;
        };
        let height = (picker.harnesses.len() as u16)
            .saturating_add(4)
            .clamp(6, 12);
        let width = area.width.saturating_sub(4).clamp(32, 64);
        let popup = centered_rect(width, height, area);
        frame.render_widget(Clear, popup);
        let items = if picker.harnesses.is_empty() {
            vec![ListItem::new("No harness CLIs found on PATH.")]
        } else {
            picker
                .harnesses
                .iter()
                .map(|harness| {
                    ListItem::new(Line::from(vec![
                        Span::raw(harness.harness.label()),
                        Span::styled(
                            format!("  {}", harness.command_path.display()),
                            self.palette.muted_style(),
                        ),
                    ]))
                })
                .collect::<Vec<_>>()
        };
        let mut state = ListState::default();
        if !picker.harnesses.is_empty() {
            state.select(Some(picker.selected.min(picker.harnesses.len() - 1)));
            self.push_popover_row_hits(
                popup,
                picker.harnesses.len(),
                PopoverHitKind::InteractivePickerEntry,
            );
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block("Interactive", self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
    }

    pub(super) fn live_interactive_count(&self) -> usize {
        self.tabs
            .iter()
            .filter(|tab| matches!(&tab.kind, MainTabKind::Interactive(term) if term.is_running()))
            .count()
    }

    pub(super) fn scroll_interactive_by_id(&mut self, tab_id: u64, delta: isize) {
        let Some(tab) = self.interactive_tab_mut_by_id(tab_id) else {
            return;
        };
        tab.scrollback =
            apply_pty_scrollback_delta(tab.scrollback, delta, INTERACTIVE_SCROLLBACK_LIMIT);
        tab.parser.screen_mut().set_scrollback(tab.scrollback);
    }

    pub(super) fn open_interactive_picker(&mut self) {
        self.interactive_picker = Some(InteractiveHarnessPicker {
            harnesses: available_interactive_harnesses(),
            selected: 0,
        });
        self.focus_pane = FocusPane::Main;
    }

    pub(super) fn open_interactive_tab(
        &mut self,
        harness: AvailableInteractiveHarness,
        options: InteractiveLaunchOptions,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if harness.harness == InteractiveHarness::Antigravity {
            if options.prompt.trim().is_empty() && options.image_attachments.is_empty() {
                self.open_existing_dashboard_or_create();
                self.composer.mode = ComposerMode::Interactive;
                self.composer.interactive_harness = harness.harness;
                self.composer.focus = ComposerFocus::Prompt;
                self.focus_pane = FocusPane::Composer;
                return Ok(());
            }
            self.composer.interactive_harness = harness.harness;
            self.open_codex_session_tab(options, app_tx);
            return Ok(());
        }
        let tab_id = self.next_tab_id;
        let cwd = self.current_target_dir()?;
        let project_environment = self.project_environment_for_new_session(&cwd);
        let session_title = interactive_session_title(harness.harness, &options);
        let session_harness = harness.harness;
        let attachments = options.image_attachments.clone();
        let requested_model = options.harness_options.model.clone();
        let (options, prompt_snapshot) = catalog_interactive_launch_options(&cwd, options)?;
        let mut tab = spawn_interactive_tab(
            tab_id,
            &self.state_dir,
            &cwd,
            harness,
            options,
            project_environment,
            app_tx.clone(),
        )?;
        let mut record = InteractiveSessionRecord::new(
            session_harness,
            session_title,
            cwd,
            Some(tab.transcript_path.clone()),
            Vec::new(),
            attachments,
            tab_id,
        );
        record.prompt_snapshot = Some(prompt_snapshot);
        record.push_running_turn(requested_model, None);
        record.id = tab.session_id;
        if let Err(error) = self.add_interactive_session(record) {
            let _ = kill_running_interactive(&mut tab);
            return Err(error);
        }
        self.push_tab_with_id_dashboard_pane(tab_id, MainTabKind::Interactive(Box::new(tab)));
        self.status_message = Some("interactive session started".to_owned());
        Ok(())
    }

    pub(super) fn handle_interactive_picker_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(mut picker) = self.interactive_picker.take() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                if self.tabs.is_empty() {
                    self.open_core_tab(MainView::Dashboard);
                }
                return;
            }
            KeyCode::Enter => {
                if let Some(harness) = picker
                    .harnesses
                    .get(
                        picker
                            .selected
                            .min(picker.harnesses.len().saturating_sub(1)),
                    )
                    .cloned()
                {
                    let command = harness.harness.command();
                    let selected_harness = harness.harness;
                    match self.open_interactive_tab(
                        harness,
                        InteractiveLaunchOptions {
                            prompt: String::new(),
                            skill: None,
                            preset: InteractivePreset::Default,
                            harness_options: self.interactive_harness_options(
                                selected_harness,
                                InteractivePreset::Default,
                            ),
                            image_attachments: Vec::new(),
                        },
                        app_tx,
                    ) {
                        Ok(()) => return,
                        Err(error) => {
                            self.error_message =
                                Some(format!("{command} launch failed: {error:#}"));
                        }
                    }
                }
            }
            KeyCode::Down => {
                picker.selected = next_index(picker.selected, picker.harnesses.len());
            }
            KeyCode::Up => {
                picker.selected = previous_index(picker.selected, picker.harnesses.len());
            }
            _ => {}
        }
        self.interactive_picker = Some(picker);
    }

    pub(super) fn handle_interactive_tab_key(&mut self, key: KeyEvent) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        self.handle_interactive_tab_key_by_id(tab_id, key);
    }

    pub(super) fn handle_interactive_tab_key_by_id(&mut self, tab_id: u64, key: KeyEvent) {
        let Some(tab) = self.interactive_tab_mut_by_id(tab_id) else {
            return;
        };
        if !tab.is_running() {
            return;
        }
        let Some(bytes) = encode_key_for_pty(key) else {
            return;
        };
        if let Err(error) = write_pty_bytes(tab.writer.as_ref(), &bytes) {
            self.error_message = Some(error);
        }
    }

    pub(super) fn handle_interactive_tab_paste(&mut self, text: &str) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        self.handle_interactive_tab_paste_by_id(tab_id, text);
    }

    pub(super) fn handle_interactive_tab_paste_by_id(&mut self, tab_id: u64, text: &str) {
        let Some(tab) = self.interactive_tab_mut_by_id(tab_id) else {
            return;
        };
        if !tab.is_running() {
            return;
        }
        if let Err(error) = write_pty_bytes(tab.writer.as_ref(), text.as_bytes()) {
            self.error_message = Some(error);
        }
    }

    fn interactive_tab_mut_by_id(&mut self, tab_id: u64) -> Option<&mut InteractiveTab> {
        self.tab_mut_by_id(tab_id)
            .and_then(|tab| match &mut tab.kind {
                MainTabKind::Interactive(tab) => Some(tab.as_mut()),
                _ => None,
            })
    }

    pub(super) fn kill_interactive_tab(&mut self, tab_id: u64) {
        if let Some(index) = self.tab_index_by_id(tab_id) {
            let mut killed_session = None;
            if let MainTabKind::Interactive(tab) = &mut self.tabs[index].kind
                && tab.is_running()
            {
                killed_session = Some(tab.session_id);
                if let Err(error) = kill_running_interactive(tab) {
                    self.error_message = Some(format!("interactive kill failed: {error}"));
                }
            }
            if let Some(session_id) = killed_session {
                self.mark_interactive_session_killed(session_id);
            }
            self.remove_tab_by_index(index);
            self.status_message = Some("interactive session killed".to_owned());
        }
    }

    pub(super) fn kill_all_interactive_tabs(&mut self) {
        let mut killed_sessions = Vec::new();
        for tab in &mut self.tabs {
            if let MainTabKind::Interactive(term) = &mut tab.kind
                && term.is_running()
            {
                killed_sessions.push(term.session_id);
                let _ = kill_running_interactive(term);
            }
        }
        for session_id in killed_sessions {
            self.mark_interactive_session_killed(session_id);
        }
    }
}

fn interactive_title(tab: &InteractiveTab) -> String {
    tab.status.tab_title(
        &format!("{} interactive", tab.harness.label()),
        tab.harness.label(),
    )
}

fn interactive_status_line(tab: &InteractiveTab) -> String {
    tab.status.transcript_status_line(&tab.transcript_path)
}

pub(super) fn kill_running_interactive(
    tab: &mut InteractiveTab,
) -> std::result::Result<(), String> {
    kill_pty_process_handles(
        &mut tab.writer,
        &mut tab.killer,
        &mut tab.master,
        &mut tab.status,
        &mut tab.drain_state,
    )
}

pub(super) fn clear_interactive_process_handles(tab: &mut InteractiveTab) {
    clear_pty_process_handles(&mut tab.writer, &mut tab.killer, &mut tab.master);
}

pub(super) fn available_interactive_harnesses() -> Vec<AvailableInteractiveHarness> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    available_interactive_harnesses_in_path(std::env::var_os("PATH").as_deref(), &cwd)
}

pub(super) fn available_interactive_harnesses_in_path(
    path: Option<&std::ffi::OsStr>,
    cwd: &Path,
) -> Vec<AvailableInteractiveHarness> {
    let Some(path) = path else {
        return Vec::new();
    };
    InteractiveHarness::all()
        .filter(|harness| *harness != InteractiveHarness::Codex)
        .filter_map(|harness| {
            resolve_command_in(harness.command(), path, cwd)
                .ok()
                .map(|command_path| AvailableInteractiveHarness {
                    harness,
                    command_path,
                })
        })
        .collect()
}

pub(super) fn spawn_interactive_tab(
    tab_id: u64,
    transcript_base: &Utf8Path,
    cwd: &Utf8Path,
    harness: AvailableInteractiveHarness,
    options: InteractiveLaunchOptions,
    project_environment: ProjectCommandEnvironment,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<InteractiveTab> {
    if harness.harness == InteractiveHarness::Codex {
        bail!("Codex interactive PTY tabs have been replaced by app-server structured sessions");
    }
    anyhow::ensure!(
        harness.harness != InteractiveHarness::Antigravity,
        "Antigravity interactive sessions require ACP"
    );
    let InteractiveCommandLaunch {
        args,
        initial_input,
        transcript_header_command,
    } = interactive_command_launch(harness.harness, &options);
    let session_id = Uuid::new_v4();
    let spawned = spawn_pty_tab(PtySpawnConfig {
        usage_session: Some((session_id, harness.harness.harness_kind())),
        target: PtyTabTarget::Interactive { tab_id },
        transcript_dir: interactive_transcript_dir(transcript_base),
        transcript_slug: harness.harness.command().to_owned(),
        command_path: harness.command_path,
        args,
        cwd: cwd.to_path_buf(),
        transcript_header_command,
        project_environment,
        openpty_context: "opening interactive pty",
        spawn_context: format!("spawning {} interactive harness", harness.harness.command()),
        output_reader_context: "opening interactive output reader",
        input_writer_context: "opening interactive input writer",
        read_error_prefix: "interactive read failed",
        wait_error_prefix: "interactive wait failed",
        initial_input,
        initial_input_delay: Some(INITIAL_INTERACTIVE_INPUT_DELAY),
        initial_input_error_prefix: Some("writing initial interactive input failed"),
        scrollback_limit: INTERACTIVE_SCROLLBACK_LIMIT,
        app_tx,
    })?;
    Ok(InteractiveTab {
        session_id,
        harness: harness.harness,
        cwd: spawned.cwd,
        transcript_path: spawned.transcript_path,
        output_buffer: spawned.output_buffer,
        parser: spawned.parser,
        writer: Some(spawned.writer),
        killer: Some(spawned.killer),
        master: Some(spawned.master),
        status: spawned.status,
        drain_state: spawned.drain_state,
        scrollback: spawned.scrollback,
        size: spawned.size,
    })
}

pub(super) fn encode_key_for_pty(key: KeyEvent) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    if key.modifiers.contains(KeyModifiers::ALT) {
        bytes.push(0x1b);
    }

    match key.code {
        KeyCode::Char(ch) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let code = ctrl_char_byte(ch)?;
            bytes.push(code);
        }
        KeyCode::Char(ch) => {
            let mut buffer = [0_u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        }
        KeyCode::Enter => bytes.push(b'\r'),
        KeyCode::Backspace => bytes.push(0x7f),
        KeyCode::Tab => bytes.push(b'\t'),
        KeyCode::BackTab => bytes.extend_from_slice(b"\x1b[Z"),
        KeyCode::Esc => bytes.push(0x1b),
        KeyCode::Left => bytes.extend_from_slice(b"\x1b[D"),
        KeyCode::Right => bytes.extend_from_slice(b"\x1b[C"),
        KeyCode::Up => bytes.extend_from_slice(b"\x1b[A"),
        KeyCode::Down => bytes.extend_from_slice(b"\x1b[B"),
        KeyCode::Home => bytes.extend_from_slice(b"\x1b[H"),
        KeyCode::End => bytes.extend_from_slice(b"\x1b[F"),
        KeyCode::PageUp => bytes.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => bytes.extend_from_slice(b"\x1b[6~"),
        KeyCode::Delete => bytes.extend_from_slice(b"\x1b[3~"),
        KeyCode::Insert => bytes.extend_from_slice(b"\x1b[2~"),
        KeyCode::F(number) => bytes.extend_from_slice(function_key_sequence(number)?),
        _ => return None,
    }
    Some(bytes)
}

pub(super) fn ctrl_char_byte(ch: char) -> Option<u8> {
    match ch {
        'a'..='z' => Some((ch as u8) - b'a' + 1),
        'A'..='Z' => Some((ch as u8) - b'A' + 1),
        ' ' => Some(0),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' => Some(0x1f),
        '?' => Some(0x7f),
        _ => None,
    }
}

pub(super) fn function_key_sequence(number: u8) -> Option<&'static [u8]> {
    match number {
        1 => Some(b"\x1bOP"),
        2 => Some(b"\x1bOQ"),
        3 => Some(b"\x1bOR"),
        4 => Some(b"\x1bOS"),
        5 => Some(b"\x1b[15~"),
        6 => Some(b"\x1b[17~"),
        7 => Some(b"\x1b[18~"),
        8 => Some(b"\x1b[19~"),
        9 => Some(b"\x1b[20~"),
        10 => Some(b"\x1b[21~"),
        11 => Some(b"\x1b[23~"),
        12 => Some(b"\x1b[24~"),
        _ => None,
    }
}

pub(super) fn interactive_transcript_dir(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join("interactive")
}
