use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

use sha2::{Digest, Sha256};

use crate::git::GitRepo;
use crate::trust_store::sha256_hex;
use crate::workflows::types::HarnessKind;

const PROJECT_SKILL_ROOTS: &[&str] = &[
    ".agents/skills",
    ".gemini/antigravity-cli/skills",
    ".opencode/skills",
];
const GLOBAL_SKILL_ROOTS: &[&str] = &[
    ".agents/skills",
    ".codex/skills",
    ".gemini/antigravity-cli/skills",
    ".config/opencode/skills",
];
const SKILL_FILE: &str = "SKILL.md";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSkill {
    pub name: String,
    pub sources: Vec<Utf8PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedSkillSource {
    pub name: String,
    pub path: Utf8PathBuf,
    pub content_sha256: String,
}

impl PinnedSkillSource {
    pub fn resolve(registry: &SkillRegistry, name: &str) -> Result<Self> {
        let discovered = registry.require(name)?;
        let path = discovered
            .sources
            .first()
            .ok_or_else(|| anyhow!("skill '{name}' has no source path"))?;
        Self::from_skill_file(discovered.name.clone(), path)
    }

    pub fn from_skill_file(name: String, path: &Utf8Path) -> Result<Self> {
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("canonicalizing skill source '{path}'"))?;
        let canonical = Utf8PathBuf::from_path_buf(canonical)
            .map_err(|path| anyhow!("skill source path is not UTF-8: {}", path.display()))?;
        let bytes =
            fs::read(&canonical).with_context(|| format!("reading skill source '{canonical}'"))?;
        Ok(Self {
            name,
            path: canonical,
            content_sha256: sha256_hex(&bytes),
        })
    }

    pub fn verify(&self) -> Result<()> {
        self.read_verified_bytes().map(drop)
    }

    // Embed exactly the bytes we verified, even if the file changes afterwards.
    pub(crate) fn verified_contents(&self) -> Result<String> {
        String::from_utf8(self.read_verified_bytes()?)
            .with_context(|| format!("skill source '{}' is not UTF-8", self.path))
    }

    fn read_verified_bytes(&self) -> Result<Vec<u8>> {
        let bytes = fs::read(&self.path)
            .with_context(|| format!("verifying pinned skill source '{}'", self.path))?;
        let actual = sha256_hex(&bytes);
        if actual != self.content_sha256 {
            bail!(
                "pinned skill source '{}' for skill '{}' changed: expected SHA-256 {}, found {}",
                self.path,
                self.name,
                self.content_sha256,
                actual
            );
        }
        Ok(bytes)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillRegistry {
    skills: BTreeMap<String, DiscoveredSkill>,
    warnings: Vec<String>,
}

impl SkillRegistry {
    pub fn discover(base: &Utf8Path) -> Result<Self> {
        let base_canonical = base.canonicalize_utf8().unwrap_or_else(|_| base.to_owned());
        let git_root = GitRepo::discover(&base_canonical)?
            .map(|repo| repo.root.canonicalize_utf8().unwrap_or(repo.root));
        Self::discover_with_git_root(base, git_root.as_deref())
    }

    /// Discover without spawning Git when the caller already knows the
    /// repository root. `None` means the base is not inside a repository.
    pub(crate) fn discover_with_git_root(
        base: &Utf8Path,
        git_root: Option<&Utf8Path>,
    ) -> Result<Self> {
        let mut registry = Self::default();
        for root in skill_search_roots_with_git_root(base, home_dir(), git_root)? {
            registry.scan_root(&root);
        }
        Ok(registry)
    }

    pub(crate) fn claude(base: &Utf8Path) -> Result<Self> {
        let base_canonical = base.canonicalize_utf8().unwrap_or_else(|_| base.to_owned());
        let git_root = GitRepo::discover(&base_canonical)?
            .map(|repo| repo.root.canonicalize_utf8().unwrap_or(repo.root));
        Self::claude_with_git_root(base, git_root.as_deref())
    }

    pub(crate) fn claude_with_git_root(
        base: &Utf8Path,
        git_root: Option<&Utf8Path>,
    ) -> Result<Self> {
        use crate::claude_trust::{Action, update};
        let mut registry = Self::default();
        if !update(base, Action::Inspect, None).is_ok_and(|g| g.repository) {
            return Ok(registry);
        }
        for dir in project_scan_dirs_with_git_root(base, git_root)?
            .into_iter()
            .chain(home_dir())
        {
            registry.scan_root(&dir.join(".claude/skills"));
        }
        Ok(registry)
    }

    /// Claude-gated discovery using the workspace repository context. Only the
    /// display cache calls this; launch authorization still verifies freshly.
    pub(crate) fn claude_with_context(
        base: &Utf8Path,
        context: &crate::git::RepoContext,
    ) -> Result<Self> {
        let mut registry = Self::default();
        if !crate::claude_trust::repository_trusted_with_context(context)
            .is_ok_and(|trusted| trusted)
        {
            return Ok(registry);
        }
        for dir in project_scan_dirs_with_git_root(base, Some(context.root.as_path()))?
            .into_iter()
            .chain(home_dir())
        {
            registry.scan_root(&dir.join(".claude/skills"));
        }
        Ok(registry)
    }

    /// Path-and-metadata manifest over every scan root (project, global, and
    /// Claude-gated). Comparing fingerprints lets callers skip re-parsing
    /// unchanged skill files; a changed manifest may still parse to the
    /// same names, which is safe (just a re-parse).
    #[allow(dead_code)]
    pub(crate) fn manifest_fingerprint(base: &Utf8Path) -> Result<String> {
        let base_canonical = base.canonicalize_utf8().unwrap_or_else(|_| base.to_owned());
        let git_root = GitRepo::discover(&base_canonical)?
            .map(|repo| repo.root.canonicalize_utf8().unwrap_or(repo.root));
        Self::manifest_fingerprint_with_git_root(base, git_root.as_deref())
    }

    /// Manifest check using an already-resolved Git root. `None` is the
    /// ordinary outside-repository state and performs no Git lookup.
    pub(crate) fn manifest_fingerprint_with_git_root(
        base: &Utf8Path,
        git_root: Option<&Utf8Path>,
    ) -> Result<String> {
        let project_dirs = project_scan_dirs_with_git_root(base, git_root)?;
        let mut roots = Vec::new();
        for dir in &project_dirs {
            for root in PROJECT_SKILL_ROOTS {
                roots.push(dir.join(root));
            }
            roots.push(dir.join(".claude/skills"));
        }
        if let Some(home) = home_dir() {
            for root in GLOBAL_SKILL_ROOTS {
                roots.push(home.join(root));
            }
            roots.push(home.join(".claude/skills"));
        }
        let mut hasher = Sha256::new();
        for root in &roots {
            hasher.update(root.as_str().as_bytes());
            hasher.update(b"\0");
            let mut entries = match fs::read_dir(root) {
                Ok(entries) => entries
                    .filter_map(|entry| {
                        entry
                            .ok()
                            .and_then(|entry| Utf8PathBuf::from_path_buf(entry.path()).ok())
                    })
                    .collect::<Vec<_>>(),
                Err(_) => continue,
            };
            entries.sort();
            for entry in entries {
                if !entry.is_dir() {
                    continue;
                }
                hasher.update(entry.as_str().as_bytes());
                match fs::metadata(entry.join(SKILL_FILE)) {
                    Ok(metadata) => {
                        hasher.update(metadata.len().to_le_bytes());
                        if let Ok(modified) = metadata.modified()
                            && let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH)
                        {
                            hasher.update(elapsed.as_secs().to_le_bytes());
                            hasher.update(elapsed.subsec_nanos().to_le_bytes());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        hasher.update(b"absent");
                    }
                    Err(error) => {
                        hasher.update(format!("{error:?}").as_bytes());
                    }
                }
            }
        }
        Ok(format!("{:x}", hasher.finalize()))
    }

    /// Copilot native roots. Project customization is trust-gated exactly
    /// like Claude: without repository trust no skills are discovered.
    pub(crate) fn copilot(base: &Utf8Path) -> Result<Self> {
        Self::copilot_with_home(base, home_dir())
    }

    pub(crate) fn copilot_with_home(base: &Utf8Path, home: Option<Utf8PathBuf>) -> Result<Self> {
        let mut registry = Self::default();
        if !crate::copilot_trust::trusted(base) {
            return Ok(registry);
        }
        const PROJECT_ROOTS: &[&str] = &[".github/skills", ".agents/skills", ".claude/skills"];
        const PERSONAL_ROOTS: &[&str] = &[".copilot/skills", ".agents/skills", ".claude/skills"];
        let base_canonical = base.canonicalize_utf8().unwrap_or_else(|_| base.to_owned());
        let git_root = GitRepo::discover(&base_canonical)?
            .map(|repo| repo.root.canonicalize_utf8().unwrap_or(repo.root));
        for dir in project_scan_dirs_with_git_root(base, git_root.as_deref())? {
            for root in PROJECT_ROOTS {
                registry.scan_root(&dir.join(root));
            }
        }
        if let Some(home) = home {
            for root in PERSONAL_ROOTS {
                registry.scan_root(&home.join(root));
            }
        }
        Ok(registry)
    }

    pub fn discover_with_home(base: &Utf8Path, home: Option<Utf8PathBuf>) -> Result<Self> {
        let mut registry = Self::default();
        for root in skill_search_roots(base, home)? {
            registry.scan_root(&root);
        }
        Ok(registry)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.skills.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&DiscoveredSkill> {
        self.skills.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.skills.keys().map(String::as_str)
    }

    pub fn skills(&self) -> impl Iterator<Item = &DiscoveredSkill> {
        self.skills.values()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn require(&self, name: &str) -> Result<&DiscoveredSkill> {
        validate_skill_name(name)?;
        self.get(name).ok_or_else(|| {
            let discovered = self.names().collect::<Vec<_>>().join(", ");
            if discovered.is_empty() {
                anyhow!("skill '{name}' was not discovered in project or global skill roots")
            } else {
                anyhow!(
                    "skill '{name}' was not discovered in project or global skill roots; discovered: {discovered}"
                )
            }
        })
    }

    fn scan_root(&mut self, root: &Utf8Path) {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                self.warnings
                    .push(format!("skill root ignored at {root}: {error}"));
                return;
            }
        };

        for entry in entries {
            let path = match skill_entry_path(root, entry.map(|entry| entry.path())) {
                Ok(path) => path,
                Err(warning) => {
                    self.warnings.push(warning);
                    continue;
                }
            };
            if !path.is_dir() {
                continue;
            }
            match read_skill_at(&path) {
                Ok(Some(skill)) => self.insert(skill),
                Ok(None) => {}
                Err(error) => self
                    .warnings
                    .push(format!("skill ignored at {path}: {error:#}")),
            }
        }
    }

    fn insert(&mut self, skill: DiscoveredSkill) {
        match self.skills.get_mut(&skill.name) {
            Some(existing) => existing.sources.extend(skill.sources),
            None => {
                self.skills.insert(skill.name.clone(), skill);
            }
        }
    }
}

fn skill_entry_path(
    root: &Utf8Path,
    path: std::io::Result<PathBuf>,
) -> std::result::Result<Utf8PathBuf, String> {
    match path {
        Ok(path) => Utf8PathBuf::from_path_buf(path)
            .map_err(|path| format!("non-UTF-8 skill path ignored: {}", path.display())),
        Err(error) => Err(format!("skill entry ignored under {root}: {error}")),
    }
}

pub fn validate_skill_name(name: &str) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("skill name cannot be empty");
    }
    if trimmed != name {
        bail!("skill name '{name}' cannot contain leading or trailing whitespace");
    }
    let mut chars = name.chars();
    let first = chars.next().expect("empty names returned above");
    if !first.is_ascii_alphanumeric() {
        bail!("skill name '{name}' must start with an ASCII letter or digit");
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        bail!("skill name '{name}' may contain only ASCII letters, digits, '-' and '_'");
    }
    Ok(())
}

