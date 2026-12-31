//! Startup queries share the VT decoder, so unrelated input (including a
//! paste which spans the deadline) remains in the normal input stream.
use super::*;
use model_images::Protocol;

const QUERY: &[u8] =
    b"\x1b_Gi=67931,a=q,t=d,f=24,s=1,v=1;AAAA\x1b\\\x1b]1337;ReportCellSize\x07\x1b[16t\x1b[c";
const TIMEOUT: Duration = Duration::from_millis(140);
const KITTY: &[u8] = b"\x1b_Gi=67931;";
const ITERM: &[u8] = b"\x1b]1337;ReportCellSize=";
const ATTRIBUTES: &[u8] = b"\x1b[?";

pub(super) fn reply_prefix(bytes: &[u8]) -> bool {
    [KITTY, ITERM, ATTRIBUTES]
        .iter()
        .any(|p| bytes.starts_with(p))
}

#[derive(Debug, Default)]
pub(super) struct Probe {
    protocol: Option<Protocol>,
    cell: Option<(u16, u16)>,
    pub(super) finishing: bool,
}

impl WindowsVtInputConverter {
    // Freeze capabilities at the deadline. A report already in flight still
    // gets the ordinary input gap to finish, including a split paste marker.
    fn finish_probe(&mut self) -> Probe {
        let detected = self.probe.take().unwrap_or_default();
        self.filter_late_reports = true;
        if !self.pending_vt_report.is_empty() {
            self.probe = Some(Probe {
                finishing: true,
                ..Default::default()
            });
        }
        detected
    }
}

impl Probe {
    // Retain only prefixes of responses we solicited. Ordinary CSI input
    // resumes at the same byte, with the original modifiers and framing.
    pub(super) fn consume(&mut self, pending: &mut Vec<u8>) -> bool {
        if pending.len() > 128 {
            return false;
        }
        if KITTY.starts_with(pending) {
            return true;
        }
        if let Some(reply) = pending.strip_prefix(KITTY) {
            if let Some(status) = reply.strip_suffix(b"\x1b\\") {
                if status == b"OK" {
                    self.protocol = Some(Protocol::Kitty)
                }
                pending.clear();
                return true;
            }
            return !reply.contains(&0x1b) || reply.ends_with(b"\x1b");
        }
        if ITERM.starts_with(pending) {
            return true;
        }
        if let Some(reply) = pending.strip_prefix(ITERM) {
            let Some(fields) = reply
                .strip_suffix(b"\x07")
                .or_else(|| reply.strip_suffix(b"\x1b\\"))
            else {
                return reply
                    .strip_suffix(b"\x1b")
                    .unwrap_or(reply)
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b';'));
            };
            let values = std::str::from_utf8(fields)
                .unwrap_or("")
                .split(';')
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>();
            if let Ok(fields) = values
                && let [h, w, rest @ ..] = fields.as_slice()
                && rest.len() <= 1
            {
                let scale = rest.first().copied().unwrap_or(1.);
                let (w, h) = ((w * scale).round() as u16, (h * scale).round() as u16);
                if (1..=256).contains(&w)
                    && (1..=512).contains(&h)
                    && self.protocol != Some(Protocol::Kitty)
                {
                    self.cell = Some((w, h));
                    self.protocol = Some(Protocol::Iterm);
                }
            }
            pending.clear();
            return true;
        }
        let cell = b"\x1b[6;";
        if cell.starts_with(pending) || ATTRIBUTES.starts_with(pending) {
            return true;
        }
        let (params, end) = if let Some(p) = pending.strip_prefix(ATTRIBUTES) {
            (p, b'c')
        } else if let Some(p) = pending.strip_prefix(cell) {
            (p, b't')
        } else {
            return false;
        };
        let digits = |v: &u8| v.is_ascii_digit() || *v == b';';
        let Some(fields) = params.strip_suffix(&[end]) else {
            return params.iter().all(digits);
        };
        if !fields.iter().all(digits) {
            return false;
        }
        let fields = std::str::from_utf8(fields)
            .unwrap_or("")
            .split(';')
            .collect::<Vec<_>>();
        if end == b'c' && fields.iter().skip(1).any(|s| *s == "4") && self.protocol.is_none() {
            self.protocol = Some(Protocol::Sixel);
        } else if end == b't'
            && let [height, width] = fields.as_slice()
            && let (Ok(w @ 1..=256), Ok(h @ 1..=512)) = (width.parse(), height.parse())
        {
            self.cell = Some((w, h));
        }
        pending.clear();
        true
    }
}

