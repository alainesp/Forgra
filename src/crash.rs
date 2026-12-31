mod delete;
mod lifecycle;
mod redaction;
mod report;
mod summaries;
mod types;

use camino::{Utf8Path, Utf8PathBuf};

use crate::artifacts::forgra_root;
use crate::git::GitRepo;

pub use delete::delete_crash_report;
pub use lifecycle::{init, report_tui_error, set_active_contexts};
pub(crate) use summaries::{recent_crashes_for_current_dir, tui_recent_crash_warning};
pub use types::{CrashContext, CrashDeleteOutcome};

pub(crate) use lifecycle::report_tui_owner_lost;
pub(crate) use lifecycle::take_initial_repo;
pub(crate) use types::CrashSummary;
pub(crate) use types::PreviousTuiOwner;

pub(crate) const MAX_CRASH_CONTEXTS: usize = 10;

pub(crate) fn resolve_storage_base(cwd: &Utf8Path) -> (Utf8PathBuf, Option<GitRepo>) {
    match GitRepo::discover(cwd) {
        Ok(Some(repo)) => (repo.root.clone(), Some(repo)),
        _ => (cwd.to_owned(), None),
    }
}

pub(crate) fn logs_dir(base_dir: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base_dir).join("logs")
}

pub(crate) fn crashes_dir(base_dir: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base_dir).join("crashes")
}
