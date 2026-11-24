#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{Command, Stdio};

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

#[test]
fn killing_the_helper_terminates_its_worker_and_releases_the_slot() {
    let repo = tempfile::tempdir().unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let helper = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_forgra-check-slot"));
        command.current_dir(&repo);
        command
    };
    let mut first = helper()
        .args([
            "powershell",
            "-NoProfile",
            "-Command",
            "[Console]::WriteLine($PID); Start-Sleep 60",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pid = String::new();
    BufReader::new(first.stdout.take().unwrap())
        .read_line(&mut pid)
        .unwrap();
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid.trim().parse().unwrap()) };
    assert!(!process.is_null());
    let worker = unsafe { OwnedHandle::from_raw_handle(process) };
    first.kill().unwrap();
    first.wait().unwrap();
    assert!(
        helper()
            .args(["git", "rev-parse", "--git-dir"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        unsafe { WaitForSingleObject(worker.as_raw_handle(), 0) },
        WAIT_OBJECT_0
    );
}
