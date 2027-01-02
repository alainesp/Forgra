use std::fmt;
use std::future;
use std::io::{self, Read, Write};
use std::process::{Child as StdChild, Command as StdCommand, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant as StdInstant};

use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child as TokioChild, Command as TokioCommand};
use tokio::time::Instant as TokioInstant;
use tokio_util::sync::CancellationToken;

pub(crate) const DOCTOR_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const VSWHERE_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const VSDEVCMD_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const LOCAL_GIT_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const REMOTE_GIT_TIMEOUT: Duration = Duration::from_secs(300);
pub(crate) const GITHUB_CLI_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const GITHUB_CLI_ATTACH_TIMEOUT: Duration = Duration::from_secs(300);
const KILLED_BLOCKING_OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const KILLED_PROCESS_GROUP_EXIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub(crate) struct BoundedProcessTimeout {
    pub label: String,
    pub timeout: Duration,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl BoundedProcessTimeout {
    fn new(label: impl Into<String>, timeout: Duration, stdout: Vec<u8>, stderr: Vec<u8>) -> Self {
        Self {
            label: label.into(),
            timeout,
            stdout,
            stderr,
        }
    }
}

impl fmt::Display for BoundedProcessTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} timed out after {} seconds",
            self.label,
            self.timeout.as_secs()
        )
    }
}

impl std::error::Error for BoundedProcessTimeout {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessTermination {
    ChildOnly,
    ProcessTree,
}

impl ProcessTermination {
    fn is_process_tree(self) -> bool {
        matches!(self, Self::ProcessTree)
    }

