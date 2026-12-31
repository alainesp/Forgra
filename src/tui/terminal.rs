mod graphics;
use super::*;

use termwiz::input::{
    InputEvent as TermwizInputEvent, KeyCode as TermwizKeyCode, KeyEvent as TermwizKeyEvent,
    Modifiers as TermwizModifiers, MouseButtons as TermwizMouseButtons,
    MouseEvent as TermwizMouseEvent,
};

const TERMINAL_MOUSE_CAPTURE_ENABLE_SEQUENCE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const TERMINAL_MOUSE_CAPTURE_DISABLE_SEQUENCE: &str =
    "\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
const SGR_MOUSE_REPORT_PREFIX: &[u8] = b"\x1b[<";
const MAX_VT_REPORT_LEN: usize = 64;
const FOCUS_LOST_REPORT: &[u8] = b"\x1b[O";
const FOCUS_GAINED_REPORT: &[u8] = b"\x1b[I";
const BRACKETED_PASTE_START: &[u8] = b"\x1b[200~";
const BRACKETED_PASTE_END: &[u8] = b"\x1b[201~";
const VT_INPUT_GAP: Duration = Duration::from_millis(50);

pub(super) type TuiTerminal = Terminal<CrosstermBackend<io::BufWriter<io::Stdout>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalPollOutcome {
    InputReady,
    Woken,
    Timeout,
}

impl std::ops::Not for TerminalPollOutcome {
    type Output = bool;

    fn not(self) -> bool {
        !matches!(self, Self::InputReady)
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct EventLoopWaker {
    #[cfg(windows)]
    event: std::sync::Arc<WindowsWakeEvent>,
    #[cfg(unix)]
    pipe: std::sync::Arc<UnixWakePipe>,
}

#[cfg(windows)]
#[derive(Debug)]
struct WindowsWakeEvent {
    handle: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl WindowsWakeEvent {
    fn raw_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsRawHandle;
        self.handle.as_raw_handle()
    }
}

#[cfg(unix)]
#[derive(Debug)]
struct UnixWakePipe {
    read_fd: libc::c_int,
    write_fd: libc::c_int,
}

#[cfg(unix)]
impl UnixWakePipe {
    fn new() -> io::Result<Self> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: fds has space for the two descriptors written by pipe(2).
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            // SAFETY: fcntl operates on valid descriptors just returned by pipe.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
            {
                let error = io::Error::last_os_error();
                unsafe {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                }
                return Err(error);
            }
            // SAFETY: setting close-on-exec on a valid descriptor.
            let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if fd_flags >= 0 {
                unsafe { libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) };
            }
        }
        Ok(Self {
            read_fd: fds[0],
            write_fd: fds[1],
        })
    }

    fn wake(&self) {
        let byte = [1_u8];
        // SAFETY: write to the nonblocking wake pipe with a one-byte buffer.
        unsafe {
            let _ = libc::write(self.write_fd, byte.as_ptr().cast(), byte.len());
        }
    }

    fn drain(&self) {
        let mut buffer = [0_u8; 64];
        loop {
            // SAFETY: reading from the nonblocking wake pipe into a valid buffer.
            let count =
                unsafe { libc::read(self.read_fd, buffer.as_mut_ptr().cast(), buffer.len()) };
            if count <= 0 {
                break;
            }
        }
    }
}

#[cfg(unix)]
impl Drop for UnixWakePipe {
    fn drop(&mut self) {
        // SAFETY: descriptors are owned uniquely by this pipe and not used again.
        unsafe {
            libc::close(self.read_fd);
            libc::close(self.write_fd);
        }
    }
}

impl EventLoopWaker {
    pub(in crate::tui) fn new() -> Result<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::io::FromRawHandle;
            use windows_sys::Win32::System::Threading::CreateEventW;

            // SAFETY: all optional arguments are null; the returned handle is owned below.
            let handle = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error()).context("creating terminal wake event");
            }
            Ok(Self {
                event: std::sync::Arc::new(WindowsWakeEvent {
                    handle: unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) },
                }),
            })
        }
        #[cfg(unix)]
        {
            Ok(Self {
                pipe: std::sync::Arc::new(
                    UnixWakePipe::new().context("creating terminal wake pipe")?,
                ),
            })
        }
        #[cfg(not(any(windows, unix)))]
        {
            Ok(Self {})
        }
    }

    pub(in crate::tui) fn wake(&self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::SetEvent;
            // SAFETY: the event handle is owned by the Arc and valid.
            unsafe {
                SetEvent(self.event.raw_handle());
            }
        }
        #[cfg(unix)]
        {
            self.pipe.wake();
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = self;
        }
    }

    #[cfg(windows)]
    fn raw_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.event.raw_handle()
    }

    #[cfg(test)]
    fn wait_for_wake_test(&self, timeout: Duration) -> bool {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
            use windows_sys::Win32::System::Threading::WaitForSingleObject;

            let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
            // SAFETY: event handle is owned by self and valid for the call.
            unsafe { WaitForSingleObject(self.raw_handle(), millis) == WAIT_OBJECT_0 }
        }
        #[cfg(unix)]
        {
            let mut pfd = libc::pollfd {
                fd: self.pipe.read_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
            // SAFETY: pfd points to one valid pollfd entry.
            let ready =
                unsafe { libc::poll(&mut pfd, 1, millis) } > 0 && (pfd.revents & libc::POLLIN) != 0;
            if ready {
                self.pipe.drain();
            }
            ready
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = timeout;
            false
        }
    }
}

static ACTIVE_EVENT_LOOP_WAKER: std::sync::OnceLock<
    std::sync::Mutex<Option<(u64, EventLoopWaker)>>,
> = std::sync::OnceLock::new();
static NEXT_EVENT_LOOP_WAKER_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

pub(in crate::tui) struct EventLoopWakerGuard {
    id: u64,
}

impl Drop for EventLoopWakerGuard {
    fn drop(&mut self) {
        if let Some(slot) = ACTIVE_EVENT_LOOP_WAKER.get() {
            let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.as_ref().is_some_and(|(id, _)| *id == self.id) {
                *guard = None;
            }
        }
    }
}

pub(in crate::tui) fn register_event_loop_waker(waker: EventLoopWaker) -> EventLoopWakerGuard {
    let id = NEXT_EVENT_LOOP_WAKER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let slot = ACTIVE_EVENT_LOOP_WAKER.get_or_init(|| std::sync::Mutex::new(None));
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((id, waker));
    EventLoopWakerGuard { id }
}

pub(in crate::tui) fn wake_active_event_loop() {
    let waker = ACTIVE_EVENT_LOOP_WAKER.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|(_, waker)| waker.clone())
    });
    if let Some(waker) = waker {
        waker.wake();
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
pub(super) struct TerminalRestoreState {
    original_input_mode: u32,
    original_output_mode: u32,
}

#[cfg(not(windows))]
#[derive(Debug, Clone, Copy)]
pub(super) struct TerminalRestoreState;

impl TerminalRestoreState {
    fn capture() -> Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self {
                original_input_mode: windows_terminal_mode::input_mode()
                    .context("read original console input mode")?,
                original_output_mode: windows_terminal_mode::output_mode()
                    .context("read original console output mode")?,
            })
        }

        #[cfg(not(windows))]
        {
            Ok(Self)
        }
    }

    fn restore(self) -> Result<()> {
        #[cfg(windows)]
        {
            let mut first_error = None;
            record_restore_error(
                &mut first_error,
                windows_terminal_mode::set_input_mode(self.original_input_mode)
                    .context("restore original console input mode"),
            );
            record_restore_error(
                &mut first_error,
                windows_terminal_mode::set_output_mode(self.original_output_mode)
                    .context("restore original console output mode"),
            );
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        #[cfg(not(windows))]
        {
            crossterm::terminal::disable_raw_mode().context("disable terminal raw mode")?;
            Ok(())
        }
    }
}

#[cfg(any(windows, test))]
const WINDOWS_ENABLE_PROCESSED_INPUT: u32 = 0x0001;
#[cfg(any(windows, test))]
const WINDOWS_ENABLE_WINDOW_INPUT: u32 = 0x0008;
#[cfg(any(windows, test))]
const WINDOWS_ENABLE_MOUSE_INPUT: u32 = 0x0010;
#[cfg(any(windows, test))]
const WINDOWS_ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
#[cfg(any(windows, test))]
const WINDOWS_ENABLE_EXTENDED_FLAGS: u32 = 0x0080;
#[cfg(any(windows, test))]
const WINDOWS_ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
#[cfg(any(windows, test))]
const WINDOWS_ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

#[cfg(any(windows, test))]
fn windows_terminal_input_mode(mode: u32) -> u32 {
    (mode
        | WINDOWS_ENABLE_MOUSE_INPUT
        | WINDOWS_ENABLE_WINDOW_INPUT
        | WINDOWS_ENABLE_EXTENDED_FLAGS
        | WINDOWS_ENABLE_VIRTUAL_TERMINAL_INPUT)
        & !(WINDOWS_ENABLE_PROCESSED_INPUT | WINDOWS_ENABLE_QUICK_EDIT_MODE)
}

#[cfg(any(windows, test))]
fn windows_virtual_terminal_output_mode(mode: u32) -> u32 {
    mode | WINDOWS_ENABLE_VIRTUAL_TERMINAL_PROCESSING
}

#[cfg(windows)]
mod windows_terminal_mode {
    use super::*;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle,
        STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    };

    pub(super) fn viewport() -> Result<Rect> {
        // Crossterm's size() opens CONOUT$ on every call. Borrow stdout instead.
        let handle = console_handle(STD_OUTPUT_HANDLE)?;
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0 {
            return Err(io::Error::last_os_error()).context("GetConsoleScreenBufferInfo");
        }
        let window = info.srWindow;
        Ok(Rect::new(
            0,
            0,
            (i32::from(window.Right) - i32::from(window.Left) + 1) as u16,
            (i32::from(window.Bottom) - i32::from(window.Top) + 1) as u16,
        ))
    }

    pub(super) fn input_mode() -> Result<u32> {
        console_mode(STD_INPUT_HANDLE).context("get console input mode")
    }

    pub(super) fn output_mode() -> Result<u32> {
        console_mode(STD_OUTPUT_HANDLE).context("get console output mode")
    }

    pub(super) fn set_input_mode(mode: u32) -> Result<()> {
        set_console_mode(STD_INPUT_HANDLE, mode).context("set console input mode")
    }

    pub(super) fn set_output_mode(mode: u32) -> Result<()> {
        set_console_mode(STD_OUTPUT_HANDLE, mode).context("set console output mode")
    }

    pub(super) fn enable_virtual_terminal_input() -> Result<()> {
        let mode = input_mode()?;
        set_input_mode(windows_terminal_input_mode(mode))
    }

    pub(super) fn repair_virtual_terminal_input() -> Result<()> {
        let mode = input_mode().context("inspect console virtual terminal input mode")?;
        let safe_mode = windows_terminal_input_mode(mode);
        if mode != safe_mode {
            set_input_mode(safe_mode).context("repair console virtual terminal input mode")?;
        }
        Ok(())
    }

    pub(super) fn enable_virtual_terminal_output() -> Result<()> {
        let mode = output_mode()?;
        set_output_mode(windows_virtual_terminal_output_mode(mode))
    }

    fn console_mode(std_handle: STD_HANDLE) -> Result<u32> {
        let handle = console_handle(std_handle)?;
        let mut mode = 0;
        if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
            return Err(io::Error::last_os_error()).context("get console mode");
        }
        Ok(mode)
    }

    fn set_console_mode(std_handle: STD_HANDLE, mode: u32) -> Result<()> {
        let handle = console_handle(std_handle)?;
        if unsafe { SetConsoleMode(handle, mode) } == 0 {
            return Err(io::Error::last_os_error()).context("set console mode");
        }
        Ok(())
    }

    fn console_handle(std_handle: STD_HANDLE) -> Result<HANDLE> {
        let handle = unsafe { GetStdHandle(std_handle) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            bail!("standard console handle unavailable");
        }
        Ok(handle)
    }
}

#[cfg(windows)]
fn force_ansi_command(writer: &mut impl Write, command: impl crossterm::Command) -> Result<()> {
    let mut sequence = String::new();
    command
        .write_ansi(&mut sequence)
        .map_err(|_| anyhow!("failed to build terminal escape sequence"))?;
    writer.write_all(sequence.as_bytes())?;
    writer.flush()?;
    Ok(())
}

fn keyboard_enhancement_flags() -> KeyboardEnhancementFlags {
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
}

fn push_keyboard_enhancement(writer: &mut impl Write) -> Result<()> {
    let command = PushKeyboardEnhancementFlags(keyboard_enhancement_flags());
    #[cfg(windows)]
    {
        force_ansi_command(writer, command).context("enable terminal keyboard enhancement")
    }
    #[cfg(not(windows))]
    {
        execute!(writer, command).context("enable terminal keyboard enhancement")
    }
}

fn pop_keyboard_enhancement(writer: &mut impl Write) -> Result<()> {
    #[cfg(windows)]
    {
        force_ansi_command(writer, PopKeyboardEnhancementFlags)
            .context("disable terminal keyboard enhancement")
    }
    #[cfg(not(windows))]
    {
        execute!(writer, PopKeyboardEnhancementFlags)
            .context("disable terminal keyboard enhancement")
    }
}