pub fn apply_skill_prompt(harness: HarnessKind, skill: Option<&str>, prompt: &str) -> String {
    let Some(skill) = skill else {
        return prompt.to_owned();
    };
    let token = skill_command_token(harness, skill);
    let prompt = prompt.trim_start();
    if prompt.is_empty() {
        token
    } else {
        format!("{token} {prompt}")
    }
}

pub fn skill_command_token(harness: HarnessKind, skill: &str) -> String {
    match harness.real_kind() {
        HarnessKind::Codex | HarnessKind::FakeCodex => format!("${skill}"),
        HarnessKind::Antigravity | HarnessKind::FakeAntigravity => format!("/{skill}"),
        HarnessKind::Muse
        | HarnessKind::Claude
        | HarnessKind::Copilot
        | HarnessKind::OpenCode
        | HarnessKind::FakeOpenCode
        | HarnessKind::FakeCopilot
        | HarnessKind::FakeMuse => format!("/{skill}"),
    }
}

fn read_skill_at(path: &Utf8Path) -> Result<Option<DiscoveredSkill>> {
    let skill_file = path.join(SKILL_FILE);
    let text = match fs::read_to_string(&skill_file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("reading {skill_file}")),
    };
    let name = skill_name_from_text(&text, path.file_name().unwrap_or_default())
        .with_context(|| format!("parsing {skill_file}"))?;
    validate_skill_name(&name)?;
    Ok(Some(DiscoveredSkill {
        name,
        sources: vec![skill_file],
    }))
}

