//! The scene, format conversion, and output transform/scale matrix goldens of `kosmo-compositor`.

use kosmo_compositor::{
    FrameBuffer, OutputScale, OutputTransform, PrivateCopies, compose_tree_scene,
    transform_and_scale_framebuffer,
};
use kosmo_scene::{
    Input, Layer, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKey, ViewKind, ViewTree,
};
use kosmo_types::{BufferDesc, Damage, DamageRect, PixelFormat, convert};

use super::{Checked, failed};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;

pub struct Scene {
    pub name: &'static str,
    pub render_fn: fn() -> Checked<(BufferDesc, Vec<u8>)>,
}

impl Scene {
    pub fn render(&self) -> Checked<(BufferDesc, Vec<u8>)> {
        (self.render_fn)()
    }
}

pub fn all() -> Checked<Vec<Scene>> {
    Ok(vec![
        Scene {
            name: "compose-opaque-single",
            render_fn: render_opaque_single,
        },
        Scene {
            name: "compose-stacked-alpha",
            render_fn: render_stacked_alpha,
        },
        Scene {
            name: "compose-clip-and-unaligned",
            render_fn: render_clip_and_unaligned,
        },
        Scene {
            name: "compose-multi-damage",
            render_fn: render_multi_damage,
        },
        Scene {
            name: "compose-overlap-occlusion",
            render_fn: render_overlap_occlusion,
        },
        Scene {
            name: "compose-boundary-edge",
            render_fn: render_boundary_edge,
        },
        Scene {
            name: "format-rgba8-premul",
            render_fn: || render_format(PixelFormat::Rgba8Premul),
        },
        Scene {
            name: "format-xrgb8888",
            render_fn: || render_format(PixelFormat::Xrgb8888),
        },
        Scene {
            name: "format-rgb565",
            render_fn: || render_format(PixelFormat::Rgb565),
        },
        Scene {
            name: "format-argb8888-premul",
            render_fn: || render_format(PixelFormat::Argb8888Premul),
        },
        Scene {
            name: "compose-translucent-backdrop",
            render_fn: render_translucent_backdrop,
        },
        Scene {
            name: "compose-alpha-multi-role",
            render_fn: render_alpha_multi_role,
        },
        Scene {
            name: "convert-rgba8-opaque-roundtrip",
            render_fn: render_rgba8_opaque_roundtrip,
        },
        Scene {
            name: "output-matrix-64x48-normal-1x",
            render_fn: || render_output_matrix(64, 48, OutputTransform::Normal, 120, 120),
        },
        Scene {
            name: "output-matrix-64x48-rot90-1x",
            render_fn: || render_output_matrix(64, 48, OutputTransform::Rotate90, 120, 120),
        },
        Scene {
            name: "output-matrix-64x48-rot180-1x",
            render_fn: || render_output_matrix(64, 48, OutputTransform::Rotate180, 120, 120),
        },
        Scene {
            name: "output-matrix-64x48-rot270-1x",
            render_fn: || render_output_matrix(64, 48, OutputTransform::Rotate270, 120, 120),
        },
        Scene {
            name: "output-matrix-80x48-normal-150pct",
            render_fn: || render_output_matrix(80, 48, OutputTransform::Normal, 180, 120),
        },
        Scene {
            name: "output-matrix-80x48-rot90-150pct",
            render_fn: || render_output_matrix(80, 48, OutputTransform::Rotate90, 180, 120),
        },
        Scene {
            name: "output-matrix-48x32-rot180-2x",
            render_fn: || render_output_matrix(48, 32, OutputTransform::Rotate180, 240, 120),
        },
        Scene {
            name: "output-matrix-96x64-rot270-2x",
            render_fn: || render_output_matrix(96, 64, OutputTransform::Rotate270, 240, 120),
        },
    ])
}

fn new_tree() -> Checked<ViewTree> {
    ViewTree::new(
        &[Size::new(WIDTH, HEIGHT)],
        Limits {
            views: 16,
            views_per_session: 16,
        },
    )
    .map_err(|err| format!("{err:?}"))
}