fn enable_bracketed_paste(writer: &mut impl Write) -> Result<()> {
    #[cfg(windows)]
    {
        force_ansi_command(writer, EnableBracketedPaste).context("enable bracketed paste")
    }
    #[cfg(not(windows))]
    {
        execute!(writer, EnableBracketedPaste).context("enable bracketed paste")
    }
}

fn disable_bracketed_paste(writer: &mut impl Write) -> Result<()> {
    #[cfg(windows)]
    {
        force_ansi_command(writer, DisableBracketedPaste).context("disable bracketed paste")
    }
    #[cfg(not(windows))]
    {
        execute!(writer, DisableBracketedPaste).context("disable bracketed paste")
    }
}

fn enable_terminal_mouse_capture(writer: &mut impl Write) -> Result<()> {
    write_terminal_sequence(writer, TERMINAL_MOUSE_CAPTURE_ENABLE_SEQUENCE)
        .context("enable terminal mouse capture")
}

fn disable_terminal_mouse_capture(writer: &mut impl Write) -> Result<()> {
    write_terminal_sequence(writer, TERMINAL_MOUSE_CAPTURE_DISABLE_SEQUENCE)
        .context("disable terminal mouse capture")
}

fn write_terminal_sequence(writer: &mut impl Write, sequence: &str) -> Result<()> {
    writer.write_all(sequence.as_bytes())?;
    writer.flush()?;
    Ok(())
}

fn record_restore_error(first_error: &mut Option<anyhow::Error>, result: Result<()>) {
    if let Err(error) = result
        && first_error.is_none()
    {
        *first_error = Some(error);
    }
}

#[derive(Debug)]
pub(in crate::tui) struct WindowsVtInputConverter {
    parser: termwiz::input::InputParser,
    mouse: WindowsVtMouseState,
    pending_utf16_surrogate: Option<u16>,
    // The ASCII framing of the next Win32 report is itself read as UTF-16.
    #[cfg(windows)]
    pending_win32_surrogate: Option<u16>,
    probe: Option<graphics::Probe>,
    filter_late_reports: bool,
    pending_vt_report: Vec<u8>,
    discard_partial_input: bool,
    bracketed_paste_active: bool,
    bracketed_paste_marker_match: usize,
    discarding_paste: bool,
}

#[derive(Debug, Default)]
struct WindowsVtMouseState {
    pressed: Option<MouseButton>,
}

impl WindowsVtInputConverter {
    pub(in crate::tui) fn new() -> Self {
        Self {
            parser: termwiz::input::InputParser::new(),
            mouse: WindowsVtMouseState::default(),
            pending_utf16_surrogate: None,
            #[cfg(windows)]
            pending_win32_surrogate: None,
            probe: None,
            filter_late_reports: false,
            pending_vt_report: Vec::new(),
            discard_partial_input: false,
            bracketed_paste_active: false,
            bracketed_paste_marker_match: 0,
            discarding_paste: false,
        }
    }

    pub(in crate::tui) fn parse_bytes(&mut self, bytes: &[u8], maybe_more: bool) -> Vec<Event> {
        if !bytes.is_empty() {
            self.pending_utf16_surrogate = None;
        }
        if self.discard_partial_input && bytes.len() > 1 {
            let mut events = Vec::new();
            for (index, byte) in bytes.iter().enumerate() {
                let more = maybe_more || index + 1 < bytes.len();
                events.extend(self.parse_bytes_with_key_modifiers(
                    std::slice::from_ref(byte),
                    more,
                    KeyModifiers::NONE,
                ));
            }
            return events;
        }
        self.parse_bytes_with_key_modifiers(bytes, maybe_more, KeyModifiers::NONE)
    }

    #[cfg(any(windows, test))]
    pub(in crate::tui) fn parse_utf16_unit(
        &mut self,
        unit: u16,
        modifiers: KeyModifiers,
        maybe_more: bool,
    ) -> Vec<Event> {
        let Some(ch) = decode_utf16_unit(&mut self.pending_utf16_surrogate, unit) else {
            return Vec::new();
        };
        let mut buffer = [0_u8; 4];
        self.parse_bytes_with_key_modifiers(
            ch.encode_utf8(&mut buffer).as_bytes(),
            maybe_more,
            modifiers,
        )
    }

    pub(in crate::tui) fn flush(&mut self) -> Vec<Event> {
        self.parse_bytes(&[], false)
    }

    #[cfg(any(windows, test))]
    fn discard_pending(&mut self) {
        *self = Self {
            // Redraw recovery drops queued keystrokes. The terminal can
            // still answer the startup queries after input resumes.
            filter_late_reports: self.filter_late_reports,
            bracketed_paste_active: self.bracketed_paste_active,
            bracketed_paste_marker_match: self.bracketed_paste_marker_match,
            discarding_paste: self.bracketed_paste_active || self.bracketed_paste_marker_match != 0,
            ..Self::new()
        };
    }

    // Scan stale input without buffering its text in the termwiz parser.
    // Focus reports share the ESC [ prefix with the paste start marker.
    fn discard_byte(&mut self, byte: u8) -> Option<Event> {
        let focus = if !self.bracketed_paste_active && self.bracketed_paste_marker_match == 2 {
            match byte {
                b'I' => Some(Event::FocusGained),
                b'O' => Some(Event::FocusLost),
                _ => None,
            }
        } else {
            None
        };
        self.update_bracketed_paste_state(byte);
        self.discarding_paste =
            self.bracketed_paste_active || self.bracketed_paste_marker_match != 0;
        focus
    }

    #[cfg(windows)]
    fn clear_pending_utf16_surrogate(&mut self) {
        self.pending_utf16_surrogate = None;
        self.pending_win32_surrogate = None;
    }

    pub(in crate::tui) fn discard_partial_composer_input(&mut self) {
        self.discard_partial_input = !self.pending_vt_report.is_empty()
            || self.bracketed_paste_active
            || self.pending_utf16_surrogate.is_some();
        #[cfg(windows)]
        {
            self.discard_partial_input |= self.pending_win32_surrogate.is_some();
        }
    }

    fn parse_bytes_with_key_modifiers(
        &mut self,
        bytes: &[u8],
        maybe_more: bool,
        modifiers: KeyModifiers,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        let mut termwiz_bytes = Vec::new();

        for &byte in bytes {
            let in_bracketed_paste = self.bracketed_paste_active;
            // A new ESC outside a paste starts a fresh report, even if the
            // discarded input ended with a partial start marker.
            if self.discarding_paste && (in_bracketed_paste || byte != b'\x1b') {
                if let Some(focus) = self.discard_byte(byte) {
                    events.push(focus);
                    continue;
                }
                if in_bracketed_paste || self.discarding_paste {
                    continue;
                }
            } else {
                self.discarding_paste = false;
                self.update_bracketed_paste_state(byte);
            }

            if in_bracketed_paste {
                termwiz_bytes.push(byte);
                continue;
            }

            if self.pending_vt_report.is_empty() {
                if byte == b'\x1b' {
                    self.pending_vt_report.push(byte);
                } else {
                    termwiz_bytes.push(byte);
                }
                continue;
            }

            self.pending_vt_report.push(byte);
            if let Some(probe) = &mut self.probe {
                let consumed = probe.consume(&mut self.pending_vt_report);
                if probe.finishing && (!consumed || self.pending_vt_report.is_empty()) {
                    self.probe = None;
                }
                if consumed {
                    continue;
                }
            }
            // Capability selection has a deadline. The replies themselves
            // can arrive much later, interleaved with ordinary input.
            if self.probe.is_none()
                && self.filter_late_reports
                && graphics::Probe::default().consume(&mut self.pending_vt_report)
            {
                continue;
            }
            match decode_vt_report(&self.pending_vt_report, modifiers) {
                VtReport::SgrMouse(button) => {
                    const MODIFIERS: u16 = 4 | 8 | 16;
                    const RIGHT_PRESS: u16 = 2;
                    const RIGHT_DRAG: u16 = 32 | RIGHT_PRESS;
                    const EXTENDED_BUTTON: u16 = 128;

                    // Termwiz masks off extended button bits and maps drags to presses.
                    if button >= EXTENDED_BUTTON {
                        self.pending_vt_report.clear();
                        continue;
                    }
                    let action = button & !MODIFIERS;
                    if byte == b'M' && matches!(action, RIGHT_PRESS | RIGHT_DRAG) {
                        // A preceding press or release may still be in this batch.
                        events.extend(self.parse_termwiz_bytes(&termwiz_bytes, false, modifiers));
                        termwiz_bytes.clear();
                        if action == RIGHT_PRESS {
                            // SGR explicitly starts a new press even if focus loss hid the release.
                            self.mouse.pressed = None;
                        } else if self.mouse.pressed != Some(MouseButton::Right) {
                            self.pending_vt_report.clear();
                            continue;
                        }
                    }
                    termwiz_bytes.append(&mut self.pending_vt_report);
                }
                VtReport::Complete(event) => {
                    self.finish_vt_report(&mut termwiz_bytes, modifiers, &mut events);
                    #[cfg(windows)]
                    self.clear_pending_utf16_surrogate();
                    events.push(event);
                }
                #[cfg(windows)]
                VtReport::Win32Key(key) => {
                    self.finish_vt_report(&mut termwiz_bytes, modifiers, &mut events);
                    if let Some(key) = key.into_event(&mut self.pending_win32_surrogate) {
                        events.push(Event::Key(key));
                    }
                }
                VtReport::Partial => continue,
                VtReport::Unrecognized => {
                    if let Some(preceding) = self.pending_vt_report.strip_suffix(b"\x1b") {
                        termwiz_bytes.extend_from_slice(preceding);
                        self.pending_vt_report.clear();
                        self.pending_vt_report.push(byte);
                    } else {
                        termwiz_bytes.append(&mut self.pending_vt_report);
                    }
                }
            }
        }

        if !maybe_more {
            if self.probe.as_ref().is_some_and(|p| p.finishing) {
                self.probe = None;
                // Never replay an identifiable partial terminal answer as typing.
                if graphics::reply_prefix(&self.pending_vt_report) {
                    self.pending_vt_report.clear();
                }
            }
            if self.probe.is_none() {
                termwiz_bytes.append(&mut self.pending_vt_report);
            }
        }

        events.extend(self.parse_termwiz_bytes(&termwiz_bytes, maybe_more, modifiers));
        if !maybe_more && self.pending_vt_report.is_empty() {
            self.reset_inactive_bracketed_paste_marker();
        }
        // Finish the report that began while editing was locked. Resetting
        // the parser would expose its suffix as text, especially inside paste.
        if self.discard_partial_input {
            events.retain(|event| !matches!(event, Event::Key(_) | Event::Paste(_)));
            self.discard_partial_composer_input();
        }
        events
    }

    fn finish_vt_report(
        &mut self,
        preceding: &mut Vec<u8>,
        modifiers: KeyModifiers,
        events: &mut Vec<Event>,
    ) {
        events.extend(self.parse_termwiz_bytes(preceding, false, modifiers));
        self.reset_inactive_bracketed_paste_marker();
        preceding.clear();
        self.pending_vt_report.clear();
    }

    fn parse_termwiz_bytes(
        &mut self,
        bytes: &[u8],
        maybe_more: bool,
        modifiers: KeyModifiers,
    ) -> Vec<Event> {
        #[cfg(windows)]
        if !bytes.is_empty() {
            self.pending_win32_surrogate = None;
        }
        let events = self.parser.parse_as_vec(bytes, maybe_more);
        self.convert_events(events, modifiers)
    }

    fn update_bracketed_paste_state(&mut self, byte: u8) {
        let marker = if self.bracketed_paste_active {
            BRACKETED_PASTE_END
        } else {
            BRACKETED_PASTE_START
        };

        if byte == marker[self.bracketed_paste_marker_match] {
            self.bracketed_paste_marker_match += 1;
        } else if byte == marker[0] {
            self.bracketed_paste_marker_match = 1;
        } else {
            self.bracketed_paste_marker_match = 0;
        }

        if self.bracketed_paste_marker_match == marker.len() {
            self.bracketed_paste_active = !self.bracketed_paste_active;
            self.bracketed_paste_marker_match = 0;
        }
    }

    fn reset_inactive_bracketed_paste_marker(&mut self) {
        if !self.bracketed_paste_active && !self.discarding_paste {
            self.bracketed_paste_marker_match = 0;
        }
    }

    fn convert_events(
        &mut self,
        events: Vec<TermwizInputEvent>,
        key_modifiers: KeyModifiers,
    ) -> Vec<Event> {
        events
            .into_iter()
            .filter_map(|event| self.convert_event(event, key_modifiers))
            .collect()
    }