fn skill_name_from_text(text: &str, fallback: &str) -> Result<String> {
    let Some(frontmatter) = frontmatter(text)? else {
        return Ok(fallback.to_owned());
    };
    let metadata: SkillMetadata = yaml_serde::from_str(&frontmatter)?;
    Ok(metadata
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| fallback.to_owned()))
}

fn frontmatter(text: &str) -> Result<Option<String>> {
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Ok(None);
    };
    if first.trim_end_matches('\r') != "---" {
        return Ok(None);
    }
    let mut frontmatter = String::new();
    for line in lines {
        if line.trim_end_matches('\r') == "---" {
            return Ok(Some(frontmatter));
        }
        frontmatter.push_str(line);
        frontmatter.push('\n');
    }
    bail!("frontmatter starts with '---' but has no closing delimiter")
}

fn skill_search_roots(base: &Utf8Path, home: Option<Utf8PathBuf>) -> Result<Vec<Utf8PathBuf>> {
    let base_canonical = base.canonicalize_utf8().unwrap_or_else(|_| base.to_owned());
    let git_root = GitRepo::discover(&base_canonical)?
        .map(|repo| repo.root.canonicalize_utf8().unwrap_or(repo.root));
    skill_search_roots_with_git_root(base, home, git_root.as_deref())
}

