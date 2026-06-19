#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    windows_app::run()
}

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("profiler_tool uses WPR/WPA and is only supported on Windows")
}

#[cfg(windows)]
mod windows_app {
    use std::env;
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io::{self, Write as _};
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use anyhow::{Context, Result, anyhow, bail};
    use clap::Parser;
    use time::OffsetDateTime;
    use time::macros::format_description;
    use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    #[derive(Debug, Parser)]
    #[command(
        name = "profiler_tool",
        about = "Automate Windows WPR/WPA profiling flows for Forgra"
    )]
    struct Args {
        #[arg(long, value_name = "DIR", default_value = ".")]
        repo: PathBuf,
        #[arg(long, value_name = "DIR")]
        profile_dir: Option<PathBuf>,
        #[arg(long, value_name = "PATH")]
        forgra_bin: Option<PathBuf>,
        #[arg(long)]
        skip_build: bool,
        #[arg(long)]
        no_launch_tui: bool,
        #[arg(long)]
        no_export: bool,
        #[arg(long)]
        open_wpa: bool,
        #[arg(long)]
        no_elevate: bool,
        #[arg(
            long,
            help = "Run cargo nextest under WPR instead of launching the TUI"
        )]
        profile_tests: bool,
        #[arg(
            long = "test-arg",
            value_name = "ARG",
            requires = "profile_tests",
            help = "Extra argument passed to cargo nextest run; repeat for multiple args"
        )]
        test_args: Vec<String>,
        #[arg(
            long = "wpr-profile",
            value_name = "PROFILE",
            default_values = ["GeneralProfile.light", "CPU.light"],
            hide_default_value = true
        )]
        wpr_profiles: Vec<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, hide = true)]
        elevated_child: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ProfileMode {
        Tui,
        Tests,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ProfileSettings {
        trace_prefix: &'static str,
        default_description: &'static str,
        xperf_process_filter: Option<&'static str>,
    }

    impl ProfileMode {
        fn settings(self) -> ProfileSettings {
            match self {
                Self::Tui => ProfileSettings {
                    trace_prefix: "tui-latency",
                    default_description: "Forgra TUI manual latency repro",
                    xperf_process_filter: Some("forgra.exe"),
                },
                Self::Tests => ProfileSettings {
                    trace_prefix: "test-profile",
                    default_description: "Forgra test profiling run",
                    xperf_process_filter: None,
                },
            }
        }
    }

    pub(super) fn run() -> Result<()> {
        let args = Args::parse();
        let cwd = env::current_dir().context("resolve current directory")?;
        let repo = absolutize_from(&cwd, &args.repo)
            .canonicalize()
            .with_context(|| format!("resolve repo directory {}", args.repo.display()))?;
        let mode = if args.profile_tests {
            ProfileMode::Tests
        } else {
            ProfileMode::Tui
        };
        let settings = mode.settings();

        ensure_elevated(&args, &cwd)?;

        let profile_dir = args
            .profile_dir
            .as_ref()
            .map(|path| absolutize_from(&repo, path))
            .unwrap_or_else(|| repo.join(".forgra").join("profiles"));
        fs::create_dir_all(&profile_dir)
            .with_context(|| format!("create profile directory {}", profile_dir.display()))?;

        let forgra_bin = if mode == ProfileMode::Tui {
            let forgra_bin = args
                .forgra_bin
                .as_ref()
                .map(|path| absolutize_from(&repo, path))
                .unwrap_or_else(|| repo.join("target").join("release").join("forgra.exe"));

            if args.forgra_bin.is_some() {
                println!(
                    "Using provided Forgra binary {}; skipping release build.",
                    forgra_bin.display()
                );
            } else if args.skip_build {
                println!(
                    "Skipping release build; using existing {}.",
                    forgra_bin.display()
                );
            } else {
                build_release_forgra(&repo)?;
            }

            if !forgra_bin.exists() {
                bail!("Forgra binary does not exist: {}", forgra_bin.display());
            }

            Some(forgra_bin)
        } else {
            if args.skip_build {
                println!(
                    "Ignoring --skip-build in --profile-tests mode; cargo nextest owns the test build."
                );
            }
            if args.forgra_bin.is_some() {
                println!("Ignoring --forgra-bin in --profile-tests mode.");
            }
            if args.no_launch_tui {
                println!("Ignoring --no-launch-tui in --profile-tests mode.");
            }
            None
        };

        let wpr = find_required_tool("wpr.exe", &system_wpr_fallbacks())?;
        let stamp = timestamp_for_path()?;
        let trace_path = profile_dir.join(format!("{}-{stamp}.etl", settings.trace_prefix));
        let description = args
            .description
            .as_deref()
            .unwrap_or(settings.default_description);

        println!("Starting WPR capture:");
        println!("  profiles: {}", args.wpr_profiles.join(", "));
        println!("  output:   {}", trace_path.display());
        let mut session = WprSession::start(wpr, &args.wpr_profiles)?;

        let workload_result = match mode {
            ProfileMode::Tui => run_tui_workload(&args, &repo, forgra_bin.as_deref().unwrap()),
            ProfileMode::Tests => run_test_workload(&repo, &args.test_args),
        };

        if let Err(stop_error) = session.stop(&trace_path, description) {
            if let Err(workload_error) = workload_result {
                eprintln!("Workload failed before WPR stop failed: {workload_error:#}");
            }
            return Err(stop_error);
        }
        println!("Trace saved to {}", trace_path.display());

        if args.no_export {
            println!("Export skipped by --no-export.");
        } else {
            export_trace_artifacts(&trace_path, &profile_dir, &stamp, settings)?;
        }

        if args.open_wpa {
            open_trace_in_wpa(&trace_path)?;
        }

        if let Err(error) = workload_result {
            println!("Profiling workflow captured a trace, but the workload failed.");
            return Err(error);
        }

        println!("Profiling workflow complete.");
        Ok(())
    }

    fn ensure_elevated(args: &Args, launch_dir: &Path) -> Result<()> {
        if args.no_elevate || args.elevated_child || is_process_elevated() {
            return Ok(());
        }
        println!("WPR requires administrator rights. Requesting elevation...");
        relaunch_self_elevated(launch_dir)?;
        println!("Elevation request submitted; continuing in the elevated window.");
        std::process::exit(0);
    }

    fn is_process_elevated() -> bool {
        unsafe { IsUserAnAdmin() != 0 }
    }

    fn relaunch_self_elevated(launch_dir: &Path) -> Result<()> {
        let exe = env::current_exe().context("resolve current executable")?;
        let mut args = env::args_os().skip(1).collect::<Vec<_>>();
        if !args.iter().any(|arg| arg == "--elevated-child") {
            args.push(OsString::from("--elevated-child"));
        }
        let params = args
            .iter()
            .map(|arg| quote_windows_arg_os(arg.as_os_str()))
            .collect::<Vec<_>>()
            .join(" ");

        let verb = wide_null(OsStr::new("runas"));
        let exe_wide = wide_null(exe.as_os_str());
        let params_wide = wide_null(OsStr::new(&params));
        let launch_dir_wide = wide_null(launch_dir.as_os_str());
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                exe_wide.as_ptr(),
                params_wide.as_ptr(),
                launch_dir_wide.as_ptr(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if result <= 32 {
            bail!("administrator elevation request failed with ShellExecuteW code {result}");
        }
        Ok(())
    }

    fn build_release_forgra(repo: &Path) -> Result<()> {
        println!("Building release Forgra binary with source line tables...");
        let mut command = Command::new("cargo");
        command
            .current_dir(repo)
            .env("CARGO_PROFILE_RELEASE_DEBUG", "line-tables-only")
            .args(["build", "--release", "--bin", "forgra"]);
        run_required(&mut command, "cargo build --release --bin forgra")
    }

    fn run_tui_workload(args: &Args, repo: &Path, forgra_bin: &Path) -> Result<()> {
        if args.no_launch_tui {
            println!("TUI launch skipped; reproduce the lag in an already-running TUI.");
        } else {
            launch_tui_in_windows_terminal(repo, forgra_bin)?;
        }

        println!();
        println!("Reproduce the TUI lag now.");
        println!("After exiting the TUI, return here and press Enter to stop the WPR trace.");
        wait_for_enter()
    }

    fn run_test_workload(repo: &Path, extra_args: &[String]) -> Result<()> {
        println!("Running tests under WPR:");
        println!("  {}", test_command_label(extra_args));

        let mut command = Command::new("cargo");
        command
            .current_dir(repo)
            .arg("nextest")
            .arg("run")
            .args(extra_args);
        run_required(&mut command, "cargo nextest run")
    }

    fn test_command_label(extra_args: &[String]) -> String {
        ["cargo", "nextest", "run"]
            .into_iter()
            .map(ToOwned::to_owned)
            .chain(extra_args.iter().cloned())
            .map(|arg| quote_windows_arg(&arg))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn launch_tui_in_windows_terminal(repo: &Path, forgra_bin: &Path) -> Result<()> {
        let wt = find_required_tool("wt.exe", &[])?;
        let ps_command = format!("& {} tui", powershell_single_quoted(forgra_bin));
        println!("Launching visible TUI in Windows Terminal...");
        let mut command = Command::new(wt);
        command
            .current_dir(repo)
            .arg("-d")
            .arg(repo)
            .arg("powershell.exe")
            .arg("-NoExit")
            .arg("-Command")
            .arg(ps_command);
        let mut child = command.spawn().context("launch Windows Terminal TUI")?;
        let _ = child.wait();
        Ok(())
    }

    struct WprSession {
        wpr: PathBuf,
        active: bool,
    }

    impl WprSession {
        fn start(wpr: PathBuf, profiles: &[String]) -> Result<Self> {
            let mut command = Command::new(&wpr);
            for profile in profiles {
                command.arg("-start").arg(profile);
            }
            command.arg("-filemode");
            run_required(&mut command, "wpr start")?;
            Ok(Self { wpr, active: true })
        }

        fn stop(&mut self, trace_path: &Path, description: &str) -> Result<()> {
            let mut command = Command::new(&self.wpr);
            command.arg("-stop").arg(trace_path).arg(description);
            let result = run_required(&mut command, "wpr stop");
            if result.is_ok() {
                self.active = false;
            }
            result
        }
    }

    impl Drop for WprSession {
        fn drop(&mut self) {
            if !self.active {
                return;
            }
            let _ = Command::new(&self.wpr).arg("-cancel").status();
        }
    }

    fn export_trace_artifacts(
        trace_path: &Path,
        profile_dir: &Path,
        stamp: &str,
        settings: ProfileSettings,
    ) -> Result<()> {
        let wpt_dir = windows_performance_toolkit_dir();
        let export_dir = profile_dir.join(format!("export-{}-{stamp}", settings.trace_prefix));
        fs::create_dir_all(&export_dir)
            .with_context(|| format!("create export directory {}", export_dir.display()))?;

        if let Some(wpaexporter) =
            find_optional_tool("wpaexporter.exe", &[wpt_dir.join("wpaexporter.exe")])
        {
            let profile = wpt_dir.join("Catalog").join("AppLaunch.wpaProfile");
            if profile.exists() {
                let trace_input = wpa_compatible_path(trace_path);
                let profile_input = wpa_compatible_path(&profile);
                let export_output = wpa_compatible_path(&export_dir);
                let mut command = Command::new(wpaexporter);
                command
                    .arg("-i")
                    .arg(&trace_input)
                    .arg("-profile")
                    .arg(&profile_input)
                    .arg("-outputfolder")
                    .arg(&export_output)
                    .arg("-prefix")
                    .arg("forgra_")
                    .arg("-outputformat")
                    .arg("CSV");
                run_optional(&mut command, "wpaexporter AppLaunch CSV export")?;
            } else {
                println!(
                    "Skipping WPA CSV export; AppLaunch profile not found at {}.",
                    profile.display()
                );
            }
        } else {
            println!("Skipping WPA CSV export; wpaexporter.exe was not found.");
        }

        if let Some(xperf) = find_optional_tool("xperf.exe", &[wpt_dir.join("xperf.exe")]) {
            let profile_output = profile_dir.join(format!(
                "forgra-profile-{}-{stamp}.txt",
                settings.trace_prefix
            ));
            let mut profile_command = Command::new(&xperf);
            profile_command
                .arg("-i")
                .arg(trace_path)
                .arg("-o")
                .arg(&profile_output)
                .arg("-a")
                .arg("profile")
                .arg("-detail");
            run_optional(&mut profile_command, "xperf sampled CPU profile")?;

            let stack_output = profile_dir.join(format!(
                "forgra-stack-{}-{stamp}.html",
                settings.trace_prefix
            ));
            let mut stack_command = Command::new(xperf);
            stack_command
                .arg("-i")
                .arg(trace_path)
                .arg("-o")
                .arg(&stack_output)
                .arg("-a")
                .arg("stack");
            if let Some(process) = settings.xperf_process_filter {
                stack_command.arg("-process").arg(process);
            }
            stack_command.arg("-butterfly").arg("5");
            run_optional(&mut stack_command, "xperf stack report")?;
        } else {
            println!("Skipping xperf exports; xperf.exe was not found.");
        }

        println!("Export directory: {}", export_dir.display());
        Ok(())
    }

    fn open_trace_in_wpa(trace_path: &Path) -> Result<()> {
        let wpt_dir = windows_performance_toolkit_dir();
        let wpa = find_required_tool("wpa.exe", &[wpt_dir.join("wpa.exe")])?;
        println!("Opening trace in WPA...");
        Command::new(wpa)
            .arg(wpa_compatible_path(trace_path))
            .spawn()
            .context("open trace in WPA")?;
        Ok(())
    }

    fn run_required(command: &mut Command, label: &str) -> Result<()> {
        let status = command.status().with_context(|| format!("run {label}"))?;
        if !status.success() {
            bail!("{label} failed with status {status}");
        }
        Ok(())
    }

    fn run_optional(command: &mut Command, label: &str) -> Result<()> {
        let status = command.status().with_context(|| format!("run {label}"))?;
        if !status.success() {
            println!("Warning: {label} failed with status {status}.");
        }
        Ok(())
    }

    fn wait_for_enter() -> Result<()> {
        print!("Press Enter to stop WPR...");
        io::stdout().flush().ok();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .context("wait for stop confirmation")?;
        Ok(())
    }

    fn timestamp_for_path() -> Result<String> {
        let format = format_description!("[year][month][day]-[hour][minute][second]");
        OffsetDateTime::now_local()
            .unwrap_or_else(|_| OffsetDateTime::now_utc())
            .format(format)
            .map_err(Into::into)
    }

    fn find_required_tool(name: &str, fallbacks: &[PathBuf]) -> Result<PathBuf> {
        find_optional_tool(name, fallbacks)
            .ok_or_else(|| anyhow!("{name} was not found in PATH or known install locations"))
    }

    fn find_optional_tool(name: &str, fallbacks: &[PathBuf]) -> Option<PathBuf> {
        which::which(name)
            .ok()
            .or_else(|| fallbacks.iter().find(|path| path.exists()).cloned())
    }

    fn system_wpr_fallbacks() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(system_root) = env::var_os("SystemRoot") {
            paths.push(PathBuf::from(system_root).join("System32").join("wpr.exe"));
        }
        let wpt_dir = windows_performance_toolkit_dir();
        paths.push(wpt_dir.join("wpr.exe"));
        paths
    }

    fn windows_performance_toolkit_dir() -> PathBuf {
        env::var_os("ProgramFiles(x86)")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
            .join("Windows Kits")
            .join("10")
            .join("Windows Performance Toolkit")
    }

    fn wpa_compatible_path(path: &Path) -> PathBuf {
        use std::path::{Component, Prefix};

        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return path.to_path_buf();
        };

        let mut normalized = match prefix.kind() {
            Prefix::VerbatimDisk(disk) => PathBuf::from(format!("{}:\\", char::from(disk))),
            Prefix::VerbatimUNC(server, share) => {
                let mut root = OsString::from(r"\\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                PathBuf::from(root)
            }
            Prefix::Verbatim(raw) => PathBuf::from(raw),
            _ => return path.to_path_buf(),
        };

        for component in components {
            if !matches!(component, Component::RootDir) {
                normalized.push(component.as_os_str());
            }
        }
        normalized
    }

    fn absolutize_from(base: &Path, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            base.join(path)
        }
    }

    fn powershell_single_quoted(path: &Path) -> String {
        format!("'{}'", path.display().to_string().replace('\'', "''"))
    }

    fn quote_windows_arg_os(arg: &OsStr) -> String {
        quote_windows_arg(&arg.to_string_lossy())
    }

    fn quote_windows_arg(arg: &str) -> String {
        if arg.is_empty()
            || arg
                .chars()
                .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '\\'))
        {
            let mut quoted = String::from("\"");
            let mut backslashes = 0;
            for ch in arg.chars() {
                match ch {
                    '\\' => backslashes += 1,
                    '"' => {
                        quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                        quoted.push('"');
                        backslashes = 0;
                    }
                    _ => {
                        quoted.push_str(&"\\".repeat(backslashes));
                        backslashes = 0;
                        quoted.push(ch);
                    }
                }
            }
            quoted.push_str(&"\\".repeat(backslashes * 2));
            quoted.push('"');
            quoted
        } else {
            arg.to_owned()
        }
    }

    fn wide_null(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(Some(0)).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn windows_arg_quoting_handles_spaces_quotes_and_trailing_slashes() {
            assert_eq!(quote_windows_arg("plain"), "plain");
            assert_eq!(quote_windows_arg("has space"), "\"has space\"");
            assert_eq!(quote_windows_arg("say\"hi"), "\"say\\\"hi\"");
            assert_eq!(quote_windows_arg(r"C:\path\"), r#""C:\path\\""#);
        }

        #[test]
        fn relative_paths_absolutize_from_base() {
            let base = PathBuf::from(r"C:\repo");
            assert_eq!(
                absolutize_from(&base, Path::new("target")),
                PathBuf::from(r"C:\repo\target")
            );
            assert_eq!(
                absolutize_from(&base, Path::new(r"C:\other")),
                PathBuf::from(r"C:\other")
            );
        }

        #[test]
        fn wpa_compatible_path_downgrades_verbatim_disk_paths() {
            assert_eq!(
                wpa_compatible_path(Path::new(r"\\?\C:\repo\.forgra\profiles\tui.etl")),
                PathBuf::from(r"C:\repo\.forgra\profiles\tui.etl")
            );
        }

        #[test]
        fn wpa_compatible_path_downgrades_verbatim_unc_paths() {
            assert_eq!(
                wpa_compatible_path(Path::new(
                    r"\\?\UNC\server\share\repo\.forgra\profiles\tui.etl"
                )),
                PathBuf::from(r"\\server\share\repo\.forgra\profiles\tui.etl")
            );
        }

        #[test]
        fn wpa_compatible_path_leaves_ordinary_paths_unchanged() {
            assert_eq!(
                wpa_compatible_path(Path::new(r"C:\repo\.forgra\profiles\tui.etl")),
                PathBuf::from(r"C:\repo\.forgra\profiles\tui.etl")
            );
        }

        #[test]
        fn profile_mode_uses_distinct_settings() {
            assert_eq!(
                ProfileMode::Tui.settings(),
                ProfileSettings {
                    trace_prefix: "tui-latency",
                    default_description: "Forgra TUI manual latency repro",
                    xperf_process_filter: Some("forgra.exe"),
                }
            );
            assert_eq!(
                ProfileMode::Tests.settings(),
                ProfileSettings {
                    trace_prefix: "test-profile",
                    default_description: "Forgra test profiling run",
                    xperf_process_filter: None,
                }
            );
        }

        #[test]
        fn parser_supplies_default_wpr_profiles() {
            let args = Args::try_parse_from(["profiler_tool"]).unwrap();
            assert_eq!(args.wpr_profiles, ["GeneralProfile.light", "CPU.light"]);
        }

        #[test]
        fn explicit_wpr_profiles_replace_defaults_in_order() {
            let args = Args::try_parse_from([
                "profiler_tool",
                "--wpr-profile",
                "First.light",
                "--wpr-profile",
                "Second.verbose",
            ])
            .unwrap();
            assert_eq!(args.wpr_profiles, ["First.light", "Second.verbose"]);
        }

        #[test]
        fn wide_null_encodes_utf16_and_appends_one_terminator() {
            assert_eq!(
                wide_null(OsStr::new("WPR 🚀")),
                [0x0057, 0x0050, 0x0052, 0x0020, 0xd83d, 0xde80, 0x0000]
            );
        }

        #[test]
        fn test_command_label_quotes_extra_nextest_args() {
            let extra_args = vec![
                "output buffer".to_owned(),
                "--no-capture".to_owned(),
                r#"filter="quoted""#.to_owned(),
            ];
            assert_eq!(
                test_command_label(&extra_args),
                r#"cargo nextest run "output buffer" --no-capture "filter=\"quoted\"""#
            );
        }
    }
}
