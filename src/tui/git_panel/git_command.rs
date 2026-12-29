use super::*;

pub(in crate::tui) const TUI_GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

pub(in crate::tui) fn run_tui_git_at<I, S>(cwd: &Utf8Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = run_tui_git_raw_bytes_checked_at(cwd, args)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(in crate::tui) fn run_tui_git_checked_at<I, S>(
    cwd: &Utf8Path,
    args: I,
) -> Result<crate::git::GitCommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = run_tui_git_raw_at(cwd, args)?;
    if !output.success {
        bail!(
            "git failed with status {}: {}",
            output
                .status_code
                .map_or_else(|| "unknown".to_owned(), |code| code.to_string()),
            output.stderr.trim()
        );
    }
    Ok(output)
}

pub(in crate::tui) fn run_tui_git_bytes_at<I, S>(cwd: &Utf8Path, args: I) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Ok(run_tui_git_raw_bytes_checked_at(cwd, args)?.stdout)
}

struct TuiGitBytesOutput {
    status_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
    success: bool,
}

fn run_tui_git_raw_bytes_checked_at<I, S>(cwd: &Utf8Path, args: I) -> Result<TuiGitBytesOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = run_tui_git_raw_bytes_at(cwd, args)?;
    if !output.success {
        bail!(
            "git failed with status {}: {}",
            output
                .status_code
                .map_or_else(|| "unknown".to_owned(), |code| code.to_string()),
            output.stderr.trim()
        );
    }
    Ok(output)
}

pub(in crate::tui) fn run_tui_git_raw_at<I, S>(
    cwd: &Utf8Path,
    args: I,
) -> Result<crate::git::GitCommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = run_tui_git_raw_bytes_at(cwd, args)?;
    Ok(crate::git::GitCommandOutput {
        status_code: output.status_code,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: output.stderr,
        success: output.success,
    })
}

fn run_tui_git_raw_bytes_at<I, S>(cwd: &Utf8Path, args: I) -> Result<TuiGitBytesOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let args = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect::<Vec<_>>();
    use crate::bounded_process::{ProcessOptions, ProcessTermination, run_blocking_command};
    let mut command = crate::git::git_command(cwd);
    command.args(&args);
    crate::git::note_git_spawn_args(&args);
    let output = run_blocking_command(
        command,
        "git command",
        ProcessOptions {
            deadline: Instant::now() + TUI_GIT_COMMAND_TIMEOUT,
            timeout: TUI_GIT_COMMAND_TIMEOUT,
            termination: ProcessTermination::ProcessTree,
        },
    )?;
    Ok(TuiGitBytesOutput {
        status_code: output.status.code(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        success: output.status.success(),
    })
}