    fn convert_event(
        &mut self,
        event: TermwizInputEvent,
        key_modifiers: KeyModifiers,
    ) -> Option<Event> {
        match event {
            TermwizInputEvent::Key(key) => convert_termwiz_key(key)
                .map(|key| apply_native_key_modifiers(key, key_modifiers))
                .map(Event::Key),
            TermwizInputEvent::Mouse(mouse) => self.convert_sgr_mouse(mouse).map(Event::Mouse),
            TermwizInputEvent::Resized { cols, rows } => Some(Event::Resize(
                usize_to_terminal_coord(cols),
                usize_to_terminal_coord(rows),
            )),
            TermwizInputEvent::Paste(text) => Some(Event::Paste(text)),
            TermwizInputEvent::PixelMouse(_) | TermwizInputEvent::Wake => None,
        }
    }

    fn convert_sgr_mouse(&mut self, mouse: TermwizMouseEvent) -> Option<MouseEvent> {
        let kind = self.mouse.event_kind(mouse.mouse_buttons)?;
        Some(MouseEvent {
            kind,
            column: mouse.x.saturating_sub(1),
            row: mouse.y.saturating_sub(1),
            modifiers: convert_termwiz_modifiers(mouse.modifiers),
        })
    }
}

#[cfg(any(windows, test))]
fn decode_utf16_unit(pending: &mut Option<u16>, unit: u16) -> Option<char> {
    let high = pending.take();
    match unit {
        0xD800..=0xDBFF => {
            *pending = Some(unit);
            None
        }
        0xDC00..=0xDFFF => char::decode_utf16([high?, unit]).next()?.ok(),
        _ => char::from_u32(unit.into()),
    }
}

enum VtReport {
    Partial,
    Complete(Event),
    #[cfg(windows)]
    Win32Key(windows_terminal_events::Win32KeyReport),
    SgrMouse(u16),
    Unrecognized,
}

// Decode Enter, Escape and keypad CSI u reports before Termwiz sees lock-state bits.
const CSI_U_CODES: &[(&[u8], KeyCode)] = &[
    (b"13", KeyCode::Enter),
    (b"27", KeyCode::Esc),
    (b"57399", KeyCode::Char('0')),
    (b"57400", KeyCode::Char('1')),
    (b"57401", KeyCode::Char('2')),
    (b"57402", KeyCode::Char('3')),
    (b"57403", KeyCode::Char('4')),
    (b"57404", KeyCode::Char('5')),
    (b"57405", KeyCode::Char('6')),
    (b"57406", KeyCode::Char('7')),
    (b"57407", KeyCode::Char('8')),
    (b"57408", KeyCode::Char('9')),
    (b"57409", KeyCode::Char('.')),
    (b"57410", KeyCode::Char('/')),
    (b"57411", KeyCode::Char('*')),
    (b"57412", KeyCode::Char('-')),
    (b"57413", KeyCode::Char('+')),
    (b"57414", KeyCode::Enter),
    (b"57415", KeyCode::Char('=')),
    (b"57416", KeyCode::Char(',')),
    (b"57417", KeyCode::Left),
    (b"57418", KeyCode::Right),
    (b"57419", KeyCode::Up),
    (b"57420", KeyCode::Down),
    (b"57421", KeyCode::PageUp),
    (b"57422", KeyCode::PageDown),
    (b"57423", KeyCode::Home),
    (b"57424", KeyCode::End),
    (b"57425", KeyCode::Insert),
    (b"57426", KeyCode::Delete),
    (b"57427", KeyCode::KeypadBegin),
];

fn decode_vt_report(pending: &[u8], native_modifiers: KeyModifiers) -> VtReport {
    if pending.len() > MAX_VT_REPORT_LEN {
        return VtReport::Unrecognized;
    }
    match pending {
        FOCUS_LOST_REPORT => return VtReport::Complete(Event::FocusLost),
        FOCUS_GAINED_REPORT => return VtReport::Complete(Event::FocusGained),
        b"\x1b" | b"\x1b[" => return VtReport::Partial,
        _ => {}
    }
    if let Some(report) = pending.strip_prefix(SGR_MOUSE_REPORT_PREFIX) {
        if matches!(report.last(), None | Some(b'0'..=b'9' | b';')) {
            return VtReport::Partial;
        }
        if matches!(report.last(), Some(b'M' | b'm'))
            && let Ok(fields) = std::str::from_utf8(report)
            && let Some((button, _)) = fields.split_once(';')
            && let Ok(code) = button.parse()
        {
            return VtReport::SgrMouse(code);
        }
    }
    let Some(report) = pending.strip_prefix(b"\x1b[") else {
        return VtReport::Unrecognized;
    };
    // Win32 keys, Kitty keys and bracketed paste share numeric CSI prefixes.
    if matches!(report.last(), Some(b'0'..=b'9' | b';')) {
        return VtReport::Partial;
    }
    #[cfg(windows)]
    if let Some(params) = report.strip_suffix(b"_") {
        return windows_terminal_events::Win32KeyReport::parse(params)
            .map_or(VtReport::Unrecognized, VtReport::Win32Key);
    }
    for &(digits, key) in CSI_U_CODES {
        if let Some(suffix) = report.strip_prefix(digits) {
            return decode_csi_u_suffix(key, suffix, native_modifiers);
        }
    }
    VtReport::Unrecognized
}

fn decode_csi_u_suffix(key: KeyCode, suffix: &[u8], native_modifiers: KeyModifiers) -> VtReport {
    // Kitty CSI u encodes modifiers as a one-based bitmask, defaulting to 1.
    let mask = match suffix {
        b"u" => 0,
        [b';', digits @ .., b'u'] => {
            let Ok(value @ 1..=256) = std::str::from_utf8(digits).unwrap_or("").parse::<u16>()
            else {
                return VtReport::Unrecognized;
            };
            value - 1
        }
        _ => return VtReport::Unrecognized,
    };
    // Ignore the Caps Lock and Num Lock state bits when building shortcuts.
    let mut modifiers = native_modifiers;
    for (bit, modifier) in [
        (1, KeyModifiers::SHIFT),
        (2, KeyModifiers::ALT),
        (4, KeyModifiers::CONTROL),
        (8, KeyModifiers::SUPER),
        (16, KeyModifiers::HYPER),
        (32, KeyModifiers::META),
    ] {
        if mask & bit != 0 {
            modifiers |= modifier;
        }
    }
    VtReport::Complete(Event::Key(KeyEvent::new(key, modifiers)))
}

impl WindowsVtMouseState {
    fn event_kind(&mut self, buttons: TermwizMouseButtons) -> Option<MouseEventKind> {
        if buttons.contains(TermwizMouseButtons::VERT_WHEEL) {
            return Some(if buttons.contains(TermwizMouseButtons::WHEEL_POSITIVE) {
                MouseEventKind::ScrollUp
            } else {
                MouseEventKind::ScrollDown
            });
        }
        if buttons.contains(TermwizMouseButtons::HORZ_WHEEL) {
            return Some(if buttons.contains(TermwizMouseButtons::WHEEL_POSITIVE) {
                MouseEventKind::ScrollLeft
            } else {
                MouseEventKind::ScrollRight
            });
        }

        let current = termwiz_mouse_button(buttons);
        match (self.pressed, current) {
            (None, None) => Some(MouseEventKind::Moved),
            (None, Some(button)) => {
                self.pressed = Some(button);
                Some(MouseEventKind::Down(button))
            }
            (Some(button), None) => {
                self.pressed = None;
                Some(MouseEventKind::Up(button))
            }
            (Some(previous), Some(button)) if previous == button => {
                Some(MouseEventKind::Drag(button))
            }
            (Some(_), Some(button)) => {
                self.pressed = Some(button);
                Some(MouseEventKind::Down(button))
            }
        }
    }
}

fn termwiz_mouse_button(buttons: TermwizMouseButtons) -> Option<MouseButton> {
    if buttons.contains(TermwizMouseButtons::LEFT) {
        Some(MouseButton::Left)
    } else if buttons.contains(TermwizMouseButtons::MIDDLE) {
        Some(MouseButton::Middle)
    } else if buttons.contains(TermwizMouseButtons::RIGHT) {
        Some(MouseButton::Right)
    } else {
        None
    }
}

fn convert_termwiz_key(key: TermwizKeyEvent) -> Option<KeyEvent> {
    let modifiers = convert_termwiz_modifiers(key.modifiers);
    let code = match key.key {
        TermwizKeyCode::Char('\r') | TermwizKeyCode::Char('\n') | TermwizKeyCode::Enter => {
            KeyCode::Enter
        }
        TermwizKeyCode::Char('\t') | TermwizKeyCode::Tab
            if modifiers.contains(KeyModifiers::SHIFT) =>
        {
            KeyCode::BackTab
        }
        TermwizKeyCode::Char('\t') | TermwizKeyCode::Tab => KeyCode::Tab,
        TermwizKeyCode::Char('\x08') | TermwizKeyCode::Backspace => KeyCode::Backspace,
        TermwizKeyCode::Char('\x1b') | TermwizKeyCode::Escape => KeyCode::Esc,
        TermwizKeyCode::Char('\x7f') | TermwizKeyCode::Delete => KeyCode::Delete,
        TermwizKeyCode::Char(ch) => KeyCode::Char(ch),
        TermwizKeyCode::LeftArrow | TermwizKeyCode::ApplicationLeftArrow => KeyCode::Left,
        TermwizKeyCode::RightArrow | TermwizKeyCode::ApplicationRightArrow => KeyCode::Right,
        TermwizKeyCode::UpArrow | TermwizKeyCode::ApplicationUpArrow => KeyCode::Up,
        TermwizKeyCode::DownArrow | TermwizKeyCode::ApplicationDownArrow => KeyCode::Down,
        TermwizKeyCode::Home | TermwizKeyCode::KeyPadHome => KeyCode::Home,
        TermwizKeyCode::End | TermwizKeyCode::KeyPadEnd => KeyCode::End,
        TermwizKeyCode::PageUp | TermwizKeyCode::KeyPadPageUp => KeyCode::PageUp,
        TermwizKeyCode::PageDown | TermwizKeyCode::KeyPadPageDown => KeyCode::PageDown,
        TermwizKeyCode::Insert => KeyCode::Insert,
        TermwizKeyCode::Function(number) => KeyCode::F(number),
        TermwizKeyCode::CapsLock => KeyCode::CapsLock,
        TermwizKeyCode::ScrollLock => KeyCode::ScrollLock,
        TermwizKeyCode::NumLock => KeyCode::NumLock,
        TermwizKeyCode::PrintScreen => KeyCode::PrintScreen,
        TermwizKeyCode::Pause => KeyCode::Pause,
        TermwizKeyCode::Applications | TermwizKeyCode::Menu => KeyCode::Menu,
        TermwizKeyCode::KeyPadBegin => KeyCode::KeypadBegin,
        _ => return None,
    };

    Some(KeyEvent::new_with_kind(
        code,
        modifiers,
        KeyEventKind::Press,
    ))
}

fn apply_native_key_modifiers(mut key: KeyEvent, modifiers: KeyModifiers) -> KeyEvent {
    key.modifiers |= modifiers;
    if key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::SHIFT) {
        key.code = KeyCode::BackTab;
    }
    key
}

fn convert_termwiz_modifiers(modifiers: TermwizModifiers) -> KeyModifiers {
    let mut converted = KeyModifiers::empty();
    if modifiers.intersects(
        TermwizModifiers::SHIFT | TermwizModifiers::LEFT_SHIFT | TermwizModifiers::RIGHT_SHIFT,
    ) {
        converted |= KeyModifiers::SHIFT;
    }
    if modifiers.intersects(
        TermwizModifiers::ALT | TermwizModifiers::LEFT_ALT | TermwizModifiers::RIGHT_ALT,
    ) {
        converted |= KeyModifiers::ALT;
    }
    if modifiers.intersects(
        TermwizModifiers::CTRL | TermwizModifiers::LEFT_CTRL | TermwizModifiers::RIGHT_CTRL,
    ) {
        converted |= KeyModifiers::CONTROL;
    }
    if modifiers.contains(TermwizModifiers::SUPER) {
        converted |= KeyModifiers::SUPER;
    }
    converted
}

fn usize_to_terminal_coord(value: usize) -> u16 {
    value.min(u16::MAX as usize) as u16
}

#[cfg(any(not(windows), test))]
pub(super) fn draw_tui_frame<B>(
    terminal: &mut Terminal<B>,
    app: &mut TuiApp,
) -> std::result::Result<(), B::Error>
where
    B: ratatui::backend::Backend,
{
    (|| {
        terminal.hide_cursor()?;
        terminal.draw(|frame| {
            app.render(frame);
            app.images.flush_cleanup();
        })?;
        if let Some(target) = app.cursor_target() {
            terminal.set_cursor_position(target)?;
            terminal.show_cursor()?;
        }
        terminal.backend_mut().flush()?;
        Ok(())
    })()
}

#[cfg(windows)]
pub(super) fn draw_windows_frame(
    terminal: &mut TuiTerminal,
    app: &mut TuiApp,
    repaint: bool,
) -> Result<()> {
    draw_console_frame(terminal, app, repaint, windows_terminal_mode::viewport)
}