impl TerminalEventReader {
    pub(in crate::tui) fn detect_images(&mut self, images: &mut model_images::Images) {
        if images.mode != ModelImages::Auto || std::env::var_os("TMUX").is_some() {
            return;
        }
        let term = std::env::var("TERM").unwrap_or_default();
        if term.starts_with("tmux") || term.starts_with("screen") {
            return;
        }
        let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
        let known = if term == "xterm-kitty" || std::env::var_os("KITTY_WINDOW_ID").is_some() {
            Some(Protocol::Kitty)
        } else if program == "iTerm.app" || std::env::var_os("ITERM_SESSION_ID").is_some() {
            Some(Protocol::Iterm)
        } else {
            None
        };
        let mut probe = Probe {
            protocol: known,
            ..Default::default()
        };
        let mut out = io::stdout();
        if out.write_all(QUERY).and_then(|()| out.flush()).is_ok() {
            let deadline = Instant::now() + TIMEOUT;
            #[cfg(windows)]
            {
                self.inner.converter.probe = Some(probe);
                let mut replay = VecDeque::new();
                while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
                    match self.inner.poll(wait) {
                        Ok(TerminalPollOutcome::InputReady) => match self.inner.read_available() {
                            Ok(events) => replay.extend(events),
                            Err(_) => break,
                        },
                        Ok(TerminalPollOutcome::Woken | TerminalPollOutcome::Timeout) => continue,
                        Err(_) => break,
                    }
                }
                probe = self.inner.converter.finish_probe();
                if self.inner.converter.probe.is_some() {
                    self.inner.flush_deadline = Some(Instant::now() + VT_INPUT_GAP);
                }
                self.inner.pending.extend(replay);
            }
            #[cfg(unix)]
            {
                let mut parser = WindowsVtInputConverter::new();
                parser.probe = Some(probe);
                let mut bytes = [0; 4096];
                while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
                    let Ok(n @ 1..) = unix_read(&mut bytes, wait) else {
                        break;
                    };
                    self.pending.extend(parser.parse_bytes(&bytes[..n], true));
                }
                probe = self.finish_unix_probe(parser);
            }
        }
        images.native = probe.protocol;
        if let Some(cell) = probe.cell {
            images.cell = cell;
        } else if let Ok(size) = crossterm::terminal::window_size()
            && size.columns > 0
            && size.rows > 0
            && size.width >= size.columns
            && size.height >= size.rows
        {
            images.cell = (size.width / size.columns, size.height / size.rows);
        }
    }

    #[cfg(unix)]
    fn finish_unix_probe(&mut self, mut parser: WindowsVtInputConverter) -> Probe {
        let detected = parser.finish_probe();
        // Keep the same reader for delayed replies, even after an idle gap.
        self.probed = Some((parser, Some(Instant::now() + VT_INPUT_GAP)));
        self.size = unix_size();
        detected
    }
}

#[cfg(unix)]
pub(super) fn unix_size() -> Option<(u16, u16)> {
    let mut size = std::mem::MaybeUninit::<libc::winsize>::uninit();
    // SAFETY: TIOCGWINSZ writes one winsize on success.
    unsafe {
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, size.as_mut_ptr()) != 0 {
            return None;
        }
        let size = size.assume_init();
        Some((size.ws_col, size.ws_row))
    }
}