fn register_and_place(
    tree: &mut ViewTree,
    session: SessionKey,
    view: ViewKey,
    kind: ViewKind,
    rect: Rect,
) -> Checked {
    match tree.step(Input::Register {
        view,
        session,
        kind,
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("register rejected: {err:?}")),
    }
    match tree.step(Input::Place {
        view,
        output: OutputKey::new(0),
        layer: kind.layer(),
        rect,
    }) {
        Outcome::Accepted => Ok(()),
        Outcome::Rejected(err) => Err(format!("place rejected: {err:?}")),
    }
}

fn fill_pattern_buffer(
    width: u32,
    height: u32,
    mut pixel: impl FnMut(u32, u32) -> [u8; 4],
) -> Checked<FrameBuffer> {
    let desc =
        BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut bytes = vec![0_u8; desc.byte_len() as usize];
    for y in 0..height {
        for x in 0..width {
            let off = ((y * width + x) * 4) as usize;
            bytes[off..off + 4].copy_from_slice(&pixel(x, y));
        }
    }
    FrameBuffer::from_bytes(desc, bytes).map_err(|err| format!("{err:?}"))
}

fn render_opaque_single() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, v) = (SessionKey::new(1), ViewKey::new(1));
    register_and_place(
        &mut tree,
        s,
        v,
        ViewKind::Application,
        Rect::new(12, 8, 40, 30),
    )?;

    let mut copies = PrivateCopies::new();
    let buf = fill_pattern_buffer(40, 30, |x, y| {
        if y < 6 {
            [40, 120, 210, 255]
        } else {
            [(x * 5 + 30) as u8, (y * 6 + 40) as u8, 180, 255]
        }
    })?;
    copies.insert(v, buf);

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [24, 32, 48, 255],
        &whole,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;
    Ok((target.desc(), target.into_bytes()))
}

fn render_stacked_alpha() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, v1, v2, v3) = (
        SessionKey::new(1),
        ViewKey::new(1),
        ViewKey::new(2),
        ViewKey::new(3),
    );
    register_and_place(
        &mut tree,
        s,
        v1,
        ViewKind::Application,
        Rect::new(4, 4, 40, 36),
    )?;
    register_and_place(
        &mut tree,
        s,
        v2,
        ViewKind::Application,
        Rect::new(16, 10, 36, 30),
    )?;
    register_and_place(&mut tree, s, v3, ViewKind::Shell, Rect::new(24, 16, 32, 24))?;

    let mut copies = PrivateCopies::new();
    copies.insert(
        v1,
        fill_pattern_buffer(40, 36, |x, y| {
            if ((x / 4) + (y / 4)).is_multiple_of(2) {
                [210, 180, 60, 255]
            } else {
                [60, 140, 90, 255]
            }
        })?,
    );
    copies.insert(v2, fill_pattern_buffer(36, 30, |_, _| [128, 32, 16, 128])?);
    copies.insert(v3, fill_pattern_buffer(32, 24, |_, _| [16, 96, 144, 192])?);

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [20, 24, 30, 255],
        &whole,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;
    Ok((target.desc(), target.into_bytes()))
}

