use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::schedule::format_datetime;
use super::state::{automation_lock_path, automation_root};
use super::types::{
    AUTOMATION_LOCK_STALE_AFTER_SECONDS, AutomationLockState, AutomationLockStatus,
};

// Never unlink the guard. Replacing its inode would allow two owners.
fn try_guard(base: &Utf8Path) -> Result<Option<File>> {
    let dir = automation_root(base);
    fs::create_dir_all(&dir)?;
    let path = dir.join("operator.guard");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("opening {path}"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error).with_context(|| format!("locking {path}")),
    }
}

pub(super) struct AutomationLock {
    _guard: File,
    path: Utf8PathBuf,
    token: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationLockFile {
    pid: u32,
    started_at: String,
    token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<Utf8PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    executable: Option<Utf8PathBuf>,
}

#[derive(Debug)]
struct ExistingAutomationLock {
    raw: Vec<u8>,
    pid: Option<u32>,
    started_at: Option<OffsetDateTime>,
    observed_at: Option<OffsetDateTime>,
    token: Option<String>,
    cwd: Option<String>,
    executable: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessLiveness {
    Alive,
    Dead,
    Unverifiable,
}

impl AutomationLock {
    pub(super) fn acquire(base: &Utf8Path) -> Result<Self> {
        let path = automation_lock_path(base);
        let Some(guard) = try_guard(base)? else {
            bail!(
                "automation operator is already running: {}",
                automation_lock_status(base)?.diagnostic
            );
        };
        let token = Uuid::new_v4().to_string();
        for _ in 0..16 {
            if let Some(existing) = ExistingAutomationLock::read(&path)? {
                let status = existing.status(&path, OffsetDateTime::now_utc());
                if status.state != AutomationLockState::Stale {
                    bail!(
                        "automation operator is already running: {}",
                        status.diagnostic
                    );
                }
                if !remove_automation_lock_if_unchanged(&path, &existing.raw)? {
                    continue;
                }
            }
            if create_automation_lock_file(&path, OffsetDateTime::now_utc(), &token)? {
                return Ok(Self {
                    path,
                    token,
                    _guard: guard,
                });
            }
        }
        bail!("automation lock at {path} changed too often while acquiring it")
    }
}

impl Drop for AutomationLock {
    fn drop(&mut self) {
        let Ok(Some(existing)) = ExistingAutomationLock::read(&self.path) else {
            return;
        };
        if existing.token.as_deref() == Some(self.token.as_str()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl ExistingAutomationLock {
    fn read(path: &Utf8Path) -> Result<Option<Self>> {
        let raw = match fs::read(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("reading {path}")),
        };
        let observed_at = fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(OffsetDateTime::from);
        Ok(Some(Self::from_json(raw, observed_at)))
    }

    fn from_json(raw: Vec<u8>, observed_at: Option<OffsetDateTime>) -> Self {
        let Ok(file) = serde_json::from_slice::<AutomationLockFile>(&raw) else {
            return Self::malformed(raw, observed_at);
        };
        let Ok(started_at) = OffsetDateTime::parse(&file.started_at, &Rfc3339) else {
            return Self::malformed(raw, observed_at);
        };
        if file.pid == 0 || file.token.trim().is_empty() {
            return Self::malformed(raw, observed_at);
        }
        Self {
            raw,
            pid: Some(file.pid),
            started_at: Some(started_at),
            observed_at,
            token: Some(file.token),
            cwd: file.cwd.map(|path| path.into_string()),
            executable: file.executable.map(|path| path.into_string()),
        }
    }

    fn malformed(raw: Vec<u8>, observed_at: Option<OffsetDateTime>) -> Self {
        Self {
            raw,
            pid: None,
            started_at: None,
            observed_at,
            token: None,
            cwd: None,
            executable: None,
        }
    }

    fn status(&self, path: &Utf8Path, now: OffsetDateTime) -> AutomationLockStatus {
        let age_source = self.started_at.or(self.observed_at);
        let age_duration = age_source.map(|started_at| nonnegative_age(now, started_at));
        let age = age_duration.map(format_lock_age);
        let stale_reason = self.stale_reason(age_duration, process_liveness);
        let state = if stale_reason.is_some() {
            AutomationLockState::Stale
        } else {
            AutomationLockState::Active
        };
        let diagnostic = self.diagnostic(path, state, age.as_deref(), stale_reason.as_deref());
        AutomationLockStatus {
            state,
            lock_path: path.to_path_buf(),
            pid: self.pid,
            started_at: self.started_at,
            age,
            stale_reason,
            diagnostic,
        }
    }

    fn stale_reason(
        &self,
        age: Option<Duration>,
        liveness: impl FnOnce(u32) -> ProcessLiveness,
    ) -> Option<String> {
        let old_enough =
            age.is_some_and(|age| age >= Duration::seconds(AUTOMATION_LOCK_STALE_AFTER_SECONDS));
        if let Some(pid) = self.pid {
            return match liveness(pid) {
                ProcessLiveness::Alive | ProcessLiveness::Unverifiable => None,
                ProcessLiveness::Dead => Some(format!("pid {pid} is not running")),
            };
        }
        old_enough.then(|| "malformed lock is at least 1h old".to_owned())
    }

    fn diagnostic(
        &self,
        path: &Utf8Path,
        state: AutomationLockState,
        age: Option<&str>,
        stale_reason: Option<&str>,
    ) -> String {
        let mut parts = Vec::new();
        parts.push(match state {
            AutomationLockState::Unlocked => "unlocked".to_owned(),
            AutomationLockState::Active => "active automation lock".to_owned(),
            AutomationLockState::Stale => "stale automation lock".to_owned(),
        });
        if self.pid.is_none() {
            parts.push("malformed".to_owned());
        }
        if let Some(pid) = self.pid {
            parts.push(format!("pid {pid}"));
        } else {
            parts.push("no usable pid".to_owned());
        }
        if let Some(started_at) = self.started_at {
            parts.push(format!("started {}", format_datetime(started_at)));
        }
        if let Some(age) = age {
            parts.push(format!("age {age}"));
        }
        if let Some(reason) = stale_reason {
            parts.push(format!("stale: {reason}"));
        }
        if let Some(cwd) = self.cwd.as_deref() {
            parts.push(format!("cwd {cwd}"));
        }
        if let Some(executable) = self.executable.as_deref() {
            parts.push(format!("executable {executable}"));
        }
        parts.push(format!("lock {path}"));
        parts.join(", ")
    }
}

fn create_automation_lock_file(
    path: &Utf8Path,
    started_at: OffsetDateTime,
    token: &str,
) -> Result<bool> {
    let contents = AutomationLockFile {
        pid: std::process::id(),
        started_at: format_datetime(started_at),
        token: token.to_owned(),
        cwd: std::env::current_dir()
            .ok()
            .and_then(|path| Utf8PathBuf::from_path_buf(path).ok()),
        executable: std::env::current_exe()
            .ok()
            .and_then(|path| Utf8PathBuf::from_path_buf(path).ok()),
    };
    crate::artifacts::write_json_noclobber(path, &contents)
}

fn remove_automation_lock_if_unchanged(path: &Utf8Path, observed_raw: &[u8]) -> Result<bool> {
    let current = match fs::read(path) {
        Ok(current) => current,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    if current != observed_raw {
        return Ok(false);
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("removing stale automation lock {path}")),
    }
}

fn nonnegative_age(now: OffsetDateTime, since: OffsetDateTime) -> Duration {
    let age = now - since;
    if age.is_negative() {
        Duration::seconds(0)
    } else {
        age
    }
}

fn format_lock_age(age: Duration) -> String {
    let seconds = age.whole_seconds().max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 60 * 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

#[cfg(windows)]
fn process_liveness(pid: u32) -> ProcessLiveness {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND, GetLastError,
        STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == std::process::id() {
        return ProcessLiveness::Alive;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return match GetLastError() {
                ERROR_ACCESS_DENIED => ProcessLiveness::Alive,
                ERROR_INVALID_PARAMETER | ERROR_NOT_FOUND => ProcessLiveness::Dead,
                _ => ProcessLiveness::Unverifiable,
            };
        }
        let mut exit_code = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        let _ = CloseHandle(handle);
        if ok == 0 {
            ProcessLiveness::Unverifiable
        } else if exit_code == STILL_ACTIVE as u32 {
            ProcessLiveness::Alive
        } else {
            ProcessLiveness::Dead
        }
    }
}

#[cfg(unix)]
fn process_liveness(pid: u32) -> ProcessLiveness {
    if pid == std::process::id() {
        return ProcessLiveness::Alive;
    }
    let Ok(pid) = i32::try_from(pid) else {
        return ProcessLiveness::Dead;
    };
    let result = unsafe { libc::kill(pid, 0) };
    if result == 0 {
        return ProcessLiveness::Alive;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => ProcessLiveness::Dead,
        Some(libc::EPERM) => ProcessLiveness::Alive,
        _ => ProcessLiveness::Unverifiable,
    }
}

#[cfg(not(any(unix, windows)))]
fn process_liveness(pid: u32) -> ProcessLiveness {
    if pid == std::process::id() {
        ProcessLiveness::Alive
    } else {
        ProcessLiveness::Unverifiable
    }
}

pub fn automation_lock_status(base: &Utf8Path) -> Result<AutomationLockStatus> {
    let path = automation_lock_path(base);
    let Some(existing) = ExistingAutomationLock::read(&path)? else {
        return Ok(unlocked_automation_lock_status(path));
    };
    Ok(existing.status(&path, OffsetDateTime::now_utc()))
}

pub fn unlock_automation_lock(base: &Utf8Path, force: bool) -> Result<AutomationLockStatus> {
    if !force {
        bail!("automation unlock requires --force");
    }
    let Some(_guard) = try_guard(base)? else {
        bail!("refusing to remove active automation lock: operator guard is held");
    };
    let path = automation_lock_path(base);
    let Some(existing) = ExistingAutomationLock::read(&path)? else {
        return Ok(unlocked_automation_lock_status(path));
    };
    let status = existing.status(&path, OffsetDateTime::now_utc());
    if status.state != AutomationLockState::Stale {
        bail!(
            "refusing to remove active automation lock: {}",
            status.diagnostic
        );
    }
    if !remove_automation_lock_if_unchanged(&path, &existing.raw)? {
        bail!("automation lock at {path} changed while unlocking; try again");
    }
    Ok(status)
}

fn unlocked_automation_lock_status(path: Utf8PathBuf) -> AutomationLockStatus {
    AutomationLockStatus {
        state: AutomationLockState::Unlocked,
        diagnostic: format!("no automation lock at {path}"),
        lock_path: path,
        pid: None,
        started_at: None,
        age: None,
        stale_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::test_support::write_test_automation_lock;
    use crate::test_support::dead_test_pid;

    #[test]
    fn guard_serializes_stale_replacement_and_survives_token_changes() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = automation_lock_path(&root);
        assert_eq!(
            automation_lock_status(&root).unwrap().state,
            AutomationLockState::Unlocked
        );
        assert!(!automation_root(&root).exists());
        let stale = serde_json::json!({
            "pid": dead_test_pid(), "started_at": format_datetime(OffsetDateTime::UNIX_EPOCH), "token": "old"
        });
        write_test_automation_lock(&root, stale.clone());
        let barrier = std::sync::Barrier::new(4);
        let winners = std::thread::scope(|scope| {
            let handles = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        let result = AutomationLock::acquire(&root);
                        barrier.wait();
                        result
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().unwrap().ok())
                .collect::<Vec<_>>()
        });
        assert_eq!(winners.len(), 1);
        write_test_automation_lock(&root, stale);
        assert!(unlock_automation_lock(&root, true).is_err());
        assert!(AutomationLock::acquire(&root).is_err());
        drop(winners);
        assert!(path.exists());
        assert!(automation_root(&root).join("operator.guard").is_file());
        assert_eq!(
            unlock_automation_lock(&root, true).unwrap().state,
            AutomationLockState::Stale
        );
    }

    #[test]
    fn invalid_utf8_ages_as_malformed_and_unverifiable_pid_does_not_expire() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = automation_lock_path(&root);
        fs::create_dir_all(automation_root(&root)).unwrap();
        fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(unlock_automation_lock(&root, true).is_err());
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3601))
            .unwrap();
        drop(file);
        let _lock = AutomationLock::acquire(&root).unwrap();
        let existing = ExistingAutomationLock::read(&path).unwrap().unwrap();
        assert!(
            existing
                .stale_reason(Some(Duration::days(2)), |_| ProcessLiveness::Unverifiable)
                .is_none()
        );
    }

