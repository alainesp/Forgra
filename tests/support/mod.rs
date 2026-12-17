use std::{env, ffi::OsString, path::Path};

pub fn install(bin: &Path, names: &[&str]) -> OsString {
    for name in names {
        std::fs::copy(
            env!("CARGO_BIN_EXE_fake_harness"),
            bin.join(format!("{name}{}", env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let path = env::var_os("PATH").unwrap_or_default();
    env::join_paths(std::iter::once(bin.to_owned()).chain(env::split_paths(&path))).unwrap()
}