    fn should_wait_for_output_after_termination(self) -> bool {
        self.is_process_tree()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ProcessOptions<I> {
    pub deadline: I,
    pub timeout: Duration,
    pub termination: ProcessTermination,
}

pub(crate) fn run_blocking_command(
    command: StdCommand,
    label: impl Into<String>,
    options: ProcessOptions<StdInstant>,
) -> Result<Output> {
    run_blocking_command_with_stdin(command, label, options, Stdio::null())
}

pub(crate) fn run_blocking_command_with_stdin(
    mut command: StdCommand,
    label: impl Into<String>,
    options: ProcessOptions<StdInstant>,
    stdin: Stdio,
) -> Result<Output> {
    let label = label.into();
    configure_blocking_command(&mut command, options.termination, stdin);
    let child = command
        .spawn()
        .with_context(|| format!("running {label}"))?;
    let process_tree = BlockingProcessTree::attach(&child, &label, options.termination);
    wait_for_blocking_output(child, process_tree, label, options)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BoundedCommandOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stderr_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputLimits {
    pub max_stdout_bytes: usize,
    pub max_stderr_bytes: usize,
}

/// Run a command with optional piped stdin bytes and bounded stdout/stderr
/// collection. Stdout beyond `max_stdout_bytes` is drained but reported as an
/// error; stderr beyond `max_stderr_bytes` is drained and truncated.
pub(crate) fn run_blocking_command_with_input(
    mut command: StdCommand,
    label: impl Into<String>,
    options: ProcessOptions<StdInstant>,
    stdin_bytes: Option<&[u8]>,
    limits: OutputLimits,
) -> Result<BoundedCommandOutput> {
    let label = label.into();
    let stdin_stdio = if stdin_bytes.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    configure_blocking_command(&mut command, options.termination, stdin_stdio);
    let mut child = command
        .spawn()
        .with_context(|| format!("running {label}"))?;
    let process_tree = BlockingProcessTree::attach(&child, &label, options.termination);
    if let Some(bytes) = stdin_bytes
        && let Some(mut stdin) = child.stdin.take()
    {
        let bytes = bytes.to_vec();
        thread::spawn(move || {
            if let Err(error) = stdin.write_all(&bytes)
                && error.kind() != io::ErrorKind::BrokenPipe
            {
                tracing::debug!(error = %error, "writing child stdin failed");
            }
            drop(stdin);
        });
    }
    wait_for_blocking_output_inner(child, process_tree, label, options, Some(limits))
}

/// Keep the pipe exchange off the waiting thread so blocked reads and writes
/// share the process tree's deadline. A nonzero exit lets callers fall back
/// when the installed executable doesn't support the requested protocol.
pub(crate) fn run_interactive<T: Send + 'static>(
    mut command: StdCommand,
    label: &'static str,
    timeout: Duration,
    exchange: impl FnOnce(std::process::ChildStdin, std::process::ChildStdout) -> Result<T>
    + Send
    + 'static,
) -> Result<Option<T>> {
    let options = ProcessOptions {
        deadline: StdInstant::now() + timeout,
        timeout,
        termination: ProcessTermination::ProcessTree,
    };
    configure_blocking_command(&mut command, options.termination, Stdio::piped());
    let mut child = command
        .spawn()
        .with_context(|| format!("running {label}"))?;
    let tree = BlockingProcessTree::attach(&child, label, options.termination);
    let input = child.stdin.take().context("missing child stdin")?;
    let output = child.stdout.take().context("missing child stdout")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(exchange(input, output));
    });
    // stdout belongs to the exchange. The ordinary waiter drains stderr.
    let result = wait_for_blocking_output(child, tree, label.into(), options)?;
    if !result.status.success() {
        return Ok(None);
    }
    rx.recv_timeout(
        options
            .deadline
            .saturating_duration_since(StdInstant::now()),
    )
    .context("interactive exchange did not complete")?
    .map(Some)
}

fn wait_for_blocking_output(
    child: StdChild,
    process_tree: BlockingProcessTree,
    label: String,
    options: ProcessOptions<StdInstant>,
) -> Result<Output> {
    let output = wait_for_blocking_output_inner(child, process_tree, label, options, None)?;
    Ok(Output {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

fn wait_for_blocking_output_inner(
    mut child: StdChild,
    mut process_tree: BlockingProcessTree,
    label: String,
    options: ProcessOptions<StdInstant>,
    limits: Option<OutputLimits>,
) -> Result<BoundedCommandOutput> {
    let mut readers =
        BlockingOutputReaders::spawn(child.stdout.take(), child.stderr.take(), limits);
    let mut backoff = Duration::from_micros(250);

    let status = loop {
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("waiting for {label}"))?
        {
            process_tree
                .root_exited()
                .with_context(|| format!("terminating surviving descendants of {label}"))?;
            break status;
        }
        if StdInstant::now() >= options.deadline {
            let termination = process_tree.terminate(&mut child, &label);
            let _ = child.wait();
            let reaped = process_tree.root_exited();
            let (stdout, stderr) = readers.collect_after_termination(options.termination);
            termination
                .and(reaped)
                .with_context(|| format!("terminating {label}"))?;
            return Err(BoundedProcessTimeout::new(label, options.timeout, stdout, stderr).into());
        }
        wait_for_blocking_child_exit(&child, options.deadline, &mut backoff)
            .with_context(|| format!("waiting for {label}"))?;
    };

    let (stdout, stderr, stderr_truncated) =
        readers.read_after_exit(&label, options.deadline, options.timeout, limits)?;
    Ok(BoundedCommandOutput {
        status,
        stdout,
        stderr,
        stderr_truncated,
    })
}

#[cfg(windows)]
fn wait_for_blocking_child_exit(
    child: &StdChild,
    deadline: StdInstant,
    _backoff: &mut Duration,
) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::WAIT_FAILED;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    let remaining = deadline.saturating_duration_since(StdInstant::now());
    if remaining.is_zero() {
        return Ok(());
    }
    let wait_ms = remaining
        .as_nanos()
        .div_ceil(1_000_000)
        .clamp(1, u128::from(u32::MAX - 1)) as u32;
    let result = unsafe { WaitForSingleObject(child.as_raw_handle(), wait_ms) };
    if result == WAIT_FAILED {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn wait_for_blocking_child_exit(
    _child: &StdChild,
    deadline: StdInstant,
    backoff: &mut Duration,
) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(StdInstant::now());
    if !remaining.is_zero() {
        thread::sleep((*backoff).min(remaining));
        *backoff = backoff.saturating_mul(2).min(Duration::from_millis(10));
    }
    Ok(())
}

pub(crate) async fn run_async_command(
    mut command: TokioCommand,
    label: impl Into<String>,
    options: ProcessOptions<TokioInstant>,
    cancellation_token: Option<&CancellationToken>,
) -> Result<Output> {
    let label = label.into();
    configure_async_command(&mut command, options.termination);
    let child = command
        .spawn()
        .with_context(|| format!("running {label}"))?;
    let process_tree = AsyncProcessTree::attach(&child, &label, options.termination);
    wait_for_async_output(child, process_tree, label, options, cancellation_token).await
}

async fn wait_for_async_output(
    mut child: TokioChild,
    mut process_tree: AsyncProcessTree,
    label: String,
    options: ProcessOptions<TokioInstant>,
    cancellation_token: Option<&CancellationToken>,
) -> Result<Output> {
    let readers = AsyncOutputReaders::spawn(child.stdout.take(), child.stderr.take());

    let status_result = wait_for_async_status(
        &mut child,
        &mut process_tree,
        &label,
        options,
        cancellation_token,
    )
    .await;

    let status = match status_result {
        Ok(status) => status,
        Err(mut error) => {
            // A retry must not race the process that just timed out or was
            // cancelled. In particular, Windows can keep built executables
            // locked until the process handle has observed termination.
            let _ = child.wait().await;
            let _ = process_tree.root_exited();
            if let Some(timeout) = error.downcast_mut::<BoundedProcessTimeout>() {
                (timeout.stdout, timeout.stderr) =
                    readers.collect_after_termination(options.termination).await;
            }
            return Err(error);
        }
    };
    process_tree
        .root_exited()
        .with_context(|| format!("terminating surviving descendants of {label}"))?;

    let (stdout, stderr) = readers
        .read_after_exit(
            cancellation_token,
            &label,
            options.deadline,
            options.timeout,
        )
        .await?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn configure_blocking_command(
    command: &mut StdCommand,
    termination: ProcessTermination,
    stdin: Stdio,
) {
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_blocking_process_group(command, termination);
}

fn configure_async_command(command: &mut TokioCommand, termination: ProcessTermination) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_async_process_group(command, termination);
}

#[cfg(unix)]
fn configure_blocking_process_group(command: &mut StdCommand, termination: ProcessTermination) {
    use std::os::unix::process::CommandExt;

    if termination.is_process_tree() {
        command.process_group(0);
    }
}

#[cfg(not(unix))]
fn configure_blocking_process_group(_command: &mut StdCommand, _termination: ProcessTermination) {}

#[cfg(unix)]
pub(crate) fn configure_async_process_group(
    command: &mut TokioCommand,
    termination: ProcessTermination,
) {
    if termination.is_process_tree() {
        use std::os::unix::process::CommandExt;

        command.as_std_mut().process_group(0);
    }
}

#[cfg(not(unix))]
pub(crate) fn configure_async_process_group(
    _command: &mut TokioCommand,
    _termination: ProcessTermination,
) {
}

#[derive(Default)]
struct StreamOutput {
    data: Vec<u8>,
    truncated: bool,
}

struct BlockingOutputReaders {
    stdout: Option<mpsc::Receiver<io::Result<StreamOutput>>>,
    stderr: Option<mpsc::Receiver<io::Result<StreamOutput>>>,
}

impl BlockingOutputReaders {
    fn spawn<Stdout, Stderr>(
        stdout: Option<Stdout>,
        stderr: Option<Stderr>,
        limits: Option<OutputLimits>,
    ) -> Self
    where
        Stdout: Read + Send + 'static,
        Stderr: Read + Send + 'static,
    {
        Self {
            stdout: stdout
                .map(|reader| spawn_blocking_reader(reader, limits.map(|l| l.max_stdout_bytes))),
            stderr: stderr
                .map(|reader| spawn_blocking_reader(reader, limits.map(|l| l.max_stderr_bytes))),
        }
    }

    fn read_after_exit(
        &mut self,
        label: &str,
        deadline: StdInstant,
        timeout: Duration,
        limits: Option<OutputLimits>,
    ) -> Result<(Vec<u8>, Vec<u8>, bool)> {
        let stdout = read_blocking_stream(
            self.stdout.take(),
            &mut self.stderr,
            label,
            deadline,
            timeout,
        )?;
        if let Some(limits) = limits
            && stdout.truncated
        {
            return Err(anyhow!(
                "reading {label} stdout exceeded {} byte limit",
                limits.max_stdout_bytes
            ));
        }
        let mut no_rx = None;
        let stderr =
            match read_blocking_stream(self.stderr.take(), &mut no_rx, label, deadline, timeout) {
                Ok(stderr) => stderr,
                Err(error) => {
                    let timeout_error = error.downcast::<BoundedProcessTimeout>()?;
                    return Err(BoundedProcessTimeout::new(
                        timeout_error.label,
                        timeout_error.timeout,
                        stdout.data,
                        timeout_error.stderr,
                    )
                    .into());
                }
            };
        Ok((stdout.data, stderr.data, stderr.truncated))
    }

    fn collect_after_termination(&mut self, termination: ProcessTermination) -> (Vec<u8>, Vec<u8>) {
        if termination.should_wait_for_output_after_termination() {
            (
                collect_killed_blocking_stream(&self.stdout).data,
                collect_killed_blocking_stream(&self.stderr).data,
            )
        } else {
            (
                try_collect_blocking_stream(&self.stdout).data,
                try_collect_blocking_stream(&self.stderr).data,
            )
        }
    }
}

fn spawn_blocking_reader<R>(
    mut reader: R,
    max_bytes: Option<usize>,
) -> mpsc::Receiver<io::Result<StreamOutput>>
where
    R: Read + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = match max_bytes {
            None => {
                let mut data = Vec::new();
                reader.read_to_end(&mut data).map(|_| StreamOutput {
                    data,
                    truncated: false,
                })
            }
            Some(max_bytes) => {
                let mut data = Vec::new();
                let mut truncated = false;
                let mut buffer = [0_u8; 8192];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break Ok(StreamOutput { data, truncated }),
                        Ok(read) => {
                            let chunk = &buffer[..read];
                            if data.len() < max_bytes {
                                let take = (max_bytes - data.len()).min(chunk.len());
                                data.extend_from_slice(&chunk[..take]);
                                if take < chunk.len() {
                                    truncated = true;
                                }
                            } else {
                                truncated = true;
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => break Err(error),
                    }
                }
            }
        };
        let _ = tx.send(result);
    });
    rx
}