fn render_clip_and_unaligned() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, v1, v2) = (SessionKey::new(1), ViewKey::new(1), ViewKey::new(2));
    register_and_place(
        &mut tree,
        s,
        v1,
        ViewKind::Application,
        Rect::new(4, 6, 24, 32),
    )?;
    register_and_place(
        &mut tree,
        s,
        v2,
        ViewKind::Application,
        Rect::new(34, 6, 24, 32),
    )?;

    let mut copies = PrivateCopies::new();
    // Smaller client buffer (14x18) leaves opaque black [0, 0, 0, 255] in uncovered area.
    copies
        .allocate(v1, 24, 32)
        .map_err(|err| format!("{err:?}"))?;
    let small_desc = BufferDesc::new(14, 18, 14 * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let small_bytes = [230_u8, 160, 40, 255].repeat(14 * 18);
    let mut small_damage = Damage::new(small_desc);
    small_damage.add(0, 0, 14, 18);
    copies
        .seal_commit(v1, small_desc, &small_bytes, &small_damage)
        .map_err(|err| format!("{err:?}"))?;

    // Larger client buffer (40x44) is top-left aligned and clipped to 24x32.
    copies
        .allocate(v2, 24, 32)
        .map_err(|err| format!("{err:?}"))?;
    let large_desc = BufferDesc::new(40, 44, 40 * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut large_bytes = vec![0_u8; large_desc.byte_len() as usize];
    for y in 0..44_u32 {
        for x in 0..40_u32 {
            let off = ((y * 40 + x) * 4) as usize;
            let px = if x >= 24 || y >= 32 {
                [255, 0, 255, 255]
            } else if x == 23 || y == 31 {
                [240, 240, 240, 255]
            } else {
                [50, (120 + x * 4) as u8, (80 + y * 4) as u8, 255]
            };
            large_bytes[off..off + 4].copy_from_slice(&px);
        }
    }
    let mut large_damage = Damage::new(large_desc);
    large_damage.add(0, 0, 40, 44);
    copies
        .seal_commit(v2, large_desc, &large_bytes, &large_damage)
        .map_err(|err| format!("{err:?}"))?;

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [30, 30, 36, 255],
        &whole,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;
    Ok((target.desc(), target.into_bytes()))
}

fn render_multi_damage() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, v) = (SessionKey::new(1), ViewKey::new(1));
    register_and_place(
        &mut tree,
        s,
        v,
        ViewKind::Application,
        Rect::new(8, 8, 48, 32),
    )?;

    let mut copies = PrivateCopies::new();
    copies.insert(v, fill_pattern_buffer(48, 32, |_, _| [140, 210, 60, 255])?);

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    // Pre-fill with a sentinel background color; pixels outside damage keep it.
    target.fill([90, 20, 70, 255]);

    let mut damage = Damage::new(target.desc());
    damage.add(4, 4, 16, 16);
    damage.add(40, 24, 18, 16);
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [16, 48, 64, 255],
        &damage,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;
    Ok((target.desc(), target.into_bytes()))
}

fn render_overlap_occlusion() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, lower, upper) = (SessionKey::new(1), ViewKey::new(1), ViewKey::new(2));
    register_and_place(
        &mut tree,
        s,
        lower,
        ViewKind::Application,
        Rect::new(6, 6, 44, 36),
    )?;
    register_and_place(
        &mut tree,
        s,
        upper,
        ViewKind::Application,
        Rect::new(20, 14, 32, 24),
    )?;
    match tree.step(Input::StackingOrder {
        output: OutputKey::new(0),
        layer: Layer::Application,
        order: vec![lower, upper],
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("stacking rejected: {err:?}")),
    }

    let mut copies = PrivateCopies::new();
    copies.insert(
        lower,
        fill_pattern_buffer(44, 36, |_, _| [220, 70, 50, 255])?,
    );
    copies.insert(
        upper,
        fill_pattern_buffer(32, 24, |_, _| [40, 190, 210, 255])?,
    );

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [18, 22, 28, 255],
        &whole,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;

    // Update lower view and compose only a partial damage rect crossing the upper view's boundary.
    copies.insert(
        lower,
        fill_pattern_buffer(44, 36, |_, _| [245, 160, 40, 255])?,
    );
    let mut partial = Damage::new(target.desc());
    partial.add(12, 10, 32, 24);
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [18, 22, 28, 255],
        &partial,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;

    Ok((target.desc(), target.into_bytes()))
}

