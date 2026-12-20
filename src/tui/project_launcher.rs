use super::*;

pub(in crate::tui) trait ProjectLauncher: Send + Sync {
    fn launch(&self, project_dir: &Utf8Path) -> Result<()>;
}

#[cfg_attr(test, allow(dead_code))]
#[derive(Debug, Default)]
pub(in crate::tui) struct RealProjectLauncher {
    executable: Option<PathBuf>,
}

impl RealProjectLauncher {
    #[cfg(test)]
    pub(in crate::tui) fn with_executable(executable: PathBuf) -> Self {
        Self {
            executable: Some(executable),
        }
    }
}

#[cfg(test)]
#[derive(Debug, Default)]
pub(in crate::tui) struct TestDisabledProjectLauncher;

#[cfg(test)]
impl ProjectLauncher for TestDisabledProjectLauncher {
    fn launch(&self, _project_dir: &Utf8Path) -> Result<()> {
        bail!("project launching is disabled in tests")
    }
}

impl ProjectLauncher for RealProjectLauncher {
    fn launch(&self, project_dir: &Utf8Path) -> Result<()> {
        let executable = match &self.executable {
            Some(executable) => executable.clone(),
            None => std::env::current_exe().context("resolving current Forgra executable")?,
        };
        launch_in_new_terminal(&executable, project_dir)
    }
}

#[cfg_attr(test, allow(dead_code))]
fn launch_in_new_terminal(executable: &Path, project_dir: &Utf8Path) -> Result<()> {
    #[cfg(windows)]
    {
        spawn_windows_new_console(executable, project_dir)
    }
    #[cfg(target_os = "macos")]
    {
        spawn_macos_terminal(executable, project_dir)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        spawn_linux_terminal(executable, project_dir)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (executable, project_dir);
        bail!("opening a new terminal window is not supported on this platform")
    }
}

#[cfg(any(windows, test))]
pub(in crate::tui) const WINDOWS_CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct WindowsLaunchPlan {
    pub(in crate::tui) executable: PathBuf,
    pub(in crate::tui) args: Vec<String>,
    pub(in crate::tui) current_dir: PathBuf,
    pub(in crate::tui) creation_flags: u32,
}

#[cfg(any(windows, test))]
pub(in crate::tui) fn windows_launch_plan(
    executable: &Path,
    project_dir: &Utf8Path,
) -> WindowsLaunchPlan {
    WindowsLaunchPlan {
        executable: executable.to_path_buf(),
        args: vec!["tui".to_owned()],
        current_dir: project_dir.as_std_path().to_path_buf(),
        creation_flags: WINDOWS_CREATE_NEW_CONSOLE,
    }
}