#[cfg(any(windows, test))]
pub(super) fn draw_console_frame<B: ratatui::backend::Backend<Error = io::Error>>(
    terminal: &mut Terminal<B>,
    app: &mut TuiApp,
    repaint: bool,
    viewport: impl FnOnce() -> Result<Rect>,
) -> Result<()> {
    (|| {
        terminal
            .hide_cursor()
            .context("hide cursor before redraw")?;
        let area = viewport().context("measure console viewport")?;
        // Use Ratatui's manual draw path to avoid a second size query. A failed
        // flush may have swapped buffers already, or left a partial frame in either.
        if repaint || area != terminal.get_frame().area() {
            app.images.clear_native();
            terminal.resize(area).context("resize and clear console")?;
            terminal.current_buffer_mut().reset();
        }
        app.render(&mut terminal.get_frame());
        app.images.flush_cleanup();
        terminal
            .apply_buffer()
            .context("draw and flush console frame")?;
        if let Some(target) = app.cursor_target() {
            terminal
                .set_cursor_position(target)
                .context("position console cursor")?;
            terminal.show_cursor().context("show console cursor")?;
        }
        terminal
            .backend_mut()
            .flush()
            .context("flush console frame")?;
        Ok(())
    })()
}

pub(super) trait TerminalEventSource {
    fn poll(&mut self, timeout: Duration) -> Result<TerminalPollOutcome>;
    fn read_available(&mut self) -> Result<Vec<Event>>;
}

#[cfg(windows)]
pub(super) struct TerminalEventReader {
    inner: windows_terminal_events::WindowsTerminalEventReader,
}

#[cfg(windows)]
impl TerminalEventReader {
    pub(super) fn new_with_waker(waker: EventLoopWaker) -> Result<Self> {
        Ok(Self {
            inner: windows_terminal_events::WindowsTerminalEventReader::new_with_waker(waker)?,
        })
    }

    pub(super) fn converter(&mut self) -> &mut WindowsVtInputConverter {
        &mut self.inner.converter
    }

    pub(super) fn repair_virtual_terminal_input(&mut self) -> Result<()> {
        windows_terminal_mode::repair_virtual_terminal_input()
    }

    pub(super) fn discard_unseen_input(&mut self) -> Result<()> {
        self.inner.discard_unseen_input()
    }

    fn poll(&mut self, timeout: Duration) -> Result<TerminalPollOutcome> {
        self.inner.poll(timeout)
    }

    fn read_available(&mut self) -> Result<Vec<Event>> {
        self.inner.read_available()
    }
}

#[cfg(not(windows))]
pub(super) struct TerminalEventReader {
    pending: VecDeque<Event>,
    probed: Option<(WindowsVtInputConverter, Option<Instant>)>,
    size: Option<(u16, u16)>,
    waker: EventLoopWaker,
}

#[cfg(unix)]
enum UnixWaitOutcome {
    Input,
    Hangup,
    Woken,
    Timeout,
    Interrupted,
}

#[cfg(unix)]
fn poll_stdin_or_wake(pipe: &UnixWakePipe, timeout: Duration) -> io::Result<UnixWaitOutcome> {
    let mut fds = [
        libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: pipe.read_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let millis = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
    // SAFETY: fds points to two valid pollfd entries for the duration of the call.
    let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
    if result < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(UnixWaitOutcome::Interrupted);
        }
        return Err(error);
    }
    if result == 0 {
        return Ok(UnixWaitOutcome::Timeout);
    }
    if fds[1].revents != 0 {
        pipe.drain();
    }
    if fds[0].revents & libc::POLLIN != 0 {
        return Ok(UnixWaitOutcome::Input);
    }
    if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        return Ok(UnixWaitOutcome::Hangup);
    }
    if fds[1].revents != 0 {
        return Ok(UnixWaitOutcome::Woken);
    }
    Ok(UnixWaitOutcome::Timeout)
}

#[cfg(not(windows))]
impl TerminalEventReader {
    #[cfg(test)]
    pub(super) fn new() -> Result<Self> {
        Self::new_with_waker(EventLoopWaker::new()?)
    }

    pub(super) fn new_with_waker(waker: EventLoopWaker) -> Result<Self> {
        Ok(Self {
            pending: VecDeque::new(),
            probed: None,
            size: None,
            waker,
        })
    }

    fn crossterm_has_event(&self) -> Result<bool> {
        match event::poll(Duration::ZERO) {
            Ok(ready) => Ok(ready),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(false),
            Err(error) => Err(error).context("poll terminal input"),
        }
    }

    fn poll(&mut self, timeout: Duration) -> Result<TerminalPollOutcome> {
        if !self.pending.is_empty() {
            return Ok(TerminalPollOutcome::InputReady);
        }
        if self.probed.is_some() {
            let wait = self.probed_deadline_wait(timeout);
            #[cfg(unix)]
            let outcome = match poll_stdin_or_wake(&self.waker.pipe, wait) {
                Ok(UnixWaitOutcome::Woken) => TerminalPollOutcome::Woken,
                Ok(UnixWaitOutcome::Interrupted) => {
                    if self.crossterm_has_event()? {
                        TerminalPollOutcome::InputReady
                    } else {
                        TerminalPollOutcome::Woken
                    }
                }
                Ok(UnixWaitOutcome::Input) => TerminalPollOutcome::InputReady,
                Ok(UnixWaitOutcome::Hangup) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "terminal input closed",
                    ))
                    .context("poll terminal input");
                }
                Ok(UnixWaitOutcome::Timeout) => TerminalPollOutcome::Timeout,
                Err(error) => return Err(error).context("poll terminal input"),
            };
            #[cfg(not(unix))]
            let outcome = {
                let _ = wait;
                TerminalPollOutcome::Timeout
            };
            let ready =
                self.poll_probed(Duration::ZERO, graphics::unix_read, graphics::unix_size)?;
            return Ok(match outcome {
                TerminalPollOutcome::InputReady if ready => TerminalPollOutcome::InputReady,
                TerminalPollOutcome::InputReady => TerminalPollOutcome::Timeout,
                TerminalPollOutcome::Woken if ready => TerminalPollOutcome::InputReady,
                other => other,
            });
        }
        if self.crossterm_has_event()? {
            return Ok(TerminalPollOutcome::InputReady);
        }
        #[cfg(unix)]
        {
            match poll_stdin_or_wake(&self.waker.pipe, timeout) {
                Ok(UnixWaitOutcome::Input) => Ok(TerminalPollOutcome::InputReady),
                Ok(UnixWaitOutcome::Hangup) => Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "terminal input closed",
                ))
                .context("poll terminal input"),
                Ok(UnixWaitOutcome::Woken) => {
                    if self.crossterm_has_event()? {
                        Ok(TerminalPollOutcome::InputReady)
                    } else {
                        Ok(TerminalPollOutcome::Woken)
                    }
                }
                Ok(UnixWaitOutcome::Interrupted) => {
                    if self.crossterm_has_event()? {
                        Ok(TerminalPollOutcome::InputReady)
                    } else {
                        Ok(TerminalPollOutcome::Woken)
                    }
                }
                Ok(UnixWaitOutcome::Timeout) => {
                    if self.crossterm_has_event()? {
                        Ok(TerminalPollOutcome::InputReady)
                    } else {
                        Ok(TerminalPollOutcome::Timeout)
                    }
                }
                Err(error) => Err(error).context("poll terminal input"),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = timeout;
            Ok(TerminalPollOutcome::Timeout)
        }
    }

    fn probed_deadline_wait(&self, timeout: Duration) -> Duration {
        self.probed
            .as_ref()
            .and_then(|(_, deadline)| *deadline)
            .map_or(timeout, |deadline| {
                timeout.min(deadline.saturating_duration_since(Instant::now()))
            })
    }

    fn poll_probed(
        &mut self,
        timeout: Duration,
        read: impl FnOnce(&mut [u8], Duration) -> io::Result<usize>,
        size: impl FnOnce() -> Option<(u16, u16)>,
    ) -> Result<bool> {
        if let Some((parser, deadline)) = &mut self.probed {
            let mut bytes = [0; 4096];
            let wait = deadline.map_or(timeout, |d| {
                timeout.min(d.saturating_duration_since(Instant::now()))
            });
            let n = match read(&mut bytes, wait) {
                Ok(n) => n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => 0,
                Err(error) => return Err(error).context("read terminal input"),
            };
            if n > 0 {
                self.pending.extend(parser.parse_bytes(&bytes[..n], true));
                *deadline = (!parser.bracketed_paste_active).then(|| Instant::now() + VT_INPUT_GAP);
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                *deadline = None;
                if !parser.bracketed_paste_active
                    && !graphics::reply_prefix(&parser.pending_vt_report)
                {
                    self.pending.extend(parser.flush());
                }
            }
            // Crossterm normally reports SIGWINCH alongside keyboard input.
            if let Some((w, h)) = size()
                && self.size.replace((w, h)) != Some((w, h))
            {
                self.pending.push_back(Event::Resize(w, h));
            }
        }
        Ok(!self.pending.is_empty())
    }

    fn read_available(&mut self) -> Result<Vec<Event>> {
        if self.probed.is_some() || !self.pending.is_empty() {
            return Ok(self.pending.drain(..).collect());
        }
        let first = match event::read() {
            Ok(event) => event,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(Vec::new()),
            Err(error) => return Err(error).context("read terminal input"),
        };
        let mut events = vec![first];
        loop {
            match event::poll(Duration::ZERO) {
                Ok(true) => match event::read() {
                    Ok(event) => events.push(event),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => break,
                    Err(error) => return Err(error).context("read terminal input"),
                },
                Ok(false) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => break,
                Err(error) => return Err(error).context("poll terminal input"),
            }
        }
        Ok(events)
    }
}

impl TerminalEventSource for TerminalEventReader {
    fn poll(&mut self, timeout: Duration) -> Result<TerminalPollOutcome> {
        TerminalEventReader::poll(self, timeout)
    }

    fn read_available(&mut self) -> Result<Vec<Event>> {
        TerminalEventReader::read_available(self)
    }
}

#[cfg(windows)]
mod windows_terminal_events {
    use super::*;
    use std::io;
    use std::mem::MaybeUninit;

    use winapi::shared::minwindef::{DWORD, FALSE};
    use winapi::um::consoleapi::{GetNumberOfConsoleInputEvents, ReadConsoleInputW};
    use winapi::um::handleapi::INVALID_HANDLE_VALUE;
    use winapi::um::processenv::GetStdHandle;
    use winapi::um::winbase::{STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    use winapi::um::wincon::{
        CONSOLE_SCREEN_BUFFER_INFO, DOUBLE_CLICK, FOCUS_EVENT, FROM_LEFT_1ST_BUTTON_PRESSED,
        FROM_LEFT_2ND_BUTTON_PRESSED, GetConsoleScreenBufferInfo, INPUT_RECORD, KEY_EVENT,
        KEY_EVENT_RECORD, MOUSE_EVENT, MOUSE_EVENT_RECORD, MOUSE_HWHEELED, MOUSE_MOVED,
        MOUSE_WHEELED, RIGHTMOST_BUTTON_PRESSED, WINDOW_BUFFER_SIZE_EVENT,
    };
    use winapi::um::winnt::HANDLE;
    use winapi::um::winuser;

    pub(super) struct WindowsTerminalEventReader {
        input: HANDLE,
        output: HANDLE,
        waker: EventLoopWaker,
        pub(super) converter: WindowsVtInputConverter,
        pub(super) flush_deadline: Option<Instant>,
        native_mouse: NativeMouseButtons,
        pub(super) pending: VecDeque<Event>,
    }

    impl WindowsTerminalEventReader {
        pub(super) fn new_with_waker(waker: EventLoopWaker) -> Result<Self> {
            Ok(Self::with_handles_and_waker(
                console_handle(STD_INPUT_HANDLE).context("get console input handle")?,
                console_handle(STD_OUTPUT_HANDLE).context("get console output handle")?,
                waker,
            ))
        }

        #[cfg(test)]
        fn with_handles(input: HANDLE, output: HANDLE) -> Self {
            Self::with_handles_and_waker(
                input,
                output,
                EventLoopWaker::new().expect("create terminal wake event"),
            )
        }

        fn with_handles_and_waker(input: HANDLE, output: HANDLE, waker: EventLoopWaker) -> Self {
            Self {
                input,
                output,
                waker,
                converter: WindowsVtInputConverter::new(),
                flush_deadline: None,
                native_mouse: NativeMouseButtons::default(),
                pending: VecDeque::new(),
            }
        }

        pub(super) fn discard_unseen_input(&mut self) -> Result<()> {
            self.discard_pending();
            // Drain a snapshot so continuous input cannot stall recovery. A
            // blind flush would also lose focus changes and paste boundaries.
            let mut remaining = self.available_records()?;
            while remaining > 0 {
                let records = self.read_records(remaining.min(128))?;
                if records.is_empty() {
                    break;
                }
                remaining -= records.len() as DWORD;
                for record in records {
                    self.discard_record(&record);
                }
            }
            Ok(())
        }

        fn discard_pending(&mut self) {
            self.converter.discard_pending();
            self.flush_deadline = None;
            self.native_mouse = NativeMouseButtons::default();
            let focus = self
                .pending
                .drain(..)
                .rfind(|event| matches!(event, Event::FocusGained | Event::FocusLost));
            self.pending.extend(focus);
        }

        fn discard_record(&mut self, record: &INPUT_RECORD) {
            let focus = match record.EventType {
                FOCUS_EVENT => Some(focus_event(record)),
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent() };
                    let unit = unsafe { *key.uChar.UnicodeChar() };
                    if key.bKeyDown == 0 || unit == 0 {
                        return;
                    }
                    let byte = u8::try_from(unit).unwrap_or(0);
                    let mut focus = None;
                    for _ in 0..key.wRepeatCount.max(1) {
                        focus = self.converter.discard_byte(byte).or(focus);
                    }
                    focus
                }
                _ => None,
            };
            if let Some(focus) = focus {
                self.pending.clear();
                self.pending.push_back(focus);
            }
        }

