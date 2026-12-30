use std::fs;

use anyhow::bail;
use serde_json::{Value, json};

use crate::artifacts::{read_json, write_json};
use crate::test_support::temp_utf8_dir;

use super::*;

#[cfg(windows)]
#[test]
fn long_artifact_paths_support_atomic_creation_replacement_and_copy() {
    let (_temp, mut dir) = temp_utf8_dir();
    for _ in 0..8 {
        dir.push("isolated-worktree-execution-directory");
    }
    let path = dir.join("session.json");
    assert!(write_atomic_text_noclobber(&path, "first").unwrap());
    assert!(!write_atomic_text_noclobber(&path, "second").unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), "first");
    write_atomic_text(&path, "third").unwrap();
    let copy = dir.join("copy.json");
    copy_file_atomic(&path, &copy).unwrap();
    assert_eq!(fs::read_to_string(copy).unwrap(), "third");
}

#[cfg(windows)]
fn lock_against_replace(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;

    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn write_json_retries_windows_replace_lock() {
    let (_temp, target) = temp_utf8_dir();
    let path = target.join("state.json");
    fs::write(&path, br#"{"state":"old"}"#).unwrap();
    let locked = lock_against_replace(path.as_std_path());
    let release_lock = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        drop(locked);
    });

    let result = write_json(&path, &json!({"state": "new"}));
    release_lock.join().unwrap();
    result.unwrap();
    assert_eq!(read_json::<Value>(&path).unwrap(), json!({"state": "new"}));
}

#[cfg(windows)]
#[test]
fn windows_persist_retries_the_same_file_after_a_sharing_violation() {
    use std::io::Write as _;

    let (_temp, target) = temp_utf8_dir();
    let path = target.join("state.json");
    let path = path.as_std_path();
    fs::write(path, "old").unwrap();
    let mut locked = Some(lock_against_replace(path));
    let mut staged = NamedTempFile::new_in(&target).unwrap();
    staged.write_all(b"new").unwrap();
    let mut attempts = 0;

    persist_temp_file_with_retry(staged, path, |file, path| {
        attempts += 1;
        let result = file.persist(path);
        if let Some(lock) = locked.take() {
            let failure = result.as_ref().unwrap_err();
            assert!(is_windows_transient_replace_error(&failure.error));
            assert_eq!(fs::read_to_string(path).unwrap(), "old");
            drop(lock);
        }
        result
    })
    .unwrap();

    assert!(attempts >= 2);
    assert_eq!(fs::read_to_string(path).unwrap(), "new");
}

#[test]
fn write_json_fault_before_persist_preserves_existing_file() {
    let (_temp, target) = temp_utf8_dir();
    let path = target.join("state.json");
    let old_bytes = br#"{"state":"old"}"#;
    fs::write(&path, old_bytes).unwrap();

    let _fault = set_before_persist_fault_hook({
        let path = path.clone();
        move |persist_path| {
            if persist_path == path.as_std_path() {
                bail!("injected JSON persist failure");
            }
            Ok(())
        }
    });

    let error = write_json(&path, &json!({"state": "new"})).unwrap_err();
    let error = format!("{error:#}");

    assert!(error.contains("injected JSON persist failure"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), old_bytes);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn remove_file_if_exists_ignores_missing_files_but_reports_directory_errors() {
    let (_temp, target) = temp_utf8_dir();
    let path = target.join("state.json");
    write_json(&path, &json!({"ok": true})).unwrap();
    assert_eq!(read_json::<Value>(&path).unwrap(), json!({"ok": true}));
    remove_file_if_exists(&path).unwrap();
    assert!(!path.exists());
    remove_file_if_exists(&path).unwrap();

    let error = remove_file_if_exists(&target).unwrap_err();
    assert!(error.to_string().contains("removing"), "{error:#}");
    assert!(target.is_dir());
}

#[test]
fn write_atomic_bytes_enforces_retry_evidence_noclobber_for_raw_bytes() {
    let (_temp, target) = temp_utf8_dir();
    let dir = target
        .join(".forgra")
        .join("tasks")
        .join(uuid::Uuid::new_v4().to_string())
        .join("01-implement");
    let path = dir.join("retry-preflight.patch");
    let first = b"diff --git a/legacy.txt b/legacy.txt\n-\xff\n+\xa9\xab\xbb\n";
    write_atomic_bytes(&path, first).unwrap();
    let error = write_atomic_bytes(&path, b"replacement \xfe").unwrap_err();
    assert!(
        error.to_string().contains("retry evidence already exists"),
        "{error:#}"
    );
    assert_eq!(fs::read(&path).unwrap(), first);
}

#[test]
fn parentless_paths_stage_in_the_current_directory() {
    for path in [Path::new(""), Path::new("local.json")] {
        ensure_parent_dir(path).unwrap();
        assert_eq!(non_empty_parent(path), None);
        assert_eq!(temp_parent_dir(path), Path::new("."));
    }
}
