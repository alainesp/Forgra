use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;

use camino::{Utf8Path, Utf8PathBuf};

use crate::git::run_git_status_at;

#[allow(dead_code)]
#[path = "../tests/support/temp_dir.rs"]
mod temp_dir;

pub(crate) use temp_dir::{TestTempDir, git_ceiling_directories_value, test_temp_root};

pub(crate) fn stage_fake_harness_base() -> std::io::Result<PathBuf> {
    temp_dir::stage_fake_harness_base(fixtures::FAKE_HARNESS)
}

pub(crate) fn link_fake_harness(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    temp_dir::link_fake_harness(dir, name, fixtures::FAKE_HARNESS)
}

pub(crate) static ENV_LOCK: StdMutex<()> = StdMutex::new(());

impl crate::artifacts::TaskMetadata {
    pub(crate) fn mark_test_split_failure(&mut self) {
        self.workflow_id = "plan_implement_review".into();
        if self.step("plan").is_none() {
            let graph = crate::workflows::built_in_registry()
                .unwrap()
                .require(&self.workflow_id)
                .unwrap()
                .graph(&crate::workflows::types::WorkflowInput {
                    user_prompt: "Test".into(),
                    target: self.target.clone(),
                    input: None,
                    image_attachments: vec![],
                })
                .unwrap();
            self.steps.push(crate::artifacts::StepTaskMetadata::pending(
                graph.step("plan").unwrap(),
            ));
            self.set_test_graph(graph);
        }
        let plan = self.step_mut("plan").unwrap();
        plan.pending_question = None;
        plan.mark_blocked("Automatic split failed".into());
        plan.retry_state.automatic_split = Some(crate::artifacts::AutomaticSplitRecovery {
            sequence: 1,
            attempt: plan.attempts,
            markdown_digest: "markdown".into(),
            assessment_digest: "assessment".into(),
        });
    }

    pub(crate) fn set_test_graph(&mut self, graph: crate::workflows::types::WorkflowGraph) {
        self.runtime_options.get_or_insert_default();
        self.prompt_snapshot.get_or_insert_with(|| {
            Box::new(
                crate::prompt_catalog::PromptCatalog::load_from_owner(&self.target)
                    .unwrap()
                    .snapshot_for_steps(&self.workflow_id, graph.steps()),
            )
        });
        self.graph = Some(graph);
    }
}

pub(crate) mod fixtures {
    include!(concat!(env!("OUT_DIR"), "/test-fixtures.rs"));
}

#[cfg(windows)]
pub(crate) fn assert_hidden_consoles(record: &std::path::Path, expected: &[&str]) {
    let log = record.with_extension("console");
    let entries = fs::read_to_string(&log).unwrap();
    let mut roles = Vec::new();
    for line in entries.lines() {
        let (role, visible, ids): (&str, bool, Vec<u32>) = serde_json::from_str(line).unwrap();
        assert!(!visible, "visible console: {line}");
        assert!(!ids.is_empty(), "missing console process list: {line}");
        assert!(!ids.contains(&std::process::id()), "shared console: {line}");
        roles.push(role);
    }
    assert_eq!(roles, expected);
    fs::remove_file(log).unwrap();
}

// Re-run just this test with an isolated PATH. Never change the environment
// of other tests or allow a live harness to supply the sample.
pub(crate) fn fake_harness_record(test: &str, name: &str, mode: &str) -> Option<PathBuf> {
    if env::var("FORGRA_FAKE_AGENT_MODE").as_deref() == Ok(mode) {
        let record = PathBuf::from(env::var_os("FORGRA_FAKE_AGENT_RECORD").unwrap());
        let executable = crate::commands::resolve_command(name).unwrap();
        assert_eq!(executable.parent(), record.parent());
        return Some(record);
    }
    let temp = TestTempDir::new().unwrap();
    link_fake_harness(temp.path(), name).unwrap();
    let mut paths = vec![temp.path().to_owned()];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
    let mut child = std::process::Command::new(env::current_exe().unwrap());
    // Give the test driver a console even on a headless runner. Inheriting
    // this hidden console must still fail the harness isolation assertions.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        child.env_remove(crate::commands::AGY_DISABLE_AUTO_UPDATE);
    }
    let output = child
        .args(["--exact", test])
        .env("PATH", env::join_paths(paths).unwrap())
        .env("FORGRA_FAKE_AGENT_MODE", mode)
        .env(
            "FORGRA_FAKE_AGENT_RECORD",
            temp.path().join("records.jsonl"),
        )
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    None
}

const TEST_GIT_CONFIG: &str = include_str!("../tests/fixtures/gitconfig");

pub(crate) fn temp_utf8_dir() -> (TestTempDir, Utf8PathBuf) {
    let temp = TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf())
        .expect("test temp directory path is UTF-8");
    // Git reports the physical root even when TMPDIR starts with /var or /tmp on macOS.
    let root = crate::artifacts::normalize_existing_dir(&root, "test temp directory").unwrap();
    (temp, root)
}

