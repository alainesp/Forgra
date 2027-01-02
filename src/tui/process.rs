use super::*;
use crate::command_display::{shell_name_for_display, shell_quote_command_line};

pub(super) const PROCESS_SCROLLBACK_LIMIT: usize = PTY_SCROLLBACK_LIMIT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShellKind {
    PowerShell,
    #[cfg(any(windows, test))]
    Cmd,
    #[cfg(any(not(windows), test))]
    Sh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProcessCommandSpec {
    pub(super) title: String,
    pub(super) command: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) transcript_slug: String,
    pub(super) transcript_header_command: String,
    pub(super) refresh_git_on_exit: bool,
    pub(super) keep_open_on_success: bool,
}

impl ProcessCommandSpec {
    pub(super) fn command_line_label(&self) -> String {
        std::iter::once(shell_label(&self.command))
            .chain(self.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub(super) struct ProcessTab {
    pub(super) title: String,
    pub(super) command_line: String,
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
    pub(super) refresh_git_on_exit: bool,
    pub(super) keep_open_on_success: bool,
}

impl std::fmt::Debug for ProcessTab {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProcessTab")
            .field("title", &self.title)
            .field("command_line", &self.command_line)
            .field("cwd", &self.cwd)
            .field("transcript_path", &self.transcript_path)
            .field("status", &self.status)
            .field("scrollback", &self.scrollback)
            .field("size", &self.size)
            .field("refresh_git_on_exit", &self.refresh_git_on_exit)
            .field("keep_open_on_success", &self.keep_open_on_success)
            .finish_non_exhaustive()
    }
}

impl ProcessTab {
    pub(super) fn is_running(&self) -> bool {
        self.status.is_running()
    }
}

impl TuiApp {
    pub(super) fn render_process_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let palette = self.palette;
        let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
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

        let terminal_size = PtySize {
            rows: terminal_area.height.saturating_sub(2).max(1),
            cols: terminal_area.width.saturating_sub(2).max(1),
            pixel_width: 0,
            pixel_height: 0,
        };
        if terminal_size.rows != tab.size.rows || terminal_size.cols != tab.size.cols {
            if terminal_size.rows < tab.size.rows {
                preserve_bottom_output_before_shrink(tab, terminal_size.rows);
            }
            tab.parser
                .screen_mut()
                .set_size(terminal_size.rows, terminal_size.cols);
            if let Some(master) = &tab.master {
                let _ = master.resize(terminal_size);
            }
            tab.size = terminal_size;
        }
        tab.parser.screen_mut().set_scrollback(tab.scrollback);

        let finished = !tab.is_running();
        let mut terminal_widget = PseudoTerminal::new(tab.parser.screen()).block(
            focused_panel_block(process_title(tab), pane_focused, palette),
        );
        if finished {
            let mut cursor = tui_term::widget::Cursor::default();
            cursor.hide();
            terminal_widget = terminal_widget.cursor(cursor);
        }
        frame.render_widget(terminal_widget, terminal_area);

        if let Some(status_area) = status_area {
            frame.render_widget(
                Paragraph::new(process_status_line(tab))
                    .style(palette.muted_style())
                    .wrap(Wrap { trim: false }),
                status_area,
            );
        }
    }

    pub(super) fn open_process_tab(
        &mut self,
        spec: ProcessCommandSpec,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let tab_id = self.next_tab_id;
        let cwd = if spec.refresh_git_on_exit {
            self.git_base_dir().to_path_buf()
        } else {
            self.current_target_dir()?
        };
        let project_environment = if spec.refresh_git_on_exit {
            ProjectCommandEnvironment::default()
        } else {
            self.project_environment_for_new_session(&cwd)
        };
        let tab = spawn_process_tab(
            tab_id,
            &self.state_dir,
            &cwd,
            spec,
            project_environment,
            app_tx.clone(),
        )?;
        let title = tab.title.clone();
        self.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));
        self.status_message = Some(format!("{title} started"));
        self.focus_pane = FocusPane::Main;
        Ok(())
    }

    pub(super) fn live_process_count(&self) -> usize {
        self.tabs
            .iter()
            .filter(|tab| matches!(&tab.kind, MainTabKind::Process(term) if term.is_running()))
            .count()
    }

    pub(super) fn scroll_process_by_id(&mut self, tab_id: u64, delta: isize) {
        let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
            return;
        };
        let next = apply_pty_scrollback_delta(tab.scrollback, delta, PROCESS_SCROLLBACK_LIMIT);
        tab.parser.screen_mut().set_scrollback(next);
        tab.scrollback = tab.parser.screen().scrollback();
    }

    pub(super) fn scroll_process_to_top_by_id(&mut self, tab_id: u64) {
        let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
            return;
        };
        tab.parser
            .screen_mut()
            .set_scrollback(PROCESS_SCROLLBACK_LIMIT);
        tab.scrollback = tab.parser.screen().scrollback();
    }

    pub(super) fn scroll_process_to_bottom_by_id(&mut self, tab_id: u64) {
        let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
            return;
        };
        tab.scrollback = 0;
        tab.parser.screen_mut().set_scrollback(0);
    }

    pub(super) fn handle_process_tab_key(&mut self, key: KeyEvent) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        self.handle_process_tab_key_by_id(tab_id, key);
    }

    pub(super) fn handle_process_tab_key_by_id(&mut self, tab_id: u64, key: KeyEvent) {
        let (is_running, viewport_rows) = {
            let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
                return;
            };
            (tab.is_running(), usize::from(tab.size.rows))
        };
        if !is_running {
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                return;
            }
            let page = viewport_rows.saturating_sub(1).max(1) as isize;
            match key.code {
                KeyCode::Up => self.scroll_process_by_id(tab_id, -1),
                KeyCode::Down => self.scroll_process_by_id(tab_id, 1),
                KeyCode::PageUp => self.scroll_process_by_id(tab_id, -page),
                KeyCode::PageDown => self.scroll_process_by_id(tab_id, page),
                KeyCode::Home => self.scroll_process_to_top_by_id(tab_id),
                KeyCode::End => self.scroll_process_to_bottom_by_id(tab_id),
                _ => {}
            }
            return;
        }
        let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
            return;
        };
        let Some(bytes) = encode_key_for_process_pty(key) else {
            return;
        };
        if let Err(error) = write_pty_bytes(tab.writer.as_ref(), &bytes) {
            self.error_message = Some(error);
        }
    }

    pub(super) fn handle_process_tab_paste(&mut self, text: &str) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        self.handle_process_tab_paste_by_id(tab_id, text);
    }

    pub(super) fn handle_process_tab_paste_by_id(&mut self, tab_id: u64, text: &str) {
        let Some(tab) = self.process_tab_mut_by_id(tab_id) else {
            return;
        };
        if !tab.is_running() {
            return;
        }
        if let Err(error) = write_pty_bytes(tab.writer.as_ref(), text.as_bytes()) {
            self.error_message = Some(error);
        }
    }

    fn process_tab_mut_by_id(&mut self, tab_id: u64) -> Option<&mut ProcessTab> {
        self.tab_mut_by_id(tab_id)
            .and_then(|tab| match &mut tab.kind {
                MainTabKind::Process(tab) => Some(tab.as_mut()),
                _ => None,
            })
    }

    pub(super) fn kill_process_tab(&mut self, tab_id: u64) {
        if let Some(index) = self.tab_index_by_id(tab_id) {
            if let MainTabKind::Process(tab) = &mut self.tabs[index].kind
                && tab.is_running()
                && let Err(error) = kill_running_process(tab)
            {
                self.error_message = Some(format!("terminal kill failed: {error}"));
            }
            self.remove_tab_by_index(index);
            self.status_message = Some("terminal process killed".to_owned());
        }
    }

    pub(super) fn kill_all_process_tabs(&mut self) {
        for tab in &mut self.tabs {
            if let MainTabKind::Process(term) = &mut tab.kind
                && term.is_running()
            {
                let _ = kill_running_process(term);
            }
        }
    }

    pub(super) fn current_target_dir(&self) -> Result<Utf8PathBuf> {
        codex_session_launch_dir(&self.target_input, &self.base_dir)
    }

    pub(super) fn project_environment_for_new_session(
        &mut self,
        cwd: &Utf8Path,
    ) -> ProjectCommandEnvironment {
        let (config, warning) = crate::harness_config::load_forgra_config(&self.state_dir);
        if let Some(warning) = warning {
            self.config_warning = Some(warning);
            return ProjectCommandEnvironment::default();
        }
        let resolution = resolve_project_environment(cwd, &config.project_environment);
        if let Some(warning) = resolution.warning {
            self.status_message = Some(warning);
        }
        resolution.environment
    }
}

