use std::env;
use std::io;
use std::path::Path;
use std::process::Command;

#[path = "../../../src/check_slot/lock_file.rs"]
mod lock_file;
#[cfg(windows)]
#[path = "../../../src/bounded_process/windows_job.rs"]
mod windows_job;

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let program = args
        .next()
        .ok_or_else(|| io::Error::other("usage: cargo check-slot <program> [arguments...]"))?;
    let output = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr)));
    }
    let directory = std::str::from_utf8(&output.stdout).map_err(io::Error::other)?;
    let common_dir = Path::new(directory.trim_end_matches(['\r', '\n'])).canonicalize()?;
    let mut slot = lock_file::SlotFile::open(&common_dir)?;
    if !slot.try_acquire()? {
        eprintln!("Waiting for check slot");
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if slot.try_acquire()? {
                break;
            }
        }
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .env(lock_file::HELD_SLOT_ENV, slot.owner.to_string());
    run(command, slot)
}

#[cfg(windows)]
fn run(mut command: Command, _slot: lock_file::SlotFile) -> io::Result<()> {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // Join before spawning so even an immediately killed helper has no orphan
    // window. The kernel closes our non-inheritable job handle on process exit.
    let job = windows_job::create_kill_on_close()?;
    windows_job::assign(&job, unsafe { GetCurrentProcess() })?;
    let _ = job.into_raw_handle();
    let status = command.status()?;
    std::process::exit(status.code().unwrap_or(1))
}

#[cfg(unix)]
fn run(mut command: Command, slot: lock_file::SlotFile) -> io::Result<()> {
    use std::os::fd::{AsFd, AsRawFd};
    use std::os::unix::process::CommandExt;

    // Replace the helper with the worker, keeping its flock across exec.
    if unsafe { libc::fcntl(slot.as_fd().as_raw_fd(), libc::F_SETFD, 0) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Err(command.exec())
}
