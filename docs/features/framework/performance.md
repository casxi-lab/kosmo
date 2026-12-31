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
   GitHub-hosted runners vary in hardware and speed (see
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

Run the work-count gates, the unconditional `call-probes`-toggle digest check,
and the full golden verifier from the repository root with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes --test work_counts
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --test palette
cargo xtask golden --verify
```

Counter and layout-visit unit tests in the framework run with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --features call-probes --test layout_visits
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-layout --features call-probes --test math_relayout
```

## Frame-time measurement (`frame_times`)

`desktop/calc/examples/frame_times.rs` compiles with default features of
`kosmo-calc` (neither `call-probes` nor `test-hooks`), loads the same eight
scripts via `desktop/calc/tests/work_scripts/mod.rs`, and emits
machine-readable TSV rows with four metrics per `(scenario, size)`:

| Metric | What is timed | `frame_scope` | Default `n` |
| --- | --- | --- | --- |
| `cold_frame` | Fresh `FontSet` + `VelloRasterizer` + `RenderTarget`; `fonts.prepare` + whole-surface `rasterizer.render` | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `raster_full` | Warm `VelloRasterizer` whole-surface `render` (after 3 warm-up renders) | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `raster_cutout` | Warm `VelloRasterizer` partial `render` clipped to the captured `Damage` rectangles | `first_frame` (scenarios 01..07); `first_4_tiers` (scenario 08) | `30` |
| `e2e_measured` | Full headless execution (`Shell` + `HeadlessBackend` + `CalcProgressAnimation` + `step_animated_round`) | `full_segment` to quiescence (scenarios 01..07); `per_switch` across all switches of `cycle-font-tiers` (scenario 08) | `30` (scenarios 01..07); `80` for 20 cycles (scenario 08, ignores `--e2e-samples`) |

Notes on reading the table:

- Percentiles (`p50_ms`, `p95_ms`, `max_ms`) use nearest-rank indexing over
  sorted integer nanosecond samples formatted at 1 us resolution (`0.001` ms).
- The `surface` column names both surface role and pixel dimensions
  (`main@WxH` for scenarios 01..06 and 08; `palette@WxH` for scenario 07).
- `measured_frames` reports how many frames the measured segment presented in
  total; raster metrics time the captured first frame (`first_frame`, or the
  first 4 font-tier frames for scenario 08), while `e2e_measured` covers the
  entire measured segment to quiescence (or each individual switch in
  scenario 08).
- In scenario 08 (`font-tier-cycle`), every font-tier change redraws the
  entire surface (`damage_pixels == surface_pixels`), so `raster_cutout` and
  `raster_full` measure the same full-surface area by construction.
- The output header records `format_version=1`, `profile=release|debug`,
  `os`, `arch`, and active sample counts. Debug builds refuse to run unless
  `--allow-debug` is passed explicitly for an unrecorded smoke test.

### Build and run commands

Build the release binary once, then execute the binary directly so
compilation never overlaps with timing:

```sh
cargo build --release --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --example frame_times
./desktop/target/release/examples/frame_times
```

Optional filters support targeted runs or external script directories:

```sh
./desktop/target/release/examples/frame_times --scenario 1 --size 480x200
./desktop/target/release/examples/frame_times --scripts-dir desktop/calc/tests/scripts/work-counts
```

## Recorded fixed-host measurements

GitHub-hosted runners use variable two-tier hardware, so wall-clock timings
cannot be compared across CI runs. Fixed-host measurements follow this
protocol:

1. Compile the `--release` binary once beforehand and run only the compiled
   binary during timing.
2. Run on an idle AC-powered host (1-minute load average below 3, no
   competing build jobs) and verify zero `swapins` across each run via
   `vm_stat` (or host equivalent); discard and rerun any group with swap-ins.
3. Run two full sweeps back-to-back to establish a host noise baseline; if
   any cell's `p50_ms` differs by more than 10% between the first two runs,
   run a third sweep and record all three runs without cherry-picking.

*(Fixed-host measurement tables are populated after the measurement binary is
reviewed.)*