        pub(super) fn poll(&mut self, timeout: Duration) -> Result<TerminalPollOutcome> {
            if !self.pending.is_empty() {
                return Ok(TerminalPollOutcome::InputReady);
            }
            if self
                .flush_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                self.flush_deadline = None;
                self.pending.extend(self.converter.flush());
                if !self.pending.is_empty() {
                    return Ok(TerminalPollOutcome::InputReady);
                }
            }

            let start = Instant::now();
            let timeout = self.flush_deadline.map_or(timeout, |deadline| {
                timeout.min(deadline.saturating_duration_since(start))
            });
            loop {
                let remaining = timeout.saturating_sub(start.elapsed());
                let handles = [self.input.cast(), self.waker.raw_handle()];
                let mut input_only = false;
                let mut result = unsafe {
                    windows_sys::Win32::System::Threading::WaitForMultipleObjects(
                        handles.len() as u32,
                        handles.as_ptr(),
                        0,
                        duration_to_wait_ms(remaining),
                    )
                };
                if result == windows_sys::Win32::Foundation::WAIT_FAILED
                    && io::Error::last_os_error().raw_os_error() == Some(6)
                {
                    input_only = true;
                    result = unsafe {
                        windows_sys::Win32::System::Threading::WaitForSingleObject(
                            self.input.cast(),
                            duration_to_wait_ms(remaining),
                        )
                    };
                }
                match result {
                    windows_sys::Win32::Foundation::WAIT_OBJECT_0 => {
                        return Ok(TerminalPollOutcome::InputReady);
                    }
                    value
                        if !input_only
                            && value == windows_sys::Win32::Foundation::WAIT_OBJECT_0 + 1 =>
                    {
                        if self
                            .flush_deadline
                            .is_some_and(|deadline| Instant::now() >= deadline)
                        {
                            self.flush_deadline = None;
                            self.pending.extend(self.converter.flush());
                            if !self.pending.is_empty() {
                                return Ok(TerminalPollOutcome::InputReady);
                            }
                        }
                        return Ok(TerminalPollOutcome::Woken);
                    }
                    // Windows can report a timeout before the monotonic deadline.
                    windows_sys::Win32::Foundation::WAIT_TIMEOUT if start.elapsed() < timeout => {
                        continue;
                    }
                    windows_sys::Win32::Foundation::WAIT_TIMEOUT => break,
                    windows_sys::Win32::Foundation::WAIT_FAILED => {
                        return Err(io::Error::last_os_error()).context("poll console input");
                    }
                    other => bail!("unexpected console input wait status {other}"),
                }
            }
            if self
                .flush_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                self.flush_deadline = None;
                self.pending.extend(self.converter.flush());
            }
            Ok(if self.pending.is_empty() {
                TerminalPollOutcome::Timeout
            } else {
                TerminalPollOutcome::InputReady
            })
        }

        pub(super) fn read_available(&mut self) -> Result<Vec<Event>> {
            let mut events = self.pending.drain(..).collect::<Vec<_>>();
            loop {
                let available = self.available_records()?;
                if available == 0 {
                    break;
                }
                let records = self.read_records(available.min(128))?;
                if records.is_empty() {
                    break;
                }
                for record in records {
                    self.convert_record(&record, &mut events)?;
                }
                if self.converter.probe.is_some() {
                    break;
                }
            }
            Ok(events)
        }

        fn available_records(&self) -> Result<DWORD> {
            let mut count = 0;
            if unsafe { GetNumberOfConsoleInputEvents(self.input, &mut count) } == 0 {
                return Err(io::Error::last_os_error()).context("get console input event count");
            }
            Ok(count)
        }

        fn read_records(&self, count: DWORD) -> Result<Vec<INPUT_RECORD>> {
            let mut records = Vec::<INPUT_RECORD>::with_capacity(count as usize);
            let mut read = 0;
            if unsafe { ReadConsoleInputW(self.input, records.as_mut_ptr(), count, &mut read) } == 0
            {
                return Err(io::Error::last_os_error()).context("read console input records");
            }
            unsafe {
                records.set_len(read as usize);
            }
            Ok(records)
        }

        fn convert_record(&mut self, record: &INPUT_RECORD, events: &mut Vec<Event>) -> Result<()> {
            match record.EventType {
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent() };
                    self.convert_key_record(key, events);
                }
                MOUSE_EVENT => {
                    let mouse = unsafe { record.Event.MouseEvent() };
                    if let Some(event) = self.convert_mouse_record(mouse) {
                        events.push(Event::Mouse(event));
                    }
                }
                WINDOW_BUFFER_SIZE_EVENT => {
                    let resize = unsafe { record.Event.WindowBufferSizeEvent() };
                    events.push(Event::Resize(
                        windows_resize_coord(resize.dwSize.X),
                        windows_resize_coord(resize.dwSize.Y),
                    ));
                }
                FOCUS_EVENT => {
                    let focus = focus_event(record);
                    if focus == Event::FocusLost {
                        self.native_mouse.right = false;
                    }
                    events.push(focus);
                }
                _ => {}
            }
            Ok(())
        }

        fn convert_key_record(&mut self, key: &KEY_EVENT_RECORD, events: &mut Vec<Event>) {
            if key.bKeyDown == 0 {
                return;
            }

            let repeat_count = key.wRepeatCount.max(1);
            let unicode = unsafe { *key.uChar.UnicodeChar() };
            if unicode != 0 {
                let modifiers = windows_control_key_modifiers(key.dwControlKeyState);
                for _ in 0..repeat_count {
                    events.extend(self.converter.parse_utf16_unit(unicode, modifiers, true));
                }
                // An empty nonblocking poll can fall between UTF-16 records of one VT report.
                self.flush_deadline = Some(Instant::now() + VT_INPUT_GAP);
                return;
            }

            self.converter.clear_pending_utf16_surrogate();
            if !self.converter.bracketed_paste_active
                && let Some(event) = native_key_event(key.wVirtualKeyCode, key.dwControlKeyState)
            {
                events.extend(std::iter::repeat_n(
                    Event::Key(event),
                    repeat_count as usize,
                ));
            }
        }

        fn convert_mouse_record(&mut self, mouse: &MOUSE_EVENT_RECORD) -> Option<MouseEvent> {
            let modifiers = windows_control_key_modifiers(mouse.dwControlKeyState);
            let current = NativeMouseButtons::from_state(mouse.dwButtonState);
            let kind = match mouse.dwEventFlags {
                0 | DOUBLE_CLICK => self.native_mouse.press_release_kind(current),
                MOUSE_MOVED => Some(if let Some(button) = current.pressed_button() {
                    MouseEventKind::Drag(button)
                } else {
                    MouseEventKind::Moved
                }),
                MOUSE_WHEELED => mouse_wheel_delta(mouse.dwButtonState).map(|delta| {
                    if delta < 0 {
                        MouseEventKind::ScrollDown
                    } else {
                        MouseEventKind::ScrollUp
                    }
                }),
                MOUSE_HWHEELED => mouse_wheel_delta(mouse.dwButtonState).map(|delta| {
                    if delta < 0 {
                        MouseEventKind::ScrollLeft
                    } else {
                        MouseEventKind::ScrollRight
                    }
                }),
                _ => None,
            };
            self.native_mouse = current;
            kind.map(|kind| MouseEvent {
                kind,
                column: mouse.dwMousePosition.X.max(0) as u16,
                row: self.relative_mouse_row(mouse.dwMousePosition.Y),
                modifiers,
            })
        }

        fn relative_mouse_row(&self, row: i16) -> u16 {
            let mut info = MaybeUninit::<CONSOLE_SCREEN_BUFFER_INFO>::uninit();
            if unsafe { GetConsoleScreenBufferInfo(self.output, info.as_mut_ptr()) } == 0 {
                return row.max(0) as u16;
            }
            let info = unsafe { info.assume_init() };
            row.saturating_sub(info.srWindow.Top).max(0) as u16
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    struct NativeMouseButtons {
        left: bool,
        right: bool,
        middle: bool,
    }

    impl NativeMouseButtons {
        fn from_state(state: DWORD) -> Self {
            Self {
                left: state & FROM_LEFT_1ST_BUTTON_PRESSED != 0,
                right: state & RIGHTMOST_BUTTON_PRESSED != 0,
                middle: state & FROM_LEFT_2ND_BUTTON_PRESSED != 0,
            }
        }

        fn pressed_button(self) -> Option<MouseButton> {
            if self.right {
                Some(MouseButton::Right)
            } else if self.middle {
                Some(MouseButton::Middle)
            } else if self.left {
                Some(MouseButton::Left)
            } else {
                None
            }
        }

        fn press_release_kind(&self, current: Self) -> Option<MouseEventKind> {
            if current.left && !self.left {
                Some(MouseEventKind::Down(MouseButton::Left))
            } else if !current.left && self.left {
                Some(MouseEventKind::Up(MouseButton::Left))
            } else if current.right && !self.right {
                Some(MouseEventKind::Down(MouseButton::Right))
            } else if !current.right && self.right {
                Some(MouseEventKind::Up(MouseButton::Right))
            } else if current.middle && !self.middle {
                Some(MouseEventKind::Down(MouseButton::Middle))
            } else if !current.middle && self.middle {
                Some(MouseEventKind::Up(MouseButton::Middle))
            } else {
                None
            }
        }
    }

    fn focus_event(record: &INPUT_RECORD) -> Event {
        if unsafe { record.Event.FocusEvent() }.bSetFocus != FALSE {
            Event::FocusGained
        } else {
            Event::FocusLost
        }
    }

    fn console_handle(handle: DWORD) -> Result<HANDLE> {
        let handle = unsafe { GetStdHandle(handle) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            bail!("standard console handle unavailable");
        }
        Ok(handle)
    }

    fn duration_to_wait_ms(timeout: Duration) -> DWORD {
        timeout
            .as_nanos()
            .div_ceil(1_000_000)
            .min(DWORD::MAX as u128) as DWORD
    }

    pub(super) struct Win32KeyReport {
        virtual_key: u16,
        unicode: u16,
        key_down: bool,
        control_state: DWORD,
    }

    impl Win32KeyReport {
        // ConPTY win32-input-mode: CSI Vk ; Sc ; Uc ; Kd ; Cs ; Rc _
        pub(super) fn parse(params: &[u8]) -> Option<Self> {
            let mut parts = std::str::from_utf8(params).ok()?.split(';');
            let mut fields = [0, 0, 0, 0, 0, 1];
            for value in &mut fields {
                let field = parts.next()?;
                if !field.is_empty() {
                    *value = field.parse::<u32>().ok()?;
                }
            }
            let [vk, scan, unicode, down, control_state, repeat] = fields;
            // Only a key-down report produces a press. Never expand a repeat
            // count from a terminal sequence into a burst of TUI actions.
            if parts.next().is_some()
                || scan > u32::from(u16::MAX)
                || down > 1
                || repeat > u32::from(u16::MAX)
            {
                return None;
            }
            Some(Self {
                virtual_key: vk.try_into().ok()?,
                unicode: unicode.try_into().ok()?,
                key_down: down == 1,
                control_state,
            })
        }

        pub(super) fn into_event(self, surrogate: &mut Option<u16>) -> Option<KeyEvent> {
            if !self.key_down {
                return None;
            }
            if let Some(key) = native_key_event(self.virtual_key, self.control_state) {
                *surrogate = None;
                return Some(key);
            }

            // Decode translated text directly. A reported Escape must never
            // become the prefix of another terminal sequence.
            let ch = decode_utf16_unit(surrogate, self.unicode)?;
            let modifiers = windows_control_key_modifiers(self.control_state);
            let code = match ch {
                '\0'..='\x1f'
                    if modifiers.contains(KeyModifiers::CONTROL)
                        && (0x41..=0x5a).contains(&self.virtual_key) =>
                {
                    KeyCode::Char((self.virtual_key as u8 as char).to_ascii_lowercase())
                }
                '\x08' | '\x7f' => KeyCode::Backspace,
                '\t' => KeyCode::Tab,
                '\r' | '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                '\0' if self.virtual_key == winuser::VK_SPACE as u16 => KeyCode::Char(' '),
                ch if ch.is_control() => return None,
                ch => KeyCode::Char(ch),
            };
            Some(apply_native_key_modifiers(code.into(), modifiers))
        }
    }

    fn native_key_event(virtual_key: u16, state: DWORD) -> Option<KeyEvent> {
        Some(apply_native_key_modifiers(
            native_key_code(virtual_key)?.into(),
            windows_control_key_modifiers(state),
        ))
    }

    fn native_key_code(virtual_key: u16) -> Option<KeyCode> {
        let key = virtual_key as i32;
        if (winuser::VK_F1..=winuser::VK_F24).contains(&key) {
            return Some(KeyCode::F((key - winuser::VK_F1 + 1) as u8));
        }
        match key {
            winuser::VK_BACK => Some(KeyCode::Backspace),
            winuser::VK_TAB => Some(KeyCode::Tab),
            winuser::VK_RETURN => Some(KeyCode::Enter),
            winuser::VK_ESCAPE => Some(KeyCode::Esc),
            winuser::VK_PRIOR => Some(KeyCode::PageUp),
            winuser::VK_NEXT => Some(KeyCode::PageDown),
            winuser::VK_END => Some(KeyCode::End),
            winuser::VK_HOME => Some(KeyCode::Home),
            winuser::VK_LEFT => Some(KeyCode::Left),
            winuser::VK_UP => Some(KeyCode::Up),
            winuser::VK_RIGHT => Some(KeyCode::Right),
            winuser::VK_DOWN => Some(KeyCode::Down),
            winuser::VK_INSERT => Some(KeyCode::Insert),
            winuser::VK_DELETE => Some(KeyCode::Delete),
            winuser::VK_CAPITAL => Some(KeyCode::CapsLock),
            winuser::VK_SCROLL => Some(KeyCode::ScrollLock),
            winuser::VK_NUMLOCK => Some(KeyCode::NumLock),
            winuser::VK_SNAPSHOT => Some(KeyCode::PrintScreen),
            winuser::VK_PAUSE => Some(KeyCode::Pause),
            winuser::VK_APPS => Some(KeyCode::Menu),
            _ => None,
        }
    }

    fn windows_control_key_modifiers(state: DWORD) -> KeyModifiers {
        use winapi::um::wincon::{
            LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, RIGHT_ALT_PRESSED, RIGHT_CTRL_PRESSED,
            SHIFT_PRESSED,
        };

        let mut modifiers = KeyModifiers::empty();
        if state & SHIFT_PRESSED != 0 {
            modifiers |= KeyModifiers::SHIFT;
        }
        if state & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0 {
            modifiers |= KeyModifiers::CONTROL;
        }
        if state & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0 {
            modifiers |= KeyModifiers::ALT;
        }
        modifiers
    }

    fn windows_resize_coord(value: i16) -> u16 {
        i32::from(value).saturating_add(1).clamp(0, u16::MAX as i32) as u16
    }

    fn mouse_wheel_delta(button_state: DWORD) -> Option<i16> {
        let delta = ((button_state >> 16) & 0xffff) as u16 as i16;
        (delta != 0).then_some(delta)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use winapi::um::wincon::{FROM_LEFT_3RD_BUTTON_PRESSED, FROM_LEFT_4TH_BUTTON_PRESSED};

        #[test]
        fn native_right_click_ignores_extra_buttons_and_repeated_state() {
            let idle = NativeMouseButtons::default();
            for button in [FROM_LEFT_3RD_BUTTON_PRESSED, FROM_LEFT_4TH_BUTTON_PRESSED] {
                assert_eq!(
                    idle.press_release_kind(NativeMouseButtons::from_state(button)),
                    None
                );
            }
            let pressed = NativeMouseButtons::from_state(RIGHTMOST_BUTTON_PRESSED);
            assert_eq!(
                idle.press_release_kind(pressed),
                Some(MouseEventKind::Down(MouseButton::Right))
            );
            assert_eq!(pressed.press_release_kind(pressed), None);
            assert_eq!(
                pressed.press_release_kind(idle),
                Some(MouseEventKind::Up(MouseButton::Right))
            );
        }

        fn idle_reader() -> WindowsTerminalEventReader {
            // The current process is a valid wait handle that stays unsignaled during the test.
            let idle = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
            WindowsTerminalEventReader::with_handles(idle.cast(), std::ptr::null_mut())
        }

        #[test]
        fn native_right_click_after_focus_loss_is_a_new_press_without_release() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            let mut press: INPUT_RECORD = unsafe { std::mem::zeroed() };
            press.EventType = MOUSE_EVENT;
            unsafe { press.Event.MouseEvent_mut() }.dwButtonState = RIGHTMOST_BUTTON_PRESSED;
            let mut focus: INPUT_RECORD = unsafe { std::mem::zeroed() };
            focus.EventType = FOCUS_EVENT;

            reader.convert_record(&press, &mut events).unwrap();
            reader.convert_record(&focus, &mut events).unwrap();
            unsafe { focus.Event.FocusEvent_mut() }.bSetFocus = 1;
            reader.convert_record(&focus, &mut events).unwrap();
            reader.convert_record(&press, &mut events).unwrap();

            let down = Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            });
            assert_eq!(
                events,
                [down.clone(), Event::FocusLost, Event::FocusGained, down]
            );
        }

        fn send_keys(reader: &mut WindowsTerminalEventReader, text: &str, events: &mut Vec<Event>) {
            for unit in text.encode_utf16() {
                let mut key: KEY_EVENT_RECORD = unsafe { std::mem::zeroed() };
                key.bKeyDown = 1;
                key.wRepeatCount = 1;
                unsafe { *key.uChar.UnicodeChar_mut() = unit };
                reader.convert_key_record(&key, events);
            }
        }

        fn discard_keys(reader: &mut WindowsTerminalEventReader, text: &str) {
            let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
            record.EventType = KEY_EVENT;
            for unit in text.encode_utf16() {
                let key = unsafe { record.Event.KeyEvent_mut() };
                key.bKeyDown = 1;
                unsafe { *key.uChar.UnicodeChar_mut() = unit };
                reader.discard_record(&record);
            }
        }

        #[test]
        fn redraw_recovery_keeps_latest_native_or_vt_focus_without_actions() {
            let mut reader = idle_reader();
            reader.pending.push_back(Event::Key(KeyCode::Enter.into()));
            reader.discard_pending();
            discard_keys(&mut reader, "y\r\x1b[O");
            assert_eq!(reader.pending, [Event::FocusLost]);

            let mut focus: INPUT_RECORD = unsafe { std::mem::zeroed() };
            focus.EventType = FOCUS_EVENT;
            unsafe { focus.Event.FocusEvent_mut() }.bSetFocus = 1;
            reader.discard_record(&focus);
            reader.discard_pending();
            discard_keys(&mut reader, "\x1b[200~\x1b[O\r\x1b[201~");
            assert_eq!(reader.pending, [Event::FocusGained]);
            assert!(reader.poll(Duration::ZERO).unwrap());

            discard_keys(&mut reader, "\x1b[");
            reader.discard_pending();
            discard_keys(&mut reader, "O\r");
            assert_eq!(reader.pending, [Event::FocusLost]);
        }

        #[test]
        fn redraw_recovery_discards_native_enter_until_paste_ends() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            send_keys(&mut reader, "\x1b[200~text", &mut events);
            reader.discard_pending();
            discard_keys(&mut reader, "more text");
            let mut enter: KEY_EVENT_RECORD = unsafe { std::mem::zeroed() };
            enter.bKeyDown = 1;
            enter.wVirtualKeyCode = winuser::VK_RETURN as u16;
            reader.convert_key_record(&enter, &mut events);
            send_keys(&mut reader, "y\r\x1b[201~", &mut events);
            assert!(events.is_empty());
            reader.convert_key_record(&enter, &mut events);
            assert_eq!(events, [Event::Key(KeyCode::Enter.into())]);
        }

        #[test]
        fn windows_vt_win32_backspace_survives_split_reads_and_ignores_release() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            send_keys(&mut reader, "\x1b[8;14;", &mut events);
            assert!(events.is_empty());
            assert!(!reader.poll(Duration::ZERO).unwrap());
            send_keys(&mut reader, "8;1;0;1_\x1b[8;14;8;0;0;1_", &mut events);
            assert!(!reader.poll(VT_INPUT_GAP).unwrap());
            assert_eq!(events, [Event::Key(KeyCode::Backspace.into())]);
        }

        #[test]
        fn windows_vt_win32_keys_use_translated_text_and_native_shortcuts() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            for (report, code, modifiers) in [
                (
                    "\x1b[65;30;97;1;32;1_",
                    KeyCode::Char('a'),
                    KeyModifiers::NONE,
                ),
                (
                    "\x1b[69;18;233;1;0;1_",
                    KeyCode::Char('é'),
                    KeyModifiers::NONE,
                ),
                (
                    "\x1b[67;46;3;1;8;1_",
                    KeyCode::Char('c'),
                    KeyModifiers::CONTROL,
                ),
                (
                    "\x1b[72;35;8;1;4;1_",
                    KeyCode::Char('h'),
                    KeyModifiers::CONTROL,
                ),
                ("\x1b[9;15;9;1;16;1_", KeyCode::BackTab, KeyModifiers::SHIFT),
                ("\x1b[13;28;13;1;16;1_", KeyCode::Enter, KeyModifiers::SHIFT),
                ("\x1b[37;75;0;1;257;1_", KeyCode::Left, KeyModifiers::ALT),
                ("\x1b[46;83;0;1;256;1_", KeyCode::Delete, KeyModifiers::NONE),
                ("\x1b[123;;0;1;;_", KeyCode::F(12), KeyModifiers::NONE),
                ("\x1b[27;1;27;1;0;1_", KeyCode::Esc, KeyModifiers::NONE),
                ("\x1b[8;14;8;1;0;5_", KeyCode::Backspace, KeyModifiers::NONE),
            ] {
                send_keys(&mut reader, report, &mut events);
                assert_eq!(
                    events,
                    [Event::Key(KeyEvent::new(code, modifiers))],
                    "{report:?}"
                );
                events.clear();
            }
            // A release, a modifier alone, and an unknown non-text key.
            send_keys(
                &mut reader,
                "\x1b[65;30;97;0;0;1_\x1b[16;42;0;1;16;1_\x1b[255;0;0;1;0;1_",
                &mut events,
            );
            events.extend(reader.converter.flush());
            assert!(events.is_empty());
        }

        #[test]
        fn windows_vt_win32_surrogates_span_key_reports_but_not_unrelated_text() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            let high = "\x1b[0;0;55357;1;0;1_\x1b[0;0;55357;0;0;1_";
            let low = "\x1b[0;0;56832;1;0;1_\x1b[0;0;56832;0;0;1_";
            send_keys(&mut reader, high, &mut events);
            assert!(events.is_empty());
            send_keys(&mut reader, low, &mut events);
            send_keys(&mut reader, high, &mut events);
            send_keys(&mut reader, "x", &mut events);
            send_keys(&mut reader, low, &mut events);
            events.extend(reader.converter.flush());
            assert_eq!(
                events,
                [
                    Event::Key(KeyCode::Char('😀').into()),
                    Event::Key(KeyCode::Char('x').into()),
                ]
            );
        }

        #[test]
        fn windows_vt_win32_keys_preserve_paste_literal_text_and_event_order() {
            let mut converter = WindowsVtInputConverter::new();
            let report = "\x1b[8;14;8;1;0;1_";
            let input = format!("x\x1b[200~{report}\x1b[201~{report}\x1b[57400;129u\x1b[O");
            assert_eq!(
                converter.parse_bytes(input.as_bytes(), false),
                [
                    Event::Key(KeyCode::Char('x').into()),
                    Event::Paste(report.to_owned()),
                    Event::Key(KeyCode::Backspace.into()),
                    Event::Key(KeyCode::Char('1').into()),
                    Event::FocusLost,
                ]
            );
            let literal = &report[1..];
            assert_eq!(
                converter.parse_bytes(literal.as_bytes(), false),
                literal
                    .chars()
                    .map(|ch| Event::Key(KeyCode::Char(ch).into()))
                    .collect::<Vec<_>>()
            );
        }

        #[test]
        fn windows_vt_win32_invalid_reports_fall_back_without_losing_the_next_key() {
            for invalid in [
                "\x1b[8_",
                "\x1b[8;14;8;2;0;1_",
                "\x1b[8;14;8;1;0;1;2_",
                "\x1b[8;14;65536;1;0;1_",
                "\x1b[1;5A",
            ] {
                let mut converter = WindowsVtInputConverter::new();
                let mut expected =
                    converter.parse_termwiz_bytes(invalid.as_bytes(), false, KeyModifiers::NONE);
                expected.push(Event::Key(KeyCode::Backspace.into()));
                let input = format!("{invalid}\x1b[8;14;8;1;0;1_");
                assert_eq!(converter.parse_bytes(input.as_bytes(), false), expected);
            }
            let mut converter = WindowsVtInputConverter::new();
            converter.parse_bytes(
                format!("\x1b[{}", "1".repeat(MAX_VT_REPORT_LEN)).as_bytes(),
                true,
            );
            assert!(converter.pending_vt_report.is_empty());
        }

        #[test]
        fn keypad_enter_survives_empty_reader_poll_between_fragments() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            send_keys(&mut reader, "\x1b[574", &mut events);
            assert!(events.is_empty());
            assert!(!reader.poll(Duration::ZERO).unwrap());
            send_keys(&mut reader, "14u", &mut events);
            assert!(!reader.poll(VT_INPUT_GAP).unwrap());
            assert_eq!(
                events,
                [Event::Key(KeyEvent::new(
                    KeyCode::Enter,
                    KeyModifiers::NONE
                ))]
            );
        }

        #[test]
        fn standalone_escape_is_delivered_when_the_reader_deadline_expires() {
            let mut reader = idle_reader();
            let mut events = Vec::new();
            send_keys(&mut reader, "\x1b", &mut events);
            assert!(events.is_empty());
            assert!(!reader.poll(Duration::ZERO).unwrap());
            assert!(reader.poll(Duration::from_secs(1)).unwrap());
            assert_eq!(
                reader.pending.pop_front(),
                Some(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            );
            assert!(!reader.poll(Duration::ZERO).unwrap());
        }
    }
}

