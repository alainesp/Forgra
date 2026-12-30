use std::{env, ffi::OsString, path::Path};

#[allow(dead_code)]
mod temp_dir;
#[allow(dead_code)]
pub use temp_dir::TestTempDir;

#[allow(dead_code)]
static FAKE_HARNESS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fake-harness.exe"));

#[allow(dead_code)]
pub fn install(bin: &Path, names: &[&str]) -> OsString {
    for name in names {
        let executable = bin.join(format!("{name}{}", env::consts::EXE_SUFFIX));
        std::fs::write(&executable, FAKE_HARNESS).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let path = env::var_os("PATH").unwrap_or_default();
    env::join_paths(std::iter::once(bin.to_owned()).chain(env::split_paths(&path))).unwrap()
}
