//! Each compositing scene and pixel format conversion matches its pixel
//! golden byte for byte, without tolerance. The ignored tests write the
//! goldens; `cargo xtask golden` runs them.

pub mod support;

use kosmo_types::{BufferDesc, PixelFormat};
use support::golden::{self, matches_golden};
use support::{Checked, failed};

#[test]
fn opaque_single_view_matches_golden() -> Checked {
    matches_golden("compose-opaque-single")
}

#[test]
fn stacked_alpha_views_match_golden() -> Checked {
    matches_golden("compose-stacked-alpha")
}

#[test]
fn clipped_and_unaligned_buffers_match_golden() -> Checked {
    matches_golden("compose-clip-and-unaligned")
}

#[test]
fn multi_damage_preserves_undamaged_pixels_and_matches_golden() -> Checked {
    matches_golden("compose-multi-damage")
}

#[test]
fn overlap_occlusion_across_damage_boundary_matches_golden() -> Checked {
    matches_golden("compose-overlap-occlusion")
}

#[test]
fn boundary_edge_and_empty_damage_match_golden() -> Checked {
    matches_golden("compose-boundary-edge")
}

#[test]
fn format_rgba8_premul_matches_golden() -> Checked {
    matches_golden("format-rgba8-premul")
}

#[test]
fn format_xrgb8888_matches_golden() -> Checked {
    matches_golden("format-xrgb8888")
}

#[test]
fn format_rgb565_matches_golden() -> Checked {
    matches_golden("format-rgb565")
}

#[test]
fn format_argb8888_premul_matches_golden() -> Checked {
    matches_golden("format-argb8888-premul")
}

#[test]
fn translucent_backdrop_preserves_transparent_margin_and_matches_golden() -> Checked {
    matches_golden("compose-translucent-backdrop")
}

#[test]
fn alpha_multi_role_stack_matches_golden() -> Checked {
    matches_golden("compose-alpha-multi-role")
}

#[test]
fn rgba8_opaque_roundtrip_matches_golden() -> Checked {
    matches_golden("convert-rgba8-opaque-roundtrip")
}

#[test]
fn output_matrix_64x48_normal_1x_matches_golden() -> Checked {
    matches_golden("output-matrix-64x48-normal-1x")
}

#[test]
fn output_matrix_64x48_rot90_1x_matches_golden() -> Checked {
    matches_golden("output-matrix-64x48-rot90-1x")
}

#[test]
fn output_matrix_64x48_rot180_1x_matches_golden() -> Checked {
    matches_golden("output-matrix-64x48-rot180-1x")
}

#[test]
fn output_matrix_64x48_rot270_1x_matches_golden() -> Checked {
    matches_golden("output-matrix-64x48-rot270-1x")
}

#[test]
fn output_matrix_80x48_normal_150pct_matches_golden() -> Checked {
    matches_golden("output-matrix-80x48-normal-150pct")
}

#[test]
fn output_matrix_80x48_rot90_150pct_matches_golden() -> Checked {
    matches_golden("output-matrix-80x48-rot90-150pct")
}

#[test]
fn output_matrix_48x32_rot180_2x_matches_golden() -> Checked {
    matches_golden("output-matrix-48x32-rot180-2x")
}

#[test]
fn output_matrix_96x64_rot270_2x_matches_golden() -> Checked {
    matches_golden("output-matrix-96x64-rot270-2x")
}

#[test]
fn the_helper_fails_without_a_named_scene() {
    let name = String::from("nowhere");
    assert_eq!(
        matches_golden(&name),
        Err("no scene is named nowhere".to_string())
    );
}

#[test]
#[ignore = "writes the goldens; cargo xtask golden runs it and then writes MANIFEST"]
fn write_goldens() -> Checked {
    golden::write(golden::GOLDENS)
}

#[test]
#[ignore = "draws the goldens again into the build directory; cargo xtask golden --verify runs it"]
fn redraw_goldens() -> Checked {
    golden::write(golden::REDRAWN)
}

