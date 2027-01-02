use super::*;

pub(super) const PTY_SCROLLBACK_LIMIT: usize = 10_000;
const DEFAULT_PTY_SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 0,
    pixel_height: 0,
};

pub(super) type PtyWriter = Arc<Mutex<Box<dyn Write + Send>>>;
#[cfg(not(any(windows, unix)))]
pub(super) type PtyKiller = Box<dyn portable_pty::ChildKiller + Send + Sync>;

#[cfg(unix)]
pub(super) struct PtyKiller {
    process_group: Option<libc::pid_t>,
    fallback: Box<dyn portable_pty::ChildKiller + Send + Sync>,
}

#[cfg(unix)]
impl PtyKiller {
    fn for_child(child: &dyn portable_pty::Child) -> Self {
        let process_group = child
            .process_id()
            .and_then(|pid| libc::pid_t::try_from(pid).ok())
            .filter(|pid| *pid > 0);
        Self {
            process_group,
            fallback: child.clone_killer(),
        }
    }

    fn kill(&mut self) -> std::io::Result<()> {
        self.kill_with_foreground_group(None)
    }

    fn kill_with_foreground_group(
        &mut self,
        foreground_pgid: Option<libc::pid_t>,
    ) -> std::io::Result<()> {
        let mut first_error = None;
        let self_pgid = unsafe { libc::getpgrp() };
        if let Some(fg_pgid) = foreground_pgid
            && fg_pgid > 0
            && fg_pgid != self_pgid
            && Some(fg_pgid) != self.process_group
            && let Err(error) = kill_unix_process_group(fg_pgid)
        {
            first_error = Some(error);
        }
        if let Some(pgid) = self.process_group {
            if let Err(error) = kill_unix_process_group(pgid)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
            return match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }
        match self.fallback.kill() {
            Ok(()) => match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            },
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            },
            Err(error) => Err(first_error.unwrap_or(error)),
        }
    }
}

#[cfg(unix)]
fn kill_unix_process_group(pgid: libc::pid_t) -> std::io::Result<()> {
    let result = unsafe { libc::kill(-pgid, libc::SIGKILL) };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(());
    }
    Err(error)
}

#[cfg(windows)]
pub(super) struct PtyKiller(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl PtyKiller {
    fn for_child(child: &dyn portable_pty::Child) -> Result<Self> {
        use std::os::windows::io::BorrowedHandle;

        let handle = child
            .as_raw_handle()
            .context("missing PTY child process handle")?;
        // The child owns the handle while we duplicate it for the UI thread.
        let owned = unsafe { BorrowedHandle::borrow_raw(handle) }.try_clone_to_owned()?;
        Ok(Self(owned))
    }

    fn kill(&mut self) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};

        // portable-pty 0.9's cloned Windows killer inverts the BOOL result.
        let handle = self.0.as_raw_handle();
        if unsafe { TerminateProcess(handle, 1) } != 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        Err(error)
    }
}

pub(super) type PtyMaster = Box<dyn MasterPty + Send>;
const PTY_KILLED_STATUS: &str = "killed";

#[derive(Debug, Clone)]
pub(super) struct PtyExit {
    pub(super) code: u32,
    pub(super) signal: Option<String>,
    pub(super) success: bool,
}

#[derive(Debug, Clone)]
pub(super) enum PtyStatus {
    Running,
    Exited(PtyExit),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub(super) struct PtyDrainState {
    pub(super) reader_finished: bool,
    pub(super) pending_success: Option<PtyExit>,
}

impl PtyStatus {
    pub(super) fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }

    pub(super) fn is_killed(&self) -> bool {
        matches!(self, Self::Failed(message) if message == PTY_KILLED_STATUS)
    }

