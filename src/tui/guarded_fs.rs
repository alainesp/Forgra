//! Test-only tripwire for synchronous I/O on the UI thread. Workers are independent.
pub(crate) use std::fs::*;
use std::{cell::Cell, path::Path};

thread_local! {
    static GUARDED: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct Guard;

pub(super) fn forbid_io() -> Guard {
    assert!(!GUARDED.replace(true));
    Guard
}

impl Drop for Guard {
    fn drop(&mut self) {
        GUARDED.set(false);
    }
}

#[track_caller]
pub(crate) fn check() {
    assert!(!GUARDED.get(), "synchronous I/O during UI processing");
}

macro_rules! guarded {
    ($name:ident, $result:ty) => {
        #[track_caller]
        pub(crate) fn $name(path: impl AsRef<Path>) -> std::io::Result<$result> {
            check();
            std::fs::$name(path)
        }
    };
}

guarded!(read, Vec<u8>);
guarded!(read_to_string, String);
guarded!(read_dir, ReadDir);
guarded!(metadata, Metadata);
guarded!(symlink_metadata, Metadata);
guarded!(canonicalize, std::path::PathBuf);
guarded!(create_dir_all, ());

#[track_caller]
pub(crate) fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    check();
    std::fs::write(path, contents)
}
