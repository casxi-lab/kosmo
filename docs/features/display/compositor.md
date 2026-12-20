# Software compositing

The library `kosmo-compositor` in the `display/` workspace performs
software compositing, private backing-copy management, scan-out format
conversion and per-output frame budget tracking for kosmo's display
server. It sits in the server-library layer outside the trusted core: a
defect in the compositor can garble pixels, never misroute input or
bypass surface quotas.

In the display server `kosmo-server`, the outer event loop connects client
sessions and `kosmo-surface` latch tasks to `PrivateCopies`, passes the
read-only scene from `ViewTree::scene` into `OutputFrameState`, and forwards
committed damage rectangles to the display device port. Unit and integration
tests also drive the library directly alongside `kosmo-scene`, `kosmo-surface`
and `kosmo-focus`.

`kosmo-compositor` uses `std`, `#![forbid(unsafe_code)]`, has no build
script and no crates.io dependencies, and is marked on the
deterministic path: it uses no floating point, no `HashMap` or
`HashSet`, and reads no wall clock. It depends on `kosmo-types`,
`kosmo-scene` and `kosmo-surface` (and `kosmo-focus` in test code only
for the input-routing invariance test). The design rules that it follows
are in the
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[buffer sealing and private copies](../../architecture.md#buffer-sealing-and-private-copies),
[execution model](../../architecture.md#execution-model) and
[determinism rules](../../architecture.md#determinism-rules) sections of
the architecture.

## Using it

`PrivateCopies` stores one `Rgba8Premul` backing `FrameBuffer` per view
(keyed by `ViewId`, which converts from both `kosmo_scene::ViewKey` and
`kosmo_surface::ViewKey`). `compose_tree_scene` reads the bottom-to-top
placed view list from `ViewTree::scene(output)` and writes only pixels
inside the output `Damage` region into the target `FrameBuffer`.

This is the example of the documentation of `kosmo-compositor`, which
`cargo test` runs:

```rust
use kosmo_compositor::{
    FrameBuffer, PrivateCopies, compose_tree_scene,
};
use kosmo_scene::{
    Input, Layer, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKind, ViewKey,
    ViewTree,
};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

let size = Size::new(4, 4);
let mut tree = ViewTree::new(&[size], Limits { views: 8, views_per_session: 8 }).unwrap();
let (output, view, session) = (OutputKey::new(0), ViewKey::new(1), SessionKey::new(1));
assert_eq!(
    tree.step(Input::Register { view, session, kind: ViewKind::Application }),
    Outcome::Accepted
);
assert_eq!(
    tree.step(Input::Place {
        view,
        output,
        layer: Layer::Application,
        rect: Rect::new(1, 1, 2, 2),
    }),
    Outcome::Accepted
);

let mut copies = PrivateCopies::new();
copies.allocate(view, 2, 2).unwrap();
let src_desc = BufferDesc::new(2, 2, 8, PixelFormat::Rgba8Premul).unwrap();
let src = [200_u8, 40, 20, 255].repeat(4);
let mut view_damage = Damage::new(src_desc);
view_damage.add(0, 0, 2, 2);
copies.seal_commit(view, src_desc, &src, &view_damage).unwrap();

let mut target = FrameBuffer::new_opaque_black(4, 4).unwrap();
let mut out_damage = Damage::new(target.desc());
out_damage.add(0, 0, 4, 4);
compose_tree_scene(&tree, output, &copies, [10, 20, 30, 255], &out_damage, &mut target).unwrap();

// Pixel (0, 0) gets the background; pixel (1, 1) gets the view pixel.
assert_eq!(&target.bytes()[0..4], &[10, 20, 30, 255]);
assert_eq!(&target.bytes()[20..24], &[200, 40, 20, 255]);
```

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-compositor
```

## Private copies and copy-on-latch sealing

Each live view holds a private `Rgba8Premul` `FrameBuffer` sized to its
configured logical view size:

- `PrivateCopies::allocate` initializes every pixel of a new opaque
  application private copy to opaque black (`[0, 0, 0, 255]`).
- `PrivateCopies::allocate_transparent` (backed by
  `FrameBuffer::new_transparent`) initializes every pixel to fully
  transparent (`[0, 0, 0, 0]`) so uncommitted margins on translucent views
  let underlying layers show through without black artifacts.
  `PrivateCopies::allocate_for_kind` selects opaque black for
  `ViewKind::Application` and transparent initialization for
  `ViewKind::Popup` and `ViewKind::Shell` (translucent dialog views backed by
  `ViewKind::Application` must call `PrivateCopies::allocate_transparent`
  explicitly).
- `PrivateCopies::seal_commit` calls `kosmo_surface::copy_rows` directly,
  aligning the client buffer at `(0, 0)`, clipping rectangles that
  extend beyond the private copy's dimensions, leaving uncovered pixels
  untouched, and converting non-`Rgba8Premul` client formats through
  `kosmo_types::convert` via a row staging buffer.
- `CopySliceCursor` breaks large latched copies into bounded slices of
  at most `SLICE_PX` pixels using `kosmo_surface::copy_rect_rows` in
  top-to-bottom row order.
- Passing a `source_bytes` slice shorter than the source `BufferDesc`'s
  `byte_len()` (`source_desc.byte_len()`) returns
  `SealError::Copy(CopyError::SourceLength)` so the caller can pass
  `Input::FailCopy` to `kosmo-surface` and tear down the faulting
  session with `BufferFault` (`72`).

## Damage compositing and scan-out conversion

`compose_scene` and `compose_tree_scene` composite only pixels covered
by the rectangles of `Damage`, leaving every pixel outside `Damage`
untouched. Rather than rasterizing through a tile-grid library, each
damaged output pixel `(x, y)` is computed directly from the background
color and every `Placed` view containing `(x, y)` in bottom-to-top
order using pure integer premultiplied source-over (`blend_source_over`):

- If `src[3] == 255`, the source pixel overwrites the accumulator
  directly.
- If `src[3] == 0`, the accumulator is unchanged.
- Otherwise each channel `c` computes
  `src[c].saturating_add(((dst[c] as u16 * (255 - src[3]) as u16 + 127) / 255) as u8)`.

Because each pixel depends solely on `(x, y)`, the background clear
color, the scene order and the private copies, overlapping damage
rectangles are idempotent and never double-blend, and compositing any
damage region produces the exact same bytes inside the damaged region as
composing the entire frame. Placed views without a backing entry in
`PrivateCopies`, or placements extending past a private copy's bounds,
sample opaque black (`[0, 0, 0, 255]`).

`FrameBuffer::convert_into` writes damaged rectangles into any scan-out
target buffer (`Rgba8Premul`, `Xrgb8888`, `Rgb565` or `Argb8888Premul`)
solely by calling `kosmo_types::convert`, with pure integer rounding and
no dithering.

`compose_scene_with_options` and `compose_tree_scene_with_options` accept
`ComposeOptions { shell_degraded: bool }` (defaulting to `false` for
`compose_scene` and `compose_tree_scene`). When `shell_degraded` is `true`,
each `Layer::Shell` pixel passes through `dim_shell_pixel`, which halves each
premultiplied RGB channel using pure integer right-shift (`c >> 1`) while
preserving alpha, leaving all other layers untouched so tier B dims an
unresponsive shell bar without tier A writing outside the reserved area
(see [trusted presentation](trusted-presentation.md)).

## Frame budget and drop-frame state

`OutputFrameState` implements the per-output frame budget and drop-frame
rules driven only by caller-supplied `MonoTime` readings:

| Constant | Value | Meaning |
| --- | --- | --- |
| `SLICE_PX` | `16_384` | Maximum pixels processed per priority-3 copy or compositing slice |
| `REQ_PER_ROUND` | `8` | Maximum priority-2 request frames served per session per event loop round |
| `DEFAULT_FRAME_PERIOD_NS` | `16_666_667` | Default output frame budget in nanoseconds (`60,000` mHz refresh rate) |

The state machine enforces four rules:

1. **One frame at a time:** at most one frame in progress (`has_in_flight`)
   and at most one pending device commit (`is_device_commit_pending`) per
   output.
2. **Latch:** when pending damage exists, no frame is in progress and no
   device commit is pending, `OutputFrameState::latch(now)` starts a
   frame with deadline `now + period_ns` and clears pending damage for the
   next frame.
3. **Finish, then commit:** an in-flight frame past its deadline is never
   aborted; `OutputFrameState::step_slice` advances up to `SLICE_PX`
   pixels per call in top-to-bottom scanline order until the final slice
   completes and submits one device commit (`SliceOutcome::Committed`),
   counting every missed deadline in `dropped_frames`.
4. **No queue, only the newest:** damage submitted via `queue_damage`
   while a frame is in progress or a device commit is pending merges into
   the pending damage (`has_pending_damage`) for the next latch without
   building a multi-frame backlog.

## Output transform and scale projection

[`display/compositor/src/transform.rs`](../../../display/compositor/src/transform.rs)
adds pure-integer, zero-float output rotation and rational scaling without
depending on `kosmo-proto`:

- `OutputTransform` (`Normal`, `Rotate90`, `Rotate180`, `Rotate270`, clockwise)
  and `OutputScale` (`num > 0`, `den > 0`, `IDENTITY = 1/1`).
- `physical_dimensions(lw, lh, transform, scale)` computes upright scaled
  dimensions `sw = ceil(lw * num / den)`, `sh = ceil(lh * num / den)` and swaps
  axes on `Rotate90`/`Rotate270`.
- `transform_and_scale_framebuffer(src, transform, scale, dst)` projects a
  pre-transform logical `FrameBuffer` into physical scan-out pixels using
  nearest-neighbor rational inverse mapping `lx = min(sx * den / num, lw - 1)`,
  `ly = min(sy * den / num, lh - 1)` followed by exact clockwise rotation, with
  a zero-overhead identity fast path on `Normal` + `1/1`.

## Pixel goldens

The twenty-one pixel goldens of `kosmo-compositor` live in
`display/compositor/tests/golden/`:

- Scene goldens (8, 64 by 48 pixels): `compose-opaque-single` (single opaque view over
  background clear), `compose-stacked-alpha` (stacked `Application` and
  `Shell` views with premultiplied translucent blending),
  `compose-clip-and-unaligned` (smaller buffer exposing opaque-black
  private-copy default and larger buffer clipped at top-left via
  `copy_rows`), `compose-multi-damage` (two disjoint damage rectangles
  preserving a sentinel pre-fill outside damage),
  `compose-overlap-occlusion` (partial damage crossing an upper opaque
  occluder), `compose-boundary-edge` (flush right/bottom placement
  plus empty damage no-op), `compose-translucent-backdrop` (translucent
  popup view initialized via `allocate_for_kind` to `[0, 0, 0, 0]` with a
  partial commit showing underlying pixels cleanly through uncommitted
  margins), and `compose-alpha-multi-role` (multi-role stack of opaque
  application, translucent dialog, translucent popup and translucent shell
  overlay verifying exact integer source-over and partial-damage
  equivalence).
- Format conversion goldens (5, 64 by 48 pixels): `format-rgba8-premul` (code `1`),
  `format-xrgb8888` (code `2`), `format-rgb565` (code `3`) and
  `format-argb8888-premul` (code `4`), all rendered from the same
  gradient, highlight and translucent-overlay scene through
  `FrameBuffer::convert_into` (`kosmo_types::convert`, no dithering), plus
  `convert-rgba8-opaque-roundtrip` (translucent `Rgba8Premul` frame
  round-tripped through `Argb8888Premul`, `Xrgb8888` and `Rgb565` back to
  `Rgba8Premul`).
- Output transform and scale matrix goldens (8): `output-matrix-64x48-normal-1x`,
  `output-matrix-64x48-rot90-1x`, `output-matrix-64x48-rot180-1x`,
  `output-matrix-64x48-rot270-1x`, `output-matrix-80x48-normal-150pct`,
  `output-matrix-80x48-rot90-150pct`, `output-matrix-48x32-rot180-2x`, and
  `output-matrix-96x64-rot270-2x`, covering four non-square resolutions, all
  four clockwise rotations, and three rational scale factors (`1/1`, `3/2`,
  `2/1`) with an asymmetric top trusted strip and colored corner markers.

Each golden file `<name>.px` holds the 16-byte little-endian `[width,
height, stride, format_code]` header followed by the raw buffer bytes,
and `MANIFEST` lists the SHA-256 of every file. Compare with zero
tolerance and regenerate or verify goldens from the repository root with:

```sh
cargo xtask golden
cargo xtask golden --verify
```

## Limits

- `kosmo-server` drives `OutputFrameState` (`latch_with_options`,
  `ComposeOptions`, and `step_slice`), `PrivateCopies`, and
  `transform_and_scale_framebuffer` in its event loop, followed by tier A
  [trusted presentation](trusted-presentation.md) inside each output's
  pre-transform reserved rectangle before physical scan-out projection.
- Hardware cursor planes remain `planned`.
- Compositing runs on a single thread on the CPU without SIMD tiling.

## Requirements

Tests live in `display/compositor/src/` (unit tests) and
`display/compositor/tests/` (`golden.rs`, `differential.rs` and
`sealing_and_budget.rs`):

1. **Deterministic pure-integer compositing:** composites placed views
   bottom-to-top using integer premultiplied source-over with no
   floating point, no unsafe code and no external dependencies. Tests:
   `src/compose.rs`: `blend_source_over_handles_opaque_transparent_and_translucent`,
   `compose_tree_scene_rejects_unknown_output_and_size_mismatch`,
   `unbacked_view_defaults_to_opaque_black`.
2. **Scene pixel goldens:** matches all eight scene goldens byte for byte
   with zero tolerance, and verifies transparent private-copy initialization
   for translucent view kinds. Tests: `src/buffer.rs`:
   `transparent_private_copy_preserves_transparent_uncommitted_margin`;
   `tests/golden.rs`:
   `opaque_single_view_matches_golden`,
   `stacked_alpha_views_match_golden`,
   `clipped_and_unaligned_buffers_match_golden`,
   `multi_damage_preserves_undamaged_pixels_and_matches_golden`,
   `overlap_occlusion_across_damage_boundary_matches_golden`,
   `boundary_edge_and_empty_damage_match_golden`,
   `translucent_backdrop_preserves_transparent_margin_and_matches_golden`,
   `alpha_multi_role_stack_matches_golden`.
3. **Scan-out format conversion goldens:** converts the composed scene
   through `kosmo_types::convert` without dithering into all four
   `PixelFormat`s, verifies translucent `Rgba8Premul` round-trip conversions,
   and matches each golden byte for byte. Tests:
   `tests/golden.rs`: `format_rgba8_premul_matches_golden`,
   `format_xrgb8888_matches_golden`, `format_rgb565_matches_golden`,
   `format_argb8888_premul_matches_golden`,
   `rgba8_opaque_roundtrip_matches_golden`,
   `the_encoding_is_the_description_and_the_bytes`,
   `a_golden_one_byte_off_fails_at_the_first_differing_pixel`.
4. **Damage-versus-full differential equivalence:** across 1,000
   fixed-seed pseudo-random multi-layer scenes with overlapping and
   boundary-clipped damage regions, local damage compositing matches
   whole-frame compositing byte for byte inside damage and preserves
   prior pixels outside damage. Test: `tests/differential.rs`:
   `damage_vs_full_1000`.
5. **Copy-on-latch sealing end to end:** mutating a client buffer after
   latch copy and before `CompleteCopy` (`Released`) leaves the composed
   output unchanged; short source reads report `SourceLength` so the
   caller can fault the session via `FailCopy`; sliced copying matches
   `copy_rows` byte for byte. Tests: `tests/sealing_and_budget.rs`:
   `copy_on_latch_end_to_end_preserves_composed_output`,
   `sliced_copy_matches_full_copy_rows`.
6. **Frame budget constants and rules 1–4:** exports `SLICE_PX`,
   `REQ_PER_ROUND` and `DEFAULT_FRAME_PERIOD_NS`, enforces one in-flight
   frame and one pending device commit, finishes late frames without
   aborting while counting missed deadlines (including constant-time
   saturation across large virtual-clock jumps), and matches one-shot compositing
   byte for byte. Tests: `tests/sealing_and_budget.rs`:
   `frame_budget_constants_and_state_rules_one_to_four`,
   `large_deadline_jump_with_min_period_counts_missed_and_saturates`.
7. **Input routing invariance under slow compositing:** under an injected
   per-slice virtual-clock cost that causes a frame's total compositing
   time to exceed `DEFAULT_FRAME_PERIOD_NS`, fewer frames are submitted
   than deadlines pass while `kosmo-focus` processed record count and
   routed outputs remain strictly equal. Test:
   `tests/sealing_and_budget.rs`:
   `input_routing_invariance_under_slow_compositing`.