    pub(super) fn tab_title(&self, running_title: &str, finished_title: &str) -> String {
        match self {
            Self::Running => running_title.to_owned(),
            Self::Exited(exit) => format!("{finished_title} exited {}", exit_status_label(exit)),
            Self::Failed(error) => format!("{finished_title} failed: {error}"),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn transcript_status_line(&self, transcript_path: &Utf8Path) -> String {
        match self {
            Self::Exited(exit) => format!(
                "exit: {}  transcript: {}",
                exit_status_label(exit),
                transcript_path
            ),
            Self::Failed(error) => format!("error: {error}  transcript: {transcript_path}"),
            Self::Running => String::new(),
        }
    }
}

pub(super) struct PtySpawnConfig {
    pub(super) tab_id: u64,
    pub(super) transcript_dir: Utf8PathBuf,
    pub(super) transcript_slug: String,
    pub(super) command_path: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) cwd: Utf8PathBuf,
    pub(super) repo_temp_root: Option<Utf8PathBuf>,
    pub(super) transcript_header_command: String,
    pub(super) project_environment: ProjectCommandEnvironment,
    pub(super) openpty_context: &'static str,
    pub(super) spawn_context: String,
    pub(super) output_reader_context: &'static str,
    pub(super) input_writer_context: &'static str,
    pub(super) read_error_prefix: &'static str,
    pub(super) wait_error_prefix: &'static str,
    pub(super) scrollback_limit: usize,
    pub(super) app_tx: mpsc::UnboundedSender<TuiMessage>,
}

pub(super) struct SpawnedPtyTab {
    pub(super) cwd: Utf8PathBuf,
    pub(super) transcript_path: Utf8PathBuf,
    pub(super) output_buffer: SharedOutputBuffer,
    pub(super) parser: vt100::Parser,
    pub(super) writer: PtyWriter,
    pub(super) killer: PtyKiller,
    pub(super) master: PtyMaster,
    pub(super) status: PtyStatus,
    pub(super) drain_state: PtyDrainState,
    pub(super) scrollback: usize,
    pub(super) size: PtySize,
}

fn build_pty_command(config: &PtySpawnConfig) -> CommandBuilder {
    let mut command = CommandBuilder::new(config.command_path.as_os_str());
    command.cwd(config.cwd.as_str());
    command.env("TERM", "xterm-256color");
    crate::repo_temp::apply_repo_temp_env_pty(
        &mut command,
        config
            .repo_temp_root
            .as_deref()
            .or(Some(config.cwd.as_path())),
        crate::repo_temp::RepoTempMode::CreateIfRepo,
    );
    config
        .project_environment
        .apply_to_pty_command(&mut command);
    for arg in &config.args {
        command.arg(arg);
    }
    command
}

pub(super) fn spawn_pty_tab(config: PtySpawnConfig) -> Result<SpawnedPtyTab> {
    fs::create_dir_all(&config.transcript_dir)
        .with_context(|| format!("creating transcript directory {}", config.transcript_dir))?;
    let transcript_path = config.transcript_dir.join(format!(
        "{}-{}.log",
        OffsetDateTime::now_utc().unix_timestamp_nanos(),
        sanitize_transcript_slug(&config.transcript_slug)
    ));

    let size = DEFAULT_PTY_SIZE;
    let pty_system = native_pty_system();
    let pair = pty_system.openpty(size).context(config.openpty_context)?;
    let mut transcript_file = fs::File::create(&transcript_path)
        .with_context(|| format!("creating transcript {transcript_path}"))?;
    let command = build_pty_command(&config);

    let mut child = match pair.slave.spawn_command(command) {
        Ok(child) => child,
        Err(error) => {
            remove_empty_file(&transcript_path);
            return Err(error).with_context(|| config.spawn_context);
        }
    };
    #[cfg(unix)]
    let mut killer = PtyKiller::for_child(child.as_ref());
    #[cfg(not(any(windows, unix)))]
    let mut killer = child.clone_killer();
    #[cfg(windows)]
    let mut killer = match PtyKiller::for_child(child.as_ref()) {
        Ok(killer) => killer,
        Err(error) => {
            let _ = child.kill();
            remove_empty_file(&transcript_path);
            return Err(error).context("duplicating PTY child process handle");
        }
    };
    let mut reader = match pair.master.try_clone_reader() {
        Ok(reader) => reader,
        Err(error) => {
            let _ = killer.kill();
            remove_empty_file(&transcript_path);
            return Err(error).context(config.output_reader_context);
        }
    };
    let writer = match pair.master.take_writer() {
        Ok(writer) => Arc::new(Mutex::new(writer)),
        Err(error) => {
            let _ = killer.kill();
            remove_empty_file(&transcript_path);
            return Err(error).context(config.input_writer_context);
        }
    };
    if let Err(error) =
        write_transcript_header(&mut transcript_file, &config.transcript_header_command)
    {
        let _ = killer.kill();
        let _ = fs::remove_file(&transcript_path);
        return Err(error);
    }

    let output_tx = config.app_tx.clone();
    let output_buffer =
        shared_output_buffer(config.tab_id, transcript_path.clone(), output_tx.clone());
    let reader_output_buffer = output_buffer.clone();
    let transcript_writer = Arc::new(Mutex::new(BatchedTranscriptWriter::new(transcript_file)));
    let reader_transcript_writer = transcript_writer.clone();
    let tab_id = config.tab_id;
    let read_error_prefix = config.read_error_prefix;
    thread::spawn(move || {
        let mut buffer = [0_u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let bytes = &buffer[..count];
                    if let Ok(mut transcript_file) = reader_transcript_writer.lock() {
                        let _ = transcript_file.write_all(bytes);
                    }
                    push_shared_output(&reader_output_buffer, bytes);
                }
                Err(error) => {
                    if let Ok(mut transcript_file) = reader_transcript_writer.lock() {
                        let _ = transcript_file.flush();
                    }
                    let _ = output_tx.send(TuiMessage::ProcessPtyReaderFinished {
                        tab_id,
                        result: Err(format!("{read_error_prefix}: {error}")),
                    });
                    return;
                }
            }
        }
        if let Ok(mut transcript_file) = reader_transcript_writer.lock() {
            let _ = transcript_file.flush();
        }
        let _ = output_tx.send(TuiMessage::ProcessPtyReaderFinished {
            tab_id,
            result: Ok(()),
        });
    });

    let app_tx = config.app_tx;
    let wait_error_prefix = config.wait_error_prefix;
    thread::spawn(move || {
        let status = child.wait();
        if let Ok(mut transcript_file) = transcript_writer.lock() {
            let _ = transcript_file.flush();
        }
        let result = match status {
            Ok(status) => Ok(PtyExit {
                code: status.exit_code(),
                signal: status.signal().map(str::to_owned),
                success: status.success(),
            }),
            Err(error) => Err(format!("{wait_error_prefix}: {error}")),
        };
        let _ = app_tx.send(TuiMessage::ProcessExited { tab_id, result });
    });

    Ok(SpawnedPtyTab {
        cwd: config.cwd,
        transcript_path,
        output_buffer,
        parser: vt100::Parser::new(size.rows, size.cols, config.scrollback_limit),
        writer,
        killer,
        master: pair.master,
        status: PtyStatus::Running,
        drain_state: PtyDrainState::default(),
        scrollback: 0,
        size,
    })
}

