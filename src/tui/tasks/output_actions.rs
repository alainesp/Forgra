#[cfg(not(test))]
use std::fs;
use std::path::PathBuf;
#[cfg(all(unix, not(any(test, target_os = "macos"))))]
use std::thread;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};

use crate::tui::config::IconMode;
use crate::tui::explorer::FILE_SIZE_LIMIT;
#[cfg(test)]
use crate::tui::guarded_fs as fs;
#[cfg(all(target_os = "macos", not(test)))]
use crate::tui::project_launcher::{MAC_LAUNCH_TIMEOUT, MacLaunch, run_mac_launch};
use crate::tui::transcript::fully_expanded_semantic_transcript_text;

#[cfg(not(any(test, target_os = "macos")))]
use super::Command;
#[cfg(test)]
use super::TEST_OPENED_ARTIFACTS_FOLDER;
use super::transcript_reader::{TranscriptAwareContent, read_copyable_transcript_aware};

pub(in crate::tui::tasks) fn artifacts_folder_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "[D]",
        IconMode::Unicode => "📁",
        IconMode::Nerd => "",
    }
}

pub(in crate::tui) fn copy_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "c",
        IconMode::Unicode => "⧉",
        IconMode::Nerd => "",
    }
}

pub(in crate::tui) fn read_copyable_artifact_text(path: &Utf8Path) -> Result<String, String> {
    match read_copyable_transcript_aware(path, FILE_SIZE_LIMIT)?.content {
        TranscriptAwareContent::Semantic(semantic) => {
            let mut text = fully_expanded_semantic_transcript_text(&semantic.events);
            if let Some(warning) = semantic.warning {
                text = if text.is_empty() {
                    warning
                } else {
                    format!("{warning}\n\n{text}")
                };
            }
            Ok(text)
        }
        TranscriptAwareContent::Plain(bytes) => String::from_utf8(bytes)
            .map_err(|_| "selected artifact file is not valid UTF-8".to_owned()),
    }
}

pub(in crate::tui::tasks) fn open_path_in_file_manager(path: &Utf8Path) -> Result<()> {
    let path = canonical_file_manager_dir(path)?;
    launch_file_manager(&path)
}

pub(in crate::tui) fn canonical_file_manager_dir(path: &Utf8Path) -> Result<Utf8PathBuf> {
    let canonical =
        fs::canonicalize(path.as_std_path()).with_context(|| format!("resolving folder {path}"))?;
    if !canonical.is_dir() {
        bail!("folder is not a directory: {path}");
    }
    let canonical = normalize_file_manager_path(canonical);
    Utf8PathBuf::from_path_buf(canonical)
        .map_err(|path| anyhow!("folder path is not valid UTF-8: {}", path.display()))
}

#[cfg(windows)]
pub(in crate::tui::tasks) fn normalize_file_manager_path(path: PathBuf) -> PathBuf {
    use std::path::Component;
    use std::path::Prefix;

    let original = path.clone();
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return original;
    };

    let mut normalized = match prefix.kind() {
        Prefix::VerbatimDisk(disk) => PathBuf::from(format!("{}:\\", disk as char)),
        Prefix::VerbatimUNC(server, share) => PathBuf::from(format!(
            r"\\{}\{}",
            server.to_string_lossy(),
            share.to_string_lossy()
        )),
        Prefix::Verbatim(prefix) => PathBuf::from(prefix),
        _ => return original,
    };
    for component in components {
        if !matches!(component, Component::RootDir) {
            normalized.push(component.as_os_str());
        }
    }
    normalized
}

#[cfg(not(windows))]
pub(in crate::tui::tasks) fn normalize_file_manager_path(path: PathBuf) -> PathBuf {
    path
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileManagerLaunchSpec {
    program: PathBuf,
    args: Vec<std::ffi::OsString>,
}

#[cfg(all(unix, not(target_os = "macos"), not(test)))]
fn is_wsl_environment() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some_and(|value| !value.is_empty())
        || std::env::var_os("WSL_INTEROP").is_some_and(|value| !value.is_empty())
}

#[cfg(all(unix, not(target_os = "macos"), not(test)))]
fn has_linux_desktop_session() -> bool {
    std::env::var_os("XDG_CURRENT_DESKTOP").is_some_and(|value| !value.is_empty())
        || std::env::var_os("DESKTOP_SESSION").is_some_and(|value| !value.is_empty())
}