pub(super) fn setup_terminal() -> Result<(TuiTerminal, TerminalRestoreState)> {
    let restore_state = TerminalRestoreState::capture()?;
    let setup_result = (|| -> Result<TuiTerminal> {
        #[cfg(windows)]
        {
            windows_terminal_mode::enable_virtual_terminal_output()
                .context("enable console virtual terminal output")?;
        }
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableFocusChange)?;
        push_keyboard_enhancement(&mut stdout)?;
        enable_bracketed_paste(&mut stdout)?;
        #[cfg(windows)]
        {
            windows_terminal_mode::enable_virtual_terminal_input()
                .context("enable console virtual terminal input")?;
        }
        enable_terminal_mouse_capture(&mut stdout)?;
        let buffered = io::BufWriter::with_capacity(64 * 1024, io::stdout());
        let backend = CrosstermBackend::new(buffered);
        let mut terminal = Terminal::new(backend)?;
        terminal.clear()?;
        // Setting the title is the last setup step so earlier failures never leave it behind.
        let _ = write_terminal_title(terminal.backend_mut(), INITIAL_TERMINAL_TITLE);
        terminal.backend_mut().flush()?;
        Ok(terminal)
    })();

    match setup_result {
        Ok(terminal) => Ok((terminal, restore_state)),
        Err(error) => {
            let _ = restore_state.restore();
            Err(error)
        }
    }
}