#[test]
fn the_encoding_is_the_description_and_the_bytes() -> Checked {
    let codes = [
        (PixelFormat::Rgba8Premul, 1),
        (PixelFormat::Xrgb8888, 2),
        (PixelFormat::Rgb565, 3),
        (PixelFormat::Argb8888Premul, 4),
    ];
    for (format, code) in codes {
        let desc = BufferDesc::new(3, 2, 7 * format.bytes_per_pixel(), format).map_err(failed)?;
        let bytes: Vec<u8> = (0..desc.byte_len()).map(|byte| byte as u8).collect();
        let stride = 7 * format.bytes_per_pixel();
        let mut expected = Vec::new();
        for field in [3, 2, stride, code] {
            expected.extend_from_slice(&field.to_le_bytes());
        }
        expected.extend_from_slice(&bytes);
        assert_eq!(golden::encode(desc, &bytes)?, expected, "{format:?}");
    }
    Ok(())
}

#[test]
fn a_golden_one_byte_off_fails_at_the_first_differing_pixel() -> Checked {
    let (name, golden) = golden::drawings()?.remove(0);
    assert_eq!(name, "compose-opaque-single");
    let mut drawn = golden.clone();
    let at = |x: usize, y: usize, byte: usize| 16 + y * 64 * 4 + x * 4 + byte;
    drawn[at(10, 5, 1)] = drawn[at(10, 5, 1)].wrapping_add(1);
    let error = golden::compare(name, &golden, &drawn).unwrap_err();
    assert!(
        error.starts_with("compose-opaque-single: pixel (10, 5) is "),
        "{error}"
    );
    assert_eq!(golden::compare(name, &golden, &golden), Ok(()));
    Ok(())
}