pub(super) fn exit_status_label(exit: &PtyExit) -> String {
    match exit.signal.as_deref() {
        Some(signal) => format!("signal {signal}"),
        None => format!("code {}", exit.code),
    }
}

pub(super) fn write_transcript_header(file: &mut fs::File, command: &str) -> Result<()> {
    file.write_all(format!("$ {command}\n").as_bytes())
        .and_then(|_| file.flush())
        .context("writing transcript command header")
}

pub(super) fn remove_empty_file(path: &Utf8Path) {
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() == 0) {
        let _ = fs::remove_file(path);
    }
}

pub(super) fn write_pty_bytes(
    writer: Option<&PtyWriter>,
    bytes: &[u8],
) -> std::result::Result<(), String> {
    let Some(writer) = writer else {
        return Ok(());
    };
    let mut writer = writer
        .lock()
        .map_err(|_| "pty writer lock failed".to_owned())?;
    writer
        .write_all(bytes)
        .and_then(|_| writer.flush())
        .map_err(|error| format!("pty write failed: {error}"))
}

pub(super) fn clear_pty_process_handles(
    writer: &mut Option<PtyWriter>,
    killer: &mut Option<PtyKiller>,
    master: &mut Option<PtyMaster>,
) {
    *writer = None;
    *killer = None;
    *master = None;
}

