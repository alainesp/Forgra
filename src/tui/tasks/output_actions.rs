use super::*;

pub(in crate::tui::tasks) fn artifacts_folder_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "[D]",
        IconMode::Unicode => "📁",
        IconMode::Nerd => "",
    }
}

pub(in crate::tui::tasks) fn copy_icon(mode: IconMode) -> &'static str {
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

#[cfg(not(test))]
pub(in crate::tui::tasks) fn launch_file_manager(path: &Utf8Path) -> Result<()> {
    let mut command = if cfg!(target_os = "windows") {
        Command::new("explorer.exe")
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    command.arg(path.as_std_path());
    command
        .spawn()
        .with_context(|| format!("opening folder {path}"))?;
    Ok(())
}

#[cfg(test)]
pub(in crate::tui::tasks) fn launch_file_manager(path: &Utf8Path) -> Result<()> {
    TEST_OPENED_ARTIFACTS_FOLDER.with(|opened| {
        *opened.borrow_mut() = Some(path.to_path_buf());
    });
    Ok(())
}

#[cfg(test)]
pub(in crate::tui) fn take_test_opened_artifacts_folder() -> Option<Utf8PathBuf> {
    TEST_OPENED_ARTIFACTS_FOLDER.with(|opened| opened.borrow_mut().take())
}