pub(super) fn parse_git_args(args: &str) -> Result<Vec<String>> {
    let args = args.trim();
    if args.is_empty() {
        return Ok(vec!["status".to_owned()]);
    }
    shell_words::split(args).map_err(|error| anyhow!("git command parse failed: {error}"))
}

pub(super) fn git_command_spec(args: Vec<String>) -> ProcessCommandSpec {
    let args = if args.is_empty() {
        vec!["status".to_owned()]
    } else {
        args
    };
    ProcessCommandSpec {
        title: format!("git {}", args.join(" ")),
        command: PathBuf::from("git"),
        transcript_header_command: shell_quote_command_line("git", &args),
        args,
        transcript_slug: "git".to_owned(),
        refresh_git_on_exit: true,
        keep_open_on_success: false,
    }
}

pub(super) fn terminal_command_spec(command_text: Option<&str>) -> ProcessCommandSpec {
    let (kind, shell_path) = resolve_default_shell();
    terminal_command_spec_for(kind, shell_path, command_text)
}

pub(super) fn terminal_command_spec_for(
    kind: ShellKind,
    shell_path: impl Into<PathBuf>,
    command_text: Option<&str>,
) -> ProcessCommandSpec {
    let shell_path = shell_path.into();
    let command_text = command_text
        .map(str::trim)
        .filter(|command| !command.is_empty());
    let args = shell_args_for(kind, command_text);
    let title = command_text.map_or_else(
        || "terminal".to_owned(),
        |command| format!("terminal: {}", truncate_title(command, 48)),
    );
    let transcript_header_command = command_text
        .map(str::to_owned)
        .unwrap_or_else(|| shell_name_for_display(&shell_path));
    ProcessCommandSpec {
        title,
        command: shell_path,
        args,
        transcript_slug: "terminal".to_owned(),
        transcript_header_command,
        refresh_git_on_exit: false,
        keep_open_on_success: command_text.is_some(),
    }
}

