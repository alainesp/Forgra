use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Component, Utf8Path, Utf8PathBuf};

pub(crate) fn redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

#[derive(Debug, Clone)]
pub(crate) struct ContainmentRoots {
    roots: Vec<Utf8PathBuf>,
}

impl ContainmentRoots {
    pub(crate) fn from_existing_dirs<'a>(
        roots: impl IntoIterator<Item = (&'a Utf8Path, &'a str)>,
    ) -> Result<Self> {
        let mut canonical_roots = Vec::new();
        for (root, label) in roots {
            canonical_roots.push(canonicalize_existing_dir(root, label)?);
        }
        if canonical_roots.is_empty() {
            bail!("no allowed roots are available for path containment");
        }
        Ok(Self {
            roots: canonical_roots,
        })
    }

    pub(crate) fn resolve_existing_dir(
        &self,
        input: &Utf8Path,
        label: &str,
    ) -> Result<Utf8PathBuf> {
        let path = normalize_untrusted_path_allowing_absolute(input)?;
        anyhow::ensure!(path.is_absolute(), "Expected absolute directory");
        let dir = canonicalize_existing_dir(&path, label)?;
        anyhow::ensure!(self.contains(&dir), "{label} escapes allowed root");
        Ok(dir)
    }

    pub(crate) fn resolve_existing_file(
        &self,
        base: &Utf8Path,
        input: &Utf8Path,
        label: &str,
    ) -> Result<Utf8PathBuf> {
        let normalized = normalize_untrusted_path_allowing_absolute(input)
            .with_context(|| format!("invalid {label} path: {input}"))?;
        let candidate = if normalized.is_absolute() {
            normalized
        } else {
            base.join(normalized)
        };
        self.canonical_existing_file_in_roots(&candidate, input, label)
    }

    pub(crate) fn resolve_existing_relative_file(
        &self,
        base: &Utf8Path,
        input: &Utf8Path,
        label: &str,
    ) -> Result<Utf8PathBuf> {
        let normalized = normalize_untrusted_relative_path(input)
            .with_context(|| format!("invalid {label} path: {input}"))?;
        let candidate = base.join(normalized);
        self.canonical_existing_file_in_roots(&candidate, input, label)
    }

    pub(crate) fn resolve_relative_or_missing(
        &self,
        base: &Utf8Path,
        input: &Utf8Path,
        label: &str,
    ) -> Result<Utf8PathBuf> {
        let normalized = normalize_untrusted_relative_path(input)
            .with_context(|| format!("invalid {label} path: {input}"))?;
        self.resolve_exact_relative_or_missing(base, &normalized, label)
    }

    pub(crate) fn resolve_exact_relative_or_missing(
        &self,
        base: &Utf8Path,
        input: &Utf8Path,
        label: &str,
    ) -> Result<Utf8PathBuf> {
        if input.as_str().is_empty()
            || !input
                .components()
                .all(|part| matches!(part, Utf8Component::Normal(_)))
        {
            bail!("invalid {label} path: {input}")
        }
        let candidate = base.join(input);
        let contained = canonicalize_existing_candidate_or_parent(&candidate, label)?;
        if !self.contains(&contained) {
            bail!("{label} path escapes allowed root: {input}");
        }
        Ok(candidate)
    }

    fn canonical_existing_file_in_roots(
        &self,
        candidate: &Utf8Path,
        original_input: &Utf8Path,
        label: &str,
    ) -> Result<Utf8PathBuf> {
        let contained = canonicalize_existing_file(candidate, label)?;
        if !self.contains(&contained) {
            bail!("{label} path escapes allowed root: {original_input}");
        }
        Ok(contained)
    }

    fn contains(&self, candidate: &Utf8Path) -> bool {
        self.roots
            .iter()
            .any(|root| candidate == root || candidate.starts_with(root))
    }
}

pub(crate) fn normalize_untrusted_relative_path(input: &Utf8Path) -> Result<Utf8PathBuf> {
    normalize_candidate_path(input, false)
}

pub(crate) fn normalize_untrusted_path_allowing_absolute(input: &Utf8Path) -> Result<Utf8PathBuf> {
    normalize_candidate_path(input, true)
}