#[test]
fn shell_degraded_option_dims_shell_layer_only_without_affecting_default() -> Checked {
    use kosmo_compositor::{
        ComposeOptions, FrameBuffer, PrivateCopies, compose_tree_scene,
        compose_tree_scene_with_options, dim_shell_pixel,
    };
    use kosmo_scene::{
        Input, Layer, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKey, ViewKind,
        ViewTree,
    };
    use kosmo_types::Damage;

    let mut tree = ViewTree::new(
        &[Size::new(32, 32)],
        Limits {
            views: 4,
            views_per_session: 4,
        },
    )
    .map_err(failed)?;
    let (out, v_shell, v_app) = (OutputKey::new(0), ViewKey::new(1), ViewKey::new(2));
    assert_eq!(
        tree.step(Input::Register {
            view: v_shell,
            session: SessionKey::new(1),
            kind: ViewKind::Shell,
        }),
        Outcome::Accepted
    );
    assert_eq!(
        tree.step(Input::Place {
            view: v_shell,
            output: out,
            layer: Layer::Shell,
            rect: Rect::new(0, 0, 32, 16),
        }),
        Outcome::Accepted
    );
    assert_eq!(
        tree.step(Input::Register {
            view: v_app,
            session: SessionKey::new(2),
            kind: ViewKind::Application,
        }),
        Outcome::Accepted
    );
    assert_eq!(
        tree.step(Input::Place {
            view: v_app,
            output: out,
            layer: Layer::Application,
            rect: Rect::new(0, 16, 32, 16),
        }),
        Outcome::Accepted
    );

    let mut copies = PrivateCopies::new();
    copies.allocate(v_shell, 32, 16).map_err(failed)?;
    copies.allocate(v_app, 32, 16).map_err(failed)?;
    let desc = BufferDesc::new(32, 16, 32 * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut dmg = Damage::new(desc);
    dmg.add(0, 0, 32, 16);
    let shell_px = [204_u8, 212, 224, 255];
    let app_px = [64_u8, 128, 192, 255];
    copies
        .seal_commit(v_shell, desc, &shell_px.repeat(32 * 16), &dmg)
        .map_err(failed)?;
    copies
        .seal_commit(v_app, desc, &app_px.repeat(32 * 16), &dmg)
        .map_err(failed)?;

    let mut normal = FrameBuffer::new_opaque_black(32, 32).map_err(failed)?;
    let mut degraded = FrameBuffer::new_opaque_black(32, 32).map_err(failed)?;
    let mut restored = FrameBuffer::new_opaque_black(32, 32).map_err(failed)?;
    let whole = normal.whole();

    compose_tree_scene(&tree, out, &copies, [0, 0, 0, 255], &whole, &mut normal).map_err(failed)?;
    compose_tree_scene_with_options(
        &tree,
        out,
        &copies,
        [0, 0, 0, 255],
        &whole,
        ComposeOptions {
            shell_degraded: true,
        },
        &mut degraded,
    )
    .map_err(failed)?;
    compose_tree_scene_with_options(
        &tree,
        out,
        &copies,
        [0, 0, 0, 255],
        &whole,
        ComposeOptions {
            shell_degraded: false,
        },
        &mut restored,
    )
    .map_err(failed)?;

    assert_eq!(restored.bytes(), normal.bytes());
    for y in 0..16 {
        for x in 0..32 {
            assert_eq!(normal.pixel_or_black(x, y), shell_px);
            assert_eq!(degraded.pixel_or_black(x, y), dim_shell_pixel(shell_px));
        }
    }
    for y in 16..32 {
        for x in 0..32 {
            assert_eq!(normal.pixel_or_black(x, y), app_px);
            assert_eq!(degraded.pixel_or_black(x, y), app_px);
        }
    }
    Ok(())
}

#[test]
fn latch_with_options_applies_uniform_shell_dimming_across_multi_slice_frame() -> Checked {
    use kosmo_compositor::{
        ComposeOptions, FrameBuffer, OutputFrameState, PrivateCopies, SliceOutcome, dim_shell_pixel,
    };
    use kosmo_scene::{
        Input, Layer, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKey, ViewKind,
        ViewTree,
    };
    use kosmo_types::{Damage, MonoTime};

    // 256 x 128 = 32,768 px = 2 * SLICE_PX, guaranteeing a 2-slice frame.
    let (w, h) = (256_u32, 128_u32);
    let out = OutputKey::new(0);
    let mut tree = ViewTree::new(
        &[Size::new(w, h)],
        Limits {
            views: 4,
            views_per_session: 4,
        },
    )
    .map_err(failed)?;
    let v_shell = ViewKey::new(1);
    assert_eq!(
        tree.step(Input::Register {
            view: v_shell,
            session: SessionKey::new(1),
            kind: ViewKind::Shell,
        }),
        Outcome::Accepted
    );
    assert_eq!(
        tree.step(Input::Place {
            view: v_shell,
            output: out,
            layer: Layer::Shell,
            rect: Rect::new(0, 0, w, h),
        }),
        Outcome::Accepted
    );

    let mut copies = PrivateCopies::new();
    copies.allocate(v_shell, w, h).map_err(failed)?;
    let desc = BufferDesc::new(w, h, w * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut dmg = Damage::new(desc);
    dmg.add(0, 0, w, h);
    let shell_px = [200_u8, 160, 120, 255];
    copies
        .seal_commit(v_shell, desc, &shell_px.repeat((w * h) as usize), &dmg)
        .map_err(failed)?;

    let mut state = OutputFrameState::with_default_period(desc).map_err(failed)?;
    state.queue_damage(&dmg).map_err(failed)?;
    assert!(state.latch_with_options(
        MonoTime::from_nanos(0),
        ComposeOptions {
            shell_degraded: true,
        },
    ));

    let scene: Vec<_> = tree.scene(out).collect();
    let mut fb = FrameBuffer::new_opaque_black(w, h).map_err(failed)?;
    let first = state
        .step_slice(
            MonoTime::from_nanos(1_000),
            &scene,
            &copies,
            [0, 0, 0, 255],
            &mut fb,
        )
        .map_err(failed)?;
    assert!(matches!(first, SliceOutcome::InProgress { .. }));

    let second = state
        .step_slice(
            MonoTime::from_nanos(2_000),
            &scene,
            &copies,
            [0, 0, 0, 255],
            &mut fb,
        )
        .map_err(failed)?;
    assert!(matches!(second, SliceOutcome::Committed { .. }));

    let expected = dim_shell_pixel(shell_px);
    for y in 0..h {
        for x in 0..w {
            assert_eq!(fb.pixel_or_black(x, y), expected, "mismatch at ({x}, {y})");
        }
    }
    Ok(())
}