pub(super) fn kill_pty_process_handles(
    writer: &mut Option<PtyWriter>,
    killer: &mut Option<PtyKiller>,
    master: &mut Option<PtyMaster>,
    status: &mut PtyStatus,
    drain_state: &mut PtyDrainState,
) -> std::result::Result<(), String> {
    #[cfg(unix)]
    let foreground_pgid = master
        .as_deref()
        .and_then(|master| master.process_group_leader())
        .filter(|pgid| *pgid > 0);
    let result = match killer {
        #[cfg(unix)]
        Some(killer) => killer
            .kill_with_foreground_group(foreground_pgid)
            .map_err(|error| error.to_string()),
        #[cfg(not(unix))]
        Some(killer) => killer.kill().map_err(|error| error.to_string()),
        None => Ok(()),
    };
    clear_pty_process_handles(writer, killer, master);
    drain_state.pending_success = None;
    *status = PtyStatus::Failed(PTY_KILLED_STATUS.to_owned());
    result
}

pub(super) fn apply_pty_scrollback_delta(scrollback: usize, delta: isize, limit: usize) -> usize {
    if delta > 0 {
        scrollback.saturating_sub(delta.unsigned_abs())
    } else {
        scrollback.saturating_add(delta.unsigned_abs()).min(limit)
    }
}

pub(super) fn drain_pty_output_buffer(
    output_buffer: &SharedOutputBuffer,
    parser: &mut vt100::Parser,
    writer: Option<&PtyWriter>,
    scrollback: usize,
) -> std::result::Result<(), String> {
    let drain = drain_shared_output(output_buffer);
    if !drain.bytes.is_empty() {
        parser.process(&drain.bytes);
    }
    respond_to_terminal_status_queries(writer, parser, drain.status_query_count)?;
    parser.screen_mut().set_scrollback(scrollback);
    Ok(())
}

pub(super) fn respond_to_terminal_status_queries(
    writer: Option<&PtyWriter>,
    parser: &vt100::Parser,
    query_count: usize,
) -> std::result::Result<(), String> {
    if query_count == 0 {
        return Ok(());
    }

    let (row, col) = parser.screen().cursor_position();
    let response = format!("\x1b[{};{}R", row.saturating_add(1), col.saturating_add(1));
    for _ in 0..query_count {
        write_pty_bytes(writer, response.as_bytes())?;
    }
    Ok(())
}

