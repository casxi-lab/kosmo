//! Pure-integer damage-region software compositing.

use kosmo_scene::{Layer, OutputKey, Placed, Point, Rect, ViewTree};
use kosmo_types::{Damage, DamageRect};

use crate::buffer::{FrameBuffer, OPAQUE_BLACK, PrivateCopies, validate_damage};

/// Rendering options applied during software compositing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ComposeOptions {
    /// When `true`, views placed in [`Layer::Shell`] are deterministically
    /// dimmed (`RGB >> 1`, preserving alpha) while the graphical shell is
    /// unresponsive.
    pub shell_degraded: bool,
}

/// Deterministically dims a premultiplied `Rgba8Premul` shell pixel by halving
/// each RGB channel (`c >> 1`) while preserving alpha.
///
/// Because every valid premultiplied pixel satisfies `r, g, b <= a`, right
/// shifting RGB by 1 always yields a valid premultiplied pixel.
pub const fn dim_shell_pixel(pixel: [u8; 4]) -> [u8; 4] {
    [pixel[0] >> 1, pixel[1] >> 1, pixel[2] >> 1, pixel[3]]
}

/// Errors returned while compositing a scene into an output [`FrameBuffer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComposeError {
    /// The damage region does not match the output framebuffer's dimensions.
    DamageMismatch,
    /// The requested output key does not exist in the view tree.
    UnknownOutput(OutputKey),
    /// The output framebuffer dimensions do not match the view tree output.
    OutputSizeMismatch,
}

/// Blends premultiplied `src` over `dst` (`Rgba8Premul`) using exact integer
/// arithmetic.
///
/// - When `src[3] == 255`, `src` overwrites `dst` directly.
/// - When `src[3] == 0`, `dst` is returned unchanged.
/// - Otherwise each channel computes
///   `src[c].saturating_add(((dst[c] as u16 * (255 - src[3]) as u16 + 127) / 255) as u8)`.
pub const fn blend_source_over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let sa = src[3];
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let inv_a = (255 - sa) as u16;
    [
        src[0].saturating_add(((dst[0] as u16 * inv_a + 127) / 255) as u8),
        src[1].saturating_add(((dst[1] as u16 * inv_a + 127) / 255) as u8),
        src[2].saturating_add(((dst[2] as u16 * inv_a + 127) / 255) as u8),
        src[3].saturating_add(((dst[3] as u16 * inv_a + 127) / 255) as u8),
    ]
}

/// Pre-resolved entry in a composited scene slice.
#[derive(Clone, Copy)]
pub(crate) struct ResolvedView<'a> {
    pub(crate) rect: Rect,
    pub(crate) copy: Option<&'a FrameBuffer>,
    pub(crate) dim_shell: bool,
}

/// Resolves every placed view in `scene` against `copies` once per pass.
pub(crate) fn resolve_scene<'a>(
    scene: &[Placed],
    copies: &'a PrivateCopies,
    options: ComposeOptions,
) -> Vec<ResolvedView<'a>> {
    scene
        .iter()
        .map(|placed| ResolvedView {
            rect: placed.rect,
            copy: copies.get(placed.view),
            dim_shell: options.shell_degraded && placed.layer == Layer::Shell,
        })
        .collect()
}