fn skill_search_roots_with_git_root(
    base: &Utf8Path,
    home: Option<Utf8PathBuf>,
    git_root: Option<&Utf8Path>,
) -> Result<Vec<Utf8PathBuf>> {
    let mut roots = Vec::new();
    for project_dir in project_scan_dirs_with_git_root(base, git_root)? {
        for root in PROJECT_SKILL_ROOTS {
            roots.push(project_dir.join(root));
        }
    }
    if let Some(home) = home {
        for root in GLOBAL_SKILL_ROOTS {
            roots.push(home.join(root));
        }
    }
    Ok(roots)
}

fn project_scan_dirs_with_git_root(
    base: &Utf8Path,
    git_root: Option<&Utf8Path>,
) -> Result<Vec<Utf8PathBuf>> {
    let base = base.canonicalize_utf8().unwrap_or_else(|_| base.to_owned());
    let git_root =
        git_root.map(|root| root.canonicalize_utf8().unwrap_or_else(|_| root.to_owned()));
    let Some(git_root) = git_root else {
        return Ok(vec![base]);
    };

    let mut dirs = Vec::new();
    let mut current = Some(base.as_path());
    while let Some(dir) = current {
        dirs.push(dir.to_path_buf());
        if dir == git_root {
            break;
        }
        current = dir.parent();
    }
    Ok(dirs)
}

