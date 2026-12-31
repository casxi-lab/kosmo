# Performance counters and frame-time measurement

kosmo tracks interactive rendering and layout work through two complementary
mechanisms:

1. **Deterministic work-count gates** in CI: exact integer counters compiled
   behind the opt-in `call-probes` feature (`framework/` and `desktop/`),
   pinned by sixteen `.count` goldens (`desktop/calc/tests/golden/*.count`),
   checked against pre-measurement upper-bound formulas, and guarded by
   counterexample tests.
2. **Fixed-host frame-time measurements**: wall-clock millisecond timings
   collected from the standalone release example
   `desktop/calc/examples/frame_times.rs`, which runs the same eight plain-text
   scenarios with default features (no `call-probes` and no `test-hooks`).
   Hosted runners differ in speed (see
   [the time budget](../../../CONTRIBUTING.md#the-time-budget)), so wall-clock
   timings are recorded on fixed hardware rather than gated in CI.

## Work-count counters and gates

The work-count suite exercises eight plain-text scripts under
`desktop/calc/tests/scripts/work-counts/` at two window sizes (`480x200` and
`2400x1080`) through the shared headless driver in
`desktop/calc/tests/work_scripts/mod.rs`. Each `.count` golden records 17
keys: 9 incremental deltas across the script's `measure` section and 8
end-of-measure store readings.

### Counter mapping

Every incremental counter is gated behind `call-probes` and compiles away in
default builds (see [call probes](../../../CONTRIBUTING.md#call-probes)). The
8 end-of-measure store readings come from `Shell::readings()`, which is always
compiled (see [what is kept between
rounds](runtime.md#what-is-kept-between-rounds)).

| `.count` key(s) | Reading entry point | Crate / source | Feature |
| --- | --- | --- | --- |
| `rects`, `commands`, `pixels` | `Shell::render_work()` (per-surface: `Shell::surface_render_work(surface)`) | `kosmo-ui` (`framework/ui/src/shell.rs`) | `call-probes` |
| `glyphs_filled`, `glyphs_evicted` | `Shell::glyph_counts()` | `kosmo-ui` (`framework/ui/src/shell.rs`) | `call-probes` |
| `layout_visits` | `Runtime::layout_visits()` | `kosmo-ui` (`framework/ui/src/round.rs`) | `call-probes` |
| `math_laid_out` | `Runtime::leaf_parts()` (fed via `MeasureContext::count_parts` from `MathBoxes::work().laid_out` and `Fitted::laid_out()`) | `kosmo-ui` (`framework/ui/src/round.rs`), `kosmo-math-layout` (`framework/math-layout/src/boxes.rs`, `break_lines.rs`), `kosmo-math-controls` | `call-probes` |
| `text_shaped`, `text_broken` | `Shell::layout_counts()` (forwards `FontSet::layout_counts()`) | `kosmo-ui` (`framework/ui/src/shell.rs`), `kosmo-text` (`framework/text/src/layout.rs`) | `call-probes` |
| `store_glyphs_entries`, `store_glyphs_bytes`, `store_layouts_entries`, `store_layouts_bytes`, `store_history_entries`, `store_history_bytes`, `store_undo_entries`, `store_undo_bytes` | `Shell::readings()` (`StoreClass::{Glyphs, Layouts, History, Undo}`) | `kosmo-ui` (`framework/ui/src/shell.rs`) | Always compiled (`store_layouts_bytes` includes `MathWork` under `call-probes`) |

Under `call-probes`, `Runtime::set_skip_leaf_reuse(bool)`
(`framework/ui/src/round.rs`, default `false`) also lets counterexample tests
disable measured-leaf reuse to confirm that both the upper-bound formulas and
the `.count` goldens reject full-tree relayout regressions.

### Scenarios and verification commands

The eight scenarios in `desktop/calc/tests/scripts/work-counts/` cover:

1. `01-input-key.script`: single key press in a one-line input (`1` to `12`).
2. `02-denominator-char.script`: typing a digit in the denominator of
   `sqrt(x+1)/2`.
3. `03-nested-64.script`: typing a digit in the innermost denominator of 64
   nested `1/` fractions.
4. `04-piecewise-cell.script`: editing the value slot of
   `piecewise(x>0, x+1, 1/2)`.
5. `05-history-scroll.script`: scrolling a 32-entry history list down by one
   16 px step via the context menu.
6. `06-result-appears.script`: result `5/6` appearing in both `ResultView`
   and `HistoryEntry #1` for `1/2+1/3`.
7. `07-palette-caret-blink.script`: one caret blink in the open command
   palette query input.
8. `08-font-tier-cycle.script`: 20 full 4-tier font-size cycles (80
   `CYCLE_FONT_TIER` dispatches) with all four store classes populated.

Run the work-count gates, both halves of the unconditional `call-probes`-toggle
digest check (default features and with `call-probes`), and the full golden
verifier from the repository root with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes --test work_counts
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --test palette
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes --test palette
cargo xtask golden --verify
```

Counter and layout-visit integration tests in the framework run with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --features call-probes --test layout_visits
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-layout --features call-probes --test math_relayout
```

## Frame-time measurement (`frame_times`)

`desktop/calc/examples/frame_times.rs` compiles with default features of
`kosmo-calc` (neither `call-probes` nor `test-hooks`), loads the same eight
scripts via `desktop/calc/tests/work_scripts/mod.rs`, and emits
machine-readable TSV rows with eight metrics per `(scenario, size)`:

### Metric step matrix

The table below shows which pipeline steps fall inside the timed interval of
each metric:

| Metric | Layout & state | `fonts.prepare` | `rasterizer.render` | `RenderTarget::convert_into` | `present` |
| --- | --- | --- | --- | --- | --- |
| `cold_frame` | No | Yes (cold cache) | Yes (whole) | Yes (whole) | No |
| `raster_full` | No | No (pre-seeded) | Yes (whole) | No | No |
| `raster_cutout` | No | No (pre-seeded) | Yes (`damage_rects`) | No | No |
| `convert_full` | No | No | No (pre-rendered) | Yes (whole) | No |
| `convert_cutout` | No | No | No (pre-rendered) | Yes (`damage_rects`) | No |
| `frame_full` | No | No (pre-seeded) | Yes (whole) | Yes (whole) | No |
| `frame_cutout` | No | No (pre-seeded) | Yes (`damage_rects`) | Yes (`damage_rects`) | No |
| `e2e_measured` | Yes | Yes (mostly cached; new glyphs are filled, and scenario 08 clears cache per switch) | Yes (`damage_rects`) | Yes (`damage_rects`) | Yes (`HeadlessBackend::present`, includes whole-surface buffer clone) |

### Metric scopes and sample counts

| Metric | Setup & warm-up outside clock | `frame_scope` | Default `n` |
| --- | --- | --- | --- |
| `cold_frame` | Fresh `FontSet`, `VelloRasterizer`, `RenderTarget`, and destination buffer built anew for each sample before clock starts | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `raster_full` | One full-surface seed render per captured frame + 3 warm-up renders | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `raster_cutout` | One full-surface seed render per captured frame + 3 warm-up renders | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `convert_full` | Pre-rendered source `RenderTarget` per captured frame + 3 warm-up conversions (`Xrgb8888` on `main`, `Rgba8Premul` on `palette`) | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `convert_cutout` | Pre-rendered source `RenderTarget` per captured frame + 3 warm-up conversions | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `frame_full` | One full-surface seed render + conversion per captured frame + 3 combined warm-ups; directly measures combined `render + convert_into` percentiles without summing separate medians | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `frame_cutout` | One full-surface seed render + conversion per captured frame + 3 combined warm-ups; directly measures combined partial `render + convert_into` percentiles | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `e2e_measured` | Script warmup section unmeasured; no warm-up samples | `full_segment` to quiescence (scenarios 01..07); `per_switch` across all switches of `cycle-font-tiers` (scenario 08) | `30` (scenarios 01..07); `80` for 20 cycles (scenario 08, ignores `--e2e-samples`) |

Notes on reading the table:

- Percentiles (`p50_ms`, `p95_ms`, `max_ms`) use nearest-rank indexing over
  sorted integer nanosecond samples formatted to 1 ns (6 decimal places of a
  millisecond, exact integer arithmetic without truncation; actual clock
  granularity depends on the host, about 42 ns on Apple Silicon).
- The `surface` column names both surface role and pixel dimensions
  (`main@WxH` for scenarios 01..06 and 08; `palette@WxH` for scenario 07), and
  the `format` column names the surface's live target `PixelFormat`
  (`Xrgb8888` for `main`; `Rgba8Premul` for `palette`).
- `measured_frames` reports how many frames the measured segment presented in
  total; raster and conversion metrics time the captured first frame
  (`first_frame`, or the first 4 font-tier frames for scenario 08), while
  `e2e_measured` covers the entire measured segment to quiescence (or each
  individual switch in scenario 08).
- In scenario 08 (`font-tier-cycle`), every font-tier change redraws the
  entire surface (`damage_pixels == surface_pixels`), so `raster_cutout`,
  `convert_cutout`, and `frame_cutout` measure the same full-surface area as
  their `*_full` counterparts by construction.
- The output header records `format_version=1`, `profile=release|debug`,
  `features=default|...`, `os`, `arch`, and active sample counts. Debug builds
  refuse to run unless `--allow-debug` is passed, and builds with `call-probes`
  or `test-hooks` refuse to run unless `--allow-instrumented` is passed; any
  warning is printed on its own `# warning:` line.
- Passing an unsupported `--size` (outside `480x200` and `2400x1080`) or
  out-of-range `--scenario` exits with status 2.

### Build and run commands

Build the release binary once with default features, then execute the binary
directly so compilation never overlaps with timing:

```sh
cargo build --release --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --example frame_times
./desktop/target/release/examples/frame_times
```

Optional filters support targeted runs or external script directories:

```sh
./desktop/target/release/examples/frame_times --scenario 1 --size 480x200
./desktop/target/release/examples/frame_times --scripts-dir desktop/calc/tests/scripts/work-counts
```

## Limits

- **Headless buffer clone in `e2e_measured`**: `HeadlessBackend::present`
  clones the entire presented surface buffer on every presentation regardless
  of damage area (384,000 bytes at `480x200` and 10,368,000 bytes at
  `2400x1080` on `main`; 264,960 bytes at `360x184` and 374,400 bytes at
  `360x260` on `palette`, always equal to the presented surface's byte
  length). The display-server backend does not perform this snapshot copy
  outside `test-hooks`. Compare `e2e_measured` only within a single window
  size, and do not interpret the difference between `480x200` and `2400x1080`
  as product rendering overhead.
- **`cold_frame` boundary and first-use memory costs**: "cold" means an empty
  glyph cache and a newly constructed `VelloRasterizer`, `RenderTarget`, and
  destination pixel buffer, not a process cold start. Construction of those
  objects happens before the clock starts, and layout and platform presentation
  are outside the timed interval. However, `cold_frame` also includes first-use
  memory costs: `VelloRasterizer` allocates and zeroes its internal drawing
  buffer (4 bytes per surface pixel) during the first `render`, and the newly
  allocated `RenderTarget` and destination pixel buffers are first written
  inside the timed interval. These costs grow with surface area, so
  `cold_frame` minus `frame_full` is not the cost of filling the glyph cache
  alone.
- **Clock granularity**: 1 ns is the formatted precision, not the hardware
  clock step. Host monotonic clocks may tick more coarsely (about 42 ns on
  Apple Silicon), and each sample includes the cost of reading the clock. On
  sub-microsecond cells such as small `convert_cutout` rows (about 80-170 ns),
  a single clock tick can exceed 10% between sweeps without indicating host
  noise.
- **Separated and combined raster/conversion metrics**: `raster_full` and
  `raster_cutout` isolate `VelloRasterizer::render`, `convert_full` and
  `convert_cutout` isolate `RenderTarget::convert_into` (`Xrgb8888` on `main`,
  `Rgba8Premul` row copy on `palette`), and `frame_full` and `frame_cutout`
  time both steps together in one interval (so warm combined percentiles are
  measured directly rather than estimated by summing medians). None of these
  six includes `fonts.prepare`, layout, or platform presentation.
- **Scenario 08 (`font-tier-cycle`) mixed tiers and glyph cache**: the 30
  `cold_frame`, `raster_*`, `convert_*`, and `frame_*` samples cycle across all
  four font tiers (`8/8/7/7`), so `p95_ms` and `max_ms` primarily reflect the
  heaviest tier rather than single-frame jitter. In the application, each
  font-tier change clears the glyph cache, so per-switch glyph re-fill is
  included in `e2e_measured` (and from an empty cache in `cold_frame`), not in
  `raster_*`, `convert_*`, or `frame_*`.
- **Pre-sweep idle gate does not guard mid-sweep interference**: checking
  30 s continuous mean CPU idle >= 70% before launch guards only the 30 seconds
  before a sweep starts. Background host activity or scheduling shifts (such as
  P-core/E-core migration on Apple Silicon) can still occur during a sweep;
  that is why all sweeps are reported side by side without dropping or
  averaging anomalous runs.
- **No wall-clock CI gate**: hosted runners differ in speed (see
  [the time budget](../../../CONTRIBUTING.md#the-time-budget)), so CI gates
  deterministic `.count` work counts and records no wall-clock pass/fail
  threshold.

## Recorded fixed-host measurements

Fixed-host measurements follow this protocol:

1. Compile the `--release` binary once beforehand with default features and
   run only the compiled binary during timing.
2. Run on an idle AC-powered host with Low Power Mode off: before each sweep,
   verify zero active or queued heavy build slots and a 30-second continuous
   average CPU idle of at least 70% (`top -l` sampling; load average and
   host-wide `vm_stat` swap counts are recorded for context only). Run one
   unrecorded priming invocation (`--scenario 1 --size 480x200`) immediately
   before each sweep so clean executable pages evicted between waits are
   reloaded into memory. Wrap each timed sweep with `/usr/bin/time -l` (or
   host equivalent) and verify that the measurement process itself reports `0`
   swaps and at most `20` major `page faults` (at most ~0.5% of the ~4,000
   samples in a full sweep, unlikely to move `p50_ms` unless concentrated in
   one cell), and zero competing build slots after the sweep; discard and
   rerun any sweep that violates these checks (retaining the discarded output
   and reason, stopping after 3 discarded sweeps).
3. Run two full sweeps in succession to establish a host noise baseline; if
   any cell's `p50_ms` differs by more than 10% between the first two runs,
   run a third sweep and record all three runs side by side without dropping
   or averaging (on sub-0.5 us cells, a single clock tick can trigger the
   third sweep without indicating host noise). Fixed-host timings are
   descriptive reference numbers only and do not define pass/fail gates.

### Fixed host: Apple M2 Pro (macOS 26.5.2, arm64)

- **Host**: Apple M2 Pro (`arm64`), 16 GiB RAM, macOS 26.5.2 (`25F84`), `rustc 1.99.0 (b940084d7 2026-09-28)`.
- **Build**: `cargo build --release --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --example frame_times` (default features; `frame_times` binary `8,339,568` bytes, SHA-256 `ad626288daf891415cde7d2b5d5245e8e0f2e7ad36d53c127a377dfa6a44da97`).
- **Run conditions**: AC power, Low Power Mode off, 0 occupied / 0 queued build slots before and after every sweep, 30 s continuous mean CPU idle >= 70% before each sweep, one unrecorded priming invocation (`--scenario 1 --size 480x200`) immediately before each sweep, each sweep wrapped with `/usr/bin/time -l` (`swaps == 0`, `page_faults <= 20`), 0 discards in the recorded session (all 128 rows verified against all 16 `.count` goldens for `rects` and `pixels`). Host-wide context: macOS memory pressure level `2` (warn) with `5.1-5.3 GiB` host swap used before and after sweeps.
- **Earlier aborted session**: an earlier session that primed only once before Run 1 aborted after 3 consecutive Run 2 attempts exceeded the major `page_faults` cap (348 vs `<= 20`), exhausting the 3-discard limit; its readings are not included below. After changing only to prime immediately before each sweep while keeping both process-level caps unchanged, a fresh three-sweep session completed with 0 discards.
- **Noise baseline across sweeps**: comparing Run 1 and Run 2 across all 128 cells showed 21 cells differing in `p50_ms` by more than 10% (16 slower and 5 faster in Run 2), triggering Run 3 per rule 3. 17 of those 21 cells fall in three consecutive cases in sweep execution order (`nested-64-2400x1080`: 4 cells, `piecewise-cell-480x200`: 6 cells, `piecewise-cell-2400x1080`: 7 cells). Run 2 was slower in 15 of those 17 cells (peaking at 2.2x on `piecewise-cell-2400x1080` `frame_full`: `2.66` ms vs `1.21` ms in Run 1 and `1.23` ms in Run 3), which is consistent with transient host interference during that stretch despite `82.82%` pre-sweep idle; this is inferred from the timings, since nothing was sampled during a sweep. The remaining 4 cells are scattered across other cases. Run 1 and Run 3 also differ by more than 10% in 12 cells, and Run 2 and Run 3 in 17 (for example, `font-tier-cycle-2400x1080` `raster_full` took `0.77` ms in Run 3 vs `0.58` ms in Run 1 and `0.58` ms in Run 2), so no single sweep is a clean baseline. All three sweeps are reported side by side below without dropping Run 2 or averaging across sweeps; these readings are descriptive reference numbers only and do not set a wall-clock gate.

| Sweep | UTC window | Elapsed | Gap after post-sweep checks | Pre 30 s idle | Pre loadavg | Process `page_faults` / `swaps` | Peak RSS | Host `vm_stat` swapins (context) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| run1 | `2026-12-31T17:47:36Z..2026-12-31T17:47:40Z` | `4.297 s` | - | `83.01%` | `{ 1.76 3.02 6.63 }` | `18` / `0` | `85.6 MiB` | `690` |
| run2 | `2026-12-31T17:48:36Z..2026-12-31T17:48:41Z` | `4.581 s` | 47.0 s | `82.82%` | `{ 1.64 2.75 6.28 }` | `18` / `0` | `85.3 MiB` | `1025` |
| run3 | `2026-12-31T17:53:10Z..2026-12-31T17:53:15Z` | `4.193 s` | 260.8 s | `80.59%` | `{ 2.77 3.10 5.49 }` | `18` / `0` | `85.1 MiB` | `5500` |

#### Window size `480x200` (all 3 sweeps, ms: `p50 / p95 / max`)

| Case | Metric | `n` | Surface (`format`) | Damage / Surface px | Run 1 (`p50 / p95 / max`) | Run 2 (`p50 / p95 / max`) | Run 3 (`p50 / p95 / max`) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `input-key-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.149666 / 0.255583 / 0.310208` | `0.145750 / 0.197667 / 0.257875` | `0.148208 / 0.197625 / 0.223291` |
| `input-key-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.042250 / 0.044416 / 0.051000` | `0.043792 / 0.057708 / 0.061458` | `0.041750 / 0.043083 / 0.043125` |
| `input-key-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.010500 / 0.012958 / 0.020875` | `0.010584 / 0.010958 / 0.013125` | `0.010583 / 0.010750 / 0.010792` |
| `input-key-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.020917 / 0.021000 / 0.021041` | `0.021208 / 0.021334 / 0.021375` | `0.023125 / 0.024500 / 0.024583` |
| `input-key-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.000167 / 0.000167 / 0.000167` | `0.000167 / 0.000209 / 0.000250` | `0.000167 / 0.000208 / 0.000250` |
| `input-key-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.060166 / 0.077833 / 0.083000` | `0.059167 / 0.059417 / 0.063958` | `0.061125 / 0.062292 / 0.064750` |
| `input-key-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.010250 / 0.010375 / 0.014375` | `0.010625 / 0.010792 / 0.010875` | `0.011166 / 0.015416 / 0.020209` |
| `input-key-480x200` | `e2e_measured` | 30 | `main@480x200` (`Xrgb8888`) | `400 / 96000` | `0.063375 / 0.069667 / 0.077958` | `0.062292 / 0.078875 / 0.091750` | `0.065791 / 0.090500 / 0.091334` |
| `denominator-char-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.171583 / 0.238458 / 0.344709` | `0.158959 / 0.171792 / 0.180167` | `0.165834 / 0.201000 / 0.201917` |
| `denominator-char-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.043666 / 0.044208 / 0.044583` | `0.043833 / 0.044792 / 0.044958` | `0.046458 / 0.049542 / 0.049750` |
| `denominator-char-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.013958 / 0.014375 / 0.017917` | `0.014041 / 0.014250 / 0.016583` | `0.014459 / 0.014791 / 0.014792` |
| `denominator-char-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.022042 / 0.026500 / 0.028500` | `0.021000 / 0.021375 / 0.021459` | `0.021667 / 0.022000 / 0.022250` |
| `denominator-char-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.000625 / 0.000667 / 0.000750` | `0.000584 / 0.000625 / 0.000708` | `0.000584 / 0.000625 / 0.000625` |
| `denominator-char-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.061208 / 0.071917 / 0.077750` | `0.060959 / 0.062917 / 0.063792` | `0.062125 / 0.063875 / 0.065750` |
| `denominator-char-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.014333 / 0.014583 / 0.014625` | `0.014792 / 0.015083 / 0.015083` | `0.015250 / 0.017291 / 0.017875` |
| `denominator-char-480x200` | `e2e_measured` | 30 | `main@480x200` (`Xrgb8888`) | `2250 / 96000` | `0.088041 / 0.105709 / 0.159875` | `0.087292 / 0.093500 / 0.096250` | `0.089708 / 0.099042 / 0.110625` |
| `nested-64-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.180542 / 0.713291 / 0.817250` | `0.166833 / 0.180958 / 0.200167` | `0.165542 / 0.179833 / 0.198292` |
| `nested-64-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.055083 / 0.127375 / 0.205042` | `0.051375 / 0.052458 / 0.055208` | `0.050792 / 0.057125 / 0.057334` |
| `nested-64-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.029958 / 0.030583 / 0.032250` | `0.028958 / 0.029375 / 0.032583` | `0.028458 / 0.032334 / 0.032750` |
| `nested-64-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.022291 / 0.023083 / 0.023833` | `0.021416 / 0.022250 / 0.022375` | `0.021125 / 0.025375 / 0.029875` |
| `nested-64-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.004416 / 0.004541 / 0.004541` | `0.004416 / 0.004500 / 0.004542` | `0.004333 / 0.004416 / 0.004417` |
| `nested-64-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.071917 / 0.075625 / 0.076500` | `0.070166 / 0.076333 / 0.077542` | `0.071958 / 0.078917 / 0.084750` |
| `nested-64-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.032667 / 0.048583 / 0.052416` | `0.032500 / 0.033917 / 0.036417` | `0.031709 / 0.038666 / 0.040666` |
| `nested-64-480x200` | `e2e_measured` | 30 | `main@480x200` (`Xrgb8888`) | `18285 / 96000` | `0.369042 / 0.464625 / 2.075875` | `0.369167 / 0.430291 / 0.438167` | `0.371666 / 0.418167 / 0.772583` |
| `piecewise-cell-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.335417 / 0.397500 / 0.453333` | `0.657083 / 3.073250 / 3.289292` | `0.337208 / 0.419458 / 0.561083` |
| `piecewise-cell-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.070166 / 0.077167 / 0.079709` | `0.077208 / 2.057292 / 2.057375` | `0.072959 / 0.086459 / 0.090208` |
| `piecewise-cell-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.033334 / 0.037375 / 0.037458` | `0.035084 / 0.796208 / 0.855125` | `0.032916 / 0.037208 / 0.037542` |
| `piecewise-cell-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.021250 / 0.024500 / 0.035000` | `0.022500 / 0.143000 / 0.166917` | `0.020917 / 0.025209 / 0.025833` |
| `piecewise-cell-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.001875 / 0.002125 / 0.002167` | `0.001584 / 0.001750 / 0.013584` | `0.001500 / 0.001542 / 0.001542` |
| `piecewise-cell-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.095167 / 0.208500 / 0.290792` | `0.136291 / 0.500167 / 0.908917` | `0.089500 / 0.109750 / 0.116500` |
| `piecewise-cell-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.033875 / 0.037792 / 0.038167` | `0.057917 / 0.132459 / 0.163334` | `0.034125 / 0.038000 / 0.043958` |
| `piecewise-cell-480x200` | `e2e_measured` | 30 | `main@480x200` (`Xrgb8888`) | `6816 / 96000` | `0.144833 / 0.176500 / 0.190541` | `0.251666 / 0.579750 / 1.037750` | `0.147750 / 0.205541 / 0.228250` |
| `history-scroll-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.232000 / 0.309334 / 0.396792` | `0.233792 / 0.256583 / 0.278417` | `0.236708 / 0.299000 / 0.378250` |
| `history-scroll-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.057667 / 0.064167 / 0.075584` | `0.057417 / 0.062209 / 0.065375` | `0.058250 / 0.063000 / 0.068292` |
| `history-scroll-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.021250 / 0.024958 / 0.030250` | `0.021792 / 0.025208 / 0.026583` | `0.023333 / 0.033416 / 0.033875` |
| `history-scroll-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.020750 / 0.022042 / 0.024750` | `0.021250 / 0.024209 / 0.025833` | `0.021958 / 0.027083 / 0.027834` |
| `history-scroll-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.000583 / 0.000625 / 0.000625` | `0.000625 / 0.000709 / 0.000709` | `0.000584 / 0.000750 / 0.000750` |
| `history-scroll-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.075292 / 0.085000 / 0.085459` | `0.077625 / 0.082458 / 0.093916` | `0.075750 / 0.081500 / 0.084417` |
| `history-scroll-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.022250 / 0.029333 / 0.040459` | `0.022625 / 0.022875 / 0.032167` | `0.022333 / 0.025333 / 0.026375` |
| `history-scroll-480x200` | `e2e_measured` | 30 | `main@480x200` (`Xrgb8888`) | `1898 / 96000` | `0.413208 / 0.453709 / 0.516500` | `0.409000 / 0.426250 / 0.446666` | `0.410459 / 0.440750 / 0.449416` |
| `result-appears-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.248875 / 0.289334 / 0.308250` | `0.251958 / 0.307042 / 0.313875` | `0.265083 / 0.330250 / 0.449334` |
| `result-appears-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.060292 / 0.084625 / 0.090917` | `0.057583 / 0.061167 / 0.063625` | `0.062458 / 0.064166 / 0.067167` |
| `result-appears-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.054375 / 0.058792 / 0.067708` | `0.054167 / 0.065667 / 0.089792` | `0.056667 / 0.058292 / 0.058875` |
| `result-appears-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.020916 / 0.024958 / 0.025458` | `0.020916 / 0.025000 / 0.026750` | `0.021958 / 0.030708 / 0.032458` |
| `result-appears-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.014375 / 0.014542 / 0.022958` | `0.014417 / 0.016625 / 0.018625` | `0.014708 / 0.016084 / 0.018709` |
| `result-appears-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.079458 / 0.103625 / 0.125250` | `0.078166 / 0.082250 / 0.086708` | `0.080042 / 0.082042 / 0.083750` |
| `result-appears-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.063958 / 0.067917 / 0.069125` | `0.066583 / 0.071250 / 0.071291` | `0.068833 / 0.070416 / 0.072834` |
| `result-appears-480x200` | `e2e_measured` | 30 | `main@480x200` (`Xrgb8888`) | `65888 / 96000` | `0.394375 / 0.779333 / 2.391875` | `0.382417 / 0.415458 / 0.432375` | `0.386583 / 0.442500 / 0.470625` |
| `palette-caret-blink-480x200` | `cold_frame` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.327584 / 0.347541 / 0.366334` | `0.340209 / 0.403042 / 0.454458` | `0.338333 / 0.388625 / 0.458875` |
| `palette-caret-blink-480x200` | `raster_full` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.118584 / 0.134291 / 0.158250` | `0.138292 / 0.180584 / 0.216500` | `0.114708 / 0.122166 / 0.157375` |
| `palette-caret-blink-480x200` | `raster_cutout` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.071667 / 0.084125 / 0.087625` | `0.073667 / 0.104500 / 0.129625` | `0.069375 / 0.077875 / 0.078333` |
| `palette-caret-blink-480x200` | `convert_full` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.004500 / 0.008125 / 0.008583` | `0.004125 / 0.005000 / 0.005417` | `0.003833 / 0.003875 / 0.003958` |
| `palette-caret-blink-480x200` | `convert_cutout` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.000083 / 0.000125 / 0.000125` | `0.000083 / 0.000125 / 0.000125` | `0.000083 / 0.000125 / 0.000125` |
| `palette-caret-blink-480x200` | `frame_full` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.124000 / 0.147291 / 0.154834` | `0.126209 / 0.154625 / 0.167750` | `0.121833 / 0.137292 / 0.144500` |
| `palette-caret-blink-480x200` | `frame_cutout` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `0.070667 / 0.084625 / 0.089875` | `0.073042 / 0.079125 / 0.083083` | `0.069458 / 0.078542 / 0.078917` |
| `palette-caret-blink-480x200` | `e2e_measured` | 30 | `palette@360x184` (`Rgba8Premul`) | `40 / 66240` | `1.254375 / 3.442875 / 4.051583` | `1.087625 / 1.212334 / 1.272083` | `1.074583 / 1.125916 / 1.162125` |
| `font-tier-cycle-480x200` | `cold_frame` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.268083 / 0.290416 / 0.304334` | `0.273417 / 0.299625 / 0.322667` | `0.296000 / 0.311792 / 0.397375` |
| `font-tier-cycle-480x200` | `raster_full` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.069875 / 0.076583 / 0.080209` | `0.067000 / 0.077625 / 0.079917` | `0.073000 / 0.078000 / 0.078459` |
| `font-tier-cycle-480x200` | `raster_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.068000 / 0.075500 / 0.082584` | `0.068875 / 0.089041 / 0.100083` | `0.073625 / 0.100042 / 0.360084` |
| `font-tier-cycle-480x200` | `convert_full` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.021000 / 0.026833 / 0.032500` | `0.020917 / 0.021000 / 0.026417` | `0.021917 / 0.022500 / 0.023791` |
| `font-tier-cycle-480x200` | `convert_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.020334 / 0.024459 / 0.024875` | `0.020875 / 0.021000 / 0.024959` | `0.022833 / 0.025125 / 0.028750` |
| `font-tier-cycle-480x200` | `frame_full` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.087667 / 0.101833 / 0.115833` | `0.090042 / 0.117167 / 0.138500` | `0.093416 / 0.107125 / 0.170250` |
| `font-tier-cycle-480x200` | `frame_cutout` | 30 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.085250 / 0.099750 / 0.102166` | `0.088250 / 0.108250 / 0.109334` | `0.095542 / 0.108750 / 0.111375` |
| `font-tier-cycle-480x200` | `e2e_measured` | 80 | `main@480x200` (`Xrgb8888`) | `96000 / 96000` | `0.366292 / 0.412958 / 0.452375` | `0.365500 / 0.447292 / 0.679000` | `0.374458 / 0.774125 / 1.863084` |

#### Window size `2400x1080` (all 3 sweeps, ms: `p50 / p95 / max`)

| Case | Metric | `n` | Surface (`format`) | Damage / Surface px | Run 1 (`p50 / p95 / max`) | Run 2 (`p50 / p95 / max`) | Run 3 (`p50 / p95 / max`) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `input-key-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `1.299875 / 1.765125 / 2.117958` | `1.267708 / 1.551542 / 2.460958` | `1.270667 / 1.495792 / 1.505542` |
| `input-key-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `0.540583 / 0.558041 / 0.558833` | `0.552542 / 0.579041 / 0.599041` | `0.544667 / 0.556750 / 0.562584` |
| `input-key-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `0.012875 / 0.016875 / 0.017375` | `0.012916 / 0.013042 / 0.013083` | `0.012792 / 0.015917 / 0.016625` |
| `input-key-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `0.557416 / 0.614000 / 0.619208` | `0.545208 / 0.565625 / 0.567792` | `0.561709 / 0.588791 / 0.600834` |
| `input-key-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `0.000167 / 0.000167 / 0.000167` | `0.000167 / 0.000167 / 0.000292` | `0.000167 / 0.000167 / 0.000167` |
| `input-key-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `1.171500 / 1.261791 / 1.284667` | `1.136667 / 1.149375 / 1.154292` | `1.145792 / 1.201667 / 1.206792` |
| `input-key-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `0.013333 / 0.016834 / 0.017833` | `0.013042 / 0.013334 / 0.017709` | `0.013125 / 0.013667 / 0.022791` |
| `input-key-2400x1080` | `e2e_measured` | 30 | `main@2400x1080` (`Xrgb8888`) | `400 / 2592000` | `0.307667 / 0.334583 / 0.422292` | `0.315417 / 0.344792 / 0.353833` | `0.315083 / 0.334375 / 0.352708` |
| `denominator-char-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `1.355250 / 1.501667 / 1.541125` | `1.293083 / 1.346333 / 1.355916` | `1.323167 / 1.383917 / 1.398708` |
| `denominator-char-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `0.670958 / 1.235958 / 1.523000` | `0.553625 / 0.589916 / 0.623125` | `0.546417 / 0.557000 / 0.561375` |
| `denominator-char-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `0.018084 / 0.019250 / 0.019417` | `0.017625 / 0.021667 / 0.022042` | `0.016750 / 0.017000 / 0.017125` |
| `denominator-char-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `0.565541 / 0.633500 / 0.692666` | `0.566333 / 1.093333 / 1.405084` | `0.547500 / 0.575208 / 0.575333` |
| `denominator-char-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `0.000583 / 0.000625 / 0.000625` | `0.000625 / 0.000666 / 0.000708` | `0.000583 / 0.000625 / 0.000625` |
| `denominator-char-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `1.208292 / 1.421292 / 1.485125` | `1.236458 / 1.396167 / 1.548167` | `1.156916 / 1.201542 / 1.209000` |
| `denominator-char-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `0.017042 / 0.017333 / 0.017417` | `0.018083 / 0.021917 / 0.022375` | `0.018375 / 0.019000 / 0.019041` |
| `denominator-char-2400x1080` | `e2e_measured` | 30 | `main@2400x1080` (`Xrgb8888`) | `2250 / 2592000` | `0.341459 / 0.467375 / 0.488709` | `0.349375 / 0.376375 / 0.379291` | `0.339833 / 0.357750 / 0.389375` |
| `nested-64-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `1.467500 / 1.928834 / 2.351375` | `1.328375 / 1.403708 / 1.412291` | `1.357875 / 1.429208 / 1.429375` |
| `nested-64-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `0.637375 / 0.746709 / 0.761625` | `0.608583 / 0.698750 / 0.719208` | `0.606584 / 0.634709 / 0.638875` |
| `nested-64-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `0.079625 / 0.086792 / 0.087208` | `0.079875 / 0.086542 / 0.087375` | `0.081708 / 0.082916 / 0.096000` |
| `nested-64-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `0.576375 / 0.702667 / 0.797875` | `0.557792 / 0.597916 / 0.599833` | `0.563750 / 0.700083 / 0.731750` |
| `nested-64-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `0.027000 / 0.029583 / 0.030834` | `0.026125 / 0.027000 / 0.027042` | `0.025750 / 0.029750 / 0.036542` |
| `nested-64-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `1.255166 / 1.504291 / 1.514292` | `1.862708 / 2.576000 / 2.778708` | `1.186750 / 1.255792 / 1.269083` |
| `nested-64-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `0.104750 / 0.112750 / 0.117791` | `0.149375 / 0.264750 / 0.269083` | `0.103459 / 0.108416 / 0.114708` |
| `nested-64-2400x1080` | `e2e_measured` | 30 | `main@2400x1080` (`Xrgb8888`) | `105894 / 2592000` | `0.690042 / 0.895625 / 1.455833` | `1.108959 / 1.479875 / 1.559709` | `0.694959 / 1.159459 / 1.372375` |
| `piecewise-cell-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `1.528458 / 1.702917 / 1.718917` | `2.781000 / 3.460875 / 4.280875` | `1.594583 / 1.698458 / 1.720666` |
| `piecewise-cell-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `0.618167 / 0.673209 / 0.691041` | `1.213834 / 2.401625 / 2.516167` | `0.645167 / 0.754667 / 0.784833` |
| `piecewise-cell-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `0.042833 / 0.046708 / 0.047375` | `0.056083 / 0.152084 / 0.182083` | `0.042667 / 0.061667 / 0.064334` |
| `piecewise-cell-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `0.557834 / 0.567416 / 0.567916` | `1.115042 / 2.305791 / 2.987917` | `0.564667 / 0.749209 / 0.806208` |
| `piecewise-cell-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `0.001500 / 0.001542 / 0.001583` | `0.001625 / 0.038875 / 0.062708` | `0.001500 / 0.001542 / 0.005666` |
| `piecewise-cell-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `1.210125 / 1.290500 / 1.308084` | `2.659500 / 4.684833 / 4.918750` | `1.226459 / 1.394083 / 1.418042` |
| `piecewise-cell-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `0.044833 / 0.048125 / 0.050834` | `0.054333 / 0.112208 / 0.271000` | `0.043916 / 0.059667 / 0.077584` |
| `piecewise-cell-2400x1080` | `e2e_measured` | 30 | `main@2400x1080` (`Xrgb8888`) | `6816 / 2592000` | `0.409792 / 0.433584 / 0.437583` | `0.592666 / 0.950666 / 1.237833` | `0.398500 / 0.540167 / 1.261375` |
| `history-scroll-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `1.408375 / 1.464750 / 1.481666` | `1.407833 / 1.504917 / 1.527958` | `1.415959 / 1.523500 / 1.531416` |
| `history-scroll-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `0.591958 / 0.611125 / 0.613125` | `0.602833 / 0.615375 / 0.617000` | `0.604375 / 0.618625 / 0.622917` |
| `history-scroll-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `0.085417 / 0.089292 / 0.091250` | `0.084500 / 0.093542 / 0.093625` | `0.086875 / 0.093916 / 0.098375` |
| `history-scroll-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `0.541708 / 0.556500 / 0.557917` | `0.545666 / 0.554834 / 0.555000` | `0.559208 / 0.606375 / 0.630084` |
| `history-scroll-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `0.007833 / 0.008000 / 0.008000` | `0.007875 / 0.008000 / 0.010875` | `0.007833 / 0.007917 / 0.007917` |
| `history-scroll-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `1.212583 / 1.318959 / 1.329875` | `1.196500 / 1.212209 / 1.212375` | `1.287000 / 1.817208 / 1.825750` |
| `history-scroll-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `0.092583 / 0.097875 / 0.100833` | `0.092125 / 0.096875 / 0.096916` | `0.093041 / 0.113584 / 0.117292` |
| `history-scroll-2400x1080` | `e2e_measured` | 30 | `main@2400x1080` (`Xrgb8888`) | `24778 / 2592000` | `0.734792 / 1.023000 / 1.026833` | `0.739833 / 0.784542 / 0.791542` | `0.742041 / 0.879667 / 1.443791` |
| `result-appears-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `1.563167 / 2.152000 / 2.732750` | `1.494125 / 2.914500 / 3.006416` | `1.385000 / 1.457875 / 1.476959` |
| `result-appears-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `0.573333 / 0.591167 / 0.593417` | `0.622542 / 0.734042 / 0.880292` | `0.566250 / 0.575250 / 0.578042` |
| `result-appears-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `0.126125 / 0.146833 / 0.150292` | `0.131416 / 0.137125 / 0.138250` | `0.124666 / 0.128833 / 0.132250` |
| `result-appears-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `0.573750 / 0.900083 / 0.987209` | `0.558542 / 0.568125 / 0.573459` | `0.545916 / 0.582833 / 0.602833` |
| `result-appears-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `0.072166 / 0.106333 / 0.110041` | `0.077083 / 0.085833 / 0.087000` | `0.073708 / 0.074583 / 0.078625` |
| `result-appears-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `1.237875 / 1.449375 / 1.472666` | `1.186167 / 1.321458 / 1.324291` | `1.156167 / 1.170042 / 1.173000` |
| `result-appears-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `0.198584 / 0.231500 / 0.248250` | `0.201708 / 0.223542 / 0.224541` | `0.196416 / 0.206417 / 0.207625` |
| `result-appears-2400x1080` | `e2e_measured` | 30 | `main@2400x1080` (`Xrgb8888`) | `355216 / 2592000` | `0.791083 / 0.878750 / 0.956875` | `0.833000 / 1.004666 / 1.021416` | `0.799792 / 0.826250 / 0.828833` |
| `palette-caret-blink-2400x1080` | `cold_frame` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.436333 / 0.496209 / 0.530042` | `0.427458 / 0.451417 / 0.477375` | `0.436416 / 0.491959 / 0.522959` |
| `palette-caret-blink-2400x1080` | `raster_full` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.155375 / 0.214041 / 0.251667` | `0.154250 / 0.170250 / 0.173417` | `0.176500 / 0.231250 / 0.266625` |
| `palette-caret-blink-2400x1080` | `raster_cutout` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.088833 / 0.094916 / 0.108500` | `0.088375 / 0.093833 / 0.096292` | `0.088459 / 0.102166 / 0.111084` |
| `palette-caret-blink-2400x1080` | `convert_full` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.007000 / 0.011125 / 0.011625` | `0.005292 / 0.005500 / 0.009333` | `0.005500 / 0.006458 / 0.009958` |
| `palette-caret-blink-2400x1080` | `convert_cutout` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.000084 / 0.000125 / 0.000167` | `0.000083 / 0.000084 / 0.000125` | `0.000083 / 0.000125 / 0.000125` |
| `palette-caret-blink-2400x1080` | `frame_full` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.162750 / 0.172083 / 0.189166` | `0.160834 / 0.171542 / 0.174750` | `0.165958 / 0.181333 / 0.190500` |
| `palette-caret-blink-2400x1080` | `frame_cutout` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `0.090167 / 0.096417 / 0.096667` | `0.088000 / 0.092417 / 0.096708` | `0.087875 / 0.098417 / 0.112208` |
| `palette-caret-blink-2400x1080` | `e2e_measured` | 30 | `palette@360x260` (`Rgba8Premul`) | `40 / 93600` | `1.152958 / 1.297041 / 1.666750` | `1.111083 / 1.170084 / 1.187542` | `1.132791 / 1.222000 / 4.485791` |
| `font-tier-cycle-2400x1080` | `cold_frame` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `1.423333 / 1.481667 / 1.505875` | `1.462292 / 1.534542 / 1.644500` | `1.456917 / 1.516125 / 1.523167` |
| `font-tier-cycle-2400x1080` | `raster_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `0.580375 / 0.593750 / 0.612583` | `0.584958 / 0.611791 / 0.612375` | `0.767375 / 0.986958 / 1.014708` |
| `font-tier-cycle-2400x1080` | `raster_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `0.583416 / 0.606625 / 0.606625` | `0.591792 / 0.613792 / 0.617625` | `0.621167 / 0.689791 / 0.694417` |
| `font-tier-cycle-2400x1080` | `convert_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `0.551583 / 0.623458 / 1.119208` | `0.548833 / 0.562708 / 0.694500` | `0.550042 / 0.590792 / 0.614083` |
| `font-tier-cycle-2400x1080` | `convert_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `0.546042 / 0.558167 / 0.559458` | `0.548666 / 0.570875 / 0.578584` | `0.550458 / 0.568375 / 0.575875` |
| `font-tier-cycle-2400x1080` | `frame_full` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `1.175959 / 1.217875 / 1.259375` | `1.187709 / 1.212125 / 1.223791` | `1.204667 / 1.406167 / 1.470250` |
| `font-tier-cycle-2400x1080` | `frame_cutout` | 30 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `1.185417 / 1.228750 / 1.244500` | `1.205167 / 1.257000 / 1.279541` | `1.191250 / 1.225084 / 1.245458` |
| `font-tier-cycle-2400x1080` | `e2e_measured` | 80 | `main@2400x1080` (`Xrgb8888`) | `2592000 / 2592000` | `1.799375 / 1.857125 / 1.947500` | `1.834250 / 1.950167 / 2.020417` | `1.828875 / 1.936625 / 2.062458` |

### Raspberry Pi 5

Not measured on Raspberry Pi 5: no measurement date has been scheduled.
