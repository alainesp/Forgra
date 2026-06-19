#![cfg(coverage)]

use std::process::Command;

use assert_cmd::cargo::cargo_bin;
use assert_cmd::prelude::*;
use tempfile::tempdir;

#[test]
fn tui_status_probe_full_suite_passes_under_coverage() {
    let out_dir = tempdir().expect("probe output directory");
    let mut command = Command::cargo_bin("tui_status_probe").expect("tui_status_probe binary");
    command
        .arg("--all")
        .arg("--timeout")
        .arg("300")
        .arg("--out-dir")
        .arg(out_dir.path())
        .arg("--forgra-bin")
        .arg(cargo_bin("forgra"));
    command.env("FORGRA_TUI_PROBE_SKIP_FULL_CARGO_TEST", "1");
    command.env("FORGRA_TUI_PROBE_COVERAGE_MODE", "1");
    command.assert().success();
}