/// Computes the exact final pixel `(x, y)` bottom-to-top from `bg` and the
/// resolved view stack.
///
/// Because every pixel is evaluated directly from `bg` and `views` rather than
/// blending incrementally onto previous framebuffer contents, overlapping
/// damage rectangles remain idempotent and order-independent.
#[inline]
pub(crate) fn compose_resolved_pixel(
    x: u32,
    y: u32,
    views: &[ResolvedView<'_>],
    bg: [u8; 4],
) -> [u8; 4] {
    let mut acc = bg;
    let point = Point::new(x, y);
    for view in views {
        if !view.rect.contains(point) {
            continue;
        }
        let vx = x - view.rect.x;
        let vy = y - view.rect.y;
        let mut src = match view.copy {
            Some(buf) => buf.pixel_or_black(vx, vy),
            None => OPAQUE_BLACK,
        };
        if view.dim_shell {
            src = dim_shell_pixel(src);
        }
        acc = blend_source_over(acc, src);
    }
    acc
}

/// Returns `true` if `view_rect` intersects `damage_rect`.
fn rect_intersects(view_rect: Rect, damage_rect: DamageRect) -> bool {
    let dx0 = u64::from(damage_rect.x());
    let dy0 = u64::from(damage_rect.y());
    let dx1 = dx0 + u64::from(damage_rect.width());
    let dy1 = dy0 + u64::from(damage_rect.height());
    u64::from(view_rect.x) < dx1
        && dx0 < view_rect.right()
        && u64::from(view_rect.y) < dy1
        && dy0 < view_rect.bottom()
}

/// Composites `scene` (ordered bottom-to-top) over `bg` inside the rectangles
/// of `damage` into `target`, leaving every pixel outside `damage` untouched.
///
/// Pixels covered by a placed view that has no entry in `copies`, or whose
/// placement extends beyond its private copy dimensions, sample opaque black
/// `[0, 0, 0, 255]`.
pub fn compose_scene(
    scene: &[Placed],
    copies: &PrivateCopies,
    bg: [u8; 4],
    damage: &Damage,
    target: &mut FrameBuffer,
) -> Result<(), ComposeError> {
    compose_scene_with_options(scene, copies, bg, damage, ComposeOptions::default(), target)
}

/// Composites `scene` over `bg` inside `damage` into `target`, applying
/// `options` (such as deterministic [`Layer::Shell`] dimming when the shell is
/// degraded).
pub fn compose_scene_with_options(
    scene: &[Placed],
    copies: &PrivateCopies,
    bg: [u8; 4],
    damage: &Damage,
    options: ComposeOptions,
    target: &mut FrameBuffer,
) -> Result<(), ComposeError> {
    validate_damage(target.desc(), damage).map_err(|_| ComposeError::DamageMismatch)?;
    if damage.is_empty() {
        return Ok(());
    }
    let resolved = resolve_scene(scene, copies, options);
    for &rect in damage.rects() {
        let active: Vec<ResolvedView<'_>> = resolved
            .iter()
            .copied()
            .filter(|view| rect_intersects(view.rect, rect))
            .collect();
        let x_end = rect.x().saturating_add(rect.width());
        let y_end = rect.y().saturating_add(rect.height());
        for y in rect.y()..y_end {
            for x in rect.x()..x_end {
                let pixel = compose_resolved_pixel(x, y, &active, bg);
                target.set_pixel(x, y, pixel);
            }
        }
    }
    Ok(())
}

/// Reads the read-only scene of `output` from `tree` and composites `damage`
/// into `target` via [`compose_scene`].
pub fn compose_tree_scene(
    tree: &ViewTree,
    output: OutputKey,
    copies: &PrivateCopies,
    bg: [u8; 4],
    damage: &Damage,
    target: &mut FrameBuffer,
) -> Result<(), ComposeError> {
    compose_tree_scene_with_options(
        tree,
        output,
        copies,
        bg,
        damage,
        ComposeOptions::default(),
        target,
    )
}

/// Reads the read-only scene of `output` from `tree` and composites `damage`
/// into `target` via [`compose_scene_with_options`].
pub fn compose_tree_scene_with_options(
    tree: &ViewTree,
    output: OutputKey,
    copies: &PrivateCopies,
    bg: [u8; 4],
    damage: &Damage,
    options: ComposeOptions,
    target: &mut FrameBuffer,
) -> Result<(), ComposeError> {
    let Some(size) = tree.output_size(output) else {
        return Err(ComposeError::UnknownOutput(output));
    };
    if size.width != target.desc().width() || size.height != target.desc().height() {
        return Err(ComposeError::OutputSizeMismatch);
    }
    let scene: Vec<Placed> = tree.scene(output).collect();
    compose_scene_with_options(&scene, copies, bg, damage, options, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kosmo_scene::{Input, Layer, Limits, Outcome, SessionKey, Size, ViewKey, ViewKind};
    use kosmo_types::{BufferDesc, PixelFormat};

    #[test]
    fn blend_source_over_handles_opaque_transparent_and_translucent() {
        let dst = [40, 80, 120, 255];
        assert_eq!(blend_source_over(dst, [10, 20, 30, 255]), [10, 20, 30, 255]);
        assert_eq!(blend_source_over(dst, [0, 0, 0, 0]), dst);

        // 50% premultiplied white over opaque black -> [128, 128, 128, 255].
        let black = [0, 0, 0, 255];
        assert_eq!(
            blend_source_over(black, [128, 128, 128, 128]),
            [128, 128, 128, 255]
        );
        // Translucent over opaque always preserves alpha = 255.
        for sa in 0..=255_u8 {
            let out = blend_source_over([10, 20, 30, 255], [0, 0, 0, sa]);
            assert_eq!(out[3], 255, "alpha drifted for sa={sa}");
        }
    }

    #[test]
    fn compose_tree_scene_rejects_unknown_output_and_size_mismatch() {
        let tree = ViewTree::new(
            &[Size::new(8, 8)],
            Limits {
                views: 4,
                views_per_session: 4,
            },
        )
        .unwrap();
        let copies = PrivateCopies::new();
        let mut target = FrameBuffer::new_opaque_black(8, 8).unwrap();
        let whole = target.whole();
        assert_eq!(
            compose_tree_scene(
                &tree,
                OutputKey::new(9),
                &copies,
                [0, 0, 0, 255],
                &whole,
                &mut target
            ),
            Err(ComposeError::UnknownOutput(OutputKey::new(9)))
        );

        let mut wrong_size = FrameBuffer::new_opaque_black(4, 8).unwrap();
        let wrong_whole = wrong_size.whole();
        assert_eq!(
            compose_tree_scene(
                &tree,
                OutputKey::new(0),
                &copies,
                [0, 0, 0, 255],
                &wrong_whole,
                &mut wrong_size
            ),
            Err(ComposeError::OutputSizeMismatch)
        );
    }

    #[test]
    fn unbacked_view_defaults_to_opaque_black() {
        let mut tree = ViewTree::new(
            &[Size::new(4, 4)],
            Limits {
                views: 4,
                views_per_session: 4,
            },
        )
        .unwrap();
        let view = ViewKey::new(1);
        assert_eq!(
            tree.step(Input::Register {
                view,
                session: SessionKey::new(1),
                kind: ViewKind::Application,
            }),
            Outcome::Accepted
        );
        assert_eq!(
            tree.step(Input::Place {
                view,
                output: OutputKey::new(0),
                layer: Layer::Application,
                rect: Rect::new(1, 1, 2, 2),
            }),
            Outcome::Accepted
        );
        let copies = PrivateCopies::new();
        let desc = BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul).unwrap();
        let mut target = FrameBuffer::new(desc).unwrap();
        let whole = target.whole();
        compose_tree_scene(
            &tree,
            OutputKey::new(0),
            &copies,
            [50, 60, 70, 255],
            &whole,
            &mut target,
        )
        .unwrap();
        assert_eq!(target.pixel_or_black(0, 0), [50, 60, 70, 255]);
        assert_eq!(target.pixel_or_black(1, 1), [0, 0, 0, 255]);
    }

    #[test]
    fn shell_degraded_dims_only_shell_layer_and_preserves_alpha() {
        assert_eq!(dim_shell_pixel([200, 101, 51, 255]), [100, 50, 25, 255]);
        assert_eq!(dim_shell_pixel([120, 80, 40, 180]), [60, 40, 20, 180]);

        let mut tree = ViewTree::new(
            &[Size::new(4, 4)],
            Limits {
                views: 4,
                views_per_session: 4,
            },
        )
        .unwrap();
        let (v_shell, v_app) = (ViewKey::new(1), ViewKey::new(2));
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
                output: OutputKey::new(0),
                layer: Layer::Shell,
                rect: Rect::new(0, 0, 4, 2),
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
                output: OutputKey::new(0),
                layer: Layer::Application,
                rect: Rect::new(0, 2, 4, 2),
            }),
            Outcome::Accepted
        );

        let mut copies = PrivateCopies::new();
        copies.allocate(v_shell, 4, 2).unwrap();
        copies.allocate(v_app, 4, 2).unwrap();
        let desc = BufferDesc::new(4, 2, 16, PixelFormat::Rgba8Premul).unwrap();
        let mut dmg = Damage::new(desc);
        dmg.add(0, 0, 4, 2);
        let shell_px = [200_u8, 150, 101, 255];
        let app_px = [180_u8, 90, 40, 255];
        copies
            .seal_commit(v_shell, desc, &shell_px.repeat(8), &dmg)
            .unwrap();
        copies
            .seal_commit(v_app, desc, &app_px.repeat(8), &dmg)
            .unwrap();

        let mut normal = FrameBuffer::new_opaque_black(4, 4).unwrap();
        let mut degraded = FrameBuffer::new_opaque_black(4, 4).unwrap();
        let whole = normal.whole();
        compose_tree_scene(
            &tree,
            OutputKey::new(0),
            &copies,
            [0, 0, 0, 255],
            &whole,
            &mut normal,
        )
        .unwrap();
        compose_tree_scene_with_options(
            &tree,
            OutputKey::new(0),
            &copies,
            [0, 0, 0, 255],
            &whole,
            ComposeOptions {
                shell_degraded: true,
            },
            &mut degraded,
        )
        .unwrap();

        assert_eq!(normal.pixel_or_black(0, 0), shell_px);
        assert_eq!(degraded.pixel_or_black(0, 0), dim_shell_pixel(shell_px));
        assert_eq!(normal.pixel_or_black(0, 2), app_px);
        assert_eq!(degraded.pixel_or_black(0, 2), app_px);

        // Restoring shell_degraded = false reproduces the exact original frame.
        let mut restored = FrameBuffer::new_opaque_black(4, 4).unwrap();
        compose_tree_scene_with_options(
            &tree,
            OutputKey::new(0),
            &copies,
            [0, 0, 0, 255],
            &whole,
            ComposeOptions {
                shell_degraded: false,
            },
            &mut restored,
        )
        .unwrap();
        assert_eq!(restored.bytes(), normal.bytes());
    }
}
