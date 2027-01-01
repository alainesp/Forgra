# Profiling TUI Latency

## Checking for UI-thread I/O

The [repaint and typing rule](tui.md#disk-free-repainting-and-typing) applies to every pane, dialog and view, from frame preparation and layout through animation, resize and recovery. Ordinary typing includes helpers called while editing and the frame that follows. Check for indirect reads and writes, metadata and existence probes, directory walks, canonicalization, persistence and disk-backed Git. A fast cache validation against disk still violates the rule.

Require focused regression coverage whenever changing these paths. Start with the existing [Dashboard test](../src/tui/tests/dashboard.rs).

```sh
cargo nextest run --lib ordinary_character_input_and_dashboard_redraw_do_not_cross_projection_loaders
```

1. Prepare fixtures before entering the guard. Include real artifact references, other visible panes and an empty cache. Exercise a warm cache and invalidation too.
2. Hold the value returned by `guarded_fs::forbid_io()` on the UI thread through key processing, frame preparation and drawing. Drop it before fixture cleanup. Check projection load counters separately. The Dashboard test covers streaming tasks, a character, redraw, state capture and a prepared waiting question. For title rendering, seed a recorded Plan or Git artifact so the test reaches the file-backed title branch. It cannot establish coverage of other surfaces or data-dependent branches.
3. Hold a worker response back and verify input and drawing still complete with cached data or a loading state. Release it and verify publication requests a repaint. Test explicit disk actions and worker failures outside the guarded scope. Preserve durable acknowledgments and recovery across shutdown.

With `cfg(test)`, the [TUI filesystem alias](../src/tui/mod.rs) uses [guarded_fs](../src/tui/guarded_fs.rs). Its thread-local flag makes `check()` panic until guard drop. It wraps `read`, `read_to_string`, `read_dir`, `metadata`, `symlink_metadata`, `canonicalize`, `create_dir_all` and `write`. Explicit checks also cover image-history `guarded_fs::check()` call sites (`src/tui/image_history.rs`, `src/tui/image_history/display.rs`), selected artifact JSON reads, atomic persistence, store discovery, launch manifest reads, output file probes and Git command construction.

For [task output](../src/tui/tasks.rs), install the runtime channel (`runtime_tx`) as the event loop does. Exercise entry loading, live output, saved transcript tabs, preview and replay, folder and Copy availability, and Continue on an earlier Ask execution. Without a channel, synchronous fallbacks can check paths, compute signatures or read files. A failure in that setup alone does not demonstrate production repaint I/O. Trace explicit clicks separately from rendering the controls.

Other re-exports such as `File::open`, direct standard library calls, path methods such as `is_file()`, third-party code and OS calls can bypass the guard. Workers have independent thread state. Review the call chain, instrument uncovered boundaries in future fixes and check for waits on channels, locks or worker joins. The guard cannot detect a wait for another thread's disk access.

## Explorer redraw trace

To investigate Explorer movement during running task animations, launch the TUI with `FORGRA_TRACE_EXPLORER=1`:

```powershell
$env:FORGRA_TRACE_EXPLORER = "1"
cargo run --bin forgra -- tui
```

Diagnostics are off by default and the variable is read at launch. While enabled, rendering records evidence in memory without doing filesystem I/O. When the owning TUI exits and the terminal has been restored, it atomically writes `.forgra/explorer-trace.json` in the workspace state root. Passive TUIs do not overwrite the owner's report. A write failure is reported after terminal restoration, and the normal exit returns an error when no earlier failure already exists.

The report deliberately contains only numeric counters, coordinates, timestamps, and fixed field labels. It excludes filenames, paths, prompts, transcript content, and raw terminal output. It retains the latest 256 frames and latest 128 position-change events; total `redraw_count` and `position_change_count` still cover the whole session. Each frame records its redraw number, `relative_timestamp_ms`, `animation_frame` (0-3), outer and inner `panel_geometry`, and the visible Explorer `rows` with their row index, screen row, depth, selection flag, and `marker_column`, `icon_column`, and `filename_column`. Each position-change entry records its redraw number, relative timestamp, target (`panel` or `row`), an optional `row`, field, and old/new values in the `from`/`to` fields.

Interpretation:

- Unchanged panel geometry and unchanged marker, icon, and filename columns with `position_change_count` zero across all four animation frames mean Forgra's layout and incremental cell diff stayed stationary. If Explorer still moves on screen, focus on the terminal's glyph-width handling, font fallback, or terminal build and include those details with the report.
- A nonzero change event identifies the redraw and relative timestamp where a panel or row coordinate changed. Changes at a resize or icon-mode switch are expected; changes during unchanged content and a running animation point to Forgra layout or refresh invalidation.
- Compare `animation_frame` values in retained frames with any reported movement. Seeing all four animation frames without coordinate changes isolates the animation from Explorer geometry.

## Optional Windows tracing

Use Windows Performance Recorder (WPR) and Windows Performance Analyzer (WPA) to investigate Forgra TUI latency. Record an optimized `forgra tui` process with the real workload reproduced in `/terminal`; inspect the system timeline before adding instrumentation.

WPR captures CPU sampling, scheduling, context switches, disk/file I/O, child processes, and kernel waits in one ETW trace. WPA provides the matching process/thread/stack analysis. `cargo flamegraph` is useful later for a CPU-only view, but it lacks the system context commonly needed for render, PTY, transcript, scheduler, and I/O stalls.

References: [WPR](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-recorder), [WPA](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-analyzer), [Windows Performance Toolkit](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/), and the [Rust Performance Book](https://nnethercote.github.io/perf-book/profiling.html).

In WPA, select the interval containing the stall and group file events by process, thread and stack. Identify the terminal event loop by its draw and input frames. Check file opens, metadata queries, directory enumeration and writes. Correlate Git process starts with the creating thread. Report projection workers and the workspace writer separately.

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

The [Windows helper](../src/bin/profiler_tool.rs) defaults to the current repository and the `GeneralProfile.light` and `CPU.light` profiles. Reproduce the lag in the Windows Terminal window it opens, exit the TUI, then press Enter in the helper window to stop recording. For a running TUI, pass `--no-launch-tui --skip-build`. Use `--forgra-bin <PATH>` for an existing executable. Additional flags include `--repo <DIR>`, `--no-elevate`, and `--description <DESCRIPTION>`.

Test mode runs `cargo nextest run` with the forwarded arguments, including test build time. To profile one scenario, pass a focused filter. Follow [scheduled Tests guidance](../AGENTS.md#validation) during workflow implementation.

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