fn read_blocking_stream(
    rx: Option<mpsc::Receiver<io::Result<StreamOutput>>>,
    other_rx: &mut Option<mpsc::Receiver<io::Result<StreamOutput>>>,
    label: &str,
    deadline: StdInstant,
    timeout: Duration,
) -> Result<StreamOutput> {
    let Some(rx) = rx else {
        return Ok(StreamOutput::default());
    };
    let remaining = deadline.saturating_duration_since(StdInstant::now());
    match rx.recv_timeout(remaining) {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(error).with_context(|| format!("reading {label} output")),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let stderr = try_collect_blocking_stream(other_rx);
            Err(BoundedProcessTimeout::new(label, timeout, Vec::new(), stderr.data).into())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(anyhow!("reading {label} output failed")),
    }
}

fn try_collect_blocking_stream(
    rx: &Option<mpsc::Receiver<io::Result<StreamOutput>>>,
) -> StreamOutput {
    match rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
        Some(Ok(output)) => output,
        _ => StreamOutput::default(),
    }
}

fn collect_killed_blocking_stream(
    rx: &Option<mpsc::Receiver<io::Result<StreamOutput>>>,
) -> StreamOutput {
    match rx
        .as_ref()
        .and_then(|rx| rx.recv_timeout(KILLED_BLOCKING_OUTPUT_DRAIN_TIMEOUT).ok())
    {
        Some(Ok(output)) => output,
        _ => StreamOutput::default(),
    }
}

type AsyncReaderTask = tokio::task::JoinHandle<io::Result<Vec<u8>>>;

struct AsyncOutputReaders {
    stdout: Option<AsyncReaderTask>,
    stderr: Option<AsyncReaderTask>,
}

impl AsyncOutputReaders {
    fn spawn<Stdout, Stderr>(stdout: Option<Stdout>, stderr: Option<Stderr>) -> Self
    where
        Stdout: AsyncRead + Unpin + Send + 'static,
        Stderr: AsyncRead + Unpin + Send + 'static,
    {
        Self {
            stdout: stdout.map(spawn_async_reader),
            stderr: stderr.map(spawn_async_reader),
        }
    }

    async fn read_after_exit(
        mut self,
        cancellation_token: Option<&CancellationToken>,
        label: &str,
        deadline: TokioInstant,
        timeout: Duration,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        tokio::select! {
            // Collect already completed readers before reporting an expired deadline.
            biased;
            _ = pending_cancellation(cancellation_token) => Err(anyhow!("aborted by user")),
            result = async {
                tokio::try_join!(
                    read_async_stream(&mut self.stdout, &mut stdout, label),
                    read_async_stream(&mut self.stderr, &mut stderr, label),
                )
            } => {
                result?;
                Ok((stdout, stderr))
            }
            _ = tokio::time::sleep_until(deadline) => {
                Err(BoundedProcessTimeout::new(label, timeout, stdout, stderr).into())
            }
        }
    }

    async fn collect_after_termination(
        mut self,
        termination: ProcessTermination,
    ) -> (Vec<u8>, Vec<u8>) {
        (
            collect_killed_async_stream(&mut self.stdout, termination).await,
            collect_killed_async_stream(&mut self.stderr, termination).await,
        )
    }
}

impl Drop for AsyncOutputReaders {
    fn drop(&mut self) {
        for task in [&self.stdout, &self.stderr].into_iter().flatten() {
            task.abort();
        }
    }
}

async fn collect_killed_async_stream(
    task: &mut Option<AsyncReaderTask>,
    termination: ProcessTermination,
) -> Vec<u8> {
    let Some(handle) = task else {
        return Vec::new();
    };
    if !termination.should_wait_for_output_after_termination() && !handle.is_finished() {
        return Vec::new();
    }
    match tokio::time::timeout(KILLED_BLOCKING_OUTPUT_DRAIN_TIMEOUT, handle).await {
        Ok(Ok(Ok(output))) => output,
        _ => Vec::new(),
    }
}

fn spawn_async_reader<R>(mut reader: R) -> AsyncReaderTask
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut output = Vec::new();
        reader.read_to_end(&mut output).await.map(|_| output)
    })
}

