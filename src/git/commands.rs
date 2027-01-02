use std::ffi::OsStr;
use std::future::Future;
use std::process::{Command, Output, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use camino::Utf8Path;

use crate::bounded_process::{
    LOCAL_GIT_TIMEOUT, ProcessOptions, ProcessTermination, REMOTE_GIT_TIMEOUT,
    run_blocking_command_with_stdin,
};

#[derive(Debug, Clone, Copy)]
struct GitExecutionContext {
    terminal_prompt: bool,
}

tokio::task_local! {
    static GIT_EXECUTION_CONTEXT: GitExecutionContext;
}

pub(crate) async fn with_queue_git_context<F>(future: F) -> F::Output
where
    F: Future,
{
    GIT_EXECUTION_CONTEXT
        .scope(
            GitExecutionContext {
                terminal_prompt: false,
            },
            future,
        )
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct GitCommandOutput {
    pub(crate) status_code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) success: bool,
}

impl GitCommandOutput {
    fn from_output(output: Output) -> Self {
        Self {
            status_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            success: output.status.success(),
        }
    }

    fn status_label(&self) -> String {
        self.status_code
            .map_or_else(|| "unknown".to_owned(), |code| code.to_string())
    }
}

pub(crate) fn run_git_at<const N: usize>(cwd: &Utf8Path, args: [&str; N]) -> Result<String> {
    let output = checked_git_output(cwd, args)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn run_git_at_with_index<I, S>(
    cwd: &Utf8Path,
    args: I,
    index_path: &Utf8Path,
) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = checked_git_output_with_index(cwd, args, index_path)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn run_git_bytes_at<const N: usize>(cwd: &Utf8Path, args: [&str; N]) -> Result<Vec<u8>> {
    Ok(checked_git_output(cwd, args)?.stdout)
}

pub(super) fn run_git_bytes_at_with_index<I, S>(
    cwd: &Utf8Path,
    args: I,
    index_path: &Utf8Path,
) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(checked_git_output_with_index(cwd, args, index_path)?.stdout)
}

pub(crate) fn run_git_raw_at<I, S>(cwd: &Utf8Path, args: I) -> Result<GitCommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_git_raw_with_env_at(cwd, args, std::iter::empty::<(&str, &str)>())
}

pub(crate) fn run_git_raw_with_env_at<I, S, E, K, V>(
    cwd: &Utf8Path,
    args: I,
    envs: E,
) -> Result<GitCommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
    E: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let args = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect::<Vec<_>>();
    let mut command = git_command(cwd);
    command.envs(envs);
    command.args(&args);
    run_git_command(command, &args).map(GitCommandOutput::from_output)
}

pub(crate) fn run_git_checked_at<I, S>(cwd: &Utf8Path, args: I) -> Result<GitCommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    ensure_git_command_success(run_git_raw_at(cwd, args)?)
}

fn ensure_git_command_success(output: GitCommandOutput) -> Result<GitCommandOutput> {
    if !output.success {
        bail!(
            "git failed with status {}: {}",
            output.status_label(),
            output.stderr.trim()
        );
    }
    Ok(output)
}

fn ensure_output_success(output: Output) -> Result<Output> {
    if !output.status.success() {
        bail!(
            "git failed with status {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output)
}

fn checked_git_output<const N: usize>(cwd: &Utf8Path, args: [&str; N]) -> Result<Output> {
    ensure_output_success(git_output(cwd, args)?)
}

pub(super) fn checked_git_output_with_index<I, S>(
    cwd: &Utf8Path,
    args: I,
    index_path: &Utf8Path,
) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect::<Vec<_>>();
    let mut command = git_command(cwd);
    command.env("GIT_INDEX_FILE", git_env_path(index_path).as_ref());
    command.args(&args);
    ensure_output_success(run_git_command(command, &args)?)
}

pub(super) fn git_env_path(path: &Utf8Path) -> std::borrow::Cow<'_, str> {
    let raw = path.as_str();
    #[cfg(windows)]
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        return std::borrow::Cow::Owned(format!(r"\\{stripped}"));
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        return std::borrow::Cow::Borrowed(stripped);
    }
    std::borrow::Cow::Borrowed(raw)
}

