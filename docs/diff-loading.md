# Windows diff loading measurements

Median time to the first readable frame fell from 2173.5 to 253.5 ms for staged files (88.3%) and from 1916.5 to 287.5 ms for unstaged files (85.0%). These are pooled medians of 80 fresh openings per status per version. Every fixture improved by at least 30% on that measure.

Full highlighting took a median of 1626.5 ms staged and 1663 ms unstaged in the new viewer. The sparse 1024 KiB unstaged case regressed from 2889 to 4485.5 ms for full highlighting, although the first frame appeared in 298.5 ms. The runs shared a machine with variable load, so these measurements do not isolate the cause.

## Method

The Windows x64 release test binaries ran side by side with Git trace2 event logging enabled. The baseline used the original loader and renderer with the same timing test added. Trace2 recorded four Git commands per unstaged opening and eight per staged opening before the change, and two per opening for both afterward. Counts exclude fixture and app setup.

Run `cargo test --release --features tui-harness-tests --lib git_diff_release_timings -- --ignored --nocapture`. The ignored harness lives in [`src/tui/tests/git_diff.rs`](../src/tui/tests/git_diff.rs). It opens fresh tabs from Git change entries in a 140 by 40 Ratatui test backend and polls for results at 1 ms intervals. Times include the frame draw but exclude app setup, physical terminal output and the production event loop. The generated Rust files change one numeric literal every 113 lines (every 53 at 4 KiB) or on alternate lines for rewrites.

Times below are milliseconds from opening the tab. Cold is the first opening of each fixture, with no OS cache flush. Only the first row starts a fresh process. Each median uses ten further openings. The baseline first frame was already highlighted. Plain and full refer to the new viewer's first readable and fully highlighted frames.

| KiB | Edit | Status | Cold baseline | Cold plain | Cold full | Median baseline | Median plain | Median full |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | Sparse | Unstaged | 394 | 172 | 194 | 271 | 130.5 | 146.5 |
| 4 | Sparse | Staged | 527 | 129 | 140 | 525 | 130 | 143 |
| 4 | Rewrite | Unstaged | 276 | 130 | 145 | 272.5 | 132 | 145 |
| 4 | Rewrite | Staged | 932 | 131 | 146 | 906 | 224.5 | 243.5 |
| 128 | Sparse | Unstaged | 1025 | 245 | 776 | 1002 | 227 | 775 |
| 128 | Sparse | Staged | 1384 | 235 | 771 | 1450.5 | 232 | 780.5 |
| 128 | Rewrite | Unstaged | 1151 | 321 | 912 | 1149.5 | 326 | 921.5 |
| 128 | Rewrite | Staged | 1612 | 342 | 977 | 1562.5 | 308.5 | 902.5 |
| 512 | Sparse | Unstaged | 2703 | 290 | 2416 | 2716.5 | 259 | 2459.5 |
| 512 | Sparse | Staged | 3010 | 243 | 2384 | 3021.5 | 261 | 2415 |
| 512 | Rewrite | Unstaged | 3584 | 936 | 3312 | 3616.5 | 947.5 | 3281 |
| 512 | Rewrite | Staged | 4063 | 932 | 3286 | 4046 | 944 | 3337 |
| 1024 | Sparse | Unstaged | 4767 | 323 | 4632 | 2889 | 298.5 | 4485.5 |
| 1024 | Sparse | Staged | 3193 | 159 | 2726 | 3145.5 | 158 | 2708 |
| 1024 | Rewrite | Unstaged | 4560 | 1571 | 4402 | 4532.5 | 1554 | 4372 |
| 1024 | Rewrite | Staged | 4826 | 1586 | 4375 | 4768 | 1559 | 4343.5 |