async fn wait_for_async_status(
    child: &mut TokioChild,
    process_tree: &mut AsyncProcessTree,
    label: &str,
    options: ProcessOptions<TokioInstant>,
    cancellation_token: Option<&CancellationToken>,
) -> Result<ExitStatus> {
    let timeout_sleep = tokio::time::sleep_until(options.deadline);
    let cancellation = pending_cancellation(cancellation_token);
    tokio::pin!(timeout_sleep);
    tokio::pin!(cancellation);

    tokio::select! {
        _ = &mut cancellation => {
            process_tree
                .terminate(child, label)
                .with_context(|| format!("terminating {label} after cancellation"))?;
            Err(anyhow!("aborted by user"))
        }
        _ = &mut timeout_sleep => {
            process_tree
                .terminate(child, label)
                .with_context(|| format!("terminating {label} after timeout"))?;
            Err(BoundedProcessTimeout::new(
                label,
                options.timeout,
                Vec::new(),
                Vec::new(),
            ).into())
        }
        status = child.wait() => {
            status.with_context(|| format!("running {label}"))
        }
    }
}

async fn pending_cancellation(cancellation_token: Option<&CancellationToken>) {
    match cancellation_token {
        Some(cancellation_token) => cancellation_token.cancelled().await,
        None => future::pending::<()>().await,
    }
}

async fn read_async_stream(
    task: &mut Option<AsyncReaderTask>,
    output: &mut Vec<u8>,
    label: &str,
) -> Result<()> {
    if let Some(task) = task {
        *output = task
            .await
            .context("joining process output reader")?
            .with_context(|| format!("reading {label} output"))?;
    }
    Ok(())
}

enum ProcessRoot<'a> {
    Blocking(&'a StdChild),
    Async(&'a TokioChild),
}

struct ProcessTreeCore {
    #[cfg(windows)]
    job: Option<WindowsProcessJob>,
    #[cfg(unix)]
    process_group: Option<libc::pid_t>,
    #[cfg(unix)]
    termination: ProcessTermination,
    #[cfg(unix)]
    termination_attempted: bool,
    #[cfg(unix)]
    label: String,
}

impl ProcessTreeCore {
    fn attach(root: ProcessRoot<'_>, label: &str, termination: ProcessTermination) -> Self {
        #[cfg(windows)]
        {
            let job = attach_windows_job(label, termination, |job| match root {
                ProcessRoot::Blocking(child) => job.assign_std(child),
                ProcessRoot::Async(child) => job.assign_tokio(child),
            });
            Self { job }
        }

        #[cfg(unix)]
        {
            let process_group = termination
                .is_process_tree()
                .then(|| unix_process_group_id(root))
                .flatten();
            if termination.is_process_tree() && process_group.is_none() {
                tracing::warn!(
                    command = %label,
                    "process exited before Unix process-group tracking; falling back to child-only termination"
                );
            }
            Self {
                process_group,
                termination,
                termination_attempted: false,
                label: label.to_owned(),
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = (root, label, termination);
            Self {}
        }
    }

    fn terminate(
        &mut self,
        label: &str,
        fallback: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        #[cfg(windows)]
        {
            let Some(job) = self.job.as_mut() else {
                return fallback();
            };
            if job.handle.is_none() {
                return Ok(());
            }
            if let Err(error) = job.terminate() {
                tracing::warn!(
                    command = %label,
                    error = %error,
                    "failed to terminate Windows job object; falling back to child-only termination"
                );
                let _ = fallback();
                job.close();
                return Err(error);
            }
            if let Err(error) = job.wait_for_exit() {
                job.close();
                return Err(error);
            }
            job.close();
            Ok(())
        }

        #[cfg(unix)]
        {
            if !self.termination.is_process_tree() {
                return fallback();
            }
            if self.termination_attempted {
                return Ok(());
            }
            if self.process_group.is_none() {
                self.termination_attempted = true;
                return fallback();
            }
            match self.terminate_unix_process_group() {
                None => Ok(()),
                Some(Ok(())) => Ok(()),
                Some(Err(error)) => {
                    tracing::warn!(
                        command = %label,
                        error = %error,
                        "failed to terminate Unix process group; falling back to child-only termination"
                    );
                    if let Err(fallback_error) = fallback() {
                        tracing::warn!(
                            command = %label,
                            error = %fallback_error,
                            "child-only fallback termination also failed"
                        );
                    }
                    Err(error)
                }
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = label;
            fallback()
        }
    }

    fn root_exited(&mut self) -> io::Result<()> {
        #[cfg(windows)]
        if let Some(job) = self.job.as_mut() {
            job.close();
        }

        #[cfg(unix)]
        if self.termination.is_process_tree() {
            if let Some(result) = self.terminate_unix_process_group() {
                result?;
            }
            self.wait_for_unix_process_group_exit()?;
        }

        Ok(())
    }

    #[cfg(unix)]
    fn terminate_unix_process_group(&mut self) -> Option<io::Result<()>> {
        if !self.termination.is_process_tree() || self.termination_attempted {
            return None;
        }
        self.termination_attempted = true;
        let process_group = self.process_group?;
        let result = unsafe { libc::kill(-process_group, libc::SIGKILL) };
        if result == 0 {
            return Some(Ok(()));
        }

        self.process_group = None;
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Some(Ok(()))
        } else {
            Some(Err(error))
        }
    }

    #[cfg(unix)]
    fn wait_for_unix_process_group_exit(&mut self) -> io::Result<()> {
        let Some(process_group) = self.process_group else {
            return Ok(());
        };
        let deadline = StdInstant::now() + KILLED_PROCESS_GROUP_EXIT_TIMEOUT;
        loop {
            let result = unsafe { libc::kill(-process_group, 0) };
            if result == 0 {
                if StdInstant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("process group {process_group} did not exit after SIGKILL"),
                    ));
                }
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            self.process_group = None;
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(error);
        }
    }
}

#[cfg(unix)]
impl Drop for ProcessTreeCore {
    fn drop(&mut self) {
        if let Some(Err(error)) = self.terminate_unix_process_group() {
            tracing::warn!(
                command = %self.label,
                error = %error,
                "failed to terminate Unix process group while dropping its owner"
            );
        }
    }
}

