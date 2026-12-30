// Embed the fixtures so archived test binaries can run on a different machine.
pub static FAKE_HARNESS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fake-harness.exe"));
pub static GIT_SEED: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/git-seed.rs"));
pub static TUI_GIT_SEED: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/tui-git-seed.rs"));
