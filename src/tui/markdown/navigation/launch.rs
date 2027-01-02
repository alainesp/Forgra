#[cfg(test)]
use crate::tui::guarded_fs as fs;
#[cfg(not(test))]
use std::fs;
use std::io::Read;

use anyhow::{Result, anyhow, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use url::Url;

use super::resolve::Target;
use crate::tui::tasks::launch_file_manager;
#[cfg(all(unix, not(target_os = "macos"), not(test)))]
use crate::tui::tasks::linux_open_command;

#[cfg(windows)]
fn launch(url: &str) -> Result<()> {
    use std::ptr::null;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let target = url.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: target is NUL terminated and remains alive for the call.
    // A null verb uses the registered handler for a validated URL or document.
    let status = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            null(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    ensure!(
        status > 32,
        "Application launch failed (Windows code {status})"
    );
    Ok(())
}

#[cfg(not(windows))]
fn launch(url: &str) -> Result<()> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    use std::process::{Command, Stdio};
    let status = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(status.success(), "Application launch failed ({status})");
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum Request {
    Web(String),
    Html(String),
    Registered(Utf8PathBuf),
    Directory(Utf8PathBuf),
    Reveal(Utf8PathBuf),
}

pub(super) fn system(request: &Request) -> Result<()> {
    match request {
        Request::Web(url) | Request::Html(url) => launch(url),
        #[cfg(all(unix, not(target_os = "macos"), not(test)))]
        Request::Registered(path) => {
            use std::process::Stdio;
            let status = linux_open_command(path)?
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            ensure!(status.success(), "Registered application failed ({status})");
            Ok(())
        }
        #[cfg(any(windows, target_os = "macos", test))]
        Request::Registered(path) => launch(path.as_str()),
        Request::Directory(dir) | Request::Reveal(dir) => launch_file_manager(dir),
    }
}

pub(super) fn reveal(target: &Target) -> Result<Request> {
    ensure!(!target.privileged, "Cannot reveal protected files");
    let parent = target.parent()?;
    ensure!(!unsafe_file(&parent), "Unsafe containing folder");
    Ok(Request::Reveal(parent))
}

pub(super) fn execute(
    request: Request,
    target: Option<Target>,
    open: impl Fn(&Request) -> Result<()>,
) -> Result<Option<String>> {
    if let Some(t) = &target {
        ensure!(!t.privileged, "Protected artifact");
        t.verify()?;
        if matches!(request, Request::Registered(_) | Request::Html(_)) {
            ensure!(!unsafe_format(&t.path)?, "File type changed");
            t.verify()?;
        }
        if matches!(request, Request::Reveal(_)) {
            ensure!(reveal(t)? == request, "Containing directory changed");
        }
    }
    if let Err(error) = open(&request) {
        if matches!(request, Request::Registered(_) | Request::Html(_))
            && let Some(t) = target
        {
            let fallback = || -> Result<()> {
                t.verify()?;
                open(&reveal(&t)?)
            };
            if let Err(second) = fallback() {
                bail!("{error:#}. Reveal failed: {second:#}");
            }
            return Ok(Some(format!(
                "Open failed ({error:#}). Opened containing folder for {}",
                t.path
            )));
        }
        return Err(error);
    }
    Ok(None)
}

pub(super) fn background(
    request: Request,
    target: Option<Target>,
    open: impl Fn(&Request) -> Result<()> + Send + 'static,
    on_result: impl FnOnce(Result<Option<String>>) + Send + 'static,
) -> Result<()> {
    std::thread::Builder::new()
        .name("forgra-link".into())
        .spawn(move || {
            on_result(execute(request, target, open));
        })?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum Action {
    External(Request),
    Preview,
    Source(usize),
}

fn registered(ext: &str) -> bool {
    matches!(
        ext,
        "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "pps"
            | "ppsx"
            | "rtf"
            | "odt"
            | "ods"
            | "odp"
            | "odg"
            | "odf"
            | "epub"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "tif"
            | "tiff"
            | "svg"
            | "ico"
            | "avif"
            | "heic"
            | "heif"
            | "mp3"
            | "wav"
            | "flac"
            | "ogg"
            | "opus"
            | "aac"
            | "m4a"
            | "wma"
            | "mp4"
            | "m4v"
            | "webm"
            | "mov"
            | "mkv"
            | "avi"
            | "wmv"
            | "mpeg"
            | "mpg"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
            | "tgz"
            | "bz2"
            | "xz"
            | "zst"
            | "tbz2"
            | "txz"
    )
}

fn unsafe_file(path: &Utf8Path) -> bool {
    matches!(
        path.extension()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "exe"
            | "com"
            | "dll"
            | "msi"
            | "msp"
            | "scr"
            | "pif"
            | "cpl"
            | "lnk"
            | "url"
            | "scf"
            | "desktop"
            | "webloc"
            | "app"
            | "appimage"
            | "jar"
            | "dmg"
            | "pkg"
            | "application"
            | "appref-ms"
            | "hta"
            | "commandbundle"
            | "bundle"
            | "workflow"
            | "action"
            | "plugin"
            | "prefpane"
    )
}

pub(super) fn unsafe_format(path: &Utf8Path) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path)?.permissions().mode() & 0o111 != 0 {
            return Ok(true);
        }
    }
    let mut header = [0; 32];
    #[cfg(test)]
    crate::tui::guarded_fs::check();
    let n = fs::File::open(path)?.read(&mut header)?;
    let bytes = &header[..n];
    Ok([
        b"MZ".as_slice(),
        b"#!",
        b"\x7fELF",
        b"\x4c\0\0\0\x01\x14\x02\0",
        b"[Desktop Entry]",
        b"[InternetShortcut]",
        b"\xcf\xfa\xed\xfe",
        b"\xca\xfe\xba\xbe",
    ]
    .iter()
    .any(|sig| bytes.starts_with(sig)))
}

pub(super) fn select(target: &Target, line: Option<usize>, fragment: &str) -> Result<Action> {
    let path = &target.path;
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    if unsafe_file(path) || unsafe_file(&target.requested) {
        ensure!(
            line.is_none() && fragment.is_empty(),
            "Invalid reference to unsafe destination"
        );
        return Ok(Action::External(reveal(target)?));
    }
    if target.directory {
        ensure!(
            line.is_none() && fragment.is_empty(),
            "Invalid directory reference"
        );
        return Ok(Action::External(Request::Directory(path.clone())));
    }
    if let Some(n) = line {
        return Ok(Action::Source(n));
    }
    if target.privileged {
        return Ok(Action::Preview);
    }
    let html = matches!(ext.as_str(), "html" | "htm");
    if html || registered(&ext) {
        ensure!(html || fragment.is_empty(), "Unexpected file fragment");
        if unsafe_format(path)? {
            ensure!(fragment.is_empty(), "Invalid reference to unsafe file");
            return Ok(Action::External(reveal(target)?));
        }
        if !html {
            return Ok(Action::External(Request::Registered(path.clone())));
        }
        let mut url = Url::from_file_path(path).map_err(|_| anyhow!("Invalid HTML path"))?;
        if !fragment.is_empty() {
            url.set_fragment(Some(&fragment.replace('%', "%25")));
        }
        return Ok(Action::External(Request::Html(url.into())));
    }
    Ok(Action::Preview)
}