pub(super) fn shell_args_for(kind: ShellKind, command_text: Option<&str>) -> Vec<String> {
    match (kind, command_text) {
        (ShellKind::PowerShell, Some(command)) => vec![
            "-NoLogo".to_owned(),
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            command.to_owned(),
        ],
        (ShellKind::PowerShell, None) => {
            vec!["-NoLogo".to_owned(), "-NoProfile".to_owned()]
        }
        #[cfg(any(windows, test))]
        (ShellKind::Cmd, Some(command)) => vec!["/C".to_owned(), command.to_owned()],
        #[cfg(any(not(windows), test))]
        (ShellKind::Sh, Some(command)) => vec!["-lc".to_owned(), command.to_owned()],
        (_, None) => Vec::new(),
    }
}

#[cfg(windows)]
fn resolve_default_shell() -> (ShellKind, PathBuf) {
    for command in ["powershell.exe", "powershell"] {
        if let Ok(path) = which::which(command) {
            return (ShellKind::PowerShell, path);
        }
    }
    if let Some(comspec) = std::env::var_os("COMSPEC") {
        return (ShellKind::Cmd, PathBuf::from(comspec));
    }
    (ShellKind::Cmd, PathBuf::from("cmd.exe"))
}

#[cfg(any(not(windows), test))]
pub(super) fn shell_kind_for_unix_shell(path: &Path) -> ShellKind {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase);
    match name.as_deref() {
        Some("pwsh" | "pwsh.exe") => ShellKind::PowerShell,
        _ => ShellKind::Sh,
    }
}

#[cfg(any(not(windows), test))]
fn resolve_unix_shell_from(
    env_shell: Option<&std::ffi::OsStr>,
    resolve_bin: impl Fn(&std::ffi::OsStr) -> Option<PathBuf>,
) -> (ShellKind, PathBuf) {
    if let Some(shell) = env_shell.filter(|value| !value.is_empty())
        && let Some(resolved) = resolve_bin(shell)
    {
        return (shell_kind_for_unix_shell(&resolved), resolved);
    }
    if let Some(bash) = resolve_bin(std::ffi::OsStr::new("bash")) {
        return (ShellKind::Sh, bash);
    }
    (ShellKind::Sh, PathBuf::from("sh"))
}

#[cfg(not(windows))]
fn resolve_default_shell() -> (ShellKind, PathBuf) {
    resolve_unix_shell_from(std::env::var_os("SHELL").as_deref(), |name| {
        which::which(name).ok()
    })
}