pub(crate) fn dead_test_pid() -> u32 {
    if cfg!(unix) {
        i32::MAX as u32
    } else {
        u32::MAX
    }
}

pub(crate) fn materialize_git_seed(seed: &[(&str, &[u8])]) -> (TestTempDir, Utf8PathBuf) {
    let (temp, root) = temp_utf8_dir();
    for (path, contents) in seed {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    (temp, root)
}

pub(crate) fn temp_git_repo() -> (TestTempDir, Utf8PathBuf) {
    materialize_git_seed(fixtures::GIT_SEED)
}

pub(crate) fn init_git_repo(root: &Utf8Path) {
    // Suppress init's default logAllRefUpdates entry before appending the fixture settings.
    run_git_status_at(root, ["-c", "core.logAllRefUpdates=false", "init"]).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(root.join(".git/config"))
        .unwrap()
        .write_all(TEST_GIT_CONFIG.as_bytes())
        .unwrap();
    trim_git_template(root);
}

pub(crate) fn commit_all(root: &Utf8Path, message: &str) {
    run_git_status_at(root, ["add", "."]).unwrap();
    run_git_status_at(root, ["commit", "-m", message]).unwrap();
}

fn trim_git_template(root: &Utf8Path) {
    for relative in [".git/hooks", ".git/logs"] {
        let path = root.join(relative);
        if path.exists() {
            fs::remove_dir_all(path).unwrap();
        }
    }
}

pub(crate) fn fixture_exe(dir: &Path) -> PathBuf {
    link_fake_harness(dir, "fake-harness").unwrap()
}

/// Deterministic fake `gh` executable for GitHub client tests. The script
/// lives at `fake-gh-script.json` next to the executable and each invocation
/// is appended to `fake-gh-requests.jsonl` in the same directory.
pub(crate) fn gh_fixture() -> std::io::Result<(TestTempDir, PathBuf)> {
    let tmp = TestTempDir::new()?;
    let exe = link_fake_harness(tmp.path(), "fake-gh")?;
    Ok((tmp, exe))
}

pub(crate) fn gh_script_path(exe: &Path) -> PathBuf {
    exe.parent().unwrap().join("fake-gh-script.json")
}

pub(crate) fn gh_requests_path(exe: &Path) -> PathBuf {
    exe.parent().unwrap().join("fake-gh-requests.jsonl")
}

// Never fall through to the installed launcher in unit or TUI tests.
pub(crate) fn muse_fixture() -> std::io::Result<(TestTempDir, PathBuf)> {
    let tmp = TestTempDir::new()?;
    let exe = link_fake_harness(tmp.path(), "muse-chat")?;
    Ok((tmp, exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn has_readonly_file_under(dir: &Path) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                if has_readonly_file_under(&path) {
                    return true;
                }
            } else if file_type.is_file()
                && entry
                    .metadata()
                    .is_ok_and(|meta| meta.permissions().readonly())
            {
                return true;
            }
        }
        false
    }

    #[test]
    fn test_temp_dir_cleans_up_git_repo_and_bare_origin_objects() {
        let (temp, root) = temp_utf8_dir();
        init_git_repo(&root);
        fs::write(root.join("sample.txt"), "sample\n").unwrap();
        commit_all(&root, "initial");

        let origin = root.join(".forgra/origin.git");
        fs::create_dir_all(origin.parent().unwrap()).unwrap();
        run_git_status_at(&root, ["init", "--bare", ".forgra/origin.git"]).unwrap();
        run_git_status_at(&root, ["remote", "add", "origin", ".forgra/origin.git"]).unwrap();
        run_git_status_at(&root, ["push", "origin", "HEAD:refs/heads/main"]).unwrap();

        #[cfg(windows)]
        {
            assert!(
                has_readonly_file_under(root.join(".git/objects").as_std_path()),
                "expected a read-only object under .git/objects"
            );
            assert!(
                has_readonly_file_under(origin.join("objects").as_std_path()),
                "expected a read-only object under .forgra/origin.git/objects"
            );
        }

        let root_path = root.as_std_path().to_path_buf();
        drop(temp);
        assert!(!root_path.exists());
    }

    #[test]
    fn test_temp_dir_does_not_follow_symlinks_or_junctions() {
        let (outside, outside_root) = temp_utf8_dir();
        let outside_file = outside_root.join("secret.txt");
        fs::write(&outside_file, "preserve me\n").unwrap();
        let mut permissions = fs::metadata(&outside_file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&outside_file, permissions).unwrap();

        let (temp, temp_root_utf8) = temp_utf8_dir();
        let readonly_file = temp_root_utf8.join("00-readonly.txt");
        fs::write(&readonly_file, "readonly\n").unwrap();
        let mut permissions = fs::metadata(&readonly_file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&readonly_file, permissions).unwrap();

        #[cfg(windows)]
        {
            let junction = temp.path().join("zz-junction");
            let output = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&junction)
                .arg(outside_root.as_std_path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "creating NTFS junction failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );

            match std::os::windows::fs::symlink_dir(
                outside_root.as_std_path(),
                temp.path().join("zz-symlink"),
            ) {
                Ok(()) => {}
                Err(err)
                    if err.kind() == std::io::ErrorKind::PermissionDenied
                        || err.raw_os_error() == Some(1314) => {}
                Err(err) => panic!("creating directory symlink failed: {err}"),
            }

            temp_dir::clear_readonly_recursive(temp.path());
            assert!(
                !fs::metadata(&readonly_file)
                    .unwrap()
                    .permissions()
                    .readonly(),
                "internal read-only file should be cleared"
            );
            assert!(
                fs::metadata(&outside_file)
                    .unwrap()
                    .permissions()
                    .readonly(),
                "linked external file must stay read-only"
            );

            let mut permissions = fs::metadata(&readonly_file).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&readonly_file, permissions).unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside_root.as_std_path(), temp.path().join("zz-symlink"))
                .unwrap();
        }

        let temp_root = temp.path().to_path_buf();
        drop(temp);
        assert!(!temp_root.exists());
        assert!(outside_file.is_file());
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "preserve me\n");
        assert!(
            fs::metadata(&outside_file)
                .unwrap()
                .permissions()
                .readonly()
        );
        drop(outside);
    }

    #[test]
    fn test_temp_dir_lives_in_repo_temp_root_and_cleans_readonly_git_objects() {
        let root = test_temp_root();
        let temp = TestTempDir::new().unwrap();
        let path = temp.path().to_path_buf();
        assert_eq!(
            path.parent(),
            Some(root.as_path()),
            "expected TestTempDir inside test_temp_root ({root:?}), got {path:?}"
        );
        // When running from Cargo/nextest, test_temp_root stays inside the repo
        // or hoisted .forgra/tmp/tests rather than OS temp_dir().
        if option_env!("OUT_DIR").is_some() {
            assert_ne!(root, std::env::temp_dir());
        }

        // Verify git-like read-only object files are removed cleanly on Drop.
        let obj_dir = path.join(".git/objects/ab");
        fs::create_dir_all(&obj_dir).unwrap();
        let obj = obj_dir.join("cdef0123456789");
        fs::write(&obj, b"readonly-object").unwrap();
        let mut perms = fs::metadata(&obj).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&obj, perms).unwrap();

        drop(temp);
        assert!(!path.exists(), "TestTempDir leaked after drop: {path:?}");
    }

    #[test]
    fn link_fake_harness_shares_base_binary_identity_with_isolated_dirs() {
        fn file_identity(path: &Path) -> (u64, u64) {
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawHandle;
                use windows_sys::Win32::Storage::FileSystem::{
                    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
                };
                let file = fs::File::open(path).unwrap();
                let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
                // SAFETY: Valid file handle and aligned output struct.
                let ok =
                    unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
                assert_ne!(ok, 0, "GetFileInformationByHandle failed for {path:?}");
                // SAFETY: Initialized by GetFileInformationByHandle on success.
                let info = unsafe { info.assume_init() };
                let file_index =
                    (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
                (u64::from(info.dwVolumeSerialNumber), file_index)
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let meta = fs::metadata(path).unwrap();
                (meta.dev(), meta.ino())
            }
        }

        let base = stage_fake_harness_base().unwrap();
        let base_id = file_identity(&base);
        let base_len = fs::metadata(&base).unwrap().len();

        let dir_a = TestTempDir::new().unwrap();
        let dir_b = TestTempDir::new().unwrap();
        let codex = link_fake_harness(dir_a.path(), "codex").unwrap();
        let gh = link_fake_harness(dir_a.path(), "gh").unwrap();
        let muse = link_fake_harness(dir_b.path(), "muse").unwrap();

        assert_eq!(file_identity(&codex), base_id);
        assert_eq!(file_identity(&gh), base_id);
        assert_eq!(file_identity(&muse), base_id);

        // Re-linking into the same destination must unlink rather than
        // copying over the shared base inode.
        let codex_again = link_fake_harness(dir_a.path(), "codex").unwrap();
        assert_eq!(codex_again, codex);
        assert_eq!(file_identity(&codex_again), base_id);
        assert_eq!(fs::metadata(&base).unwrap().len(), base_len);
        assert!(base_len > 0);

        // Per-test directories stay completely independent.
        fs::write(dir_a.path().join("records.jsonl"), "a\n").unwrap();
        fs::write(dir_b.path().join("records.jsonl"), "b\n").unwrap();
        assert_eq!(
            fs::read_to_string(dir_a.path().join("records.jsonl")).unwrap(),
            "a\n"
        );
        assert_eq!(
            fs::read_to_string(dir_b.path().join("records.jsonl")).unwrap(),
            "b\n"
        );
    }
}