fn render_boundary_edge() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, v) = (SessionKey::new(1), ViewKey::new(1));
    register_and_place(
        &mut tree,
        s,
        v,
        ViewKind::Application,
        Rect::new(44, 30, 20, 18),
    )?;

    let mut copies = PrivateCopies::new();
    copies.insert(
        v,
        fill_pattern_buffer(20, 18, |x, y| {
            [(100 + x * 7) as u8, (60 + y * 10) as u8, 220, 255]
        })?,
    );

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [28, 34, 44, 255],
        &whole,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;

    // Empty damage leaves target bytes completely untouched.
    let before = target.clone();
    let empty = Damage::new(target.desc());
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [255, 0, 0, 255],
        &empty,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;
    if target.bytes() != before.bytes() {
        return Err("empty damage mutated target buffer".to_string());
    }

    Ok((target.desc(), target.into_bytes()))
}

fn render_format(target_format: PixelFormat) -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, base, overlay) = (SessionKey::new(1), ViewKey::new(1), ViewKey::new(2));
    register_and_place(
        &mut tree,
        s,
        base,
        ViewKind::Application,
        Rect::new(0, 0, WIDTH, HEIGHT),
    )?;
    register_and_place(
        &mut tree,
        s,
        overlay,
        ViewKind::Shell,
        Rect::new(12, 8, 40, 32),
    )?;

    let mut copies = PrivateCopies::new();
    // Rich gradient + crisp highlight bars.
    copies.insert(
        base,
        fill_pattern_buffer(WIDTH, HEIGHT, |x, y| {
            if y < 6 {
                match x / 16 {
                    0 => [255, 0, 0, 255],
                    1 => [0, 255, 0, 255],
                    2 => [0, 0, 255, 255],
                    _ => [255, 255, 255, 255],
                }
            } else {
                let r = ((x * 255) / (WIDTH - 1)) as u8;
                let g = ((y * 255) / (HEIGHT - 1)) as u8;
                let b = (((x + y) * 255) / (WIDTH + HEIGHT - 2)) as u8;
                [r, g, b, 255]
            }
        })?,
    );
    // Translucent premultiplied overlay.
    copies.insert(
        overlay,
        fill_pattern_buffer(40, 32, |x, y| {
            let a = 160_u32;
            let r = (((x * 6) % 256) * a / 255) as u8;
            let g = (((y * 7) % 256) * a / 255) as u8;
            let b = (220 * a / 255) as u8;
            [r, g, b, a as u8]
        })?,
    );

    let mut composed =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = composed.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [0, 0, 0, 255],
        &whole,
        &mut composed,
    )
    .map_err(|err| format!("{err:?}"))?;

    let out_stride = WIDTH * target_format.bytes_per_pixel();
    let out_desc = BufferDesc::new(WIDTH, HEIGHT, out_stride, target_format).map_err(failed)?;
    let mut out_bytes = vec![0_u8; out_desc.byte_len() as usize];
    composed
        .convert_into(&whole, out_desc, &mut out_bytes)
        .map_err(|err| format!("{err:?}"))?;
    Ok((out_desc, out_bytes))
}

fn register_and_place_popup(
    tree: &mut ViewTree,
    session: SessionKey,
    view: ViewKey,
    parent: ViewKey,
    rect: Rect,
) -> Checked {
    match tree.step(Input::RegisterPopup {
        view,
        session,
        parent,
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("register popup rejected: {err:?}")),
    }
    match tree.step(Input::Place {
        view,
        output: OutputKey::new(0),
        layer: Layer::Overlay,
        rect,
    }) {
        Outcome::Accepted => Ok(()),
        Outcome::Rejected(err) => Err(format!("place popup rejected: {err:?}")),
    }
}

