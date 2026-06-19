use std::env;

use camino::Utf8PathBuf;
use serde::Serialize;

use super::redaction::RedactionContext;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct CrashSummary {
    pub(crate) path: String,
    pub(crate) timestamp_utc: String,
    pub(crate) unix_ms: i128,
    pub(crate) pid: u32,
    pub(crate) kind: String,
    pub(crate) summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashDeleteOutcome {
    Deleted,
    AlreadyRemoved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashContext {
    pub kind: String,
    pub id: Option<String>,
    pub title: String,
    pub status: String,
}

#[derive(Debug, Clone)]
pub(crate) struct CrashState {
    pub(crate) base_dir: Utf8PathBuf,
    pub(crate) cwd: Utf8PathBuf,
    pub(crate) argv: Vec<String>,
    pub(crate) redactor: RedactionContext,
}

impl CrashState {
    pub(crate) fn capture(base_dir: Utf8PathBuf, cwd: Utf8PathBuf) -> Self {
        Self {
            redactor: RedactionContext::new(base_dir.clone()),
            base_dir,
            cwd,
            argv: env::args().collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrashKind {
    Panic,
    TuiError,
    TuiOwnerLost,
}

impl CrashKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Panic => "panic",
            Self::TuiError => "tui_error",
            Self::TuiOwnerLost => "tui_owner_lost",
        }
    }
}

pub(crate) struct CrashInput {
    pub(crate) kind: CrashKind,
    pub(crate) summary: String,
    pub(crate) source_location: Option<String>,
    pub(crate) backtrace: String,
}

pub(crate) struct LogTail {
    pub(crate) path: String,
    pub(crate) text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PreviousTuiOwner {
    pub(crate) pid: Option<u32>,
    pub(crate) executable: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) started_at: Option<String>,
}

impl PreviousTuiOwner {
    pub(crate) fn tui_owner_lost_summary(&self) -> String {
        let pid = self.pid.map(|pid| pid.to_string());

        format!(
            "Previous TUI owner disappeared before clean shutdown; previous_pid={}, previous_executable={}, previous_cwd={}, previous_started_at={}",
            pid.as_deref().unwrap_or("unknown"),
            self.executable.as_deref().unwrap_or("unknown"),
            self.cwd.as_deref().unwrap_or("unknown"),
            self.started_at.as_deref().unwrap_or("unknown")
        )
    }
}

#[cfg(test)]
pub(crate) fn test_state(root: &camino::Utf8Path) -> CrashState {
    CrashState {
        base_dir: root.to_owned(),
        cwd: root.join("subdir"),
        argv: vec![
            "forgra".to_owned(),
            "--api-key".to_owned(),
            "secret-value".to_owned(),
            root.join("file.txt").to_string(),
        ],
        redactor: RedactionContext {
            base_dir: root.to_owned(),
            home_dir: root.parent().map(camino::Utf8Path::to_owned),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::PreviousTuiOwner;

    #[test]
    fn tui_owner_lost_summary_includes_all_owner_metadata() {
        let owner = PreviousTuiOwner {
            pid: Some(1234),
            executable: Some("C:/tools/forgra.exe".to_owned()),
            cwd: Some("C:/workspace/project".to_owned()),
            started_at: Some("2026-07-13T12:34:56Z".to_owned()),
        };

        assert_eq!(
            owner.tui_owner_lost_summary(),
            "Previous TUI owner disappeared before clean shutdown; previous_pid=1234, previous_executable=C:/tools/forgra.exe, previous_cwd=C:/workspace/project, previous_started_at=2026-07-13T12:34:56Z"
        );
    }

    #[test]
    fn tui_owner_lost_summary_renders_unknown_for_absent_metadata() {
        assert_eq!(
            PreviousTuiOwner::default().tui_owner_lost_summary(),
            "Previous TUI owner disappeared before clean shutdown; previous_pid=unknown, previous_executable=unknown, previous_cwd=unknown, previous_started_at=unknown"
        );
    }
}