fn sanitize_transcript_slug(value: &str) -> String {
    let slug = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    if slug.is_empty() {
        "terminal".to_owned()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_status_formats_titles_and_transcript_lines() {
        let transcript = Utf8PathBuf::from("transcript.log");

        assert_eq!(
            PtyStatus::Running.tab_title("Codex interactive", "Codex"),
            "Codex interactive"
        );
        assert!(PtyStatus::Running.is_running());
        assert_eq!(PtyStatus::Running.transcript_status_line(&transcript), "");

        let exited = PtyStatus::Exited(PtyExit {
            code: 7,
            signal: None,
            success: false,
        });
        assert_eq!(
            exited.tab_title("Codex interactive", "Codex"),
            "Codex exited code 7"
        );
        assert!(!exited.is_running());
        assert_eq!(
            exited.transcript_status_line(&transcript),
            "exit: code 7  transcript: transcript.log"
        );

        let failed = PtyStatus::Failed("spawn failed".to_owned());
        assert_eq!(
            failed.tab_title("terminal", "terminal"),
            "terminal failed: spawn failed"
        );
        assert!(!failed.is_running());
        assert!(!failed.is_killed());
        assert_eq!(
            failed.transcript_status_line(&transcript),
            "error: spawn failed  transcript: transcript.log"
        );

        assert!(PtyStatus::Failed("killed".to_owned()).is_killed());
    }

    #[test]
    fn pty_scrollback_delta_positive_moves_toward_live_tail() {
        assert_eq!(apply_pty_scrollback_delta(10, 4, 100), 6);
        assert_eq!(apply_pty_scrollback_delta(3, 4, 100), 0);
        assert_eq!(apply_pty_scrollback_delta(10, -4, 12), 12);
    }

    #[cfg(unix)]
    #[test]
    fn unix_pty_killer_terminates_process_group_and_ignores_esrch() {
        let pair = native_pty_system().openpty(DEFAULT_PTY_SIZE).unwrap();
        let mut command = CommandBuilder::new("sh");
        command.args(["-c", "sleep 30 & echo CHILD_PID=$!; wait"]);
        let mut child = pair.slave.spawn_command(command).unwrap();
        let mut killer = PtyKiller::for_child(child.as_ref());
        let mut reader = pair.master.try_clone_reader().unwrap();
        drop(pair.slave);

        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut accumulated = String::new();
            let mut buf = [0_u8; 256];
            while let Ok(count) = reader.read(&mut buf) {
                if count == 0 {
                    break;
                }
                accumulated.push_str(&String::from_utf8_lossy(&buf[..count]));
                if let Some(rest) = accumulated.split("CHILD_PID=").nth(1) {
                    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if !digits.is_empty() && rest.len() > digits.len() {
                        let _ = tx.send(digits);
                        break;
                    }
                }
            }
        });

        let descendant_pid: libc::pid_t = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("read descendant PID from PTY")
            .parse()
            .expect("valid descendant PID");

        killer.kill().unwrap();
        let _ = child.wait();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = unsafe { libc::kill(descendant_pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
            if !alive {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "descendant PID {descendant_pid} survived PTY process-group kill"
            );
            thread::sleep(Duration::from_millis(20));
        }

        // Calling kill again after exit must ignore ESRCH cleanly.
        killer.kill().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_pty_killer_terminates_foreground_job_control_process_group() {
        let pair = native_pty_system().openpty(DEFAULT_PTY_SIZE).unwrap();
        // Noninteractive macOS sh can leave the job in the shell's own group
        // even with -m. Request interactive job control without startup scripts.
        let mut command = CommandBuilder::new("/bin/sh");
        command.env("ENV", "/dev/null");
        command.args([
            "-i",
            "-m",
            "-c",
            // Keep macOS sh from replacing itself with the last command.
            "sh -c 'trap \"\" HUP; echo FG_PID=$$; exec sleep 30'; exit $?",
        ]);
        let mut child = pair.slave.spawn_command(command).unwrap();
        let shell_pid = child.process_id().expect("shell PID") as libc::pid_t;
        let mut killer = PtyKiller::for_child(child.as_ref());
        let mut reader = pair.master.try_clone_reader().unwrap();
        drop(pair.slave);

        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut accumulated = String::new();
            let mut buf = [0_u8; 256];
            while let Ok(count) = reader.read(&mut buf) {
                if count == 0 {
                    break;
                }
                accumulated.push_str(&String::from_utf8_lossy(&buf[..count]));
                if let Some(rest) = accumulated.split("FG_PID=").nth(1) {
                    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if !digits.is_empty() && rest.len() > digits.len() {
                        let _ = tx.send(digits);
                        break;
                    }
                }
            }
        });

        let fg_pid: libc::pid_t = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("read foreground job PID from PTY")
            .parse()
            .expect("valid foreground job PID");

        let fg_pgid = pair.master.process_group_leader();
        assert_ne!(fg_pid, shell_pid);
        assert_eq!(fg_pgid, Some(fg_pid));

        killer.kill_with_foreground_group(fg_pgid).unwrap();
        let _ = child.wait();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = unsafe { libc::kill(fg_pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
            if !alive {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "foreground job PID {fg_pid} survived PTY process-group kill"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn pty_command_applies_repo_temp_and_honors_project_override_and_non_git_fallback() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let (_repo_temp, repo_root) = crate::test_support::temp_git_repo();
        let expected_tmp = crate::artifacts::tmp_root(&repo_root).into_std_path_buf();

        let repo_config = PtySpawnConfig {
            tab_id: 1,
            command_path: PathBuf::from("shell"),
            args: Vec::new(),
            cwd: repo_root.clone(),
            repo_temp_root: Some(repo_root.clone()),
            project_environment: ProjectCommandEnvironment::default(),
            transcript_dir: repo_root.join(".forgra/terminals"),
            transcript_slug: "term".to_owned(),
            transcript_header_command: "shell".to_owned(),
            openpty_context: "openpty",
            spawn_context: "spawn".to_owned(),
            output_reader_context: "reader",
            input_writer_context: "writer",
            read_error_prefix: "read",
            wait_error_prefix: "wait",
            scrollback_limit: 100,
            app_tx: tx.clone(),
        };
        let repo_cmd = build_pty_command(&repo_config);
        assert_eq!(repo_cmd.get_env("TEMP"), Some(expected_tmp.as_os_str()));
        assert_eq!(repo_cmd.get_env("TMP"), Some(expected_tmp.as_os_str()));
        #[cfg(unix)]
        assert_eq!(repo_cmd.get_env("TMPDIR"), Some(expected_tmp.as_os_str()));

        let override_config = PtySpawnConfig {
            project_environment: ProjectCommandEnvironment::for_test_vars(&[
                ("TEMP", "override-temp"),
                ("TMP", "override-tmp"),
            ]),
            ..repo_config
        };
        let override_cmd = build_pty_command(&override_config);
        assert_eq!(
            override_cmd.get_env("TEMP"),
            Some(std::ffi::OsStr::new("override-temp"))
        );
        assert_eq!(
            override_cmd.get_env("TMP"),
            Some(std::ffi::OsStr::new("override-tmp"))
        );

        let (_plain_temp, plain_root) = crate::test_support::temp_utf8_dir();
        let plain_config = PtySpawnConfig {
            tab_id: 2,
            command_path: PathBuf::from("shell"),
            args: Vec::new(),
            cwd: plain_root.clone(),
            repo_temp_root: Some(plain_root.clone()),
            project_environment: ProjectCommandEnvironment::default(),
            transcript_dir: plain_root.join("logs"),
            transcript_slug: "term".to_owned(),
            transcript_header_command: "shell".to_owned(),
            openpty_context: "openpty",
            spawn_context: "spawn".to_owned(),
            output_reader_context: "reader",
            input_writer_context: "writer",
            read_error_prefix: "read",
            wait_error_prefix: "wait",
            scrollback_limit: 100,
            app_tx: tx,
        };
        let plain_cmd = build_pty_command(&plain_config);
        assert!(!plain_root.join(".forgra").exists());
        // Outside Git, repo temp is not injected unless FORGRA_TMPDIR is set;
        // CommandBuilder keeps the inherited process environment untouched.
        if std::env::var_os(crate::repo_temp::FORGRA_TMPDIR_ENV).is_none() {
            assert_eq!(
                plain_cmd.get_env("TEMP"),
                std::env::var_os("TEMP").as_deref()
            );
            assert_eq!(plain_cmd.get_env("TMP"), std::env::var_os("TMP").as_deref());
        }
    }
}
