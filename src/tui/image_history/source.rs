#[cfg(not(test))]
use std::fs;
use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use crate::path_containment::{ContainmentRoots, redirected};
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::markdown::navigation::resolve;
use crate::tui::tasks::canonical_file_manager_dir;

use super::{ImageStore, MAX_BYTES, Owner};

fn reject_redirect(meta: &fs::Metadata) -> Result<()> {
    ensure!(!redirected(meta), "Redirected image path");
    Ok(())
}

/// No redirects, even if the final destination happens to be inside the root.
/// Check the existing prefix before creating any directories.
pub(in crate::tui) fn direct(base: &Utf8Path, path: &Utf8Path) -> Result<()> {
    ensure!(
        base.is_absolute() && !base.as_str().replace('\\', "/").starts_with("//"),
        "Remote image root"
    );
    reject_redirect(&fs::symlink_metadata(base)?)?;
    let mut current = base.to_owned();
    for part in path.strip_prefix(base)?.components() {
        let Utf8Component::Normal(name) = part else {
            bail!("Invalid image path")
        };
        let device = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !name.ends_with(['.', ' '])
                && !name.contains([':', '?', '*', '<', '>', '"', '|', '\\'])
                && !name.contains(char::is_control)
                && !matches!(
                    device.as_str(),
                    "NUL" | "PRN" | "AUX" | "CON" | "CONIN$" | "CONOUT$"
                )
                && !["COM", "LPT"]
                    .iter()
                    .any(|p| device.strip_prefix(p).is_some_and(
                        |s| s.chars().count() == 1 && s.starts_with(|c: char| c.is_numeric())
                    )),
            "Invalid image path component"
        );
        current.push(name);
        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        reject_redirect(&meta)?;
    }
    Ok(())
}

pub(in crate::tui) fn read(base: &Utf8Path, path: &Utf8Path) -> Result<Vec<u8>> {
    direct(base, path)?;
    let meta = fs::metadata(path).context("Missing or inaccessible image")?;
    ensure!(meta.is_file(), "Image is not a regular file");
    ensure!(meta.len() <= MAX_BYTES, "Image exceeds 20 MiB");
    let roots = ContainmentRoots::from_existing_dirs([(base, "image root")])?;
    let canonical = roots.resolve_existing_file(base, path, "image")?;
    ensure!(
        canonical == canonical_file_manager_dir(base)?.join(path.strip_prefix(base)?),
        "Redirected image"
    );
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(&canonical)?;
    let opened = file.metadata()?;
    reject_redirect(&opened)?;
    ensure!(opened.is_file(), "Invalid image file");
    // Check the opened file, since a hard link has an ordinary canonical path.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(opened.nlink() == 1, "Hard-linked image");
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the live handle and info is valid writable storage.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(info.nNumberOfLinks == 1, "Hard-linked image");
    }
    direct(base, path)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Image exceeds 20 MiB");
    direct(base, path)?;
    Ok(bytes)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Access {
    Capture,
    Fallback,
    Current,
}

impl ImageStore {
    pub(super) fn local(&self, dest: &str) -> Result<Vec<u8>> {
        self.local_file(dest, Access::Capture)
            .map(|(_, bytes)| bytes)
    }
    pub(super) fn local_file(&self, dest: &str, access: Access) -> Result<(Utf8PathBuf, Vec<u8>)> {
        let legacy = access != Access::Capture;
        if !legacy || matches!(self.owner, Owner::Execution { .. }) {
            self.directory()?;
        }
        let owner = match &self.owner {
            Owner::Execution {
                task,
                step,
                sequence,
            } => resolve::ImageScope::Execution(*task, step, *sequence),
            Owner::Chat { session, .. } | Owner::ChatBackground { session } => {
                let record = self.checked_session(legacy)?;
                resolve::ImageScope::Chat(*session, record.cwd)
            }
            Owner::Ask { key, .. } => {
                resolve::ImageScope::Ask(*key, self.checked_session(legacy)?.cwd)
            }
            Owner::Inherited { .. } => bail!("No current source for fork history"),
            Owner::UiPreview { .. } => bail!("UI preview images have no local source"),
            Owner::PlanVisual { .. } => bail!("Plan visual summary images have no local source"),
            Owner::ExplainVisual { .. } => bail!("Explain visual images have no local source"),
        };
        resolve::read_image(&self.base, owner, dest, access == Access::Current)
    }
}

/// Only the trusted local provider configuration supplies home and thread.
/// A Markdown link, display path, URI or file ID alone is never evidence.
pub(super) fn codex_file(home: &Utf8Path, thread: Uuid, path: &Utf8Path) -> Result<Vec<u8>> {
    let dir = home.join("generated_images").join(thread.to_string());
    ensure!(
        home.is_absolute()
            && !home.as_str().replace('\\', "/").starts_with("//")
            && home.parent().is_some()
            && path.parent() == Some(dir.as_path()),
        "Not a local thread output"
    );
    direct(home.ancestors().last().context("Missing Codex root")?, home)?;
    read(home, path)
}
