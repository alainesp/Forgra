use super::*;

#[test]
fn windows_vt_bracketed_paste_split_across_reads_stays_one_paste() {
    let mut converter = WindowsVtInputConverter::new();

    let mut emitted = converter.parse_bytes(b"\x1b[200~first\n", true);
    emitted.extend(converter.parse_bytes(b"second\x1b[201~", false));

    assert_eq!(
        emitted
            .iter()
            .filter_map(|event| match event {
                Event::Paste(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["first\nsecond"]
    );
}

#[test]
fn windows_vt_sgr_mouse_coordinates_match_hit_test_coordinates() {
    let mut converter = WindowsVtInputConverter::new();

    let events = converter.parse_bytes(b"\x1b[<0;42;12M", false);

    assert_eq!(
        events,
        vec![Event::Mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            41,
            11,
        ))]
    );
}

#[test]
fn terminal_command_specs_follow_shell_kind() {
    let powershell =
        terminal_command_spec_for(ShellKind::PowerShell, "powershell.exe", Some("echo hi"));
    assert_eq!(
        powershell.args,
        vec!["-NoLogo", "-NoProfile", "-Command", "echo hi"]
    );
    assert_eq!(powershell.transcript_header_command, "echo hi");

    let cmd = terminal_command_spec_for(ShellKind::Cmd, "cmd.exe", Some("echo hi"));
    assert_eq!(cmd.args, vec!["/C", "echo hi"]);
    assert_eq!(cmd.transcript_header_command, "echo hi");

    let sh = terminal_command_spec_for(ShellKind::Sh, "sh", Some("echo hi"));
    assert_eq!(sh.args, vec!["-lc", "echo hi"]);
    assert_eq!(sh.transcript_header_command, "echo hi");

    let bare = terminal_command_spec_for(ShellKind::PowerShell, "powershell.exe", None);
    assert_eq!(bare.title, "terminal");
    assert_eq!(bare.args, vec!["-NoLogo", "-NoProfile"]);
    assert_eq!(bare.transcript_header_command, "powershell");

    let git = git_command_spec(vec![
        "commit".to_owned(),
        "-m".to_owned(),
        "hello world".to_owned(),
    ]);
    assert_eq!(git.transcript_header_command, "git commit -m 'hello world'");

    assert!(powershell.keep_open_on_success);
    assert!(cmd.keep_open_on_success);
    assert!(sh.keep_open_on_success);
    assert!(!bare.keep_open_on_success);
    assert!(!git.keep_open_on_success);
}

fn process_tab_ref(app: &TuiApp, tab_id: u64) -> &ProcessTab {
    app.tabs
        .iter()
        .find_map(|tab| match &tab.kind {
            MainTabKind::Process(process) if tab.id == tab_id => Some(process.as_ref()),
            _ => None,
        })
        .expect("process tab")
}

fn push_process_stub(
    app: &mut TuiApp,
    root: &Utf8Path,
    title: &str,
    keep_open_on_success: bool,
) -> u64 {
    let mut tab = process_stub(root, title);
    tab.keep_open_on_success = keep_open_on_success;
    tab.writer = Some(recording_writer(Arc::new(Mutex::new(Vec::new()))));
    app.push_tab(MainTabKind::Process(Box::new(tab)))
}

fn success_exit() -> PtyExit {
    PtyExit {
        code: 0,
        signal: None,
        success: true,
    }
}

fn key_event(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn render_process(app: &mut TuiApp, tab_id: u64, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let area = Rect::new(0, 0, width, height);
    terminal
        .draw(|frame| app.render_process_tab(frame, area, tab_id, true))
        .unwrap();
    buffer_to_text(terminal.backend().buffer())
}

fn exited_successfully(tab: &ProcessTab) -> bool {
    matches!(&tab.status, PtyStatus::Exited(exit) if exit.success)
}

#[test]
fn clean_exit_keeps_terminal_command_tab_open_in_both_message_orderings() {
    for reader_first in [false, true] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let tab_id = push_process_stub(&mut app, &root, "terminal: echo hello-world", true);
        push_shared_output(
            &process_tab_ref(&app, tab_id).output_buffer,
            b"hello-world\r\n",
        );
        assert_eq!(app.live_process_count(), 1);

        if reader_first {
            app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
                tab_id,
                result: Ok(()),
            });
            assert!(process_tab_ref(&app, tab_id).is_running());
            app.handle_tui_message(TuiMessage::ProcessExited {
                tab_id,
                result: Ok(success_exit()),
            });
        } else {
            app.handle_tui_message(TuiMessage::ProcessExited {
                tab_id,
                result: Ok(success_exit()),
            });
            let tab = process_tab_ref(&app, tab_id);
            assert!(exited_successfully(tab));
            assert!(tab.writer.is_none());
            assert_eq!(app.live_process_count(), 0);
            assert_eq!(
                app.status_message.as_deref(),
                Some("terminal: echo hello-world exited successfully")
            );
            assert!(
                tab.parser.screen().contents().contains("hello-world"),
                "{}",
                tab.parser.screen().contents()
            );
            push_shared_output(&tab.output_buffer, b"trailing-after-exit\r\n");
            app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
                tab_id,
                result: Ok(()),
            });
            assert!(
                process_tab_ref(&app, tab_id)
                    .parser
                    .screen()
                    .contents()
                    .contains("trailing-after-exit")
            );
        }

        let tab = process_tab_ref(&app, tab_id);
        assert!(exited_successfully(tab));
        assert!(tab.writer.is_none());
        assert!(tab.killer.is_none());
        assert!(tab.master.is_none());
        assert_eq!(app.live_process_count(), 0);
        assert_eq!(
            app.status_message.as_deref(),
            Some("terminal: echo hello-world exited successfully")
        );
        assert!(tab.parser.screen().contents().contains("hello-world"));

        app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
            tab_id,
            result: Err("terminal read failed: pipe closed".to_owned()),
        });
        let tab = process_tab_ref(&app, tab_id);
        assert!(exited_successfully(tab));
        assert!(app.error_message.is_none());
    }
}

