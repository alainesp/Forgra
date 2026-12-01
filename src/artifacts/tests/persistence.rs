use std::fs;
#[cfg(windows)]
use std::{thread, time::Duration};

use anyhow::bail;
use camino::Utf8PathBuf;
#[cfg(windows)]
use serde_json::Value;
use serde_json::json;
use tempfile::tempdir;

#[cfg(windows)]
use crate::artifacts::read_json;
use crate::artifacts::write_json;

use super::*;

#[cfg(windows)]
#[test]
fn write_json_retries_windows_replace_lock() {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::time::Instant;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;

    let temp = tempdir().unwrap();
    let target = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let path = target.join("state.json");
    fs::write(&path, br#"{"state":"old"}"#).unwrap();
    let locked = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path.as_std_path())
        .unwrap();
    let release_lock = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        drop(locked);
    });

    let started_at = Instant::now();
    write_json(&path, &json!({"state": "new"})).unwrap();
    release_lock.join().unwrap();

    assert!(started_at.elapsed() >= Duration::from_millis(100));
    assert_eq!(read_json::<Value>(&path).unwrap(), json!({"state": "new"}));
}

#[test]
fn write_json_fault_before_persist_preserves_existing_file() {
    let temp = tempdir().unwrap();
    let target = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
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
    assert_eq!(fs::read(path).unwrap(), old_bytes.to_vec());
}

#[test]
fn persistence_helpers_cover_filesystem_error_and_parent_fallbacks() {
    let _env = crate::test_support::ENV_LOCK
        .lock()
        .expect("environment lock");
    let temp = tempdir().unwrap();
    let target = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();

    assert!(
        remove_file_if_exists(&target)
            .unwrap_err()
            .to_string()
            .contains("removing")
    );
    ensure_parent_dir(Path::new("")).unwrap();

    let original_dir = std::env::current_dir().unwrap();
    std::env::set_current_dir(&target).unwrap();
    let write_result = write_json(Path::new("local.json"), &json!({"ok": true}));
    let restore_result = std::env::set_current_dir(original_dir);
    restore_result.unwrap();
    write_result.unwrap();
    assert!(target.join("local.json").exists());
}
