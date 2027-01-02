use std::ffi::OsStr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use tokio::process::Command;

use crate::workflows::types::HarnessKind;

pub(crate) const AGY_DISABLE_AUTO_UPDATE: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

/// Give background harnesses a private, windowless console on Windows.
/// Ordinary descendants (including the npm wrapper's Codex binary) inherit it.
pub(crate) fn background_harness_command(
    harness: HarnessKind,
    executable: impl AsRef<OsStr>,
) -> Command {
    let mut command = Command::new(executable);
    configure_background_command(&mut command);
    // agy --bg-updater launches agy --version with a new, visible console.
    if cfg!(windows) && harness.real_kind() == HarnessKind::Antigravity {
        command.env(AGY_DISABLE_AUTO_UPDATE, "true");
    }
    command
}

fn configure_background_command(_command: &mut Command) {
    #[cfg(windows)]
    _command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
}

pub(crate) fn resolve_muse() -> Result<PathBuf> {
    resolve_muse_with(resolve_command("muse"), std::env::var_os("LOCALAPPDATA"))
}

fn resolve_muse_with(
    resolved: Result<PathBuf>,
    _local: Option<std::ffi::OsString>,
) -> Result<PathBuf> {
    #[cfg(windows)]
    if resolved.is_err()
        && let Some(local) = _local
    {
        let fallback = PathBuf::from(local).join("Programs/muse/muse.cmd");
        if fallback.is_absolute() && fallback.is_file() {
            return Ok(fallback);
        }
    }
    resolved
}

const MUSE_CHILD_ENV: [(&str, &str); 2] = [("MUSE_NO_AUTO_UPDATE", "1"), ("MUSE_LOGIN", "0")];

pub(crate) fn muse_command(executable: &std::path::Path) -> Command {
    let mut command = Command::new(executable);
    configure_background_command(&mut command);
    command.kill_on_drop(true);
    for (name, value) in MUSE_CHILD_ENV {
        command.env(name, value);
    }
    command
}

/// Blocking twin of [`muse_command`] so Doctor probes share its noninteractive
/// environment and windowless console instead of drifting from it.
pub(crate) fn muse_std_command(executable: &std::path::Path) -> std::process::Command {
    let mut command = std::process::Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    for (name, value) in MUSE_CHILD_ENV {
        command.env(name, value);
    }
    command
}

pub fn resolve_command(name: &str) -> Result<PathBuf> {
    which::which(name).with_context(|| format!("resolving command '{name}'"))
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn muse_uses_windows_fallback_only_when_missing_on_path() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let path = temp.path().join("Programs/muse/muse.cmd");
        let resolve =
            || super::resolve_muse_with(Err(anyhow::anyhow!("missing")), Some(temp.path().into()));
        assert!(resolve().is_err());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        assert_eq!(resolve().unwrap(), path);
        let preferred = temp.path().join("preferred.exe");
        assert_eq!(
            super::resolve_muse_with(Ok(preferred.clone()), Some(temp.path().into())).unwrap(),
            preferred
        );
    }

    use std::fs;
    use std::path::Path;

    fn tempdir() -> std::io::Result<crate::test_support::TestTempDir> {
        crate::test_support::TestTempDir::new()
    }

    use super::*;

    fn resolve_command_in(name: &str, dir: &Path) -> PathBuf {
        which::which_in(name, Some(dir.as_os_str()), dir).unwrap()
    }

    #[test]
    fn resolves_absolute_executable_path() {
        let temp = tempdir().unwrap();
        let executable = write_executable(temp.path(), "tool");
        assert_eq!(
            resolve_command(executable.to_str().unwrap()).unwrap(),
            executable
        );
    }

    #[test]
    fn missing_command_preserves_exact_context() {
        let temp = tempdir().unwrap();
        let missing = temp.path().join("missing.cmd");
        let name = missing.to_str().unwrap();
        assert_eq!(
            resolve_command(name).unwrap_err().to_string(),
            format!("resolving command '{name}'")
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolves_windows_cmd_shim_through_pathext() {
        let temp = tempdir().unwrap();
        let shim = write_executable(temp.path(), "codex");
        assert_eq!(resolve_command_in("codex", temp.path()), shim);
    }

    #[cfg(windows)]
    #[test]
    fn resolves_windows_cmd_shim_when_extensionless_shim_exists() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("agy"), "#!/bin/sh\necho agy\n").unwrap();
        let shim = write_executable(temp.path(), "agy");
        assert_eq!(resolve_command_in("agy", temp.path()), shim);
    }

    #[cfg(unix)]
    #[test]
    fn resolves_executable_from_path() {
        let temp = tempdir().unwrap();
        let executable = write_executable(temp.path(), "codex");
        assert_eq!(resolve_command_in("codex", temp.path()), executable);
    }

    #[cfg(unix)]
    fn write_executable(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let executable = dir.join(name);
        fs::write(&executable, "#!/bin/sh\necho ok\n").unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable, permissions).unwrap();

        executable
    }

    #[cfg(windows)]
    fn write_executable(dir: &Path, name: &str) -> PathBuf {
        let shim = dir.join(format!("{name}.cmd"));
        fs::write(&shim, format!("@echo off\r\necho {name}\r\n")).unwrap();
        shim
    }
}