    #[test]
    fn failed_publication_leaves_no_partial_token_or_guard_owner() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = automation_lock_path(&root);
        let fault = crate::artifacts::set_before_persist_fault_hook(move |file| {
            if file == path.as_std_path() {
                bail!("injected publication failure");
            }
            Ok(())
        });
        assert!(AutomationLock::acquire(&root).is_err());
        assert!(!automation_lock_path(&root).exists());
        drop(fault);
        AutomationLock::acquire(&root).unwrap();
    }

    #[test]
    fn dead_pid_automation_lock_is_recovered_on_acquire() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        write_test_automation_lock(
            &root,
            serde_json::json!({
                "pid": dead_test_pid(),
                "started_at": format_datetime(OffsetDateTime::now_utc()),
                "token": "dead-owner"
            }),
        );

        let lock = AutomationLock::acquire(&root).unwrap();
        let status = automation_lock_status(&root).unwrap();

        assert_eq!(status.state, AutomationLockState::Active);
        assert_eq!(status.pid, Some(std::process::id()));
        drop(lock);
        assert!(!automation_lock_path(&root).exists());
    }

    #[test]
    fn line_lock_is_conservatively_active_until_observed_age_is_stale() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = automation_lock_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "pid=123\nstarted_at=2020-01-01T00:00:00Z\n").unwrap();

        let status = automation_lock_status(&root).unwrap();
        assert_eq!(status.state, AutomationLockState::Active);
        assert!(status.pid.is_none());

        let now = OffsetDateTime::now_utc();
        let old = ExistingAutomationLock::malformed(
            b"pid=123\n".to_vec(),
            Some(now - Duration::hours(2)),
        );
        let status = old.status(&path, now);
        assert_eq!(status.state, AutomationLockState::Stale);
        assert_eq!(
            status.stale_reason.as_deref(),
            Some("malformed lock is at least 1h old")
        );
    }

    #[test]
    fn automation_lock_status_uses_one_observation_for_age_and_diagnostic() {
        let path = Utf8Path::new("operator.lock");
        let started_at = OffsetDateTime::UNIX_EPOCH;
        let existing = ExistingAutomationLock::from_json(
            serde_json::json!({
                "pid": dead_test_pid(),
                "started_at": format_datetime(started_at),
                "token": "owner"
            })
            .to_string()
            .into_bytes(),
            None,
        );

        let status = existing.status(path, started_at + Duration::seconds(61));

        assert_eq!(status.age.as_deref(), Some("1m 1s"));
        assert!(status.diagnostic.contains("age 1m 1s"));
    }

    #[test]
    fn automation_unlock_requires_force() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();

        let error = unlock_automation_lock(&root, false).unwrap_err();

        assert_eq!(error.to_string(), "automation unlock requires --force");
    }

    #[test]
    fn automation_unlock_without_lock_returns_unlocked() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();

        let status = unlock_automation_lock(&root, true).unwrap();

        assert_eq!(status.state, AutomationLockState::Unlocked);
        assert!(!automation_lock_path(&root).exists());
    }

    #[test]
    fn automation_unlock_removes_and_returns_stale_lock() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        write_test_automation_lock(
            &root,
            serde_json::json!({
                "pid": dead_test_pid(),
                "started_at": format_datetime(OffsetDateTime::now_utc()),
                "token": "dead-owner"
            }),
        );

        let status = unlock_automation_lock(&root, true).unwrap();

        assert_eq!(status.state, AutomationLockState::Stale);
        assert!(!automation_lock_path(&root).exists());
    }

    #[test]
    fn changed_automation_lock_is_not_removed() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = automation_lock_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "replacement").unwrap();

        let removed = remove_automation_lock_if_unchanged(&path, b"observed").unwrap();

        assert!(!removed);
        assert_eq!(fs::read_to_string(path).unwrap(), "replacement");
    }

    #[test]
    fn live_pid_automation_lock_is_preserved_and_force_unlock_refuses_it() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        write_test_automation_lock(
            &root,
            serde_json::json!({
                "pid": std::process::id(),
                "started_at": format_datetime(OffsetDateTime::now_utc() - Duration::hours(2)),
                "token": "live-owner"
            }),
        );

        let error = unlock_automation_lock(&root, true).unwrap_err();

        assert!(format!("{error:#}").contains("refusing to remove active automation lock"));
        assert!(automation_lock_path(&root).exists());
    }
}