/// Translucent popup view initialized with fully transparent `[0, 0, 0, 0]`
/// private copy and partially committed over an opaque application view,
/// confirming zero black artifacts in the uncommitted transparent margin.
fn render_translucent_backdrop() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, app, popup) = (SessionKey::new(1), ViewKey::new(1), ViewKey::new(2));
    register_and_place(
        &mut tree,
        s,
        app,
        ViewKind::Application,
        Rect::new(0, 0, WIDTH, HEIGHT),
    )?;
    register_and_place_popup(&mut tree, s, popup, app, Rect::new(8, 6, 48, 36))?;

    let mut copies = PrivateCopies::new();
    copies.insert(
        app,
        fill_pattern_buffer(WIDTH, HEIGHT, |x, y| {
            if ((x / 8) + (y / 8)).is_multiple_of(2) {
                [220, 190, 90, 255]
            } else {
                [70, 145, 195, 255]
            }
        })?,
    );

    // Initialize popup private copy as fully transparent [0, 0, 0, 0] and
    // seal only a 32x24 partial commit; the remaining 48x36 margin stays
    // transparent and lets the application checkerboard show through cleanly.
    copies
        .allocate_for_kind(popup, ViewKind::Popup, 48, 36)
        .map_err(|err| format!("{err:?}"))?;
    let partial_desc = BufferDesc::new(32, 24, 32 * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut partial_bytes = vec![0_u8; partial_desc.byte_len() as usize];
    for y in 0..24_u32 {
        for x in 0..32_u32 {
            let off = ((y * 32 + x) * 4) as usize;
            let px = if (10..22).contains(&x) && (6..18).contains(&y) {
                [0, 0, 0, 0]
            } else {
                [144, 36, 48, 180]
            };
            partial_bytes[off..off + 4].copy_from_slice(&px);
        }
    }
    let mut partial_damage = Damage::new(partial_desc);
    partial_damage.add(0, 0, 32, 24);
    copies
        .seal_commit(popup, partial_desc, &partial_bytes, &partial_damage)
        .map_err(|err| format!("{err:?}"))?;

    let mut target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [16, 20, 28, 255],
        &whole,
        &mut target,
    )
    .map_err(|err| format!("{err:?}"))?;

    // Uncommitted margin of the popup (e.g. output pixel (48, 36)) must equal
    // the underlying application pixel rather than opaque black.
    let app_margin_px = copies
        .get(app)
        .ok_or_else(|| "missing application backing copy".to_string())?
        .pixel_or_black(48, 36);
    if target.pixel_or_black(48, 36) != app_margin_px {
        return Err(format!(
            "uncommitted translucent margin did not preserve underlying pixel: got {:?}, want {:?}",
            target.pixel_or_black(48, 36),
            app_margin_px
        ));
    }
    Ok((target.desc(), target.into_bytes()))
}

