//! The 6 scene goldens and 4 format conversion goldens of `kosmo-compositor`.

use kosmo_compositor::{FrameBuffer, PrivateCopies, compose_tree_scene};
use kosmo_scene::{
    Input, Layer, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKey, ViewKind, ViewTree,
};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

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