pub(super) fn spawn_process_tab(
    tab_id: u64,
    transcript_base: &Utf8Path,
    cwd: &Utf8Path,
    spec: ProcessCommandSpec,
    project_environment: ProjectCommandEnvironment,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<ProcessTab> {
    let command_line = spec.command_line_label();
    let spawned = spawn_pty_tab(PtySpawnConfig {
        tab_id,
        transcript_dir: terminal_transcript_dir(transcript_base),
        transcript_slug: spec.transcript_slug,
        command_path: spec.command,
        args: spec.args,
        cwd: cwd.to_path_buf(),
        repo_temp_root: Some(cwd.to_path_buf()),
        transcript_header_command: spec.transcript_header_command,
        project_environment,
        openpty_context: "opening terminal pty",
        spawn_context: format!("spawning {command_line}"),
        output_reader_context: "opening terminal output reader",
        input_writer_context: "opening terminal input writer",
        read_error_prefix: "terminal read failed",
        wait_error_prefix: "terminal wait failed",
        scrollback_limit: PROCESS_SCROLLBACK_LIMIT,
        app_tx,
    })?;
    Ok(ProcessTab {
        title: spec.title,
        command_line,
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
        refresh_git_on_exit: spec.refresh_git_on_exit,
        keep_open_on_success: spec.keep_open_on_success,
    })
}

pub(super) fn kill_running_process(tab: &mut ProcessTab) -> std::result::Result<(), String> {
    kill_pty_process_handles(
        &mut tab.writer,
        &mut tab.killer,
        &mut tab.master,
        &mut tab.status,
        &mut tab.drain_state,
    )
}

pub(super) fn clear_process_handles(tab: &mut ProcessTab) {
    clear_pty_process_handles(&mut tab.writer, &mut tab.killer, &mut tab.master);
}

pub(super) fn encode_key_for_process_pty(key: KeyEvent) -> Option<Vec<u8>> {
    encode_key_for_pty(key)
}

pub(super) fn terminal_transcript_dir(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join("terminal")
}

fn process_title(tab: &ProcessTab) -> String {
    tab.status.tab_title(&tab.title, &tab.title)
}

pub(super) fn process_tab_strip_title(mode: IconMode, tab: &ProcessTab) -> String {
    match &tab.status {
        PtyStatus::Running => tab.title.clone(),
        PtyStatus::Exited(exit) if exit.success => {
            format!("{} {}", tui_success_status_icon(mode), tab.title)
        }
        PtyStatus::Exited(_) | PtyStatus::Failed(_) => {
            format!("{} {}", tui_command_failure_icon(mode), tab.title)
        }
    }
}

pub(super) fn preserve_bottom_output_before_shrink(tab: &mut ProcessTab, new_rows: u16) {
    if new_rows >= tab.size.rows {
        return;
    }
    if tab.parser.screen().alternate_screen() {
        return;
    }
    let previous_scrollback = tab.scrollback;
    tab.parser.screen_mut().set_scrollback(0);
    let mut last_content_row: Option<usize> = None;
    for row in 0..tab.size.rows {
        for col in 0..tab.size.cols {
            if tab
                .parser
                .screen()
                .cell(row, col)
                .is_some_and(|cell| cell.has_contents())
            {
                last_content_row = Some(usize::from(row));
                break;
            }
        }
    }
    tab.parser.screen_mut().set_scrollback(previous_scrollback);
    let Some(last_content_row) = last_content_row else {
        return;
    };
    let new_rows = usize::from(new_rows);
    if last_content_row < new_rows {
        return;
    }
    let overflow = last_content_row - new_rows + 1;
    tab.parser
        .process(format!("\x1b[r\x1b[{overflow}S").as_bytes());
    if previous_scrollback > 0 {
        let desired = previous_scrollback
            .saturating_add(overflow)
            .min(PROCESS_SCROLLBACK_LIMIT);
        tab.parser.screen_mut().set_scrollback(desired);
        tab.scrollback = tab.parser.screen().scrollback();
    }
}

fn process_status_line(tab: &ProcessTab) -> String {
    match &tab.status {
        PtyStatus::Exited(exit) => format!(
            "exit: {}  ·  Ctrl+W to close\ntranscript: {}",
            exit_status_label(exit),
            tab.transcript_path
        ),
        PtyStatus::Failed(error) => format!(
            "error: {error}  ·  Ctrl+W to close\ntranscript: {}",
            tab.transcript_path
        ),
        PtyStatus::Running => String::new(),
    }
}

fn shell_label(command: &Path) -> String {
    command.file_name().map_or_else(
        || command.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(super) fn truncate_title(value: &str, max_chars: usize) -> String {
    truncate_display_width_ascii(value, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn native_shell_runs_commands_and_interactive_input_in_embedded_pty() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let cwd = root.join("資料 folder");
        fs::create_dir(&cwd).unwrap();
        let shell = if cfg!(target_os = "macos") {
            "/bin/zsh"
        } else {
            "/bin/sh"
        };
        let (kind, executable) =
            resolve_unix_shell_from(Some(shell.as_ref()), |name| which::which(name).ok());
        assert_eq!(executable, Path::new(shell));
        for interactive in [false, true] {
            let command = "test -t 0 && test -t 1 && printf 'native-%s\\n' \"$PWD\"";
            let spec =
                terminal_command_spec_for(kind, &executable, (!interactive).then_some(command));
            let (tx, mut rx) = mpsc::unbounded_channel();
            let mut tab = spawn_process_tab(
                1,
                &root,
                &cwd,
                spec,
                ProjectCommandEnvironment::default(),
                tx,
            )
            .unwrap();
            if interactive {
                write_pty_bytes(tab.writer.as_ref(), format!("{command}\nexit\n").as_bytes())
                    .unwrap();
            }
            let finished = tokio::time::timeout(Duration::from_secs(10), async {
                let (mut exited, mut drained) = (false, false);
                while !(exited && drained) {
                    match rx.recv().await.unwrap() {
                        TuiMessage::ProcessExited { result, .. } => {
                            assert!(result.unwrap().success);
                            exited = true;
                        }
                        TuiMessage::ProcessPtyReaderFinished { result, .. } => {
                            result.unwrap();
                            drained = true;
                        }
                        _ => {}
                    }
                }
            })
            .await;
            if finished.is_err() {
                let _ = kill_running_process(&mut tab);
                panic!("PTY did not exit and drain");
            }
            let transcript = fs::read_to_string(&tab.transcript_path).unwrap();
            assert!(
                transcript.contains(&format!("native-{cwd}")),
                "{transcript}"
            );
        }
    }

    #[test]
    fn cmd_uses_execute_and_exit_only_for_explicit_commands() {
        assert!(shell_args_for(ShellKind::Cmd, None).is_empty());
        let command = "echo first && echo second";
        assert_eq!(
            shell_args_for(ShellKind::Cmd, Some(command)),
            ["/C", command]
        );
    }

    #[test]
    fn unix_shell_kind_distinguishes_pwsh_from_posix_shells() {
        assert_eq!(
            shell_kind_for_unix_shell(Path::new("/usr/bin/pwsh")),
            ShellKind::PowerShell
        );
        assert_eq!(
            shell_kind_for_unix_shell(Path::new("/bin/bash")),
            ShellKind::Sh
        );
        assert_eq!(
            shell_kind_for_unix_shell(Path::new("/usr/bin/zsh")),
            ShellKind::Sh
        );
        assert_eq!(
            shell_kind_for_unix_shell(Path::new("/usr/bin/fish")),
            ShellKind::Sh
        );
        assert_eq!(
            shell_kind_for_unix_shell(Path::new("/bin/sh")),
            ShellKind::Sh
        );
    }

    #[test]
    fn unix_shell_resolution_requires_executable_lookup_and_falls_back_to_bash_then_sh() {
        assert_eq!(
            resolve_unix_shell_from(Some(std::ffi::OsStr::new("/usr/bin/pwsh")), |name| {
                (name == std::ffi::OsStr::new("/usr/bin/pwsh"))
                    .then(|| PathBuf::from("/usr/bin/pwsh"))
            }),
            (ShellKind::PowerShell, PathBuf::from("/usr/bin/pwsh"))
        );
        assert_eq!(
            resolve_unix_shell_from(Some(std::ffi::OsStr::new("non-executable-file")), |name| {
                (name == std::ffi::OsStr::new("bash")).then(|| PathBuf::from("/bin/bash"))
            }),
            (ShellKind::Sh, PathBuf::from("/bin/bash"))
        );
        assert_eq!(
            resolve_unix_shell_from(None, |_| None),
            (ShellKind::Sh, PathBuf::from("sh"))
        );
    }
}