#[cfg(unix)]
fn unix_process_group_id(root: ProcessRoot<'_>) -> Option<libc::pid_t> {
    let process_id = match root {
        ProcessRoot::Blocking(child) => Some(child.id()),
        ProcessRoot::Async(child) => child.id(),
    }?;
    libc::pid_t::try_from(process_id)
        .ok()
        .filter(|process_group| *process_group > 0)
}

pub(crate) struct BlockingProcessTree {
    core: ProcessTreeCore,
}

impl BlockingProcessTree {
    pub(crate) fn attach(child: &StdChild, label: &str, termination: ProcessTermination) -> Self {
        Self {
            core: ProcessTreeCore::attach(ProcessRoot::Blocking(child), label, termination),
        }
    }

    pub(crate) fn terminate(&mut self, child: &mut StdChild, label: &str) -> io::Result<()> {
        self.core.terminate(label, || child.kill())
    }

    pub(crate) fn root_exited(&mut self) -> io::Result<()> {
        self.core.root_exited()
    }
}

pub(crate) struct AsyncProcessTree {
    core: ProcessTreeCore,
}

impl AsyncProcessTree {
    pub(crate) fn attach(child: &TokioChild, label: &str, termination: ProcessTermination) -> Self {
        Self {
            core: ProcessTreeCore::attach(ProcessRoot::Async(child), label, termination),
        }
    }

    pub(crate) fn terminate(&mut self, child: &mut TokioChild, label: &str) -> io::Result<()> {
        self.core.terminate(label, || terminate_tokio_child(child))
    }

    pub(crate) fn root_exited(&mut self) -> io::Result<()> {
        self.core.root_exited()
    }
}