fn home_dir() -> Option<Utf8PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .and_then(|value| Utf8PathBuf::from_path_buf(value.into()).ok())
}

#[derive(Debug, Deserialize)]
struct SkillMetadata {
    name: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tempfile::tempdir;

    use crate::test_support::temp_git_repo;

    use super::*;

    #[test]
    fn manifest_fingerprint_changes_only_with_skill_files() {
        let (_temp, base) = temp_git_repo();
        let root = base.join(".agents/skills/demo");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("SKILL.md");
        fs::write(&file, "name: demo\n").unwrap();
        let first = SkillRegistry::manifest_fingerprint(&base).unwrap();
        let again = SkillRegistry::manifest_fingerprint(&base).unwrap();
        assert_eq!(first, again);
        fs::write(&file, "name: demo-renamed\n").unwrap();
        let changed = SkillRegistry::manifest_fingerprint(&base).unwrap();
        assert_ne!(first, changed);
    }

    #[test]
    fn validates_skill_names() {
        validate_skill_name("grill-me").unwrap();
        validate_skill_name("Skill_2").unwrap();

        assert!(validate_skill_name("").is_err());
        assert!(validate_skill_name(" skill").is_err());
        assert!(validate_skill_name("bad/skill").is_err());
        assert!(validate_skill_name("-bad").is_err());
    }

    #[test]
    fn formats_skill_prompts_for_harnesses() {
        assert_eq!(
            apply_skill_prompt(HarnessKind::Codex, Some("grill-me"), "task"),
            "$grill-me task"
        );
        assert_eq!(
            apply_skill_prompt(HarnessKind::Antigravity, Some("grill-me"), "task"),
            "/grill-me task"
        );
        assert_eq!(
            apply_skill_prompt(HarnessKind::Codex, Some("grill-me"), "   "),
            "$grill-me"
        );
        assert_eq!(apply_skill_prompt(HarnessKind::Codex, None, "task"), "task");
    }

    #[test]
    fn discovers_project_and_global_skills_with_deduped_names() {
        let project = tempdir().unwrap();
        let project = Utf8PathBuf::from_path_buf(project.path().to_path_buf()).unwrap();
        let home = tempdir().unwrap();
        let home = Utf8PathBuf::from_path_buf(home.path().to_path_buf()).unwrap();

        write_skill(
            &project.join(".agents/skills/grill-me"),
            "---\nname: grill-me\n---\nbody\n",
        );
        write_skill(
            &project.join(".claude/skills/claude-plan"),
            "---\ndescription: no explicit name\n---\nbody\n",
        );
        write_skill(
            &home.join(".claude/skills/global-claude"),
            "---\nname: global-claude\n---\nbody\n",
        );
        write_skill(
            &home.join(".codex/skills/grill-me"),
            "---\nname: grill-me\n---\nbody\n",
        );
        write_skill(
            &home.join(".config/opencode/skills/open-skill"),
            "---\nname: open-skill\n---\nbody\n",
        );
        write_skill(
            &home.join(".gemini/antigravity-cli/skills/agy-skill"),
            "---\nname: agy-skill\n---\nbody\n",
        );

        let registry = SkillRegistry::discover_with_home(&project, Some(home)).unwrap();
        assert_eq!(
            registry.names().collect::<Vec<_>>(),
            ["agy-skill", "grill-me", "open-skill"]
        );
        assert_eq!(registry.get("grill-me").unwrap().sources.len(), 2);
        assert!(registry.warnings().is_empty());
    }