#[test]
fn clean_exit_auto_closes_bare_terminal_tab_in_both_message_orderings() {
    for reader_first in [false, true] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let tab_id = push_process_stub(&mut app, &root, "terminal", false);
        push_shared_output(&process_tab_ref(&app, tab_id).output_buffer, b"prompt\r\n");

        if reader_first {
            app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
                tab_id,
                result: Ok(()),
            });
            assert!(app.tab_index_by_id(tab_id).is_some());
            app.handle_tui_message(TuiMessage::ProcessExited {
                tab_id,
                result: Ok(success_exit()),
            });
        } else {
            app.handle_tui_message(TuiMessage::ProcessExited {
                tab_id,
                result: Ok(success_exit()),
            });
            assert!(app.tab_index_by_id(tab_id).is_some());
            app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
                tab_id,
                result: Ok(()),
            });
        }

        assert!(app.tab_index_by_id(tab_id).is_none());
        assert_eq!(
            app.status_message.as_deref(),
            Some("terminal exited successfully")
        );
    }
}

#[test]
fn finished_process_tab_strip_titles_and_status_bar_render_all_icon_modes() {
    let (_temp, root) = temp_root();
    let mut tab = process_stub(&root, "terminal: echo hi");
    for (mode, success_icon, failure_icon) in
        [(IconMode::Unicode, "✓", "✗"), (IconMode::Ascii, "+", "x")]
    {
        tab.status = PtyStatus::Running;
        assert_eq!(process_tab_strip_title(mode, &tab), "terminal: echo hi");
        tab.status = PtyStatus::Exited(success_exit());
        assert_eq!(
            process_tab_strip_title(mode, &tab),
            format!("{success_icon} terminal: echo hi")
        );
        tab.status = PtyStatus::Exited(PtyExit {
            code: 2,
            signal: None,
            success: false,
        });
        assert_eq!(
            process_tab_strip_title(mode, &tab),
            format!("{failure_icon} terminal: echo hi")
        );
        tab.status = PtyStatus::Failed("boom".to_owned());
        assert_eq!(
            process_tab_strip_title(mode, &tab),
            format!("{failure_icon} terminal: echo hi")
        );
    }
    tab.status = PtyStatus::Exited(success_exit());
    assert_eq!(
        process_tab_strip_title(IconMode::Nerd, &tab),
        format!(
            "{} terminal: echo hi",
            crate::tui::shared::tui_success_status_icon(IconMode::Nerd)
        )
    );
    tab.status = PtyStatus::Failed("boom".to_owned());
    assert_eq!(
        process_tab_strip_title(IconMode::Nerd, &tab),
        format!(
            "{} terminal: echo hi",
            crate::tui::shared::tui_command_failure_icon(IconMode::Nerd)
        )
    );

    let mut app = test_app(root.clone());
    let mut finished = process_stub(&root, "terminal: echo hi");
    finished.keep_open_on_success = true;
    finished.status = PtyStatus::Exited(success_exit());
    finished.transcript_path =
        Utf8PathBuf::from("/very/long/transcript/path/that/keeps/going/terminal-123456.log");
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(finished)));
    app.icon_mode = IconMode::Unicode;
    assert_eq!(
        app.tab_title(app.tab_by_id(tab_id).expect("process tab")),
        "✓ terminal: echo hi"
    );
    app.icon_mode = IconMode::Ascii;
    assert_eq!(
        app.tab_title(app.tab_by_id(tab_id).expect("process tab")),
        "+ terminal: echo hi"
    );

    let text = render_process(&mut app, tab_id, 120, 24);
    assert!(text.contains("terminal: echo hi exited code 0"), "{text}");
    assert!(text.contains("exit: code 0  ·  Ctrl+W to close"), "{text}");
    assert!(
        text.contains(
            "transcript: /very/long/transcript/path/that/keeps/going/terminal-123456.log"
        ),
        "{text}"
    );

    let mut failed = process_stub(&root, "terminal: exit 2");
    failed.keep_open_on_success = true;
    failed.status = PtyStatus::Failed("boom".to_owned());
    let failed_id = app.push_tab(MainTabKind::Process(Box::new(failed)));
    let text = render_process(&mut app, failed_id, 120, 24);
    assert!(text.contains("terminal: exit 2 failed: boom"), "{text}");
    assert!(text.contains("error: boom  ·  Ctrl+W to close"), "{text}");
    assert!(text.contains("transcript:"), "{text}");
}