#[cfg(unix)]
pub(super) fn unix_read(bytes: &mut [u8], timeout: Duration) -> io::Result<usize> {
    let mut input = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: stdin is in raw mode. This is its sole reader after issuing
    // the queries. Both buffers are valid for the supplied lengths.
    unsafe {
        match libc::poll(&mut input, 1, millis) {
            -1 => return Err(io::Error::last_os_error()),
            0 => return Ok(0),
            _ if input.revents & libc::POLLIN == 0 => return Err(io::ErrorKind::BrokenPipe.into()),
            _ => {}
        }
        match libc::read(input.fd, bytes.as_mut_ptr().cast(), bytes.len()) {
            -1 => Err(io::Error::last_os_error()),
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            n => Ok(n as usize),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unix_graphics_idle_probe_keeps_filtering_after_input_and_resize() -> Result<()> {
        let mut reader = TerminalEventReader::new()?;
        let mut parser = WindowsVtInputConverter::new();
        parser.probe = Some(Probe::default());
        assert_eq!(reader.finish_unix_probe(parser).protocol, None);
        reader.size = Some((80, 24));
        reader.probed.as_mut().unwrap().1 = Some(Instant::now());
        assert!(!reader.poll_probed(Duration::ZERO, |_, _| Ok(0), || Some((80, 24)))?);
        let stream = b"x\x1b_Gi=67931;OK\x1b\\\x1b[200~a\x1b[?62;4c\x1b[201~\x1b]1337;ReportCellSize=14;7\x07\x7f\r";
        let mut events = vec![];
        for &byte in stream {
            if reader.poll_probed(
                Duration::ZERO,
                |buf, _| {
                    buf[0] = byte;
                    Ok(1)
                },
                || Some((100, 30)),
            )? {
                events.extend(reader.read_available()?);
            }
            if byte == b'K' {
                reader.probed.as_mut().unwrap().1 = Some(Instant::now());
                assert!(!reader.poll_probed(Duration::ZERO, |_, _| Ok(0), || Some((100, 30)))?);
            }
        }
        assert!(
            matches!(events.as_slice(),
                [Event::Key(x), Event::Resize(100, 30), Event::Paste(text), Event::Key(back), Event::Key(enter)]
                if x.code == KeyCode::Char('x') && text == "a\x1b[?62;4c" && back.code == KeyCode::Backspace && enter.code == KeyCode::Enter
            ),
            "{events:?}"
        );
        assert!(
            reader
                .poll_probed(
                    Duration::ZERO,
                    |_, _| Err(io::ErrorKind::UnexpectedEof.into()),
                    || None
                )
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn windows_vt_graphics_probe_capabilities() {
        for (input, expected) in [
            (&b"\x1b[?61;4c"[..], Some(Protocol::Sixel)),
            (
                b"\x1b]1337;ReportCellSize=14.0;7.0;2.0\x07",
                Some(Protocol::Iterm),
            ),
            (
                b"\x1b]1337;ReportCellSize=14.0;7.0\x1b\\",
                Some(Protocol::Iterm),
            ),
            (b"\x1b[?1;2c", None),
            (b"\x1b_Gi=67931;EINVAL\x1b\\", None),
        ] {
            let mut parser = WindowsVtInputConverter::new();
            parser.probe = Some(Probe::default());
            for b in input {
                assert!(parser.parse_bytes(std::slice::from_ref(b), true).is_empty());
            }
            assert_eq!(parser.probe.unwrap().protocol, expected);
        }
    }

    #[test]
    fn windows_vt_graphics_deadline_preserves_partial_input() {
        for stream in [
            &b"\x1b[200~text\x1b[?62;4c\x1b[201~"[..],
            b"\x1b[<0;5;6M",
            b"\x1b[13;5u",
            b"\x1b[I",
            b"\x1b[O",
        ] {
            let expected = WindowsVtInputConverter::new().parse_bytes(stream, false);
            assert_eq!(expected.len(), 1);
            for i in 1..stream.len() {
                let mut parser = WindowsVtInputConverter::new();
                parser.probe = Some(Probe::default());
                let mut events = parser.parse_bytes(&stream[..i], true);
                events.extend(parser.flush());
                assert_eq!(parser.finish_probe().protocol, None);
                events.extend(parser.parse_bytes(&stream[i..], false));
                assert_eq!(events, expected, "split {i} of {stream:?}");
            }
        }
        let response = b"\x1b_Gi=67931;OK\x1b\\";
        for i in 1..response.len() {
            let mut parser = WindowsVtInputConverter::new();
            parser.probe = Some(Probe::default());
            assert!(parser.parse_bytes(&response[..i], true).is_empty());
            assert_eq!(parser.finish_probe().protocol, None);
            assert!(parser.parse_bytes(&response[i..], false).is_empty());
            assert!(parser.probe.is_none());
        }
    }

    #[test]
    fn windows_vt_graphics_late_reports_never_type_into_prompt() {
        let reports =
            b"\x1b[?62;4c\x1b[6;20;10t\x1b_Gi=67931;OK\x1b\\\x1b]1337;ReportCellSize=14;7\x07";
        let input = b"x\x1b[6;5~\x1b[200~\x1b[?62;4c\x1b[201~";
        let expected = WindowsVtInputConverter::new().parse_bytes(input, false);
        for split in 0..=reports.len() {
            let mut parser = WindowsVtInputConverter::new();
            parser.probe = Some(Probe::default());
            assert_eq!(parser.finish_probe().protocol, None);
            for recovery in [false, true] {
                if recovery {
                    parser.discard_pending();
                }
                assert_eq!(parser.parse_bytes(input, false), expected);
                assert!(parser.parse_bytes(&reports[..split], true).is_empty());
                assert!(parser.parse_bytes(&reports[split..], false).is_empty());
                assert_eq!(parser.parse_bytes(input, false), expected);
            }
        }
    }

    #[test]
    fn windows_vt_graphics_probe_mixed_input() {
        let stream=b"a\x1b[?62;4;22c\x1b[I\x1b[6;18;9t\x1b[<0;3;2M\x1b[200~\x1b[?62;4c\x1b[201~\x1b_Gi=67931;OK\x1b\\b";
        for i in 0..=stream.len() {
            let mut parser = WindowsVtInputConverter::new();
            parser.probe = Some(Probe::default());
            let mut events = parser.parse_bytes(&stream[..i], true);
            events.extend(parser.parse_bytes(&stream[i..], false));
            let probe = parser.probe.unwrap();
            assert_eq!(probe.protocol, Some(Protocol::Kitty));
            assert_eq!(probe.cell, Some((9, 18)));
            assert!(
                matches!(events.as_slice(),[Event::Key(a),Event::FocusGained,Event::Mouse(_),Event::Paste(p),Event::Key(b)] if a.code==KeyCode::Char('a') && b.code==KeyCode::Char('b') && p=="\x1b[?62;4c"),
                "{i} {events:?}"
            );
        }
    }
}
