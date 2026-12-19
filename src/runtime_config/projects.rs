use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

use crate::artifacts::write_atomic_text;
use crate::json_object::JsonObject;

const PROJECTS_VERSION: u32 = 1;
#[cfg_attr(test, allow(dead_code))]
const PROJECTS_FILE: &str = "projects.json";
const PROJECTS_LOCK_FILE: &str = "projects.lock";

const _: () = assert!(PROJECTS_VERSION == 1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProjects {
    version: u32,
    projects: Vec<JsonObject<RawProject>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    path: String,
}

#[derive(Debug, Serialize)]
struct ProjectsDocument<'a> {
    version: u32,
    projects: Vec<ProjectDocumentEntry<'a>>,
}

#[derive(Debug, Serialize)]
struct ProjectDocumentEntry<'a> {
    path: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectRegistration {
    pub(crate) projects: Vec<Utf8PathBuf>,
    pub(crate) wrote: bool,
}

/// Resolve `~/.forgra/projects.json` from an absolute home directory.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn path() -> Result<PathBuf> {
    std::env::home_dir()
        .filter(|path| path.is_absolute())
        .map(|home| home.join(".forgra").join(PROJECTS_FILE))
        .context("could not resolve home directory")
}

/// Load the ordered project list. A missing file is an empty registry.
/// Invalid documents are reported and left untouched.
pub(crate) fn load(path: &Path) -> Result<Vec<Utf8PathBuf>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    parse(&text).with_context(|| format!("validating {}", path.display()))
}

/// Register the startup folder at the front of the list and return the complete
/// resulting list. The read-modify-write transaction is serialized with the
/// sibling `projects.lock` file and writes only when the document changes.
pub(crate) fn register(path: &Path, startup: &Utf8Path) -> Result<ProjectRegistration> {
    let startup = normalize_absolute_path(startup)?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("project registry path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    let lock_path = path.with_file_name(PROJECTS_LOCK_FILE);
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("opening project registry lock {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking project registry {}", lock_path.display()))?;

    // Re-read under the lock so concurrent Forgra startups cannot lose entries.
    let existing = load(path)?;
    let projects = register_entry(existing.clone(), &startup);
    let changed = projects != existing;
    if changed {
        let document = ProjectsDocument {
            version: PROJECTS_VERSION,
            projects: projects
                .iter()
                .map(|project| ProjectDocumentEntry {
                    path: project.as_str(),
                })
                .collect(),
        };
        let text =
            serde_json::to_string_pretty(&document).context("serializing project registry")?;
        write_atomic_text(path, &text)?;
    }
    drop(lock);
    Ok(ProjectRegistration {
        projects,
        wrote: changed,
    })
}

fn parse(text: &str) -> Result<Vec<Utf8PathBuf>> {
    let raw = serde_json::from_str::<JsonObject<RawProjects>>(text)
        .context("parsing project registry")?
        .0;
    ensure!(
        raw.version == PROJECTS_VERSION,
        "unsupported project registry version {} (expected {})",
        raw.version,
        PROJECTS_VERSION
    );
    raw.projects
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let raw = entry.0;
            parse_stored_path(&raw.path)
                .with_context(|| format!("invalid project entry {}", index + 1))
        })
        .collect()
}

fn parse_stored_path(raw: &str) -> Result<Utf8PathBuf> {
    let normalized = normalize_absolute_path(Utf8Path::new(raw))?;
    ensure!(
        normalized.as_str() == raw,
        "project path must be stored in clean normalized form: {raw}"
    );
    Ok(normalized)
}

/// Normalize an absolute UTF-8 path lexically, removing Windows verbatim
/// prefixes, current-directory components and redundant separators.
pub(crate) fn normalize_absolute_path(path: &Utf8Path) -> Result<Utf8PathBuf> {
    let raw = path.as_str();
    ensure!(!raw.is_empty(), "project path must not be empty");
    ensure!(!raw.contains('\0'), "project path must not contain NUL");
    let stripped = strip_windows_verbatim(Path::new(raw));
    ensure!(
        stripped.is_absolute(),
        "project path must be absolute: {raw}"
    );
    let mut normalized = PathBuf::new();
    for component in stripped.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Utf8PathBuf::from_path_buf(normalized)
        .map_err(|path| anyhow!("project path is not valid UTF-8: {}", path.display()))
}