pub(super) fn restore_terminal(
    terminal: &mut TuiTerminal,
    restore_state: TerminalRestoreState,
) -> Result<()> {
    let mut first_error = None;

    record_restore_error(
        &mut first_error,
        disable_terminal_mouse_capture(terminal.backend_mut()),
    );
    record_restore_error(
        &mut first_error,
        disable_bracketed_paste(terminal.backend_mut()),
    );
    record_restore_error(
        &mut first_error,
        pop_keyboard_enhancement(terminal.backend_mut()),
    );
    record_restore_error(
        &mut first_error,
        execute!(
            terminal.backend_mut(),
            DisableFocusChange,
            LeaveAlternateScreen
        )
        .context("restore terminal screen"),
    );
    let _ = write_terminal_title(terminal.backend_mut(), EMPTY_TERMINAL_TITLE);
    record_restore_error(
        &mut first_error,
        terminal.show_cursor().context("show terminal cursor"),
    );
    record_restore_error(
        &mut first_error,
        terminal
            .backend_mut()
            .flush()
            .context("flush terminal restore"),
    );
    record_restore_error(&mut first_error, restore_state.restore());

    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

pub(crate) fn restore_terminal_after_panic() {
    let mut stdout = io::stdout();
    let _ = disable_terminal_mouse_capture(&mut stdout);
    let _ = disable_bracketed_paste(&mut stdout);
    let _ = pop_keyboard_enhancement(&mut stdout);
    let _ = execute!(stdout, DisableFocusChange, LeaveAlternateScreen);
    let _ = write_terminal_title(&mut stdout, EMPTY_TERMINAL_TITLE);
    let _ = crossterm::terminal::disable_raw_mode();
    let _ = stdout.flush();
}

pub(super) struct TerminalRestoreGuard {
    terminal: Option<TuiTerminal>,
    restore_state: Option<TerminalRestoreState>,
}

impl TerminalRestoreGuard {
    pub(super) fn new(terminal: TuiTerminal, restore_state: TerminalRestoreState) -> Self {
        Self {
            terminal: Some(terminal),
            restore_state: Some(restore_state),
        }
    }

    pub(super) fn terminal_mut(&mut self) -> &mut TuiTerminal {
        self.terminal
            .as_mut()
            .expect("terminal guard always owns terminal before restore")
    }

    pub(super) fn restore(mut self) -> Result<()> {
        let mut terminal = self
            .terminal
            .take()
            .expect("terminal guard restore called once");
        let restore_state = self
            .restore_state
            .take()
            .expect("terminal guard restore called once");
        restore_terminal(&mut terminal, restore_state)
    }
}

impl Drop for TerminalRestoreGuard {
    fn drop(&mut self) {
        if let (Some(mut terminal), Some(restore_state)) =
            (self.terminal.take(), self.restore_state.take())
        {
            let _ = restore_terminal(&mut terminal, restore_state);
        }
    }
}

#[cfg(test)]
mod terminal_mode_tests {
    use super::*;

    #[test]
    fn windows_terminal_input_mode_changes_only_required_flags() {
        let preserved = 0x0020 | 0x0400 | 0x4000;
        let disabled = WINDOWS_ENABLE_PROCESSED_INPUT | WINDOWS_ENABLE_QUICK_EDIT_MODE;
        let enabled = WINDOWS_ENABLE_MOUSE_INPUT
            | WINDOWS_ENABLE_WINDOW_INPUT
            | WINDOWS_ENABLE_EXTENDED_FLAGS
            | WINDOWS_ENABLE_VIRTUAL_TERMINAL_INPUT;

        for existing in [0, preserved | disabled, preserved | enabled] {
            let mode = windows_terminal_input_mode(existing);
            assert_eq!(mode & disabled, 0, "{existing:#x}");
            assert_eq!(mode & enabled, enabled, "{existing:#x}");
            assert_eq!(mode & preserved, existing & preserved, "{existing:#x}");
        }
    }

    #[test]
    fn windows_virtual_terminal_output_mode_enables_processing() {
        let existing = 0x0001 | 0x0002 | 0x0100;

        let mode = windows_virtual_terminal_output_mode(existing);

        assert_eq!(mode & existing, existing);
        assert_ne!(mode & WINDOWS_ENABLE_VIRTUAL_TERMINAL_PROCESSING, 0);
    }

    #[test]
    fn windows_vt_bracketed_paste_emits_single_paste_event() {
        let mut converter = WindowsVtInputConverter::new();

        let events = converter.parse_bytes(b"\x1b[200~first\nsecond\x1b[201~", false);

        assert_eq!(events, vec![Event::Paste("first\nsecond".to_owned())]);
    }

    #[test]
    fn windows_vt_bracketed_paste_can_span_reads() {
        let mut converter = WindowsVtInputConverter::new();

        assert!(
            converter
                .parse_bytes(b"\x1b[20", true)
                .into_iter()
                .chain(converter.parse_bytes(b"0~first\n", true))
                .collect::<Vec<_>>()
                .is_empty()
        );
        let events = converter.parse_bytes(b"second\x1b[201~", false);

        assert_eq!(events, vec![Event::Paste("first\nsecond".to_owned())]);
    }

    #[test]
    fn windows_vt_redraw_recovery_discards_paste_across_marker_splits() {
        let paste = b"\x1b[200~y\r\x1b[I\x1b[57414u\x1b[201~";
        for split in 1..=paste.len() {
            let mut converter = WindowsVtInputConverter::new();
            for &byte in &paste[..split] {
                converter.parse_utf16_unit(byte.into(), KeyModifiers::NONE, true);
            }
            converter.discard_pending();
            assert!(converter.flush().is_empty());
            let mut events = converter.parse_bytes(&paste[split..], false);
            events.extend(converter.parse_bytes(b"x\x1b[200~fresh\x1b[201~", false));
            assert_eq!(
                events,
                [
                    Event::Key(KeyCode::Char('x').into()),
                    Event::Paste("fresh".into())
                ],
                "split at byte {split}"
            );
        }
    }

    #[test]
    fn windows_vt_redraw_recovery_accepts_fresh_input_after_stale_escape() {
        let mut converter = WindowsVtInputConverter::new();
        converter.parse_utf16_unit(0x1b, KeyModifiers::NONE, true);
        converter.discard_pending();
        assert_eq!(
            converter.parse_bytes(b"\x1b[200~fresh\x1b[201~", false),
            [Event::Paste("fresh".into())]
        );
    }

    #[test]
    fn windows_vt_redraw_recovery_tracks_pastes_started_during_discard() {
        let mut converter = WindowsVtInputConverter::new();
        for chunk in [b"\x1b[20".as_slice(), b"0~\x1b[O\r", b"\x1b[20"] {
            converter.discard_pending();
            for &byte in chunk {
                assert!(converter.discard_byte(byte).is_none());
            }
        }
        assert_eq!(
            converter.parse_bytes(b"1~x", false),
            [Event::Key(KeyCode::Char('x').into())]
        );
    }

    #[test]
    fn windows_vt_focus_reports_emit_focus_events() {
        let mut converter = WindowsVtInputConverter::new();

        let events = converter.parse_bytes(b"\x1b[O\x1b[I", false);

        assert_eq!(events, vec![Event::FocusLost, Event::FocusGained]);
    }

    #[test]
    fn windows_vt_focus_reports_can_span_utf16_key_records() {
        let mut converter = WindowsVtInputConverter::new();
        let mut events = Vec::new();

        for unit in "\x1b[O\x1b[I".encode_utf16() {
            events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
        }
        events.extend(converter.flush());

        assert_eq!(events, vec![Event::FocusLost, Event::FocusGained]);
    }

    #[test]
    fn windows_vt_escape_reports_decode_once_across_reads_and_stay_literal_in_paste() {
        for suffix in ["u", ";1u", ";65u", ";129u", ";193u", ";198u"] {
            let report = format!("\x1b[27{suffix}");
            let mut converter = WindowsVtInputConverter::new();
            let modifiers = if suffix == ";198u" {
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            let expected = Event::Key(KeyEvent::new(KeyCode::Esc, modifiers));
            for split in 0..report.len() {
                let (start, end) = report.as_bytes().split_at(split);
                assert!(converter.parse_bytes(start, true).is_empty());
                let events = converter.parse_bytes(end, false);
                assert_eq!(events, std::slice::from_ref(&expected));
                assert!(converter.flush().is_empty());
            }
            let paste = format!("\x1b[200~{report}\x1b[201~");
            assert_eq!(
                converter.parse_bytes(paste.as_bytes(), false),
                [Event::Paste(report)]
            );
        }
    }

    #[test]
    fn windows_vt_mixed_reports_preserve_event_order_across_reads() {
        let backspace = if cfg!(windows) {
            "\x1b[8;14;8;1;0;1_\x1b[8;14;8;0;0;1_"
        } else {
            ""
        };
        let paste = "café\n🦀\x1b[13;130u\x1b[57414u\x1b[27u\x1b[I";
        let input = format!(
            "a\x1b[57400;129u\x1b[57401;193u{backspace}\x1b[13;194u\x1b[200~{paste}\x1b[201~\x1b[13;195uz\x1b[13;193u"
        );
        let expected = [
            Event::Key(KeyCode::Char('a').into()),
            Event::Key(KeyCode::Char('1').into()),
            Event::Key(KeyCode::Char('2').into()),
            #[cfg(windows)]
            Event::Key(KeyCode::Backspace.into()),
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            Event::Paste(paste.to_owned()),
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            Event::Key(KeyCode::Char('z').into()),
            Event::Key(KeyCode::Enter.into()),
        ];

        let mut converter = WindowsVtInputConverter::new();
        assert_eq!(converter.parse_bytes(input.as_bytes(), false), expected);
        assert!(converter.flush().is_empty());

        for split in 0..=input.len() {
            let (first, second) = input.as_bytes().split_at(split);
            let mut converter = WindowsVtInputConverter::new();
            let mut events = converter.parse_bytes(first, true);
            events.extend(converter.parse_bytes(second, false));
            assert_eq!(events, expected, "split at {split}");
            assert!(converter.flush().is_empty(), "split at {split}");
        }

        let mut converter = WindowsVtInputConverter::new();
        let mut events = Vec::new();
        for unit in input.encode_utf16() {
            events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
        }
        assert_eq!(events, expected);
        assert!(converter.flush().is_empty());
    }

    #[test]
    fn windows_vt_enter_preserves_modifiers_across_reads_and_ignores_locks() {
        for locks in [0, 64, 128, 192] {
            for (value, modifiers) in [
                (1, KeyModifiers::NONE),
                (2, KeyModifiers::SHIFT),
                (3, KeyModifiers::ALT),
            ] {
                let report = format!("\x1b[13;{}u", locks + value);
                for split in 0..report.len() {
                    let (first, second) = report.as_bytes().split_at(split);
                    let mut converter = WindowsVtInputConverter::new();
                    assert!(converter.parse_bytes(first, true).is_empty());
                    let mut events = converter.parse_bytes(second, false);
                    events.extend(converter.flush());
                    assert_eq!(
                        events,
                        [Event::Key(KeyEvent::new(KeyCode::Enter, modifiers))],
                        "{report:?} split at {split}"
                    );
                }
            }
        }
    }

    #[test]
    fn windows_vt_keypad_reports_decode_once_with_or_without_num_lock() {
        let keys = "0123456789./*-+".chars().map(KeyCode::Char).chain([
            KeyCode::Enter,
            KeyCode::Char('='),
            KeyCode::Char(','),
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::Insert,
            KeyCode::Delete,
            KeyCode::KeypadBegin,
        ]);
        let mut converter = WindowsVtInputConverter::new();
        for (code, key) in (57399..).zip(keys) {
            for suffix in ["u", ";1u", ";129u"] {
                let report = format!("\x1b[{code}{suffix}");
                let mut events = Vec::new();
                for unit in report.encode_utf16() {
                    events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
                }
                assert_eq!(
                    events,
                    [Event::Key(KeyEvent::new(key, KeyModifiers::NONE))],
                    "{report:?}"
                );
            }
        }
        assert!(converter.flush().is_empty());
    }

    #[test]
    fn windows_vt_keypad_reports_preserve_modifiers_and_order_across_reads() {
        let mut converter = WindowsVtInputConverter::new();
        assert!(converter.parse_bytes(b"\x1b[5739", true).is_empty());
        // 198 encodes Shift + Control with both locks set. Alt comes from Windows.
        let mut events = converter.parse_bytes(b"9u\x1b[57417;198", true);
        events.extend(converter.parse_utf16_unit('u' as u16, KeyModifiers::ALT, true));
        events.extend(converter.parse_bytes(b"\x1b[57413;57u\x1b[57427u", false));
        events.extend(converter.flush());
        assert_eq!(
            events,
            [
                Event::Key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(
                    KeyCode::Left,
                    KeyModifiers::SHIFT | KeyModifiers::CONTROL | KeyModifiers::ALT,
                )),
                Event::Key(KeyEvent::new(
                    KeyCode::Char('+'),
                    KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META,
                )),
                Event::Key(KeyEvent::new(KeyCode::KeypadBegin, KeyModifiers::NONE)),
            ]
        );
    }

    #[test]
    fn windows_vt_keypad_leaves_ordinary_input_and_other_sequences_to_termwiz() {
        for input in [
            "57400u+123\r",
            "\x1b[5~\x1b[A",
            "\x1b[57398u",
            "\x1b[57428u",
            "\x1b[57400;257u",
            "\x1b[57400~",
        ] {
            let mut converter = WindowsVtInputConverter::new();
            let mut termwiz = WindowsVtInputConverter::new();
            assert_eq!(
                converter.parse_bytes(input.as_bytes(), false),
                termwiz.parse_termwiz_bytes(input.as_bytes(), false, KeyModifiers::NONE),
                "{input:?}"
            );
        }
    }

    #[test]
    fn windows_vt_keypad_enter_decodes_once_across_console_records() {
        for (report, native, expected) in [
            ("\x1b[57414u", KeyModifiers::NONE, KeyModifiers::NONE),
            ("\x1b[57414;1u", KeyModifiers::SHIFT, KeyModifiers::SHIFT),
            ("\x1b[57414;2u", KeyModifiers::NONE, KeyModifiers::SHIFT),
            ("\x1b[57414;129u", KeyModifiers::NONE, KeyModifiers::NONE),
            ("\x1b[57414;130u", KeyModifiers::NONE, KeyModifiers::SHIFT),
        ] {
            let mut converter = WindowsVtInputConverter::new();
            let mut events = Vec::new();
            for unit in report.encode_utf16() {
                events.extend(converter.parse_utf16_unit(unit, native, true));
            }
            events.extend(converter.flush());
            assert_eq!(
                events,
                [Event::Key(KeyEvent::new(KeyCode::Enter, expected))],
                "{report:?}"
            );
        }
    }

    #[test]
    fn windows_vt_enter_and_keypad_reports_inside_paste_stay_text() {
        let mut converter = WindowsVtInputConverter::new();
        let mut events = converter.parse_bytes(b"\x1b[200~\x1b[13;130u\x1b[574", true);
        events.extend(converter.parse_bytes(b"00;129u\x1b[57414u\x1b[201~\x1b[57414u", false));
        assert_eq!(
            events,
            [
                Event::Paste("\x1b[13;130u\x1b[57400;129u\x1b[57414u".to_owned()),
                Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            ]
        );
    }

    #[test]
    fn windows_vt_bracketed_paste_keeps_focus_reports_as_text() {
        let mut converter = WindowsVtInputConverter::new();
        let payload = "first\x1b[Osecond\x1b[I";
        let input = format!("\x1b[200~{payload}\x1b[201~");

        let events = converter.parse_bytes(input.as_bytes(), false);

        assert_eq!(events, vec![Event::Paste(payload.to_owned())]);
    }

    #[test]
    fn windows_vt_literal_focus_text_without_escape_stays_text() {
        let mut converter = WindowsVtInputConverter::new();

        let events = converter.parse_bytes(b"[O[I", false);

        assert_eq!(
            events,
            vec![
                Event::Key(KeyEvent::new_with_kind(
                    KeyCode::Char('['),
                    KeyModifiers::NONE,
                    KeyEventKind::Press,
                )),
                Event::Key(KeyEvent::new_with_kind(
                    KeyCode::Char('O'),
                    KeyModifiers::NONE,
                    KeyEventKind::Press,
                )),
                Event::Key(KeyEvent::new_with_kind(
                    KeyCode::Char('['),
                    KeyModifiers::NONE,
                    KeyEventKind::Press,
                )),
                Event::Key(KeyEvent::new_with_kind(
                    KeyCode::Char('I'),
                    KeyModifiers::NONE,
                    KeyEventKind::Press,
                )),
            ]
        );
    }

    #[test]
    fn windows_vt_unicode_control_keys_keep_native_modifiers() {
        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
            let mut converter = WindowsVtInputConverter::new();

            let events = converter.parse_utf16_unit('\r' as u16, modifiers, false);

            assert_eq!(
                events,
                vec![Event::Key(KeyEvent::new_with_kind(
                    KeyCode::Enter,
                    modifiers,
                    KeyEventKind::Press,
                ))]
            );
        }
    }

    #[test]
    fn windows_vt_control_character_uses_native_control_modifier() {
        let mut converter = WindowsVtInputConverter::new();

        let events = converter.parse_utf16_unit('\x03' as u16, KeyModifiers::CONTROL, false);

        assert_eq!(
            events,
            vec![Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
            ))]
        );
    }

    #[test]
    fn windows_vt_bracketed_paste_preserves_utf16_surrogate_pair() {
        let mut converter = WindowsVtInputConverter::new();
        let ch = char::from_u32(0x1f600).unwrap();
        let mut units = [0_u16; 2];
        let units = ch.encode_utf16(&mut units);

        let mut events = converter.parse_bytes(b"\x1b[200~", true);
        events.extend(converter.parse_utf16_unit(units[0], KeyModifiers::NONE, true));
        events.extend(converter.parse_utf16_unit(units[1], KeyModifiers::NONE, true));
        events.extend(converter.parse_bytes(b"\x1b[201~", false));

        assert_eq!(events, vec![Event::Paste(ch.to_string())]);
    }

    #[test]
    fn windows_vt_bracketed_paste_preserves_pending_escape_before_surrogate_pair() {
        let mut converter = WindowsVtInputConverter::new();
        let ch = char::from_u32(0x1f600).unwrap();
        let mut units = [0_u16; 2];
        let units = ch.encode_utf16(&mut units);

        let mut events = converter.parse_bytes(b"\x1b[200~", true);
        events.extend(converter.parse_utf16_unit('\x1b' as u16, KeyModifiers::NONE, true));
        events.extend(converter.parse_utf16_unit(units[0], KeyModifiers::NONE, true));
        events.extend(converter.parse_utf16_unit(units[1], KeyModifiers::NONE, true));
        events.extend(converter.parse_bytes(b"\x1b[201~", false));

        assert_eq!(events, vec![Event::Paste(format!("\x1b{ch}"))]);
    }

    #[test]
    fn windows_vt_mouse_reports_in_bracketed_paste_stay_literal() {
        let mut converter = WindowsVtInputConverter::new();
        let text = "\x1b[<2;11;6M\x1b[<34;11;6M\x1b[<130;11;6M";
        let paste = format!("\x1b[200~{text}\x1b[201~");
        assert_eq!(
            converter.parse_bytes(paste.as_bytes(), false),
            [Event::Paste(text.to_owned())]
        );
    }

    #[test]
    fn windows_vt_right_click_after_focus_loss_is_a_new_press_without_release() {
        let mut converter = WindowsVtInputConverter::new();
        let events = converter.parse_bytes(
            b"\x1b[<2;11;6M\x1b[O\x1b[I\x1b[<2;11;6M\x1b[<34;11;6M\x1b[<2;11;6m",
            false,
        );
        let right = |kind| {
            Event::Mouse(MouseEvent {
                kind,
                column: 10,
                row: 5,
                modifiers: KeyModifiers::NONE,
            })
        };
        assert_eq!(
            events,
            [
                right(MouseEventKind::Down(MouseButton::Right)),
                Event::FocusLost,
                Event::FocusGained,
                right(MouseEventKind::Down(MouseButton::Right)),
                right(MouseEventKind::Drag(MouseButton::Right)),
                right(MouseEventKind::Up(MouseButton::Right)),
            ]
        );
    }

    #[test]
    fn windows_vt_right_click_ignores_orphan_drag_and_extra_buttons() {
        let mut converter = WindowsVtInputConverter::new();
        let events = converter.parse_bytes(
            b"\x1b[<34;11;6M\x1b[<128;11;6M\x1b[<129;11;6M\x1b[<130;11;6M\x1b[<18;11;6M",
            false,
        );
        assert_eq!(
            events,
            [Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column: 10,
                row: 5,
                modifiers: KeyModifiers::CONTROL,
            })]
        );
    }

    #[test]
    fn windows_vt_sgr_mouse_coordinates_are_zero_based() {
        let mut converter = WindowsVtInputConverter::new();

        let events = converter.parse_bytes(b"\x1b[<0;11;6M", false);

        assert_eq!(
            events,
            vec![Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 10,
                row: 5,
                modifiers: KeyModifiers::NONE,
            })]
        );
    }

    #[test]
    fn windows_vt_sgr_mouse_report_can_span_utf16_key_records() {
        let mut converter = WindowsVtInputConverter::new();
        let mut events = Vec::new();

        for unit in "\x1b[<35;10;5M".encode_utf16() {
            events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
        }
        events.extend(converter.flush());

        assert_eq!(
            events,
            vec![Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: 9,
                row: 4,
                modifiers: KeyModifiers::NONE,
            })]
        );
    }

    #[test]
    fn mouse_capture_enable_sequence_uses_button_drag_and_sgr_modes() {
        let enable = TERMINAL_MOUSE_CAPTURE_ENABLE_SEQUENCE;

        assert!(enable.contains("\x1b[?1000h"));
        assert!(enable.contains("\x1b[?1002h"));
        assert!(enable.contains("\x1b[?1006h"));
        assert!(!enable.contains("\x1b[?1003h"));
        assert!(!enable.contains("\x1b[?1015h"));
    }

    #[test]
    fn mouse_capture_disable_sequence_clears_known_mouse_modes() {
        let disable = TERMINAL_MOUSE_CAPTURE_DISABLE_SEQUENCE;

        assert!(disable.contains("\x1b[?1006l"));
        assert!(disable.contains("\x1b[?1015l"));
        assert!(disable.contains("\x1b[?1003l"));
        assert!(disable.contains("\x1b[?1002l"));
        assert!(disable.contains("\x1b[?1000l"));
    }

    #[test]
    fn keyboard_enhancement_ansi_sequences_push_and_pop() {
        use crossterm::Command;

        let mut push = String::new();
        PushKeyboardEnhancementFlags(keyboard_enhancement_flags())
            .write_ansi(&mut push)
            .unwrap();
        assert_eq!(push, "\x1b[>1u");

        let mut pop = String::new();
        PopKeyboardEnhancementFlags.write_ansi(&mut pop).unwrap();
        assert_eq!(pop, "\x1b[<1u");
    }

    #[test]
    fn event_loop_waker_wakes_immediately_and_guard_unregisters() {
        let waker = EventLoopWaker::new().unwrap();
        assert!(!waker.wait_for_wake_test(Duration::ZERO));

        let guard = register_event_loop_waker(waker.clone());
        let trigger = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(5));
            wake_active_event_loop();
        });
        let started = Instant::now();
        assert!(waker.wait_for_wake_test(Duration::from_secs(2)));
        assert!(started.elapsed() < Duration::from_secs(1));
        trigger.join().unwrap();

        // Dropping the guard unregisters the waker so later wakes are a no-op.
        drop(guard);
        wake_active_event_loop();
        assert!(!waker.wait_for_wake_test(Duration::ZERO));
    }
}
