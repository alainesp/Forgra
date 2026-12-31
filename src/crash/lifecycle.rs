use std::backtrace::Backtrace;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use anyhow::Result;
use camino::{Utf8Path, Utf8PathBuf};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::{Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

use super::redaction::RedactingEventFormat;
use super::report::write_crash_report;
use super::types::{CrashContext, CrashInput, CrashKind, CrashState, PreviousTuiOwner};
use super::{MAX_CRASH_CONTEXTS, logs_dir, resolve_storage_base};
use crate::artifacts::current_utf8_dir;

const DEFAULT_FILE_LOG_FILTER: &str = "forgra=info,warn";
const FILE_LOG_ENV: &str = "FORGRA_FILE_LOG";

static CRASH_STATE: OnceLock<CrashState> = OnceLock::new();
static ACTIVE_CONTEXTS: Mutex<Vec<CrashContext>> = Mutex::new(Vec::new());
type InitialRepoEntry = (Utf8PathBuf, Option<crate::git::GitRepo>);
static INITIAL_REPO: OnceLock<Mutex<Option<InitialRepoEntry>>> = OnceLock::new();

pub(crate) fn take_initial_repo(cwd: &Utf8Path) -> Option<Option<crate::git::GitRepo>> {
    let slot = INITIAL_REPO.get_or_init(|| Mutex::new(None));
    let mut slot = slot.lock().ok()?;
    if slot.as_ref().is_some_and(|(path, _)| path == cwd) {
        return slot.take().map(|(_, repo)| repo);
    }
    None
}

pub fn init() {
    if should_skip_persistence_for_env_args() {
        return;
    }

    let Ok(cwd) = current_utf8_dir() else {
        install_stderr_tracing_only();
        return;
    };
    let (base_dir, repo) = resolve_storage_base(&cwd);
    if let Some(repo) = &repo {
        let _ = repo.ensure_forgra_excluded();
    }
    if let Ok(mut slot) = INITIAL_REPO.get_or_init(|| Mutex::new(None)).lock() {
        *slot = Some((cwd.clone(), repo));
    }

    let state = CrashState::capture(base_dir, cwd);
    let _ = fs::create_dir_all(logs_dir(&state.base_dir));
    install_tracing(&state);
    let _ = CRASH_STATE.set(state);
    install_panic_hook();
}

pub fn report_tui_error(error: &anyhow::Error) {
    let Some(state) = CRASH_STATE.get() else {
        return;
    };
    let report = CrashInput {
        kind: CrashKind::TuiError,
        summary: format!("{error:#}"),
        source_location: None,
        backtrace: format!("{:#}", Backtrace::force_capture()),
    };
    write_and_announce_report(state, report);
}

pub(crate) fn report_tui_owner_lost(
    base_dir: &Utf8Path,
    cwd: &Utf8Path,
    previous: PreviousTuiOwner,
) -> Result<PathBuf> {
    let state = CrashState::capture(base_dir.to_owned(), cwd.to_owned());
    let report = CrashInput {
        kind: CrashKind::TuiOwnerLost,
        summary: previous.tui_owner_lost_summary(),
        source_location: None,
        backtrace:
            "No backtrace captured; this report was synthesized after stale TUI ownership was detected."
                .to_owned(),
    };
    write_report(&state, report)
}

pub fn set_active_contexts(mut contexts: Vec<CrashContext>) {
    contexts.truncate(MAX_CRASH_CONTEXTS);
    if let Ok(mut slot) = ACTIVE_CONTEXTS.lock() {
        *slot = contexts;
    }
}

fn active_contexts() -> Vec<CrashContext> {
    ACTIVE_CONTEXTS
        .lock()
        .map(|contexts| contexts.clone())
        .unwrap_or_default()
}

fn should_skip_persistence_for_env_args() -> bool {
    env::args_os().skip(1).any(|arg| {
        matches!(
            arg.to_str(),
            Some("-h" | "--help" | "-V" | "--version" | "help")
        )
    })
}

fn install_stderr_tracing_only() {
    let Some(filter) = stderr_filter() else {
        return;
    };
    let _ = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .without_time()
                .with_filter(filter),
        )
        .try_init();
}

fn install_tracing(state: &CrashState) {
    let file_filter = env::var(FILE_LOG_ENV).unwrap_or_else(|_| DEFAULT_FILE_LOG_FILTER.to_owned());
    let file_filter =
        EnvFilter::try_new(file_filter).unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILE_LOG_FILTER));
    let file_appender = tracing_appender::rolling::daily(logs_dir(&state.base_dir), "forgra.log");
    let file_format = RedactingEventFormat {
        inner: tracing_subscriber::fmt::format(),
        redactor: state.redactor.clone(),
    };
    let file_layer = tracing_subscriber::fmt::layer()
        .event_format(file_format)
        .with_writer(file_appender)
        .with_ansi(false)
        .with_filter(file_filter);

    let stderr_layer = stderr_filter().map(|filter| {
        tracing_subscriber::fmt::layer()
            .without_time()
            .with_filter(filter)
    });
    let _ = tracing_subscriber::registry()
        .with(file_layer)
        .with(stderr_layer)
        .try_init();
}

fn stderr_filter() -> Option<EnvFilter> {
    env::var("RUST_LOG")
        .ok()
        .and_then(|filter| EnvFilter::try_new(filter).ok())
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::tui::restore_terminal_after_panic();
        if let Some(state) = CRASH_STATE.get() {
            let report = CrashInput {
                kind: CrashKind::Panic,
                summary: panic_summary(info),
                source_location: info.location().map(|location| {
                    format!(
                        "{}:{}:{}",
                        location.file(),
                        location.line(),
                        location.column()
                    )
                }),
                backtrace: format!("{:#}", Backtrace::force_capture()),
            };
            write_and_announce_report(state, report);
        }
        previous(info);
    }));
}

fn write_and_announce_report(state: &CrashState, input: CrashInput) {
    match write_report(state, input) {
        Ok(path) => {
            eprintln!(
                "\nForgra wrote a local crash report. Please attach this file when reporting the issue:\n  {}",
                path.display()
            );
        }
        Err(error) => {
            eprintln!("\nForgra could not write a local crash report: {error:#}");
        }
    }
}

fn write_report(state: &CrashState, input: CrashInput) -> Result<PathBuf> {
    write_crash_report(state, input, &active_contexts())
}

fn panic_summary(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(value) = info.payload().downcast_ref::<&str>() {
        (*value).to_owned()
    } else if let Some(value) = info.payload().downcast_ref::<String>() {
        value.clone()
    } else {
        "panic with non-string payload".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_storage_caps_to_ten_entries() {
        let contexts = (0..12)
            .map(|index| CrashContext {
                kind: "task".to_owned(),
                id: Some(index.to_string()),
                title: "title".to_owned(),
                status: "running".to_owned(),
            })
            .collect::<Vec<_>>();

        set_active_contexts(contexts);
        let stored = ACTIVE_CONTEXTS.lock().unwrap().clone();
        set_active_contexts(Vec::new());

        assert_eq!(stored.len(), MAX_CRASH_CONTEXTS);
        assert_eq!(stored.last().unwrap().id.as_deref(), Some("9"));
    }
}
