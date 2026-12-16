# Profiling TUI Latency

## Checking for UI-thread I/O

The [repaint and typing rule](tui.md#disk-free-repainting-and-typing) applies to every pane, dialog and view, from frame preparation and layout through animation, resize and recovery. Ordinary typing includes helpers called while editing and the frame that follows. Check for indirect reads and writes, metadata and existence probes, directory walks, canonicalization, persistence and disk-backed Git. A fast cache validation against disk still violates the rule.

Require focused regression coverage whenever changing these paths. Start with the existing [Dashboard test](../src/tui/tests.rs).

```sh
cargo nextest run --features tui-harness-tests --lib ordinary_character_input_and_dashboard_redraw_do_not_cross_projection_loaders
```

1. Prepare fixtures before entering the guard. Include real artifact references, other visible panes and an empty cache. Exercise a warm cache and invalidation too.
2. Hold the value returned by `guarded_fs::forbid_io()` on the UI thread through key processing, frame preparation and drawing. Drop it before fixture cleanup. Check projection load counters separately. The Dashboard test covers streaming tasks, a character, redraw, state capture and a prepared waiting question. For title rendering, seed a recorded Plan or Git artifact so the test reaches the file-backed title branch. It cannot establish coverage of other surfaces or data-dependent branches.
3. Hold a worker response back and verify input and drawing still complete with cached data or a loading state. Release it and verify publication requests a repaint. Test explicit disk actions and worker failures outside the guarded scope. Preserve durable acknowledgments and recovery across shutdown.

With `cfg(all(test, feature = "tui-harness-tests"))`, the [TUI filesystem alias](../src/tui/mod.rs) uses [guarded_fs](../src/tui/guarded_fs.rs). Its thread-local flag makes `check()` panic until guard drop. It wraps `read`, `read_to_string`, `read_dir`, `metadata`, `symlink_metadata`, `canonicalize`, `create_dir_all` and `write`. Explicit checks also cover selected artifact JSON reads, atomic persistence, store discovery, launch manifest reads, output file probes and Git command construction.

Other re-exports such as `File::open`, direct standard library calls, path methods such as `is_file()`, third-party code and OS calls can bypass the guard. Workers have independent thread state. Review the call chain, instrument uncovered boundaries in future fixes and check for waits on channels, locks or worker joins. The guard cannot detect a wait for another thread's disk access.

## Optional Windows tracing

Use Windows Performance Recorder (WPR) and Windows Performance Analyzer (WPA) to investigate Forgra TUI latency. Record an optimized `forgra tui` process with the real workload reproduced in `/terminal`; inspect the system timeline before adding instrumentation.

WPR captures CPU sampling, scheduling, context switches, disk/file I/O, child processes, and kernel waits in one ETW trace. WPA provides the matching process/thread/stack analysis. `cargo flamegraph` is useful later for a CPU-only view, but it lacks the system context commonly needed for render, PTY, transcript, scheduler, and I/O stalls.

References: [WPR](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-recorder), [WPA](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-analyzer), [Windows Performance Toolkit](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/), and the [Rust Performance Book](https://nnethercote.github.io/perf-book/profiling.html).

## Four-workflow composer probe

Use a release build on a machine that allows four active tasks. The probe creates a disposable fixture and starts four fake Codex plan turns. Each emits a reasoning delta every 30 ms. The probe sends 100 ASCII keys one at a time and waits for the growing string in the PTY screen before sending the next key. It records microseconds in injection order in `latency-us.json` and prints nearest-rank p50, p95 and maximum. The target is p95 at or below 50,000 microseconds. PTY visibility includes parser and polling delay and excludes physical monitor presentation.

```powershell
$env:CARGO_PROFILE_RELEASE_DEBUG = "line-tables-only"
cargo build --release --bin forgra --bin tui_status_probe
$env:FORGRA_PROBE_LATENCY = "1"
try {
    $out = ".forgra/profiles/keys-$(Get-Date -Format yyyyMMdd-HHmmss)"
    target/release/tui_status_probe.exe --forgra-bin target/release/forgra.exe --out-dir $out
} finally {
    Remove-Item Env:FORGRA_PROBE_LATENCY
}
```

For a comparison, pass the original release executable to the same probe in a separate output directory. Use an elevated WPR session with GeneralProfile, CPU and FileIO enabled. In WPA, select the injection interval and group file events by process, thread and stack. Identify the terminal event loop by its draw and input frames. Check file opens, metadata queries, directory enumeration and writes, and correlate Git process starts with the creating thread. Report projection workers and the workspace writer separately. A latency result alone cannot verify the I/O requirement.

### Windows measurement on 2026-12-16

The comparison uses the unchanged parent from `git archive 77fe743` and the modified worktree. Both builds use line-table debug information and the same release probe at 180 columns by 48 rows. Each run injected 100 keys with Dashboard visible and four streams. The directory names identify the raw samples under `.forgra/profiles/`.

| Build | p50 (ms) | p95 (ms) | Maximum (ms) |
| --- | ---: | ---: | ---: |
| Parent 77fe743 (`before77match`) | 15.796 | 17.607 | 488.868 |
| Modified (`after77`) | 15.885 | 21.815 | 33.261 |

Both builds met the 50 ms p95 target. The modified run had a higher p95 and a lower maximum. One paired run cannot establish how often long stalls occur.

Windows rejected WPR startup with error `0xc5585011` while enabling the profiling policy for GeneralProfile, CPU and FileIO. No ETW trace was available to attribute individual stalls or verify zero UI-thread I/O by call stack. The thread-local regression guards cover the TUI filesystem wrappers, artifact JSON reads and atomic writes, manifest reads, store discovery and Git command creation. They cannot detect every direct operating system or library call.

## Capture helper

The `profiler_tool` binary handles elevation, a release build with line-table debug information, WPR start/stop, trace naming under `.forgra/profiles/`, optional export, and optional WPA launch.

```powershell
# Launch the manual TUI workload capture.
cargo run --bin profiler_tool --

# Open WPA after capture.
cargo run --bin profiler_tool -- --open-wpa

# Profile the default nextest suite.
cargo run --bin profiler_tool -- --profile-tests

# Forward repeated nextest arguments.
cargo run --bin profiler_tool -- --profile-tests --test-arg output_buffer --test-arg=--no-capture
```

The [Windows helper](../src/bin/profiler_tool.rs) defaults to the current repository and the `GeneralProfile.light` and `CPU.light` profiles. Reproduce the lag in the Windows Terminal window it opens, exit the TUI, then press Enter in the helper window to stop recording. For a running TUI, pass `--no-launch-tui --skip-build`. Use `--forgra-bin <PATH>` for an existing executable.

Test mode runs `cargo nextest run` with the forwarded arguments, including test build time. To profile gated scenarios, include `--test-arg=--features --test-arg=full-test-suite` and a focused filter. Follow [scheduled Tests guidance](../AGENTS.md#validation) during workflow implementation.

If needed, use `--no-export`, `--wpr-profile <PROFILE>`, or `--profile-dir <DIR>`. Explicit profiles replace the defaults. For file attribution, check `wpr -profiles` and request `--wpr-profile GeneralProfile --wpr-profile CPU --wpr-profile FileIO` when available. The helper requests UAC elevation when required, saves the trace even when the profiled test command fails, and reports the workload failure afterward. TUI traces use `.forgra/profiles/tui-latency-*.etl`; test traces use `test-profile-*.etl`.

## Manual recipe

Use this path to debug WPR itself, preserve an unusual launch environment, or capture a process the helper cannot start.

```powershell
wpr -profiles

$env:CARGO_PROFILE_RELEASE_DEBUG = "line-tables-only"
cargo build --release --bin forgra

New-Item -ItemType Directory -Force .forgra\profiles | Out-Null
wpr -start GeneralProfile.light -start CPU.light -filemode

.\target\release\forgra.exe tui
```

The equivalent non-PowerShell build setting is:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release --bin forgra
```

Inside the TUI, reproduce a high-output process workload such as:

```text
/terminal 1..6000 | ForEach-Object { "line $_" }
```

or:

```text
/terminal for i in $(seq 1 6000); do echo line $i; done
```

After reproducing the lag, exit the TUI and save the trace:

```powershell
wpr -stop .\.forgra\profiles\tui-latency.etl "Forgra TUI latency during high-output terminal workload"
```

Open the ETL in WPA. Keep traces under `.forgra/profiles/` and do not commit them.

## WPA analysis

Filter to `forgra.exe` and the visible lag interval, then inspect:

- CPU Usage (Sampled) for hot Forgra-owned stacks;
- per-thread activity for main-thread stalls versus worker work;
- context switches, wait reasons, and ready-thread delays when CPU is not saturated;
- Disk Usage and File I/O for transcripts, repository scans, and runtime state writes; and
- child-process activity when shell, harness, or PTY output dominates.

Record the workload command, lag interval, hot thread/stack, Windows build, terminal app, WPR profiles, build command, trace path, and relevant `.forgra/terminal/` transcript in the issue or handoff.

## Escalation

If recording fails for ETW permission or missing-toolkit reasons, install or repair Windows Performance Toolkit and retry. Use `wpr -cancel` to discard an active recording that should not be saved.

Consider `tokio-console` only after the external trace points to async scheduling/resource stalls and dev-only `tokio_unstable` instrumentation is acceptable. See [console-subscriber](https://docs.rs/console-subscriber/latest/console_subscriber/).

After identifying a likely path, use `cargo run --bin tui_status_probe -- --all --timeout 300` as a repeatability check. The probe is not the first profiling target because it exercises deterministic fake workloads rather than the manually observed stall.