#[test]
fn finished_terminal_preserves_final_output_when_status_bar_shrinks_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut tab = process_stub(&root, "terminal: seq");
    tab.keep_open_on_success = true;
    let lines = (1..=24)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    tab.parser.process(lines.as_bytes());
    tab.status = PtyStatus::Exited(success_exit());
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(tab)));
    assert!(
        process_tab_ref(&app, tab_id)
            .parser
            .screen()
            .contents()
            .contains("line-24")
    );

    let text = render_process(&mut app, tab_id, 82, 26);
    assert!(text.contains("line-24"), "{text}");
    assert!(text.contains("line-03"), "{text}");
    let contents = process_tab_ref(&app, tab_id)
        .parser
        .screen()
        .contents()
        .to_owned();
    assert!(contents.contains("line-24"), "{contents}");
    assert!(!contents.contains("line-01"), "{contents}");

    app.scroll_process_to_top_by_id(tab_id);
    let rolled_back = process_tab_ref(&app, tab_id)
        .parser
        .screen()
        .contents()
        .to_owned();
    assert!(rolled_back.contains("line-01"), "{rolled_back}");
    assert!(rolled_back.contains("line-02"), "{rolled_back}");
}

#[test]
fn finished_terminal_keyboard_navigation_and_manual_close() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let mut tab = process_stub(&root, "terminal: seq 1 80");
    tab.keep_open_on_success = true;
    let lines = (1..=80)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    tab.parser.process(lines.as_bytes());
    tab.status = PtyStatus::Exited(success_exit());
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(tab)));
    app.focus_pane = FocusPane::Main;

    let page = usize::from(process_tab_ref(&app, tab_id).size.rows)
        .saturating_sub(1)
        .max(1);
    assert_eq!(page, 23);

    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Up));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 1);
    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Up));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 2);
    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Down));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 1);
    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::PageUp));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 1 + page);
    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::PageDown));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 1);

    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Home));
    let max_scrollback = process_tab_ref(&app, tab_id).scrollback;
    assert!(max_scrollback > 1 + page, "{max_scrollback}");
    assert_eq!(
        max_scrollback,
        process_tab_ref(&app, tab_id).parser.screen().scrollback()
    );
    for _ in 0..20 {
        app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Up));
    }
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, max_scrollback);
    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Down));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, max_scrollback - 1);
    app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::End));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 0);

    app.handle_process_tab_key_by_id(tab_id, KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
    app.handle_process_tab_key_by_id(tab_id, KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 0);

    for code in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('q')] {
        app.handle_process_tab_key_by_id(tab_id, key_event(code));
        assert!(app.tab_index_by_id(tab_id).is_some());
        assert_eq!(process_tab_ref(&app, tab_id).scrollback, 0);
    }
    app.handle_key(key_event(KeyCode::Esc), &app_tx, &log_tx)
        .unwrap();
    assert!(app.tab_index_by_id(tab_id).is_some());
    app.handle_key(key_event(KeyCode::Enter), &app_tx, &log_tx)
        .unwrap();
    assert!(app.tab_index_by_id(tab_id).is_some());

    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();
    assert!(app.tab_index_by_id(tab_id).is_none());
    assert!(app.confirmation.is_none());
}

#[test]
fn background_terminal_completion_keeps_tab_without_stealing_focus() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Unicode;
    let tab_id = push_process_stub(&mut app, &root, "terminal: echo done", true);
    push_shared_output(&process_tab_ref(&app, tab_id).output_buffer, b"done\r\n");
    app.open_core_tab(MainView::Dashboard);
    let active_before = app.active_tab_id();
    let active_index_before = app.active_tab;

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(success_exit()),
    });

    let tab = process_tab_ref(&app, tab_id);
    assert!(exited_successfully(tab));
    assert_eq!(app.active_tab_id(), active_before);
    assert_eq!(app.active_tab, active_index_before);
    assert_eq!(
        app.tab_title(app.tab_by_id(tab_id).expect("process tab")),
        "✓ terminal: echo done"
    );
}