    #[test]
    fn copilot_skills_require_trust_and_use_native_roots() {
        let (_temp, root) = temp_git_repo();
        write_skill(
            &root.join(".github/skills/gh-skill"),
            "---\nname: gh-skill\n---\nbody\n",
        );
        let home = tempdir().unwrap();
        let home = Utf8PathBuf::from_path_buf(home.path().to_path_buf()).unwrap();
        write_skill(
            &home.join(".copilot/skills/personal-skill"),
            "---\nname: personal-skill\n---\nbody\n",
        );
        // Untrusted: no discovery from any root.
        let untrusted = SkillRegistry::copilot_with_home(&root, Some(home.clone())).unwrap();
        assert!(untrusted.names().next().is_none());
        // Trusted: native project and personal roots.
        crate::copilot_trust::update_scoped(
            &root,
            crate::copilot_trust::Action::Grant,
            crate::copilot_trust::Scope::Repository,
        )
        .unwrap();
        let trusted = SkillRegistry::copilot_with_home(&root, Some(home)).unwrap();
        assert!(trusted.contains("gh-skill"));
        assert!(trusted.contains("personal-skill"));
        let pin = PinnedSkillSource::resolve(&trusted, "gh-skill").unwrap();
        pin.verify().unwrap();
    }

    #[test]
    fn pinned_skill_source_uses_canonical_skill_file_and_sha256() {
        let project = tempdir().unwrap();
        let project = Utf8PathBuf::from_path_buf(project.path().to_path_buf()).unwrap();
        let skill_file = project.join(".agents/skills/source-skill/SKILL.md");
        write_skill(
            &skill_file.parent().unwrap().to_path_buf(),
            "---\nname: source-skill\n---\nbody\n",
        );

        let registry = SkillRegistry::discover_with_home(&project, None).unwrap();
        let pin = PinnedSkillSource::resolve(&registry, "source-skill").unwrap();

        assert_eq!(pin.name, "source-skill");
        assert_eq!(pin.path, skill_file.canonicalize_utf8().unwrap());
        assert_eq!(
            pin.content_sha256,
            "5b87aeb4871f58b2ca367525e36c307c9ac9262d89084ecbb87ae0017f63b306"
        );
        pin.verify().unwrap();
        assert_eq!(
            pin.verified_contents().unwrap(),
            fs::read_to_string(&skill_file).unwrap()
        );
        fs::write(&skill_file, "modified").unwrap();
        assert!(pin.verified_contents().is_err());
    }

    #[test]
    fn invalid_metadata_is_reported_without_poisoning_registry() {
        let project = tempdir().unwrap();
        let project = Utf8PathBuf::from_path_buf(project.path().to_path_buf()).unwrap();
        write_skill(
            &project.join(".agents/skills/good"),
            "---\nname: good\n---\nbody\n",
        );
        write_skill(
            &project.join(".agents/skills/bad"),
            "---\nname: bad skill\n---\nbody\n",
        );

        let registry = SkillRegistry::discover_with_home(&project, None).unwrap();
        assert!(registry.contains("good"));
        assert!(!registry.contains("bad skill"));
        assert_eq!(registry.warnings().len(), 1);
        assert!(registry.require("bad skill").is_err());
    }

    #[test]
    fn require_reports_empty_and_discovered_skill_sets() {
        let empty = SkillRegistry::default();
        let empty_error = empty.require("missing").unwrap_err().to_string();
        assert!(empty_error.contains("was not discovered"));
        assert!(!empty_error.contains("discovered:"));

        let mut registry = SkillRegistry::default();
        registry.insert(DiscoveredSkill {
            name: "known".to_owned(),
            sources: vec![Utf8PathBuf::from("known/SKILL.md")],
        });

        assert_eq!(registry.skills().next().unwrap().name, "known");
        assert_eq!(registry.require("known").unwrap().name, "known");
        let missing_error = registry.require("missing").unwrap_err().to_string();
        assert!(missing_error.contains("discovered: known"));
        assert!(
            registry
                .require(" bad")
                .unwrap_err()
                .to_string()
                .contains("whitespace")
        );
    }

    #[test]
    fn skill_file_parser_uses_fallbacks_and_reports_bad_frontmatter() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let no_file = root.join("no-file");
        fs::create_dir_all(&no_file).unwrap();
        assert_eq!(read_skill_at(&no_file).unwrap(), None);

        let fallback = root.join("fallback-name");
        write_skill(&fallback, "plain skill body\n");
        assert_eq!(
            read_skill_at(&fallback).unwrap().unwrap().name,
            "fallback-name"
        );

