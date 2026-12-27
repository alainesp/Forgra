use super::*;
use tokio::time::{Instant as RetryInstant, timeout_at};

const IDLE_FAILURE_LIMIT: Duration = Duration::from_secs(5);
const WARNING_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Repainted,
    Quit,
}

fn resource_error(error: &anyhow::Error) -> bool {
    #[cfg(windows)]
    const CODE: i32 = windows_sys::Win32::Foundation::ERROR_NO_SYSTEM_RESOURCES as i32;
    #[cfg(not(windows))]
    const CODE: i32 = 1450;
    error
        .downcast_ref::<io::Error>()
        .and_then(io::Error::raw_os_error)
        == Some(CODE)
}

fn live_workers(app: &TuiApp) -> usize {
    app.active_tasks
        .values()
        .filter(|task| task.phase == ActiveTaskPhase::Running && !task.worker_exited)
        .count()
        + usize::from(app.queue_worker_active)
        + usize::from(
            app.onboarding
                .as_ref()
                .is_some_and(|state| state.test_run_pending),
        )
        + app.live_process_count()
        + app.live_codex_session_count()
}

#[cfg(windows)]
fn resource_snapshot() -> String {
    use windows_sys::Win32::System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{GetCurrentProcess, GetProcessHandleCount},
    };
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let mut handles = 0;
    let mut stats = String::new();
    if unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut handles) } != 0 {
        stats.push_str(&format!(" handles={handles}"));
    }
    if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
        stats.push_str(&format!(
            " available_physical_mib={} available_commit_mib={}",
            memory.ullAvailPhys >> 20,
            memory.ullAvailPageFile >> 20
        ));
    }
    stats
}

#[cfg(not(windows))]
fn resource_snapshot() -> String {
    String::new()
}