/// Multi-role translucent stack (opaque application + translucent dialog +
/// translucent popup + translucent shell overlay) verifying exact integer
/// `blend_source_over` and partial-damage equivalence.
fn render_alpha_multi_role() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s_app, s_shell) = (SessionKey::new(1), SessionKey::new(2));
    let (base, dialog, popup, shell_overlay) = (
        ViewKey::new(1),
        ViewKey::new(2),
        ViewKey::new(3),
        ViewKey::new(4),
    );
    register_and_place(
        &mut tree,
        s_app,
        base,
        ViewKind::Application,
        Rect::new(0, 0, WIDTH, HEIGHT),
    )?;
    register_and_place(
        &mut tree,
        s_app,
        dialog,
        ViewKind::Application,
        Rect::new(6, 6, 38, 30),
    )?;
    register_and_place_popup(&mut tree, s_app, popup, dialog, Rect::new(14, 12, 28, 22))?;
    match tree.step(Input::Register {
        view: shell_overlay,
        session: s_shell,
        kind: ViewKind::Shell,
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("register shell overlay rejected: {err:?}")),
    }
    match tree.step(Input::Place {
        view: shell_overlay,
        output: OutputKey::new(0),
        layer: Layer::Overlay,
        rect: Rect::new(26, 18, 34, 24),
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("place shell overlay rejected: {err:?}")),
    }

    let mut copies = PrivateCopies::new();
    copies.insert(
        base,
        fill_pattern_buffer(WIDTH, HEIGHT, |x, y| {
            let r = ((x * 200) / (WIDTH - 1) + 25) as u8;
            let g = ((y * 200) / (HEIGHT - 1) + 25) as u8;
            [r, g, 140, 255]
        })?,
    );
    copies
        .allocate_transparent(dialog, 38, 30)
        .map_err(|err| format!("{err:?}"))?;
    let dlg_buf = fill_pattern_buffer(38, 30, |x, y| {
        if x < 2 || y < 2 || x >= 36 || y >= 28 {
            [0, 0, 0, 0]
        } else {
            [112, 32, 24, 144]
        }
    })?;
    let dlg_whole = dlg_buf.whole();
    copies
        .seal_commit(dialog, dlg_buf.desc(), dlg_buf.bytes(), &dlg_whole)
        .map_err(|err| format!("{err:?}"))?;

    copies
        .allocate_for_kind(popup, ViewKind::Popup, 28, 22)
        .map_err(|err| format!("{err:?}"))?;
    let pop_buf = fill_pattern_buffer(28, 22, |x, y| {
        if x < 2 || y < 2 {
            [0, 0, 0, 0]
        } else {
            [20, 120, 40, 160]
        }
    })?;
    let pop_whole = pop_buf.whole();
    copies
        .seal_commit(popup, pop_buf.desc(), pop_buf.bytes(), &pop_whole)
        .map_err(|err| format!("{err:?}"))?;

    copies
        .allocate_for_kind(shell_overlay, ViewKind::Shell, 34, 24)
        .map_err(|err| format!("{err:?}"))?;
    let ov_buf = fill_pattern_buffer(34, 24, |_, _| [24, 56, 152, 176])?;
    let ov_whole = ov_buf.whole();
    copies
        .seal_commit(shell_overlay, ov_buf.desc(), ov_buf.bytes(), &ov_whole)
        .map_err(|err| format!("{err:?}"))?;

    let mut whole_target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = whole_target.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [12, 16, 24, 255],
        &whole,
        &mut whole_target,
    )
    .map_err(|err| format!("{err:?}"))?;

    // Partial-damage compositing over multi-role overlaps must match whole
    // redraw byte for byte inside every damaged rectangle.
    let mut partial_target =
        FrameBuffer::new_opaque_black(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let mut partial_damage = Damage::new(partial_target.desc());
    partial_damage.add(6, 6, 20, 20);
    partial_damage.add(24, 16, 36, 26);
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [12, 16, 24, 255],
        &partial_damage,
        &mut partial_target,
    )
    .map_err(|err| format!("{err:?}"))?;
    for rect in partial_damage.rects() {
        for y in rect.y()..(rect.y() + rect.height()) {
            for x in rect.x()..(rect.x() + rect.width()) {
                if partial_target.pixel_or_black(x, y) != whole_target.pixel_or_black(x, y) {
                    return Err(format!(
                        "partial damage mismatch at ({x}, {y}): got {:?}, want {:?}",
                        partial_target.pixel_or_black(x, y),
                        whole_target.pixel_or_black(x, y)
                    ));
                }
            }
        }
    }

    Ok((whole_target.desc(), whole_target.into_bytes()))
}

