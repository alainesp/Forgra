use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;

use camino::{Utf8Path, Utf8PathBuf};
use tempfile::{TempDir, tempdir};

use crate::git::run_git_status_at;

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
    let temp = tempfile::tempdir().unwrap();
    let executable = temp
        .path()
        .join(format!("{name}{}", env::consts::EXE_SUFFIX));
    fs::write(&executable, fixtures::FAKE_HARNESS).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    }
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

pub(crate) fn temp_utf8_dir() -> (TempDir, Utf8PathBuf) {
    let temp = tempdir().unwrap();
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

pub(crate) fn supports_direct_tree_merge(root: &Utf8Path) -> bool {
    crate::git::run_git_raw_at(
        root,
        [
            "merge-tree",
            "--write-tree",
            "--merge-base=HEAD",
            "HEAD",
            "HEAD^{tree}",
        ],
    )
    .unwrap()
    .success
}

pub(crate) fn temp_git_repo() -> (TempDir, Utf8PathBuf) {
    let (temp, root) = temp_utf8_dir();
    for (path, contents) in fixtures::GIT_SEED {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    (temp, root)
}

#[cfg(feature = "tui-harness-tests")]
pub(crate) fn copy_git_template(template_root: &Utf8Path) -> (TempDir, Utf8PathBuf) {
    let (temp, root) = temp_utf8_dir();
    copy_dir_all(template_root, &root);
    (temp, root)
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

#[cfg(feature = "tui-harness-tests")]
fn copy_dir_all(source: &Utf8Path, destination: &Utf8Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in source.read_dir_utf8().unwrap() {
        let entry = entry.unwrap();
        let file_type = entry.file_type().unwrap();
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_all(source_path, &destination_path);
        } else {
            fs::copy(source_path, &destination_path).unwrap();
        }
    }
}

fn trim_git_template(root: &Utf8Path) {
    for relative in [".git/hooks", ".git/logs"] {
        let path = root.join(relative);
        if path.exists() {
            fs::remove_dir_all(path).unwrap();
        }
    }
}

// Never fall through to the installed launcher in unit or TUI tests.
pub(crate) fn muse_fixture() -> std::io::Result<(TempDir, PathBuf)> {
    let tmp = tempdir()?;
    let exe = tmp
        .path()
        .join(format!("muse-chat{}", env::consts::EXE_SUFFIX));
    fs::write(&exe, fixtures::FAKE_HARNESS)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))?;
    }
    Ok((tmp, exe))
}