// Run only message handling and retries while the screen is stale. In particular,
// an animation tick or a stream of task events must not bypass the backoff.
pub(super) async fn recover(
    mut error: anyhow::Error,
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    paste_guard: &mut ComposerPlainEnterPasteGuard,
    mut repaint: impl FnMut(&mut TuiApp) -> Result<()>,
    mut discard_input: impl FnMut() -> Result<()>,
) -> Result<Outcome> {
    if !resource_error(&error) {
        return Err(error);
    }
    app.set_display_unavailable(true);
    app.mouse = MouseState::default();
    app.pending_user_question_submission = None;
    *paste_guard = ComposerPlainEnterPasteGuard::default();
    let started = RetryInstant::now();
    let mut warn_at = started;
    let mut delay = Duration::from_millis(50);
    let mut retries = 0u64;
    loop {
        let now = RetryInstant::now();
        let elapsed = now - started;
        let workers = live_workers(app);
        if workers == 0 && elapsed >= IDLE_FAILURE_LIMIT {
            let _ = discard_input();
            return Err(error.context(format!(
                "console redraw failed after {retries} retries in {elapsed:?} (live_workers={workers}{})",
                resource_snapshot()
            )));
        }
        if now >= warn_at {
            tracing::warn!(
                "retrying console redraw: {error:#} retries={retries} elapsed={elapsed:?} live_workers={workers}{}",
                resource_snapshot()
            );
            warn_at = now + WARNING_INTERVAL;
        }
        let deadline = now + delay;
        while RetryInstant::now() < deadline {
            let Ok(Some(message)) = timeout_at(deadline, rx.recv()).await else {
                break;
            };
            app.handle_tui_message_with_sender(message, tx);
            drain_tui_messages(app, rx, tx, MAX_APP_MESSAGES_PER_LOOP - 1);
            app.persist_tui_state_if_changed();
            app.update_crash_contexts();
        }
        if app.pending_quit_should_exit(Instant::now()) {
            let _ = discard_input();
            return Ok(Outcome::Quit);
        }
        retries += 1;
        delay = (delay * 2).min(Duration::from_secs(1));
        let result = repaint(app);
        // Discard input even if the repaint fails, including before a fatal exit.
        let discarded = discard_input();
        match result.and(discarded) {
            Ok(()) => {
                app.set_display_unavailable(false);
                tracing::info!(
                    "console redraw recovered retries={retries} elapsed={:?}",
                    started.elapsed()
                );
                return Ok(Outcome::Repainted);
            }
            Err(next) if resource_error(&next) => error = next,
            Err(other) => return Err(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exhausted() -> anyhow::Error {
        anyhow::Error::from(io::Error::from_raw_os_error(1450)).context("draw test frame")
    }

    fn test_app() -> (tempfile::TempDir, TuiApp) {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().to_owned()).unwrap();
        (dir, TuiApp::new(root).unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn redraw_recovery_drains_messages_and_backs_off_while_workers_live() {
        let (_dir, mut app) = test_app();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut guard = ComposerPlainEnterPasteGuard {
            burst: false,
            first_key: false,
            pending_enter: Some(PendingPlainEnter {
                key: Some(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                deadline: Instant::now(),
            }),
            last_text_at: Some(Instant::now()),
        };
        for _ in 0..7 {
            let key = app.allocate_task_key();
            app.active_tasks.insert(
                key,
                ActiveTask::running_for_test(
                    "ask".into(),
                    None,
                    None,
                    HarnessTerminalSize::default(),
                    true,
                ),
            );
        }
        app.queue_worker_active = true;
        tx.send(TuiMessage::QueueFinished {
            result: Err("simulated".into()),
        })
        .unwrap();
        let mut last = RetryInstant::now();
        let mut delays = [50, 100, 200, 400, 800, 1000, 1000, 1000, 1000, 1000].into_iter();
        let mut discarded = 0;
        let outcome = recover(
            exhausted(),
            &mut app,
            &tx,
            &mut rx,
            &mut guard,
            |app| {
                assert!(app.display_unavailable());
                assert_eq!(live_workers(app), 7);
                assert!(!app.queue_worker_active);
                assert!(
                    app.active_tasks
                        .values()
                        .all(|task| !task.cancellation_token.is_cancelled())
                );
                let expected = Duration::from_millis(delays.next().unwrap());
                assert!(last.elapsed().abs_diff(expected) <= Duration::from_millis(2));
                last = RetryInstant::now();
                if delays.len() == 0 {
                    Ok(())
                } else {
                    Err(exhausted())
                }
            },
            || {
                discarded += 1;
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome, Outcome::Repainted);
        assert_eq!(discarded, 10);
        assert!(!app.display_unavailable());
        assert!(guard.pending_deadline().is_none() && guard.last_text_at.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn redraw_recovery_waits_for_onboarding_tests_to_save_before_idle_exit() {
        let (_dir, mut app) = test_app();
        let onboarding = app.onboarding.as_mut().unwrap();
        // This fixture has no Git repository for a Full Access grant.
        onboarding.automation = OnboardingAutomationChoice::SemiAuto;
        onboarding.harnesses[0].enabled = true;
        onboarding.harnesses[0].available = true;
        onboarding.primary_harness = Some(onboarding.harnesses[0].harness);
        onboarding.test_run_pending = true;
        let request_id = onboarding.test_run_request_id;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let started = RetryInstant::now();
        let error = recover(
            exhausted(),
            &mut app,
            &tx,
            &mut rx,
            &mut ComposerPlainEnterPasteGuard::default(),
            |app| {
                assert!(started.elapsed() < Duration::from_secs(8));
                if started.elapsed() >= Duration::from_secs(6) && live_workers(app) == 1 {
                    tx.send(TuiMessage::Onboarding(
                        TuiOnboardingMessage::TestRunFinished {
                            request_id,
                            outcome: OnboardingTestRunOutcome {
                                phase: OnboardingTestRunPhase::InitialTests,
                                commands: vec![vec!["echo".into(), "ok".into()]],
                                result: Some(RunTestsResult {
                                    passed: true,
                                    summary: "passed".into(),
                                    commands: Vec::new(),
                                }),
                                initial_result: None,
                                error: None,
                            },
                        },
                    ))
                    .unwrap();
                }
                Err(exhausted())
            },
            || Ok(()),
        )
        .await
        .unwrap_err();
        assert!(resource_error(&error));
        assert_eq!(live_workers(&app), 0);
        assert!(app.onboarding.is_none(), "{:?}", app.error_message);
        assert!(tui_config_path(&app.state_dir).is_file());
    }

    #[tokio::test(start_paused = true)]
    async fn redraw_recovery_persistent_error_exits_with_context_when_idle() {
        let (_dir, mut app) = test_app();
        for phase in [ActiveTaskPhase::Running, ActiveTaskPhase::Queued] {
            let key = app.allocate_task_key();
            let mut task = ActiveTask::running_for_test(
                "ask".into(),
                None,
                None,
                HarnessTerminalSize::default(),
                true,
            );
            task.phase = phase;
            task.worker_exited = phase == ActiveTaskPhase::Running;
            app.active_tasks.insert(key, task);
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let started = RetryInstant::now();
        let error = recover(
            exhausted(),
            &mut app,
            &tx,
            &mut rx,
            &mut ComposerPlainEnterPasteGuard::default(),
            |_| {
                assert!(started.elapsed() < Duration::from_secs(6));
                Err(exhausted())
            },
            || Ok(()),
        )
        .await
        .unwrap_err();
        assert!(started.elapsed() >= IDLE_FAILURE_LIMIT);
        assert!(resource_error(&error));
        let summary = format!("{error:#}");
        assert!(summary.contains("9 retries"));
        assert!(summary.contains("draw test frame") && summary.contains("live_workers=0"));
    }

    #[tokio::test(start_paused = true)]
    async fn redraw_recovery_does_not_retry_unrelated_errors() {
        let (_dir, mut app) = test_app();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let error = recover(
            io::Error::from_raw_os_error(1455).into(),
            &mut app,
            &tx,
            &mut rx,
            &mut ComposerPlainEnterPasteGuard::default(),
            |_| panic!("unexpected redraw"),
            || panic!("unexpected input discard"),
        )
        .await
        .unwrap_err();
        assert!(!app.display_unavailable());
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().raw_os_error(),
            Some(1455)
        );
    }
}