#[cfg(windows)]
fn strip_windows_verbatim(path: &Path) -> PathBuf {
    use std::path::Prefix;

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path.to_path_buf();
    };
    let mut normalized = match prefix.kind() {
        Prefix::VerbatimDisk(disk) => PathBuf::from(format!("{}:\\", char::from(disk))),
        Prefix::VerbatimUNC(server, share) => PathBuf::from(format!(
            "\\\\{}\\{}",
            server.to_string_lossy(),
            share.to_string_lossy()
        )),
        _ => return path.to_path_buf(),
    };
    for component in components {
        if !matches!(component, Component::RootDir) {
            normalized.push(component.as_os_str());
        }
    }
    normalized
}

#[cfg(not(windows))]
fn strip_windows_verbatim(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// Canonicalized filesystem identity, converted back to a clean normalized
/// absolute UTF-8 path.
pub(crate) fn filesystem_identity(path: &Utf8Path) -> Result<Utf8PathBuf> {
    let canonical = fs::canonicalize(path.as_std_path())
        .with_context(|| format!("resolving path identity for {path}"))?;
    let canonical = Utf8PathBuf::from_path_buf(canonical)
        .map_err(|path| anyhow!("canonical path is not valid UTF-8: {}", path.display()))?;
    normalize_absolute_path(&canonical)
}

fn normalized_comparison_key(path: &Utf8Path) -> String {
    let normalized = normalize_absolute_path(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        normalized.as_str().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized.as_str().to_owned()
    }
}

fn paths_equivalent(left: &Utf8Path, right: &Utf8Path) -> bool {
    match (filesystem_identity(left), filesystem_identity(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => normalized_comparison_key(left) == normalized_comparison_key(right),
    }
}

fn register_entry(existing: Vec<Utf8PathBuf>, startup: &Utf8PathBuf) -> Vec<Utf8PathBuf> {
    let mut accepted = false;
    let mut others = Vec::with_capacity(existing.len());
    for entry in existing {
        if paths_equivalent(&entry, startup) {
            if accepted {
                continue;
            }
            accepted = true;
        } else {
            others.push(entry);
        }
    }
    let mut projects = Vec::with_capacity(others.len() + 1);
    projects.push(startup.clone());
    projects.extend(others);
    projects
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use super::*;
    use crate::test_support::temp_utf8_dir;

    fn registry_path(root: &Utf8Path) -> PathBuf {
        root.join(".forgra/projects.json").into_std_path_buf()
    }

    fn raw_document(path: &Utf8Path) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn missing_file_is_empty_and_registration_creates_normalized_document() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        assert!(load(&path).unwrap().is_empty());
        assert!(!path.exists());

        let startup = root.join("repo").join("nested");
        fs::create_dir_all(&startup).unwrap();
        let clean_startup = normalize_absolute_path(&startup).unwrap();
        let registration = register(&path, &startup).unwrap();
        assert!(registration.wrote);
        assert_eq!(registration.projects, vec![clean_startup.clone()]);
        assert_eq!(
            raw_document(Utf8Path::from_path(&path).unwrap()),
            serde_json::json!({
                "version": 1,
                "projects": [{"path": clean_startup.as_str()}]
            })
        );
        assert_eq!(load(&path).unwrap(), vec![clean_startup]);

        let dotted = Utf8PathBuf::from(format!("{}/./nested/", root.join("repo").as_str()));
        let repeated = register(&path, &dotted).unwrap();
        assert!(
            !repeated.wrote,
            "clean identical registration must not rewrite"
        );
        assert_eq!(repeated.projects, load(&path).unwrap());
    }

    #[test]
    fn repeated_and_equivalent_paths_deduplicate_and_move_to_front() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        let repo = root.join("Repo");
        let other = root.join("Other");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&other).unwrap();

        register(&path, &repo).unwrap();
        register(&path, &other).unwrap();
        assert_eq!(load(&path).unwrap(), vec![other.clone(), repo.clone()]);

        let moved = register(&path, &repo).unwrap();
        assert!(moved.wrote);
        assert_eq!(moved.projects, vec![repo.clone(), other.clone()]);
        assert_eq!(load(&path).unwrap(), vec![repo.clone(), other.clone()]);

        // The same existing folder reached through a different spelling deduplicates
        // by filesystem identity and updates to the current spelling.
        #[cfg(windows)]
        let alternate_spelling = Utf8PathBuf::from(repo.as_str().to_ascii_uppercase());
        #[cfg(unix)]
        let alternate_spelling = {
            let link = root.join("repo-link");
            if std::os::unix::fs::symlink(&repo, &link).is_err() {
                return;
            }
            link
        };
        let updated = register(&path, &alternate_spelling).unwrap();
        assert!(updated.wrote);
        assert_eq!(
            updated.projects,
            vec![alternate_spelling.clone(), other.clone()]
        );
        assert_eq!(load(&path).unwrap(), updated.projects);
    }

    #[test]
    fn missing_folders_remain_valid_stored_paths() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        let missing = root.join("gone/project");
        let registration = register(&path, &missing).unwrap();
        assert_eq!(registration.projects, vec![missing.clone()]);
        assert_eq!(load(&path).unwrap(), vec![missing]);
    }

    #[test]
    fn concurrent_registrations_preserve_every_entry() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        let count = 8;
        let dirs = (0..count)
            .map(|index| {
                let dir = root.join(format!("project-{index}"));
                fs::create_dir_all(&dir).unwrap();
                dir
            })
            .collect::<Vec<_>>();
        let barrier = Arc::new(Barrier::new(count));
        let handles = dirs
            .iter()
            .cloned()
            .map(|dir| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    register(&path, &dir).unwrap();
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().unwrap();
        }
        let projects = load(&path).unwrap();
        assert_eq!(projects.len(), count);
        for dir in dirs {
            assert!(projects.contains(&dir), "missing {dir} in {projects:?}");
        }
        assert_eq!(
            projects.len(),
            projects
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        );
    }

    #[test]
    fn invalid_or_newer_documents_remain_untouched_and_block_writes() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        let startup = root.join("project");
        fs::create_dir_all(&startup).unwrap();
        let invalid_documents = [
            "{".to_owned(),
            r#"{"version":1,"projects":[{"path":"relative/project"}]}"#.to_owned(),
            r#"{"version":1,"projects":[{"path":"/tmp/ok","extra":true}]}"#.to_owned(),
            r#"{"version":1,"projects":[{"path":"/tmp/ok"},{"path":"/tmp/ok"}],"extra":true}"#
                .to_owned(),
            r#"{"version":2,"projects":[]}"#.to_owned(),
            r#"[[1,[]]]"#.to_owned(),
            r#"{"version":1,"projects":[["/tmp/ok"]]}"#.to_owned(),
        ];
        for document in invalid_documents {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &document).unwrap();
            assert!(load(&path).is_err(), "expected invalid: {document}");
            assert!(
                register(&path, &startup).is_err(),
                "expected reject: {document}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), document);
        }
    }

    #[test]
    fn injected_atomic_write_failure_preserves_the_previous_file() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        register(&path, &first).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        {
            let _fault = crate::artifacts::set_before_persist_fault_hook(|target| {
                if target.ends_with("projects.json") {
                    anyhow::bail!("injected projects write failure");
                }
                Ok(())
            });
            assert!(register(&path, &second).is_err());
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(load(&path).unwrap(), vec![first]);
    }

    #[test]
    fn unchanged_registration_does_not_write() {
        let (_temp, root) = temp_utf8_dir();
        let path = registry_path(&root);
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        register(&path, &project).unwrap();
        let _fault = crate::artifacts::set_before_persist_fault_hook(|target| {
            if target.ends_with("projects.json") {
                anyhow::bail!("registration must not rewrite an unchanged document");
            }
            Ok(())
        });
        let result = register(&path, &project).unwrap();
        assert!(!result.wrote);
        assert_eq!(result.projects, vec![project]);
    }

    #[test]
    fn path_normalization_strips_verbatim_prefixes_and_parent_components() {
        let (_temp, root) = temp_utf8_dir();
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let dotted = Utf8PathBuf::from(format!("{}/./sub/..", repo.as_str()));
        assert_eq!(normalize_absolute_path(&dotted).unwrap(), repo);
        #[cfg(windows)]
        {
            let verbatim = Utf8PathBuf::from(format!("\\\\?\\{}", repo.as_str()));
            assert_eq!(normalize_absolute_path(&verbatim).unwrap(), repo);
            assert!(
                !normalize_absolute_path(&verbatim)
                    .unwrap()
                    .as_str()
                    .starts_with(r"\\?\")
            );
        }
        assert!(normalize_absolute_path(Utf8Path::new("relative")).is_err());
    }
}
