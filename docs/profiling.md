# Profiling TUI Latency

Use Windows Performance Recorder (WPR) and Windows Performance Analyzer (WPA) first for Forgra TUI latency. Record an optimized `forgra tui` process with the real workload reproduced in `/terminal`; inspect the system timeline before adding instrumentation.

WPR captures CPU sampling, scheduling, context switches, disk/file I/O, child processes, and kernel waits in one ETW trace. WPA provides the matching process/thread/stack analysis. `cargo flamegraph` is useful later for a CPU-only view, but it lacks the system context commonly needed for render, PTY, transcript, scheduler, and I/O stalls.

References: [WPR](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-recorder), [WPA](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-analyzer), [Windows Performance Toolkit](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/), and the [Rust Performance Book](https://nnethercote.github.io/perf-book/profiling.html).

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

Test mode runs `cargo nextest run` with the forwarded arguments, including test build time. To profile gated scenarios, include `--test-arg=--features --test-arg=full-test-suite` and a focused filter. Follow [scheduled Checks guidance](../AGENTS.md#validation) during workflow implementation.

If needed, use `--no-export`, `--wpr-profile <PROFILE>`, or `--profile-dir <DIR>`. The helper requests UAC elevation when required, saves the trace even when the profiled test command fails, and reports the workload failure afterward. TUI traces use `.forgra/profiles/tui-latency-*.etl`; test traces use `test-profile-*.etl`.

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