fn terminate_tokio_child(child: &mut TokioChild) -> io::Result<()> {
    if child.id().is_some() {
        child.start_kill()
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn attach_windows_job(
    label: &str,
    termination: ProcessTermination,
    assign: impl FnOnce(&WindowsProcessJob) -> io::Result<()>,
) -> Option<WindowsProcessJob> {
    if !matches!(termination, ProcessTermination::ProcessTree) {
        return None;
    }

    match WindowsProcessJob::create_kill_on_close().and_then(|job| {
        assign(&job)?;
        Ok(job)
    }) {
        Ok(job) => Some(job),
        Err(error) => {
            tracing::warn!(
                command = %label,
                error = %error,
                "failed to assign process to Windows job object; falling back to child-only termination"
            );
            None
        }
    }
}

#[cfg(windows)]
struct WindowsProcessJob {
    handle: Option<std::os::windows::io::OwnedHandle>,
}

#[cfg(windows)]
impl WindowsProcessJob {
    fn create_kill_on_close() -> io::Result<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        let raw_handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw_handle.is_null() {
            return Err(io::Error::last_os_error());
        }

        let mut job = Self {
            handle: Some(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw_handle) }),
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let set_result = unsafe {
            SetInformationJobObject(
                job.raw_handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(limits).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set_result == 0 {
            let error = io::Error::last_os_error();
            job.close();
            return Err(error);
        }

        Ok(job)
    }

    fn assign_std(&self, child: &StdChild) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        self.assign_raw_handle(child.as_raw_handle())
    }

    fn assign_tokio(&self, child: &TokioChild) -> io::Result<()> {
        let child_handle = child.raw_handle().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "process exited before Windows job assignment",
            )
        })?;
        self.assign_raw_handle(child_handle)
    }

    fn assign_raw_handle(&self, handle: std::os::windows::io::RawHandle) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

        if handle.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process handle is null",
            ));
        }
        let assign_result = unsafe { AssignProcessToJobObject(self.raw_handle(), handle) };
        if assign_result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn terminate(&self) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;

        let terminate_result = unsafe { TerminateJobObject(self.raw_handle(), 1) };
        if terminate_result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn wait_for_exit(&self) -> io::Result<()> {
        use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

        let wait_result = unsafe { WaitForSingleObject(self.raw_handle(), INFINITE) };
        match wait_result {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            result => Err(io::Error::other(format!(
                "unexpected Windows job wait result {result}"
            ))),
        }
    }

    fn close(&mut self) {
        self.handle.take();
    }

    fn raw_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsRawHandle;

        self.handle
            .as_ref()
            .expect("Windows job handle is closed")
            .as_raw_handle()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STDOUT_MARKER: &str = "forgra-bounded-stdout";
    const STDERR_MARKER: &str = "forgra-bounded-stderr";

    #[test]
    fn blocking_timeout_includes_partial_stdout_stderr() {
        // The deadline includes shell startup and both writes before the 30-second wait.
        let timeout = Duration::from_secs(5);
        let error = run_blocking_command(
            blocking_shell_command(output_then_wait_script()),
            "blocking timeout test",
            ProcessOptions {
                deadline: StdInstant::now() + timeout,
                timeout,
                termination: ProcessTermination::ProcessTree,
            },
        )
        .expect_err("command should time out");
        let timeout = error
            .downcast::<BoundedProcessTimeout>()
            .expect("error should be a bounded process timeout");

        let stdout = String::from_utf8_lossy(&timeout.stdout);
        let stderr = String::from_utf8_lossy(&timeout.stderr);
        assert!(stdout.contains(STDOUT_MARKER), "stdout was {stdout:?}");
        assert!(stderr.contains(STDERR_MARKER), "stderr was {stderr:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn async_output_timeout_keeps_the_completed_stream() {
        let timeout = Duration::from_secs(5);
        for stdout_pending in [true, false] {
            let (_writer, pending) = tokio::io::duplex(1);
            let readers = if stdout_pending {
                AsyncOutputReaders::spawn(Some(pending), Some(STDERR_MARKER.as_bytes()))
            } else {
                AsyncOutputReaders::spawn(Some(STDOUT_MARKER.as_bytes()), Some(pending))
            };
            let deadline = TokioInstant::now() + timeout;
            let error = readers
                .read_after_exit(None, "output test", deadline, timeout)
                .await
                .unwrap_err()
                .downcast::<BoundedProcessTimeout>()
                .unwrap();

            assert_eq!(TokioInstant::now(), deadline);
            assert_eq!(error.label, "output test");
            assert_eq!(error.timeout, timeout);
            if stdout_pending {
                assert!(error.stdout.is_empty());
                assert_eq!(error.stderr, STDERR_MARKER.as_bytes());
            } else {
                assert_eq!(error.stdout, STDOUT_MARKER.as_bytes());
                assert!(error.stderr.is_empty());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn async_child_only_timeout_collects_completed_output_without_waiting_for_eof() {
        let (_writer, pending) = tokio::io::duplex(1);
        let readers = AsyncOutputReaders::spawn(Some(pending), Some(STDERR_MARKER.as_bytes()));
        // Let the in-memory reader finish before simulating child termination.
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(readers.stderr.as_ref().unwrap().is_finished());

        let start = TokioInstant::now();
        let (stdout, stderr) = readers
            .collect_after_termination(ProcessTermination::ChildOnly)
            .await;
        assert_eq!(TokioInstant::now(), start);
        assert!(stdout.is_empty());
        assert_eq!(stderr, STDERR_MARKER.as_bytes());
    }

    #[tokio::test]
    async fn async_timeout_returns_bounded_process_timeout() {
        let timeout = Duration::from_millis(200);
        let error = run_async_command(
            async_shell_command(wait_script()),
            "async timeout test",
            ProcessOptions {
                deadline: TokioInstant::now() + timeout,
                timeout,
                termination: ProcessTermination::ProcessTree,
            },
            None,
        )
        .await
        .expect_err("command should time out");

        assert!(
            error.downcast_ref::<BoundedProcessTimeout>().is_some(),
            "error was {error:#}"
        );
    }

    #[tokio::test]
    async fn async_cancellation_returns_aborted_by_user() {
        let timeout = Duration::from_secs(30);
        let cancellation_token = CancellationToken::new();
        cancellation_token.cancel();
        let started = StdInstant::now();

        let error = run_async_command(
            async_shell_command(wait_script()),
            "async cancellation test",
            ProcessOptions {
                deadline: TokioInstant::now() + timeout,
                timeout,
                termination: ProcessTermination::ProcessTree,
            },
            Some(&cancellation_token),
        )
        .await
        .expect_err("command should be cancelled");

        assert!(format!("{error:#}").contains("aborted by user"));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cancellation took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn child_only_command_preserves_stdout_and_stderr() {
        let timeout = Duration::from_secs(5);
        let output = run_blocking_command(
            blocking_shell_command(output_script()),
            "child-only output test",
            ProcessOptions {
                deadline: StdInstant::now() + timeout,
                timeout,
                termination: ProcessTermination::ChildOnly,
            },
        )
        .expect("command should succeed");

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(STDOUT_MARKER));
        assert!(String::from_utf8_lossy(&output.stderr).contains(STDERR_MARKER));
    }

    #[tokio::test]
    async fn async_process_tree_command_preserves_stdout_and_stderr() {
        let timeout = Duration::from_secs(5);
        let output = run_async_command(
            async_shell_command(output_script()),
            "async process-tree output test",
            ProcessOptions {
                deadline: TokioInstant::now() + timeout,
                timeout,
                termination: ProcessTermination::ProcessTree,
            },
            None,
        )
        .await
        .expect("command should succeed");

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(STDOUT_MARKER));
        assert!(String::from_utf8_lossy(&output.stderr).contains(STDERR_MARKER));
    }

    #[tokio::test]
    async fn async_timeout_waits_for_descendant_lock_release() {
        assert_async_tree_lock_released(false).await;
    }

    #[tokio::test]
    async fn async_cancellation_waits_for_descendant_lock_release() {
        assert_async_tree_lock_released(true).await;
    }

    async fn assert_async_tree_lock_released(cancel: bool) {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let lock_path = temp.path().join("descendant.lock");
        let ready_path = temp.path().join("ready.txt");
        let mut command = TokioCommand::new(crate::test_support::fixture_exe(temp.path()));
        command.env("FORGRA_FIXTURE_CHILD_MODE", "bounded-lock-parent");
        command.env("FORGRA_BOUNDED_LOCK_PATH", &lock_path);
        command.env("FORGRA_BOUNDED_LOCK_READY", &ready_path);
        let label = "async descendant lock test";
        let termination = ProcessTermination::ProcessTree;
        configure_async_command(&mut command, termination);
        let child = command.spawn().expect("spawn lock parent");
        let tree = AsyncProcessTree::attach(&child, label, termination);
        tokio::time::timeout(Duration::from_secs(30), async {
            while !ready_path.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("descendant should acquire lock");

        let token = CancellationToken::new();
        let timeout = if cancel {
            Duration::from_secs(30)
        } else {
            Duration::ZERO
        };
        if cancel {
            token.cancel();
        }
        let error = wait_for_async_output(
            child,
            tree,
            label.to_owned(),
            ProcessOptions {
                deadline: TokioInstant::now() + timeout,
                timeout,
                termination,
            },
            Some(&token),
        )
        .await
        .expect_err("command should terminate");
        if cancel {
            assert!(error.to_string().contains("aborted by user"), "{error:#}");
        } else {
            assert!(error.is::<BoundedProcessTimeout>(), "{error:#}");
        }

        assert_descendant_lock_released(&lock_path);
    }

    #[cfg(windows)]
    fn assert_descendant_lock_released(lock_path: &std::path::Path) {
        use std::os::windows::fs::OpenOptionsExt;

        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(lock_path)
            .expect("descendant lock should be released before bounded command returns");
    }

    #[cfg(unix)]
    fn assert_descendant_lock_released(lock_path: &std::path::Path) {
        std::fs::File::open(lock_path)
            .expect("open descendant lock")
            .try_lock()
            .expect("descendant lock should be released before bounded command returns");
    }

    #[test]
    fn blocking_process_tree_termination_kills_descendants() {
        let temp = crate::test_support::TestTempDir::new().expect("temp dir");
        let ready_path = temp.path().join("ready.txt");
        let marker_path = temp.path().join("descendant-alive.txt");
        let mut command = fixture_parent_command(temp.path());
        command.env("FORGRA_BOUNDED_PROCESS_READY", &ready_path);
        command.env("FORGRA_BOUNDED_PROCESS_MARKER", &marker_path);
        let label = "blocking process tree test";
        let termination = ProcessTermination::ProcessTree;
        configure_blocking_command(&mut command, termination, Stdio::null());
        let mut child = command.spawn().expect("spawn parent helper");
        let tree = BlockingProcessTree::attach(&child, label, termination);
        // The descendant inherits stdout. Its write handle keeps the pipe open while it lives.
        let stdout = spawn_blocking_reader(child.stdout.take().unwrap(), None);
        wait_for_path(&ready_path);

        let error = wait_for_blocking_output(
            child,
            tree,
            label.to_owned(),
            ProcessOptions {
                deadline: StdInstant::now(),
                timeout: Duration::ZERO,
                termination,
            },
        )
        .expect_err("parent helper should time out");
        error
            .downcast::<BoundedProcessTimeout>()
            .expect("error should be a bounded process timeout");

        stdout
            .recv_timeout(Duration::from_secs(5))
            .expect("descendant kept stdout open after process-tree termination")
            .expect("read helper stdout");
    }

    #[tokio::test]
    async fn async_process_tree_cancellation_kills_descendants() {
        let temp = crate::test_support::TestTempDir::new().expect("temp dir");
        let ready_path = temp.path().join("ready.txt");
        let marker_path = temp.path().join("descendant-alive.txt");
        let mut command = TokioCommand::new(crate::test_support::fixture_exe(temp.path()));
        command.env("FORGRA_FIXTURE_CHILD_MODE", "bounded-parent");
        command.env("FORGRA_BOUNDED_PROCESS_READY", &ready_path);
        command.env("FORGRA_BOUNDED_PROCESS_MARKER", &marker_path);
        command.env("FORGRA_BOUNDED_PROCESS_DELAY_MS", "1000");
        let cancellation_token = CancellationToken::new();
        let task_token = cancellation_token.clone();
        let timeout = Duration::from_secs(30);
        let task = tokio::spawn(async move {
            run_async_command(
                command,
                "async process tree test",
                ProcessOptions {
                    deadline: TokioInstant::now() + timeout,
                    timeout,
                    termination: ProcessTermination::ProcessTree,
                },
                Some(&task_token),
            )
            .await
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while !ready_path.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("parent helper should start descendant");
        cancellation_token.cancel();
        let error = task
            .await
            .expect("bounded command task should join")
            .expect_err("parent helper should be cancelled");
        assert!(format!("{error:#}").contains("aborted by user"));

        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(
            !marker_path.exists(),
            "descendant survived async process-tree termination"
        );
    }

    #[test]
    fn normal_root_exit_terminates_surviving_descendants() {
        let temp = crate::test_support::TestTempDir::new().expect("temp dir");
        let ready_path = temp.path().join("ready.txt");
        let marker_path = temp.path().join("descendant-alive.txt");
        let timeout = Duration::from_secs(5);
        let mut command = fixture_parent_command(temp.path());
        command.env("FORGRA_BOUNDED_PROCESS_READY", &ready_path);
        command.env("FORGRA_BOUNDED_PROCESS_MARKER", &marker_path);
        command.env("FORGRA_BOUNDED_PROCESS_DELAY_MS", "1000");
        command.env("FORGRA_BOUNDED_PROCESS_PARENT_EXIT", "1");

        let output = run_blocking_command(
            command,
            "normal root exit process tree test",
            ProcessOptions {
                deadline: StdInstant::now() + timeout,
                timeout,
                termination: ProcessTermination::ProcessTree,
            },
        )
        .expect("parent helper should exit normally");
        assert!(output.status.success());
        assert!(
            ready_path.exists(),
            "parent helper did not start descendant"
        );

        thread::sleep(Duration::from_millis(1500));
        assert!(
            !marker_path.exists(),
            "descendant survived normal root exit"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dropping_process_tree_owner_terminates_group() {
        let temp = crate::test_support::TestTempDir::new().expect("temp dir");
        let ready_path = temp.path().join("ready.txt");
        let marker_path = temp.path().join("descendant-alive.txt");
        let mut command = fixture_parent_command(temp.path());
        command.env("FORGRA_BOUNDED_PROCESS_READY", &ready_path);
        command.env("FORGRA_BOUNDED_PROCESS_MARKER", &marker_path);
        command.env("FORGRA_BOUNDED_PROCESS_DELAY_MS", "1000");
        configure_blocking_process_group(&mut command, ProcessTermination::ProcessTree);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn().expect("spawn parent helper");
        let process_tree = BlockingProcessTree::attach(
            &child,
            "process tree drop test",
            ProcessTermination::ProcessTree,
        );
        wait_for_path(&ready_path);

        drop(process_tree);
        child.wait().expect("wait for terminated parent");
        thread::sleep(Duration::from_millis(1500));
        assert!(
            !marker_path.exists(),
            "descendant survived process-tree owner drop"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_termination_after_root_exit_is_idempotent() {
        let mut tree = ProcessTreeCore {
            job: Some(WindowsProcessJob::create_kill_on_close().expect("create job")),
        };
        tree.root_exited().expect("close job after root exit");

        for _ in 0..2 {
            tree.terminate("Windows job cleanup test", || {
                panic!("closed job must not fall back to child termination")
            })
            .expect("terminate after root exit");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_assigns_raw_process_handle() {
        use std::os::windows::io::AsRawHandle;

        let mut child = StdCommand::new("cmd")
            .args(["/C", "timeout", "/T", "30", "/NOBREAK", ">NUL"])
            .spawn()
            .expect("spawn test child");
        let job = WindowsProcessJob::create_kill_on_close().expect("create job");
        let assign_result = job.assign_raw_handle(child.as_raw_handle());
        if let Err(error) = assign_result {
            let _ = child.kill();
            let _ = child.wait();
            panic!("assign raw process handle to job: {error}");
        }

        job.terminate().expect("terminate job");
        let _ = child.wait();
    }

    #[test]
    fn interactive_exchange_timeout() {
        let result = run_interactive(
            blocking_shell_command(wait_script()),
            "blocked batch",
            Duration::from_millis(150),
            |_, mut out| {
                let mut data = Vec::new();
                out.read_to_end(&mut data)?;
                Ok(data)
            },
        );
        assert!(result.unwrap_err().is::<BoundedProcessTimeout>());
    }

    fn bounded_input_options(timeout: Duration) -> ProcessOptions<StdInstant> {
        ProcessOptions {
            deadline: StdInstant::now() + timeout,
            timeout,
            termination: ProcessTermination::ProcessTree,
        }
    }

    fn fake_gh_bounded_command(
        script: serde_json::Value,
    ) -> (
        crate::test_support::TestTempDir,
        std::path::PathBuf,
        StdCommand,
    ) {
        let (temp, exe) = crate::test_support::gh_fixture().unwrap();
        std::fs::write(
            crate::test_support::gh_script_path(&exe),
            serde_json::to_string_pretty(&script).unwrap(),
        )
        .unwrap();
        let command = StdCommand::new(&exe);
        (temp, exe, command)
    }

    #[test]
    fn input_pipes_stdin_bytes_to_child() {
        let (_temp, exe, command) = fake_gh_bounded_command(serde_json::json!({
            "responses": [{"status": 0, "stdout": "ok", "stderr": ""}]
        }));

        let output = run_blocking_command_with_input(
            command,
            "stdin pipe test",
            bounded_input_options(Duration::from_secs(5)),
            Some(b"hello bounded stdin"),
            OutputLimits {
                max_stdout_bytes: 1024 * 1024,
                max_stderr_bytes: 8 * 1024,
            },
        )
        .expect("command should succeed");

        assert!(output.status.success());
        assert_eq!(output.stdout, b"ok");
        let requests = std::fs::read_to_string(crate::test_support::gh_requests_path(&exe))
            .expect("fake child should record its invocation");
        let request: serde_json::Value =
            serde_json::from_str(requests.lines().next().unwrap()).unwrap();
        assert_eq!(request["stdin"], serde_json::json!("hello bounded stdin"));
    }

    #[test]
    fn input_early_child_exit_ignores_broken_pipe() {
        let output = run_blocking_command_with_input(
            blocking_shell_command(output_script()),
            "early exit stdin test",
            bounded_input_options(Duration::from_secs(5)),
            Some(&vec![b'x'; 2 * 1024 * 1024]),
            OutputLimits {
                max_stdout_bytes: 1024 * 1024,
                max_stderr_bytes: 8 * 1024,
            },
        )
        .expect("early child exit should not fail stdin writing");

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(STDOUT_MARKER));
    }

    #[test]
    fn input_stdout_limit_is_an_error() {
        let (_temp, _exe, command) = fake_gh_bounded_command(serde_json::json!({
            "responses": [{
                "status": 0,
                "stdout": "x".repeat(10_000),
                "stderr": "",
            }]
        }));

        let error = run_blocking_command_with_input(
            command,
            "stdout limit test",
            bounded_input_options(Duration::from_secs(5)),
            None,
            OutputLimits {
                max_stdout_bytes: 1024,
                max_stderr_bytes: 8 * 1024,
            },
        )
        .expect_err("oversized stdout should fail");

        let message = format!("{error:#}");
        assert!(message.contains("exceeded 1024 byte limit"), "{message}");
    }

    #[test]
    fn input_stderr_is_truncated_without_blocking() {
        let (_temp, _exe, command) = fake_gh_bounded_command(serde_json::json!({
            "responses": [{
                "status": 0,
                "stdout": "done",
                "stderr": "y".repeat(10_000),
            }]
        }));

        let output = run_blocking_command_with_input(
            command,
            "stderr truncation test",
            bounded_input_options(Duration::from_secs(5)),
            None,
            OutputLimits {
                max_stdout_bytes: 1024 * 1024,
                max_stderr_bytes: 1024,
            },
        )
        .expect("command should succeed despite oversized stderr");

        assert!(output.status.success());
        assert_eq!(output.stdout, b"done");
        assert_eq!(output.stderr.len(), 1024);
        assert!(output.stderr_truncated);
    }

    #[test]
    fn input_timeout_terminates_child() {
        let error = run_blocking_command_with_input(
            blocking_shell_command(wait_script()),
            "bounded input timeout test",
            bounded_input_options(Duration::from_millis(200)),
            None,
            OutputLimits {
                max_stdout_bytes: 1024,
                max_stderr_bytes: 1024,
            },
        )
        .expect_err("command should time out");

        assert!(error.is::<BoundedProcessTimeout>(), "error was {error:#}");
    }

    fn blocking_shell_command(script: &str) -> StdCommand {
        let mut command = StdCommand::new(shell_program());
        command.args(shell_args(script));
        command
    }

    fn async_shell_command(script: &str) -> TokioCommand {
        let mut command = TokioCommand::new(shell_program());
        command.args(shell_args(script));
        command
    }

    fn wait_for_path(path: &std::path::Path) {
        let deadline = StdInstant::now() + Duration::from_secs(15);
        while !path.exists() {
            assert!(
                StdInstant::now() < deadline,
                "timed out waiting for {}",
                path.display()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    fn shell_program() -> &'static str {
        "cmd"
    }

    #[cfg(windows)]
    fn shell_args(script: &str) -> Vec<&str> {
        vec!["/D", "/C", script]
    }

    #[cfg(not(windows))]
    fn shell_program() -> &'static str {
        "sh"
    }

    #[cfg(not(windows))]
    fn shell_args(script: &str) -> Vec<&str> {
        vec!["-c", script]
    }

    #[cfg(windows)]
    fn output_then_wait_script() -> &'static str {
        "echo forgra-bounded-stdout& echo forgra-bounded-stderr 1>&2& ping -n 30 127.0.0.1 >NUL"
    }

    #[cfg(not(windows))]
    fn output_then_wait_script() -> &'static str {
        "printf 'forgra-bounded-stdout\\n'; printf 'forgra-bounded-stderr\\n' >&2; sleep 30"
    }

    #[cfg(windows)]
    fn output_script() -> &'static str {
        "echo forgra-bounded-stdout& echo forgra-bounded-stderr 1>&2"
    }

    #[cfg(not(windows))]
    fn output_script() -> &'static str {
        "printf 'forgra-bounded-stdout\\n'; printf 'forgra-bounded-stderr\\n' >&2"
    }

    #[cfg(windows)]
    fn wait_script() -> &'static str {
        "ping -n 30 127.0.0.1 >NUL"
    }

    #[cfg(not(windows))]
    fn wait_script() -> &'static str {
        "sleep 30"
    }

    fn fixture_parent_command(dir: &std::path::Path) -> StdCommand {
        let mut command = StdCommand::new(crate::test_support::fixture_exe(dir));
        command.env("FORGRA_FIXTURE_CHILD_MODE", "bounded-parent");
        command
    }
}
