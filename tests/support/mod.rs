use std::{env, ffi::OsString, path::Path};

#[allow(dead_code)]
mod temp_dir;
#[allow(dead_code)]
pub use temp_dir::{TestTempDir, git_ceiling_directories_value, link_fake_harness};

#[allow(dead_code)]
static FAKE_HARNESS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fake-harness.exe"));

#[allow(dead_code)]
pub fn install(bin: &Path, names: &[&str]) -> OsString {
    for name in names {
        link_fake_harness(bin, name, FAKE_HARNESS).unwrap();
    }
    let path = env::var_os("PATH").unwrap_or_default();
    env::join_paths(std::iter::once(bin.to_owned()).chain(env::split_paths(&path))).unwrap()
}
