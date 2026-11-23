use std::fs;
use std::io::Write;
use std::sync::{Mutex as StdMutex, OnceLock};

use camino::{Utf8Path, Utf8PathBuf};
use tempfile::{TempDir, tempdir};

use crate::git::run_git_status_at;

pub(crate) static ENV_LOCK: StdMutex<()> = StdMutex::new(());

static DEFAULT_GIT_REPO_TEMPLATE: OnceLock<TempDir> = OnceLock::new();
const TEST_GIT_CONFIG: &str = "
[core]
    autocrlf = false
    logAllRefUpdates = false
    fsyncObjectFiles = false
[gc]
    auto = 0
[advice]
    detachedHead = false
[user]
    email = test@example.com
    name = Test User
";

pub(crate) fn temp_utf8_dir() -> (TempDir, Utf8PathBuf) {
    let temp = tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf())
        .expect("test temp directory path is UTF-8");
    (temp, root)
}

pub(crate) fn dead_test_pid() -> u32 {
    if cfg!(unix) {
        i32::MAX as u32
    } else {
        u32::MAX
    }
}

pub(crate) fn temp_git_repo() -> (TempDir, Utf8PathBuf) {
    let template = DEFAULT_GIT_REPO_TEMPLATE.get_or_init(|| {
        let (temp, root) = temp_utf8_dir();
        init_git_repo(&root);
        fs::write(root.join("README.md"), "initial\n").unwrap();
        commit_all(&root, "initial");
        temp
    });
    let template_root =
        Utf8Path::from_path(template.path()).expect("git repo template path is UTF-8");
    copy_git_template(template_root)
}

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