/// Translucent composed `Rgba8Premul` frame round-tripped through
/// `Argb8888Premul` (top half, lossless), `Xrgb8888` (bottom-left) and
/// `Rgb565` (bottom-right) back to `Rgba8Premul` via `kosmo_types::convert`.
fn render_rgba8_opaque_roundtrip() -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = new_tree()?;
    let (s, bottom_layer, top_layer) = (SessionKey::new(1), ViewKey::new(1), ViewKey::new(2));
    register_and_place(
        &mut tree,
        s,
        bottom_layer,
        ViewKind::Application,
        Rect::new(4, 4, 56, 40),
    )?;
    register_and_place(
        &mut tree,
        s,
        top_layer,
        ViewKind::Shell,
        Rect::new(12, 8, 40, 32),
    )?;

    let mut copies = PrivateCopies::new();
    copies.insert(
        bottom_layer,
        fill_pattern_buffer(56, 40, |x, y| {
            let a = 192_u32;
            let r = (((x * 4 + 32).min(255)) * a / 255) as u8;
            let g = (((y * 5 + 40).min(255)) * a / 255) as u8;
            let b = (180 * a / 255) as u8;
            [r, g, b, a as u8]
        })?,
    );
    copies.insert(
        top_layer,
        fill_pattern_buffer(40, 32, |x, y| {
            let a = 144_u32;
            let r = (((x * 5 + 50).min(255)) * a / 255) as u8;
            let g = (110 * a / 255) as u8;
            let b = (((y * 6 + 60).min(255)) * a / 255) as u8;
            [r, g, b, a as u8]
        })?,
    );

    // Compose over a transparent background so the composed Rgba8Premul frame
    // retains A = 0 borders and 0 < A < 255 translucent pixels.
    let mut composed =
        FrameBuffer::new_transparent(WIDTH, HEIGHT).map_err(|err| format!("{err:?}"))?;
    let whole = composed.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [0, 0, 0, 0],
        &whole,
        &mut composed,
    )
    .map_err(|err| format!("{err:?}"))?;

    let rgba_desc = composed.desc();
    let mut result = vec![0_u8; rgba_desc.byte_len() as usize];

    // Top half (64x24): Rgba8Premul -> Argb8888Premul -> Rgba8Premul (lossless).
    let top_rect = DamageRect::new(0, 0, WIDTH, 24).ok_or_else(|| failed("top rect"))?;
    let argb_desc =
        BufferDesc::new(WIDTH, 24, WIDTH * 4, PixelFormat::Argb8888Premul).map_err(failed)?;
    let mut argb_bytes = vec![0_u8; argb_desc.byte_len() as usize];
    convert(
        rgba_desc,
        composed.bytes(),
        top_rect,
        argb_desc,
        &mut argb_bytes,
        0,
        0,
    )
    .map_err(failed)?;
    convert(
        argb_desc,
        &argb_bytes,
        top_rect,
        rgba_desc,
        &mut result,
        0,
        0,
    )
    .map_err(failed)?;
    let top_byte_len = (WIDTH * 24 * 4) as usize;
    if result[..top_byte_len] != composed.bytes()[..top_byte_len] {
        return Err("Rgba8Premul <-> Argb8888Premul roundtrip was not lossless".to_string());
    }

    // Bottom-left (32x24): Rgba8Premul -> Xrgb8888 -> Rgba8Premul.
    let bl_src = DamageRect::new(0, 24, 32, 24).ok_or_else(|| failed("bl src"))?;
    let quad_rect = DamageRect::new(0, 0, 32, 24).ok_or_else(|| failed("quad rect"))?;
    let xrgb_desc = BufferDesc::new(32, 24, 32 * 4, PixelFormat::Xrgb8888).map_err(failed)?;
    let mut xrgb_bytes = vec![0_u8; xrgb_desc.byte_len() as usize];
    convert(
        rgba_desc,
        composed.bytes(),
        bl_src,
        xrgb_desc,
        &mut xrgb_bytes,
        0,
        0,
    )
    .map_err(failed)?;
    convert(
        xrgb_desc,
        &xrgb_bytes,
        quad_rect,
        rgba_desc,
        &mut result,
        0,
        24,
    )
    .map_err(failed)?;

    // Bottom-right (32x24): Rgba8Premul -> Rgb565 -> Rgba8Premul.
    let br_src = DamageRect::new(32, 24, 32, 24).ok_or_else(|| failed("br src"))?;
    let rgb565_desc = BufferDesc::new(32, 24, 32 * 2, PixelFormat::Rgb565).map_err(failed)?;
    let mut rgb565_bytes = vec![0_u8; rgb565_desc.byte_len() as usize];
    convert(
        rgba_desc,
        composed.bytes(),
        br_src,
        rgb565_desc,
        &mut rgb565_bytes,
        0,
        0,
    )
    .map_err(failed)?;
    convert(
        rgb565_desc,
        &rgb565_bytes,
        quad_rect,
        rgba_desc,
        &mut result,
        32,
        24,
    )
    .map_err(failed)?;

    Ok((rgba_desc, result))
}

