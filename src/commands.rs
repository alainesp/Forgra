#[cfg(test)]
use std::ffi::OsStr;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

use anyhow::{Context, Result};

pub fn resolve_command(name: &str) -> Result<PathBuf> {
    which::which(name).with_context(|| resolve_context(name))
}

#[cfg(test)]
pub(crate) fn resolve_command_in(name: &str, paths: &OsStr, cwd: &Path) -> Result<PathBuf> {
    which::which_in(name, Some(paths), cwd).with_context(|| resolve_context(name))
}

fn resolve_context(name: &str) -> String {
    format!("resolving command '{name}'")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(windows)]
    #[test]
    fn resolves_windows_cmd_shim_through_pathext() {
        let temp = tempdir().unwrap();
        let shim = write_cmd_shim(temp.path(), "codex");

        let resolved = resolve_command_in("codex", temp.path().as_os_str(), temp.path()).unwrap();

        assert_eq!(resolved, shim);
    }

    #[cfg(windows)]
    #[test]
    fn resolves_windows_cmd_shim_when_extensionless_shim_exists() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("agy"), "#!/bin/sh\necho agy\n").unwrap();
        let shim = write_cmd_shim(temp.path(), "agy");

        let resolved = resolve_command_in("agy", temp.path().as_os_str(), temp.path()).unwrap();

        assert_eq!(resolved, shim);
    }

    #[cfg(unix)]
    #[test]
    fn resolves_executable_from_path() {
        let temp = tempdir().unwrap();
        let executable = temp.path().join("codex");
        fs::write(&executable, "#!/bin/sh\necho codex\n").unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable, permissions).unwrap();

        let resolved = resolve_command_in("codex", temp.path().as_os_str(), temp.path()).unwrap();

        assert_eq!(resolved, executable);
    }

    #[cfg(windows)]
    fn write_cmd_shim(dir: &Path, name: &str) -> PathBuf {
        let shim = dir.join(format!("{name}.cmd"));
        fs::write(&shim, format!("@echo off\r\necho {name}\r\n")).unwrap();
        shim
    }

    #[test]
    fn missing_command_preserves_exact_context() {
        let temp = tempdir().unwrap();

        let result = resolve_command_in(
            "definitely-not-a-forgra-command",
            temp.path().as_os_str(),
            temp.path(),
        );

        assert_eq!(
            result.unwrap_err().to_string(),
            "resolving command 'definitely-not-a-forgra-command'"
        );
    }
}