pub(super) fn git_output<const N: usize>(cwd: &Utf8Path, args: [&str; N]) -> Result<Output> {
    git_output_with_args(cwd, args)
}

fn git_output_with_args<I, S>(cwd: &Utf8Path, args: I) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect::<Vec<_>>();
    let mut command = git_command(cwd);
    command.args(&args);
    run_git_command(command, &args)
}

pub(super) fn git_with_input_file<const N: usize>(
    cwd: &Utf8Path,
    args: [&str; N],
    input: std::fs::File,
    index: Option<&Utf8Path>,
) -> Result<()> {
    let mut command = git_command(cwd);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", git_env_path(index).as_ref());
    }
    command.args(args);
    let args = args.map(std::ffi::OsString::from);
    ensure_output_success(run_git_command_with_stdin(command, &args, input.into())?)?;
    Ok(())
}

fn run_git_command(command: Command, args: &[std::ffi::OsString]) -> Result<Output> {
    run_git_command_with_stdin(command, args, Stdio::null())
}

fn run_git_command_with_stdin(
    mut command: Command,
    args: &[std::ffi::OsString],
    stdin: Stdio,
) -> Result<Output> {
    super::context::note_git_spawn_args(args);
    if active_git_execution_context().is_none() {
        return command.stdin(stdin).output().with_context(|| "running git");
    }
    let timeout = queue_git_timeout(args);
    run_blocking_command_with_stdin(
        command,
        git_command_label(args),
        ProcessOptions {
            deadline: Instant::now() + timeout,
            timeout,
            termination: ProcessTermination::ChildOnly,
        },
        stdin,
    )
    .with_context(|| "running git in queue context")
}

pub(crate) fn git_command(cwd: &Utf8Path) -> Command {
    #[cfg(test)]
    crate::tui::guarded_fs::check();
    super::context::note_git_spawn();
    git_command_for_platform(cwd, cfg!(windows))
}

fn git_command_for_platform(cwd: &Utf8Path, windows: bool) -> Command {
    let mut command = Command::new("git");
    if windows {
        command.args(["-c", "core.longPaths=true"]);
    }
    command.arg("-C").arg(cwd.as_str());
    #[cfg(test)]
    {
        command.env(
            "GIT_CEILING_DIRECTORIES",
            crate::test_support::git_ceiling_directories_value(),
        );
    }
    let background = super::context::active_git_intent()
        == Some(super::context::GitInvocationIntent::BackgroundInspection);
    if background {
        command.arg("--no-optional-locks");
        command.envs(super::context::background_inspection_env());
    } else if active_git_execution_context().is_some_and(|context| !context.terminal_prompt) {
        command.env("GIT_TERMINAL_PROMPT", "0");
    }
    command
}

fn active_git_execution_context() -> Option<GitExecutionContext> {
    GIT_EXECUTION_CONTEXT.try_with(|context| *context).ok()
}

fn queue_git_timeout(args: &[std::ffi::OsString]) -> std::time::Duration {
    match args.first().and_then(|arg| arg.to_str()) {
        Some("fetch" | "push" | "pull" | "clone" | "ls-remote") => REMOTE_GIT_TIMEOUT,
        _ => LOCAL_GIT_TIMEOUT,
    }
}

fn git_command_label(args: &[std::ffi::OsString]) -> String {
    let args = args
        .iter()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    if args.is_empty() {
        "git".to_owned()
    } else {
        format!("git {args}")
    }
}

pub(crate) fn run_git_status_at<const N: usize>(cwd: &Utf8Path, args: [&str; N]) -> Result<()> {
    run_git_at(cwd, args).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_command_long_paths_override_is_windows_only() {
        let cwd = Utf8Path::new("repository");

        let windows_args = git_command_for_platform(cwd, true)
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            windows_args,
            ["-c", "core.longPaths=true", "-C", cwd.as_str()]
        );

        let non_windows_args = git_command_for_platform(cwd, false)
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(non_windows_args, ["-C", cwd.as_str()]);
    }
}