fn render_output_matrix(
    logical_width: u32,
    logical_height: u32,
    transform: OutputTransform,
    scale_num: u32,
    scale_den: u32,
) -> Checked<(BufferDesc, Vec<u8>)> {
    let mut tree = ViewTree::new(
        &[Size::new(logical_width, logical_height)],
        Limits {
            views: 16,
            views_per_session: 16,
        },
    )
    .map_err(failed)?;

    let out = OutputKey::new(0);
    let bar_h = 8_u32.min(logical_height / 4).max(4);
    let app_h = logical_height.saturating_sub(bar_h).max(1);
    let (s_shell, s_app) = (SessionKey::new(1), SessionKey::new(2));
    let (v_strip, v_app, v_ov) = (ViewKey::new(1), ViewKey::new(2), ViewKey::new(3));

    register_and_place(
        &mut tree,
        s_shell,
        v_strip,
        ViewKind::Shell,
        Rect::new(0, 0, logical_width, bar_h),
    )?;
    register_and_place(
        &mut tree,
        s_app,
        v_app,
        ViewKind::Application,
        Rect::new(0, bar_h, logical_width, app_h),
    )?;
    let ov_w = (logical_width / 2).max(8);
    let ov_h = (app_h / 2).max(6);
    match tree.step(Input::Register {
        view: v_ov,
        session: s_shell,
        kind: ViewKind::Shell,
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("register overlay rejected: {err:?}")),
    }
    match tree.step(Input::Place {
        view: v_ov,
        output: out,
        layer: Layer::Overlay,
        rect: Rect::new(logical_width / 3, bar_h + app_h / 4, ov_w, ov_h),
    }) {
        Outcome::Accepted => {}
        Outcome::Rejected(err) => return Err(format!("place overlay rejected: {err:?}")),
    }

    let mut copies = PrivateCopies::new();
    // Asymmetric top strip: bright red top-left marker, bright green top-right marker.
    copies.insert(
        v_strip,
        fill_pattern_buffer(logical_width, bar_h, |x, y| {
            if x < 6 && y < 4 {
                [240, 40, 40, 255]
            } else if x + 6 >= logical_width && y < 4 {
                [40, 220, 60, 255]
            } else {
                [36, 48, 72, 255]
            }
        })?,
    );
    // Asymmetric application body: bright blue bottom-left, amber bottom-right, diagonal stripe.
    copies.insert(
        v_app,
        fill_pattern_buffer(logical_width, app_h, |x, y| {
            if x < 6 && y + 4 >= app_h {
                [40, 90, 245, 255]
            } else if x + 6 >= logical_width && y + 4 >= app_h {
                [245, 195, 30, 255]
            } else if (x + y * 2) % 12 < 3 {
                [210, 220, 235, 255]
            } else {
                [56, 74, 98, 255]
            }
        })?,
    );
    // Semi-transparent premultiplied overlay in the middle region (offset right and down).
    copies.insert(
        v_ov,
        fill_pattern_buffer(ov_w, ov_h, |x, y| {
            if x == 0 || y == 0 || x + 1 == ov_w || y + 1 == ov_h {
                [180, 120, 220, 224]
            } else {
                [96, 32, 128, 160]
            }
        })?,
    );

    let mut logical =
        FrameBuffer::new_opaque_black(logical_width, logical_height).map_err(failed)?;
    let whole = logical.whole();
    compose_tree_scene(&tree, out, &copies, [16, 20, 28, 255], &whole, &mut logical)
        .map_err(failed)?;

    let scale = OutputScale::new(scale_num, scale_den).map_err(failed)?;
    let projected = transform_and_scale_framebuffer(&logical, transform, scale).map_err(failed)?;
    Ok((projected.desc(), projected.into_bytes()))
}
