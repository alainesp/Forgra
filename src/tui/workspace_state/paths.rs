use super::*;
use crate::path_containment::{ContainmentRoots, normalize_untrusted_path_allowing_absolute};

pub(super) fn path_for_state(path: &Utf8Path, state_dir: &Utf8Path) -> String {
    match path.strip_prefix(state_dir) {
        Ok(relative) if relative.as_str().is_empty() => ".".to_owned(),
        Ok(relative) => relative.to_string(),
        Err(_) => path.to_string(),
    }
}

pub(super) fn path_from_state(path: &str, state_dir: &Utf8Path) -> Option<Utf8PathBuf> {
    let path = normalize_untrusted_path_allowing_absolute(Utf8Path::new(path)).ok()?;
    Some(if path.is_absolute() {
        path
    } else {
        state_dir.join(path)
    })
}

pub(super) fn restored_file_path_from_state(
    path: &str,
    state_dir: &Utf8Path,
) -> Option<Utf8PathBuf> {
    let roots = ContainmentRoots::from_existing_dirs([(state_dir, "workspace state root")]).ok()?;
    roots
        .resolve_existing_file(state_dir, Utf8Path::new(path), "restored file tab")
        .ok()
}
