use super::*;

const TUI_GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const TUI_GIT_COMMAND_POLL_INTERVAL: Duration = Duration::from_millis(25);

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
    let mut child = std::process::Command::new("git")
        .arg("-C")
        .arg(cwd.as_str())
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| "running git")?;
    let started_at = Instant::now();
    loop {
        if child
            .try_wait()
            .with_context(|| "checking git command status")?
            .is_some()
        {
            let output = child
                .wait_with_output()
                .with_context(|| "waiting for git command output")?;
            return Ok(TuiGitBytesOutput {
                status_code: output.status.code(),
                stdout: output.stdout,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                success: output.status.success(),
            });
        }
        if started_at.elapsed() >= TUI_GIT_COMMAND_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            let args_text = args
                .iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ");
            bail!(
                "git command timed out after {}s: git -C {} {}",
                TUI_GIT_COMMAND_TIMEOUT.as_secs(),
                cwd,
                args_text
            );
        }
        std::thread::sleep(TUI_GIT_COMMAND_POLL_INTERVAL);
    }
}