        let blank_name = root.join("blank-name");
        write_skill(&blank_name, "---\nname: ' '\n---\nbody\n");
        assert_eq!(
            read_skill_at(&blank_name).unwrap().unwrap().name,
            "blank-name"
        );

        let bad_yaml = root.join("bad-yaml");
        write_skill(&bad_yaml, "---\nname: [\n---\nbody\n");
        assert!(
            read_skill_at(&bad_yaml)
                .unwrap_err()
                .to_string()
                .contains("parsing")
        );

        assert!(frontmatter("").unwrap().is_none());
        assert!(frontmatter("plain\r\n---\r\n").unwrap().is_none());
        assert_eq!(
            frontmatter("---\r\nname: crlf\r\n---\r\n")
                .unwrap()
                .unwrap(),
            "name: crlf\n"
        );
        assert!(frontmatter("---\nname: missing close\n").is_err());
    }

    #[test]
    fn scanner_warns_for_unreadable_roots_and_ignores_non_skill_entries() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut registry = SkillRegistry::default();

        let file_root = root.join("file-root");
        fs::write(&file_root, "not a directory").unwrap();
        registry.scan_root(&file_root);
        assert_eq!(registry.warnings().len(), 1);
        assert!(registry.warnings()[0].contains("skill root ignored"));

        let scan_root = root.join("skills");
        fs::create_dir_all(&scan_root).unwrap();
        fs::write(scan_root.join("README.md"), "ignored").unwrap();
        fs::create_dir_all(scan_root.join("empty-dir")).unwrap();
        fs::create_dir_all(scan_root.join("unreadable-skill").join(SKILL_FILE)).unwrap();
        write_skill(
            &scan_root.join("valid-dir"),
            "---\nname: valid\n---\nbody\n",
        );
        registry.scan_root(&scan_root);

        assert!(registry.contains("valid"));
        assert_eq!(registry.get("valid").unwrap().sources.len(), 1);
        assert!(
            registry
                .warnings()
                .iter()
                .any(|warning| warning.contains("unreadable-skill"))
        );
    }

    #[test]
    fn skill_entry_path_reports_entry_and_encoding_errors() {
        let root = Utf8Path::new("skills");
        let entry_warning = skill_entry_path(
            root,
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "blocked",
            )),
        )
        .unwrap_err();
        assert!(entry_warning.contains("skill entry ignored under skills"));
        assert!(entry_warning.contains("blocked"));

        let path_warning = skill_entry_path(root, Ok(non_utf8_path_buf())).unwrap_err();
        assert!(path_warning.contains("non-UTF-8 skill path ignored"));
    }

    #[test]
    fn skill_search_roots_scan_nested_paths_until_git_root() {
        let (_repo_temp, repo) = temp_git_repo();
        let nested = repo.join("a/b/c");
        fs::create_dir_all(&nested).unwrap();
        let canonical_nested = nested.canonicalize_utf8().unwrap();
        let canonical_repo = repo.canonicalize_utf8().unwrap();
        let home = Utf8PathBuf::from("home");

        let roots = skill_search_roots(&nested, Some(home.clone())).unwrap();

        assert!(roots.contains(&canonical_nested.join(".agents/skills")));
        assert!(roots.contains(&canonical_repo.join(".agents/skills")));
        assert!(!roots.contains(&canonical_repo.parent().unwrap().join(".agents/skills")));
        assert!(roots.contains(&home.join(".codex/skills")));
        assert!(roots.contains(&home.join(".gemini/antigravity-cli/skills")));
    }

    fn write_skill(dir: &Utf8Path, text: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(SKILL_FILE), text).unwrap();
    }

    #[cfg(unix)]
    fn non_utf8_path_buf() -> PathBuf {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        PathBuf::from(OsString::from_vec(vec![b's', b'k', b'i', b'l', b'l', 0xFF]))
    }

    #[cfg(windows)]
    fn non_utf8_path_buf() -> PathBuf {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        PathBuf::from(OsString::from_wide(&[b's' as u16, b'k' as u16, 0xD800]))
    }
}
