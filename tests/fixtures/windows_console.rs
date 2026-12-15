use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

// The standalone fake harness is built with rustc and no crate dependencies.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut std::ffi::c_void;
    fn GetConsoleProcessList(ids: *mut u32, count: u32) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindowVisible(window: *mut std::ffi::c_void) -> i32;
}

pub fn record_console(record: &Path, role: &str) {
    let mut ids = [0; 32];
    // SAFETY: the buffer holds the supplied count of DWORDs. The window
    // handle is borrowed from the calling process's console.
    let (count, visible) = unsafe {
        let window = GetConsoleWindow();
        (
            GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) as usize,
            !window.is_null() && IsWindowVisible(window) != 0,
        )
    };
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(record.with_extension("console"))
        .unwrap();
    writeln!(log, r#"["{role}",{visible},{:?}]"#, &ids[..count]).unwrap();
}