#[test]
fn finished_terminal_repaint_and_scrolling_perform_no_disk_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Unicode;
    let mut tab = process_stub(&root, "terminal: seq 1 40");
    tab.keep_open_on_success = true;
    let lines = (1..=40)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    tab.parser.process(lines.as_bytes());
    tab.status = PtyStatus::Exited(success_exit());
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(tab)));

    let (text, title, scrollback) = {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_process(&mut app, tab_id, 120, 24);
        let title = app.tab_title(app.tab_by_id(tab_id).expect("process tab"));
        app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Up));
        app.handle_process_tab_key_by_id(tab_id, key_event(KeyCode::Home));
        let warm_text = render_process(&mut app, tab_id, 120, 24);
        (
            format!("{text}{warm_text}"),
            title,
            process_tab_ref(&app, tab_id).scrollback,
        )
    };

    assert!(text.contains("Ctrl+W to close"), "{text}");
    assert_eq!(title, "✓ terminal: seq 1 40");
    assert!(scrollback > 0);
}

#[test]
fn finished_terminal_shrink_keeps_scrolled_reading_position_stable() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut tab = process_stub(&root, "terminal: seq");
    tab.keep_open_on_success = true;
    let lines = (1..=40)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    tab.parser.process(lines.as_bytes());
    tab.status = PtyStatus::Exited(success_exit());
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(tab)));
    app.scroll_process_by_id(tab_id, -5);
    let before = process_tab_ref(&app, tab_id)
        .parser
        .screen()
        .contents()
        .to_owned();
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 5);
    assert!(before.starts_with("line-12\n"), "{before}");

    // 82x26 finished: terminal rows shrink 24 -> 22, pushing two rows into
    // scrollback; the scrolled-up reading position must not move.
    let _text = render_process(&mut app, tab_id, 82, 26);
    let after = process_tab_ref(&app, tab_id)
        .parser
        .screen()
        .contents()
        .to_owned();
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 7);
    assert!(after.starts_with("line-12\n"), "{after}");
    assert!(after.contains("line-33"), "{after}");
}

#[test]
fn finished_terminal_page_step_tracks_resized_viewport_and_running_terminal_forwards_to_pty() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut exited = process_stub(&root, "terminal: seq 1 80");
    exited.keep_open_on_success = true;
    let lines = (1..=80)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    exited.parser.process(lines.as_bytes());
    exited.status = PtyStatus::Exited(success_exit());
    let exited_id = app.push_tab(MainTabKind::Process(Box::new(exited)));

    {
        let _guard = crate::tui::guarded_fs::forbid_io();

        // Area height 16: 2-row exit status footer + 2 border rows => 12 inner terminal rows.
        let _ = render_process(&mut app, exited_id, 82, 16);
        assert_eq!(process_tab_ref(&app, exited_id).size.rows, 12);
        app.handle_process_tab_key_by_id(exited_id, key_event(KeyCode::PageUp));
        assert_eq!(process_tab_ref(&app, exited_id).scrollback, 11);
        app.handle_process_tab_key_by_id(exited_id, key_event(KeyCode::PageUp));
        assert_eq!(process_tab_ref(&app, exited_id).scrollback, 22);
        app.handle_process_tab_key_by_id(exited_id, key_event(KeyCode::PageDown));
        assert_eq!(process_tab_ref(&app, exited_id).scrollback, 11);

        // Area height 5: 2-row exit status footer + 2 border rows => 1 inner row (floor step 1).
        let _ = render_process(&mut app, exited_id, 82, 5);
        assert_eq!(process_tab_ref(&app, exited_id).size.rows, 1);
        let before_tiny = process_tab_ref(&app, exited_id).scrollback;
        app.handle_process_tab_key_by_id(exited_id, key_event(KeyCode::PageUp));
        assert_eq!(process_tab_ref(&app, exited_id).scrollback, before_tiny + 1);
        app.handle_process_tab_key_by_id(exited_id, key_event(KeyCode::PageDown));
        assert_eq!(process_tab_ref(&app, exited_id).scrollback, before_tiny);
    }

    // Running terminal still encodes PageUp / PageDown directly to the PTY writer.
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut running = process_stub(&root, "terminal");
    running.writer = Some(recording_writer(written.clone()));
    running.status = PtyStatus::Running;
    let running_id = app.push_tab(MainTabKind::Process(Box::new(running)));

    app.handle_process_tab_key_by_id(running_id, key_event(KeyCode::PageUp));
    app.handle_process_tab_key_by_id(running_id, key_event(KeyCode::PageDown));
    assert_eq!(written.lock().unwrap().as_slice(), b"\x1b[5~\x1b[6~");
    assert_eq!(process_tab_ref(&app, running_id).scrollback, 0);
}