#[cfg(any(windows, test))]
pub(in crate::tui) fn windows_command_line(plan: &WindowsLaunchPlan) -> String {
    // Paths cannot contain double quotes on Windows. Keep the executable and
    // explicit arguments separate; no shell interprets this command line.
    let mut line = format!("\"{}\"", plan.executable.display());
    for arg in &plan.args {
        line.push(' ');
        line.push_str(arg);
    }
    line
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn spawn_windows_new_console(executable: &Path, project_dir: &Utf8Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
    };

    fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let plan = windows_launch_plan(executable, project_dir);
    let application = wide(plan.executable.as_os_str());
    let command_line = windows_command_line(&plan);
    let mut command_line = wide(std::ffi::OsStr::new(&command_line));
    let current_dir = wide(plan.current_dir.as_os_str());
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    // Passing no STARTF_USESTDHANDLES handles lets Windows attach the new
    // process's standard handles to the new console instead of the parent's.
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            plan.creation_flags,
            std::ptr::null(),
            current_dir.as_ptr(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(anyhow!(
            "creating a new console for {} in {}: {}",
            executable.display(),
            project_dir,
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: CreateProcessW filled both handles above; closing them does not
    // wait for or terminate the new process.
    unsafe {
        CloseHandle(process.hProcess);
        CloseHandle(process.hThread);
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct MacTerminalPlan {
    pub(in crate::tui) program: &'static str,
    pub(in crate::tui) args: Vec<String>,
    pub(in crate::tui) shell_command: String,
}

#[cfg(any(target_os = "macos", test))]
pub(in crate::tui) fn posix_shell_quote(value: &str) -> String {
    let mut quoted = String::from("'");
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

#[cfg(any(target_os = "macos", test))]
pub(in crate::tui) fn apple_script_string_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(any(target_os = "macos", test))]
pub(in crate::tui) fn mac_terminal_plan(
    executable: &Path,
    project_dir: &Utf8Path,
) -> MacTerminalPlan {
    let shell_command = format!(
        "cd {} && {} tui",
        posix_shell_quote(project_dir.as_str()),
        posix_shell_quote(&executable.to_string_lossy())
    );
    let script = format!(
        "tell application \"Terminal\"\ndo script \"{}\"\nactivate\nend tell",
        apple_script_string_escape(&shell_command)
    );
    MacTerminalPlan {
        program: "/usr/bin/osascript",
        args: vec!["-e".to_owned(), script],
        shell_command,
    }
}

#[cfg(target_os = "macos")]
fn spawn_macos_terminal(executable: &Path, project_dir: &Utf8Path) -> Result<()> {
    let plan = mac_terminal_plan(executable, project_dir);
    let mut command = std::process::Command::new(plan.program);
    command.args(plan.args);
    run_mac_launch(command, MacLaunch::Terminal, MAC_LAUNCH_TIMEOUT)
}

#[cfg(target_os = "macos")]
pub(super) const MAC_LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(any(
    target_os = "macos",
    all(test, any(unix, feature = "tui-harness-tests"))
))]
pub(super) enum MacLaunch {
    Terminal,
    Finder,
}

const TERMINAL_HELP: &str = "Check Automation for Terminal.";
const FINDER_HELP: &str = "Check Files and Folders.";

pub(super) fn is_mac_launch_error(message: &str) -> bool {
    message.starts_with(TERMINAL_HELP) || message.starts_with(FINDER_HELP)
}

#[cfg(any(
    target_os = "macos",
    all(test, any(unix, feature = "tui-harness-tests"))
))]
pub(super) fn run_mac_launch(
    command: std::process::Command,
    launch: MacLaunch,
    timeout: Duration,
) -> Result<()> {
    use crate::bounded_process::{ProcessOptions, ProcessTermination, run_blocking_command};

    let (label, help) = match launch {
        MacLaunch::Terminal => ("Terminal (osascript)", TERMINAL_HELP),
        MacLaunch::Finder => ("Finder (open)", FINDER_HELP),
    };
    let settings = "See System Settings > Privacy & Security.";
    let output = run_blocking_command(
        command,
        label,
        ProcessOptions {
            deadline: Instant::now() + timeout,
            timeout,
            termination: ProcessTermination::ProcessTree,
        },
    )
    .map_err(|error| anyhow!("{help} {error:#}. {settings}"))?;
    if !output.status.success() {
        let detail = crate::log_redaction::redact_secrets(&String::from_utf8_lossy(&output.stderr));
        bail!(
            "{help} {label} failed ({}). {settings} {}",
            output.status,
            detail.trim()
        );
    }
    Ok(())
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct LinuxTerminalPlan {
    pub(in crate::tui) launcher: &'static str,
    pub(in crate::tui) args: Vec<String>,
    pub(in crate::tui) current_dir: PathBuf,
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(in crate::tui) fn linux_terminal_plan(
    launcher: &'static str,
    executable: &Path,
    project_dir: &Utf8Path,
) -> Result<LinuxTerminalPlan> {
    let executable = executable
        .to_str()
        .ok_or_else(|| anyhow!("executable path is not valid UTF-8"))?
        .to_owned();
    let args = match launcher {
        "xdg-terminal-exec" => vec![executable, "tui".to_owned()],
        "x-terminal-emulator" => vec!["-e".to_owned(), executable, "tui".to_owned()],
        other => bail!("unsupported terminal launcher: {other}"),
    };
    Ok(LinuxTerminalPlan {
        launcher,
        args,
        current_dir: project_dir.as_std_path().to_path_buf(),
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_linux_terminal(executable: &Path, project_dir: &Utf8Path) -> Result<()> {
    use std::process::{Command, Stdio};

    let mut tried = Vec::new();
    for candidate in ["xdg-terminal-exec", "x-terminal-emulator"] {
        let resolved = match which::which(candidate) {
            Ok(resolved) => resolved,
            Err(_) => {
                tried.push(format!("{candidate} (not found)"));
                continue;
            }
        };
        let plan = match linux_terminal_plan(candidate, executable, project_dir) {
            Ok(plan) => plan,
            Err(error) => {
                tried.push(format!("{candidate} ({error})"));
                continue;
            }
        };
        let mut command = Command::new(resolved);
        command
            .args(&plan.args)
            .current_dir(&plan.current_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match command.spawn() {
            Ok(child) => {
                drop(child);
                return Ok(());
            }
            Err(error) => tried.push(format!("{candidate} ({error})")),
        }
    }
    bail!(
        "could not open a new terminal; tried {}",
        if tried.is_empty() {
            "xdg-terminal-exec, x-terminal-emulator".to_owned()
        } else {
            tried.join(", ")
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_launcher_can_be_constructed_with_an_injected_executable() {
        let launcher = RealProjectLauncher::with_executable(PathBuf::from("forgra"));
        let _: &dyn ProjectLauncher = &launcher;
    }

    #[test]
    fn windows_plan_uses_explicit_tui_argument_new_console_and_project_cwd() {
        let plan = windows_launch_plan(
            Path::new(r"C:\Program Files\Forgra\forgra.exe"),
            Utf8Path::new(r"D:\Work\Other Project"),
        );
        assert_eq!(plan.args, vec!["tui".to_owned()]);
        assert_eq!(plan.current_dir, PathBuf::from(r"D:\Work\Other Project"));
        assert_eq!(
            plan.creation_flags & WINDOWS_CREATE_NEW_CONSOLE,
            WINDOWS_CREATE_NEW_CONSOLE
        );
        let command_line = windows_command_line(&plan);
        assert!(command_line.starts_with(r#""C:\Program Files\Forgra\forgra.exe""#));
        assert!(command_line.ends_with(" tui"));
        assert!(!command_line.contains("cmd"));
    }

    #[test]
    fn posix_quoting_preserves_spaces_and_shell_metacharacters() {
        assert_eq!(posix_shell_quote("plain"), "'plain'");
        assert_eq!(posix_shell_quote("two words"), "'two words'");
        assert_eq!(
            posix_shell_quote("it's $HOME; rm -rf & `echo`"),
            "'it'\\''s $HOME; rm -rf & `echo`'"
        );
        assert_eq!(posix_shell_quote(""), "''");
    }

    #[test]
    fn mac_plan_quotes_paths_and_uses_activate_without_shell_concatenation() {
        let executable = Path::new("/Applications/Forgra App/forgra");
        let project = Utf8Path::new("/Users/me/Repo 'One' $HOME; echo x");
        let plan = mac_terminal_plan(executable, project);
        assert_eq!(plan.program, "/usr/bin/osascript");
        assert_eq!(plan.args[0], "-e");
        assert_eq!(
            plan.shell_command,
            "cd '/Users/me/Repo '\\''One'\\'' $HOME; echo x' && '/Applications/Forgra App/forgra' tui"
        );
        let script = &plan.args[1];
        assert!(script.contains("tell application \"Terminal\""));
        assert!(script.contains("activate"));
        assert!(script.contains("do script"));
        assert!(script.ends_with("end tell"));
    }

    #[test]
    fn mac_plan_escapes_quotes_and_backslashes_in_applescript() {
        let plan = mac_terminal_plan(
            Path::new("/tmp/forgra"),
            Utf8Path::new("/tmp/\"quoted\"\\backslash"),
        );
        assert!(plan.shell_command.contains("'/tmp/\"quoted\"\\backslash'"));
        let script = &plan.args[1];
        assert!(script.contains("\\\"quoted\\\""));
        assert!(script.contains("\\\\backslash"));
    }

    #[test]
    #[cfg(unix)]
    fn mac_launch_checks_success_denial_and_timeout_without_a_desktop() {
        let shell = |script: &str| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]);
            command
        };
        let timeout = Duration::from_secs(3);
        for (launch, permission) in [
            (MacLaunch::Terminal, "Automation"),
            (MacLaunch::Finder, "Files and Folders"),
        ] {
            let error = run_mac_launch(shell("echo denied >&2; exit 7"), launch, timeout)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("denied") && error.contains(permission) && error.contains('7'),
                "{error}"
            );
        }
        run_mac_launch(shell("exit 0"), MacLaunch::Terminal, timeout).unwrap();
        run_mac_launch(shell("exit 0"), MacLaunch::Finder, timeout).unwrap();
        let error = run_mac_launch(
            shell("sleep 30"),
            MacLaunch::Terminal,
            Duration::from_secs(1),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("timed out") && error.contains("Automation"),
            "{error}"
        );
    }

    #[test]
    fn linux_plans_pass_program_and_args_separately_without_shell_text() {
        let executable = Path::new("/opt/Forgra Bin/forgra");
        let project = Utf8Path::new("/home/me/Repo; touch nope");
        let xdg = linux_terminal_plan("xdg-terminal-exec", executable, project).unwrap();
        assert_eq!(
            xdg.args,
            vec!["/opt/Forgra Bin/forgra".to_owned(), "tui".to_owned()]
        );
        assert_eq!(xdg.current_dir, project.as_std_path());
        assert!(!xdg.args.iter().any(|arg| arg.contains("sh -c")));

        let emulator = linux_terminal_plan("x-terminal-emulator", executable, project).unwrap();
        assert_eq!(
            emulator.args,
            vec![
                "-e".to_owned(),
                "/opt/Forgra Bin/forgra".to_owned(),
                "tui".to_owned()
            ]
        );
        assert_eq!(emulator.current_dir, project.as_std_path());
    }
}