#[cfg(all(unix, not(target_os = "macos"), not(test)))]
fn resolve_wsl_windows_path(path: &Utf8Path) -> Result<String> {
    let wslpath = which::which("wslpath").context("locating wslpath")?;
    let output = Command::new(wslpath)
        .arg("-w")
        .arg(path.as_std_path())
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("converting WSL path {path}"))?;
    if !output.status.success() {
        bail!(
            "wslpath failed for {path}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let converted = String::from_utf8(output.stdout)
        .context("wslpath output was not valid UTF-8")?
        .trim()
        .to_owned();
    if converted.is_empty() {
        bail!("wslpath returned an empty path for {path}");
    }
    Ok(converted)
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn resolve_linux_file_manager_launch(
    path: &Utf8Path,
    is_wsl: bool,
    has_linux_desktop: bool,
    resolve_bin: impl Fn(&str) -> Option<PathBuf>,
    to_wsl_windows_path: impl Fn(&Utf8Path) -> Result<String>,
) -> Result<FileManagerLaunchSpec> {
    let xdg_open_spec = || {
        resolve_bin("xdg-open").map(|xdg_open| FileManagerLaunchSpec {
            program: xdg_open,
            args: vec![path.as_std_path().as_os_str().to_os_string()],
        })
    };
    let wsl_spec = || -> Result<Option<FileManagerLaunchSpec>> {
        if let Some(wslview) = resolve_bin("wslview") {
            return Ok(Some(FileManagerLaunchSpec {
                program: wslview,
                args: vec![path.as_std_path().as_os_str().to_os_string()],
            }));
        }
        if let Some(explorer) = resolve_bin("explorer.exe") {
            let windows_path = to_wsl_windows_path(path)?;
            return Ok(Some(FileManagerLaunchSpec {
                program: explorer,
                args: vec![windows_path.into()],
            }));
        }
        Ok(None)
    };

    if is_wsl && !has_linux_desktop {
        if let Some(spec) = wsl_spec()? {
            return Ok(spec);
        }
        if let Some(spec) = xdg_open_spec() {
            return Ok(spec);
        }
        bail!(
            "opening folder {path}: neither a WSL file manager (wslview or wslpath + explorer.exe) nor xdg-open was found"
        );
    }

    if let Some(spec) = xdg_open_spec() {
        return Ok(spec);
    }
    if is_wsl {
        if let Some(spec) = wsl_spec()? {
            return Ok(spec);
        }
        bail!(
            "opening folder {path}: neither xdg-open nor a WSL file manager fallback (wslview or wslpath + explorer.exe) was found"
        );
    }
    bail!("opening folder {path}: xdg-open was not found on PATH")
}

#[cfg(any(target_os = "macos", test))]
fn finder_command(path: &Utf8Path) -> std::process::Command {
    let mut command = std::process::Command::new("/usr/bin/open");
    command.arg(path.as_std_path());
    command
}

#[cfg(all(target_os = "macos", not(test)))]
pub(in crate::tui) fn launch_file_manager(path: &Utf8Path) -> Result<()> {
    run_mac_launch(finder_command(path), MacLaunch::Finder, MAC_LAUNCH_TIMEOUT)
}

#[cfg(all(unix, not(target_os = "macos"), not(test)))]
pub(in crate::tui) fn linux_open_command(path: &Utf8Path) -> Result<Command> {
    let spec = resolve_linux_file_manager_launch(
        path,
        is_wsl_environment(),
        has_linux_desktop_session(),
        |name| which::which(name).ok(),
        resolve_wsl_windows_path,
    )?;
    let mut command = Command::new(spec.program);
    command.args(spec.args);

    Ok(command)
}

#[cfg(not(any(test, target_os = "macos")))]
pub(in crate::tui) fn launch_file_manager(path: &Utf8Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("explorer.exe");
        command.arg(path.as_std_path());
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = linux_open_command(path)?;

    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = command
        .spawn()
        .with_context(|| format!("opening folder {path}"))?;
    #[cfg(unix)]
    {
        let _ = thread::Builder::new()
            .name("forgra-open-folder-reaper".to_owned())
            .spawn(move || {
                let _ = child.wait();
            });
    }
    #[cfg(not(unix))]
    let _ = &mut child;
    Ok(())
}

#[cfg(test)]
pub(in crate::tui) fn launch_file_manager(path: &Utf8Path) -> Result<()> {
    TEST_OPENED_ARTIFACTS_FOLDER.with(|opened| {
        *opened.borrow_mut() = Some(path.to_path_buf());
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use camino::Utf8Path;

    use super::{finder_command, resolve_linux_file_manager_launch};

    #[test]
    fn finder_opens_the_whole_folder_as_one_argument() {
        let path = Utf8Path::new("/private/tmp/资料 $HOME/'quoted' folder");
        let command = finder_command(path);
        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [path.as_std_path().as_os_str()]
        );
    }

    #[test]
    fn linux_file_manager_prefers_xdg_open_and_errors_clearly_when_missing() {
        let path = Utf8Path::new("/home/alice/project/.forgra/tasks/123");
        let spec = resolve_linux_file_manager_launch(
            path,
            false,
            false,
            |name| (name == "xdg-open").then(|| PathBuf::from("/usr/bin/xdg-open")),
            |_| unreachable!("wslpath should not run outside WSL"),
        )
        .unwrap();
        assert_eq!(spec.program, PathBuf::from("/usr/bin/xdg-open"));
        assert_eq!(spec.args, vec![std::ffi::OsString::from(path.as_str())]);

        let error =
            resolve_linux_file_manager_launch(path, false, false, |_| None, |_| unreachable!())
                .unwrap_err();
        assert!(error.to_string().contains("xdg-open was not found"));
    }

    #[test]
    fn wsl_file_manager_prefers_windows_launchers_without_linux_desktop_session() {
        let path = Utf8Path::new("/mnt/c/Users/alice/repo");
        let wslview = resolve_linux_file_manager_launch(
            path,
            true,
            false,
            |name| match name {
                "xdg-open" => Some(PathBuf::from("/usr/bin/xdg-open")),
                "wslview" => Some(PathBuf::from("/usr/bin/wslview")),
                "explorer.exe" => Some(PathBuf::from("/mnt/c/Windows/explorer.exe")),
                _ => None,
            },
            |_| unreachable!("wslpath should not run when wslview is available"),
        )
        .unwrap();
        assert_eq!(wslview.program, PathBuf::from("/usr/bin/wslview"));
        assert_eq!(wslview.args, vec![std::ffi::OsString::from(path.as_str())]);

        let explorer = resolve_linux_file_manager_launch(
            path,
            true,
            false,
            |name| match name {
                "xdg-open" => Some(PathBuf::from("/usr/bin/xdg-open")),
                "explorer.exe" => Some(PathBuf::from("/mnt/c/Windows/explorer.exe")),
                _ => None,
            },
            |_| Ok(r"C:\Users\alice\repo".to_owned()),
        )
        .unwrap();
        assert_eq!(
            explorer.program,
            PathBuf::from("/mnt/c/Windows/explorer.exe")
        );
        assert_eq!(
            explorer.args,
            vec![std::ffi::OsString::from(r"C:\Users\alice\repo")]
        );

        let xdg_fallback = resolve_linux_file_manager_launch(
            path,
            true,
            false,
            |name| (name == "xdg-open").then(|| PathBuf::from("/usr/bin/xdg-open")),
            |_| unreachable!("wslpath should not run when explorer.exe is missing"),
        )
        .unwrap();
        assert_eq!(xdg_fallback.program, PathBuf::from("/usr/bin/xdg-open"));

        let linux_desktop = resolve_linux_file_manager_launch(
            path,
            true,
            true,
            |name| match name {
                "xdg-open" => Some(PathBuf::from("/usr/bin/xdg-open")),
                "wslview" => Some(PathBuf::from("/usr/bin/wslview")),
                _ => None,
            },
            |_| unreachable!("wslpath should not run when xdg-open handles desktop session"),
        )
        .unwrap();
        assert_eq!(linux_desktop.program, PathBuf::from("/usr/bin/xdg-open"));

        let missing =
            resolve_linux_file_manager_launch(path, true, false, |_| None, |_| unreachable!())
                .unwrap_err();
        assert!(missing.to_string().contains("WSL file manager"));
    }
}
