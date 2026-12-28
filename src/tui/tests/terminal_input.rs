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
}