fn normalize_candidate_path(input: &Utf8Path, allow_absolute: bool) -> Result<Utf8PathBuf> {
    let trimmed = input.as_str().trim();
    if trimmed.is_empty() {
        bail!("path is empty");
    }
    let path = Utf8Path::new(trimmed);
    let mut normal_components = 0_usize;
    let mut relative = Utf8PathBuf::new();
    let mut has_prefix = false;
    let mut has_root = false;

    for component in path.components() {
        match component {
            Utf8Component::Prefix(_) => {
                has_prefix = true;
            }
            Utf8Component::RootDir => {
                has_root = true;
            }
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => bail!("parent path components are not allowed"),
            Utf8Component::Normal(part) => {
                normal_components += 1;
                if !path.is_absolute() {
                    relative.push(part);
                }
            }
        }
    }

    if normal_components == 0 {
        bail!("root-only paths are not allowed");
    }

    if path.is_absolute() {
        if !allow_absolute {
            bail!("absolute paths are not allowed");
        }
        return Ok(path.to_path_buf());
    }

    if has_prefix || has_root {
        bail!("rooted or prefixed paths must be absolute and explicitly trusted");
    }

    Ok(relative)
}

fn canonicalize_existing_dir(path: &Utf8Path, label: &str) -> Result<Utf8PathBuf> {
    let canonical = canonicalize_existing_path(path, label)?;
    if !canonical.is_dir() {
        bail!("{label} must be a directory: {canonical}");
    }
    Ok(canonical)
}

fn canonicalize_existing_file(path: &Utf8Path, label: &str) -> Result<Utf8PathBuf> {
    let canonical = canonicalize_existing_path(path, label)?;
    if !canonical.is_file() {
        bail!("{label} must be a file: {canonical}");
    }
    Ok(canonical)
}

fn canonicalize_existing_path(path: &Utf8Path, label: &str) -> Result<Utf8PathBuf> {
    let canonical = fs::canonicalize(path.as_std_path())
        .with_context(|| format!("resolving {label} {path}"))?;
    canonical_utf8_path(canonical, label)
}

fn canonicalize_existing_candidate_or_parent(path: &Utf8Path, label: &str) -> Result<Utf8PathBuf> {
    let mut current = path.to_path_buf();
    loop {
        match fs::canonicalize(current.as_std_path()) {
            Ok(canonical) => return canonical_utf8_path(canonical, label),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if !current.pop() {
                    bail!("{label} path has no existing ancestor: {path}");
                }
            }
            Err(error) => {
                return Err(anyhow!(error)).with_context(|| format!("resolving {label} {path}"));
            }
        }
    }
}

fn canonical_utf8_path(path: PathBuf, label: &str) -> Result<Utf8PathBuf> {
    Utf8PathBuf::from_path_buf(process_safe_path(path))
        .map_err(|path| anyhow!("{label} path is not valid UTF-8: {}", path.display()))
}

fn process_safe_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};

        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next()
            && let Prefix::VerbatimDisk(disk) = prefix.kind()
        {
            let mut normalized = PathBuf::from(format!("{}:\\", char::from(disk)));
            for component in components {
                if !matches!(component, Component::RootDir) {
                    normalized.push(component.as_os_str());
                }
            }
            return normalized;
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;

    #[test]
    fn resolve_existing_relative_file_rejects_absolute_and_parent_paths() {
        let (_temp, root) = temp_utf8_dir();
        let file = root.join("file.txt");
        fs::write(&file, "content\n").unwrap();
        let roots = ContainmentRoots::from_existing_dirs([(root.as_path(), "test root")]).unwrap();

        let absolute_error = roots
            .resolve_existing_relative_file(&root, &file, "test file")
            .unwrap_err();
        let absolute_error = format!("{absolute_error:#}");
        assert!(
            absolute_error.contains("absolute paths are not allowed"),
            "{absolute_error}"
        );

        let parent_error = roots
            .resolve_existing_relative_file(&root, Utf8Path::new("../file.txt"), "test file")
            .unwrap_err();
        let parent_error = format!("{parent_error:#}");
        assert!(
            parent_error.contains("parent path components are not allowed"),
            "{parent_error}"
        );
    }

    #[test]
    fn resolve_existing_file_allows_contained_absolute_file() {
        let (_temp, root) = temp_utf8_dir();
        let file = root.join("file.txt");
        fs::write(&file, "content\n").unwrap();
        let roots = ContainmentRoots::from_existing_dirs([(root.as_path(), "test root")]).unwrap();

        let resolved = roots
            .resolve_existing_file(&root, &file, "test file")
            .unwrap();
        let expected = canonicalize_existing_file(&file, "test file").unwrap();

        assert_eq!(resolved, expected);
    }

    #[test]
    fn resolve_relative_or_missing_allows_missing_child_under_existing_contained_ancestor() {
        let (_temp, root) = temp_utf8_dir();
        fs::create_dir_all(root.join("artifacts")).unwrap();
        let roots = ContainmentRoots::from_existing_dirs([(root.as_path(), "test root")]).unwrap();

        let resolved = roots
            .resolve_relative_or_missing(
                &root,
                Utf8Path::new("artifacts/missing/output.json"),
                "test artifact",
            )
            .unwrap();

        assert_eq!(resolved, root.join("artifacts/missing/output.json"));
    }
}
