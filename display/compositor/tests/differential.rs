//! Differential test: local damage compositing equals whole-frame compositing
//! byte for byte across 1,000 fixed-seed pseudo-random scenarios.

use kosmo_compositor::{FrameBuffer, PrivateCopies, compose_tree_scene};
use kosmo_scene::{
    Input, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKey, ViewKind, ViewTree,
};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        if lo >= hi {
            return lo;
        }
        lo + (self.next_u64() % u64::from(hi - lo)) as u32
    }

    fn next_u8(&mut self) -> u8 {
        (self.next_u64() & 0xFF) as u8
    }
}

fn make_premul_buffer(rng: &mut Rng, w: u32, h: u32) -> Result<FrameBuffer, String> {
    let desc =
        BufferDesc::new(w, h, w * 4, PixelFormat::Rgba8Premul).map_err(|err| format!("{err:?}"))?;
    let mut bytes = vec![0_u8; desc.byte_len() as usize];
    for chunk in bytes.as_chunks_mut::<4>().0 {
        let mode = rng.range(0, 4);
        let a = match mode {
            0 => 255,
            1 => 0,
            _ => rng.range(1, 255) as u8,
        };
        let r = if a == 0 {
            0
        } else {
            (rng.next_u8() as u16 * a as u16 / 255) as u8
        };
        let g = if a == 0 {
            0
        } else {
            (rng.next_u8() as u16 * a as u16 / 255) as u8
        };
        let b = if a == 0 {
            0
        } else {
            (rng.next_u8() as u16 * a as u16 / 255) as u8
        };
        chunk.copy_from_slice(&[r, g, b, a]);
    }
    FrameBuffer::from_bytes(desc, bytes).map_err(|err| format!("{err:?}"))
}

#[test]
fn damage_vs_full_1000() {
    let mut rng = Rng(0x05EE_D001_0000_0001);
    let output = OutputKey::new(0);
    let session = SessionKey::new(1);

    for seed_idx in 0..1_000_u32 {
        let out_w = rng.range(16, 48);
        let out_h = rng.range(16, 40);
        let out_size = Size::new(out_w, out_h);

        let mut tree = ViewTree::new(
            &[out_size],
            Limits {
                views: 16,
                views_per_session: 16,
            },
        )
        .unwrap();

        let view_count = rng.range(1, 7);
        let mut copies = PrivateCopies::new();
        for i in 1..=view_count {
            let view = ViewKey::new(u64::from(i));
            let kind = if rng.range(0, 3) == 0 {
                ViewKind::Shell
            } else {
                ViewKind::Application
            };
            assert_eq!(
                tree.step(Input::Register {
                    view,
                    session,
                    kind,
                }),
                Outcome::Accepted
            );
            let vx = rng.range(0, out_w);
            let vy = rng.range(0, out_h);
            let vw = rng.range(1, out_w - vx + 1);
            let vh = rng.range(1, out_h - vy + 1);
            assert_eq!(
                tree.step(Input::Place {
                    view,
                    output,
                    layer: kind.layer(),
                    rect: Rect::new(vx, vy, vw, vh),
                }),
                Outcome::Accepted
            );

            // Mix matching, smaller, larger and missing private copies.
            match rng.range(0, 5) {
                0 => {}
                1 => {
                    let cw = rng.range(1, vw + 1);
                    let ch = rng.range(1, vh + 1);
                    copies.insert(view, make_premul_buffer(&mut rng, cw, ch).unwrap());
                }
                2 => {
                    let cw = vw + rng.range(1, 8);
                    let ch = vh + rng.range(1, 8);
                    copies.insert(view, make_premul_buffer(&mut rng, cw, ch).unwrap());
                }
                _ => {
                    copies.insert(view, make_premul_buffer(&mut rng, vw, vh).unwrap());
                }
            }
        }

        let stride = out_w * 4 + rng.range(0, 3) * 4;
        let out_desc = BufferDesc::new(out_w, out_h, stride, PixelFormat::Rgba8Premul).unwrap();
        let mut prior_bytes = vec![0_u8; out_desc.byte_len() as usize];
        for b in &mut prior_bytes {
            *b = rng.next_u8();
        }
        let prior = FrameBuffer::from_bytes(out_desc, prior_bytes).unwrap();
        let bg = [rng.next_u8(), rng.next_u8(), rng.next_u8(), 255];

        let rect_count = rng.range(1, 17);
        let mut damage = Damage::new(out_desc);
        for _ in 0..rect_count {
            let dx = rng.range(0, out_w + 4);
            let dy = rng.range(0, out_h + 4);
            let dw = rng.range(0, out_w);
            let dh = rng.range(0, out_h);
            damage.add(dx, dy, dw, dh);
        }

        let mut full = prior.clone();
        let whole = full.whole();
        compose_tree_scene(&tree, output, &copies, bg, &whole, &mut full).unwrap();

        let mut local = prior.clone();
        compose_tree_scene(&tree, output, &copies, bg, &damage, &mut local).unwrap();

        // Check every pixel: inside damage matches `full`, outside matches `prior`.
        let stride_usize = stride as usize;
        for y in 0..out_h {
            for x in 0..out_w {
                let inside = damage.rects().iter().any(|r| {
                    x >= r.x() && x < r.x() + r.width() && y >= r.y() && y < r.y() + r.height()
                });
                let off = y as usize * stride_usize + x as usize * 4;
                if inside {
                    assert_eq!(
                        &local.bytes()[off..off + 4],
                        &full.bytes()[off..off + 4],
                        "seed {seed_idx} mismatch inside damage at ({x}, {y})"
                    );
                } else {
                    assert_eq!(
                        &local.bytes()[off..off + 4],
                        &prior.bytes()[off..off + 4],
                        "seed {seed_idx} mutated outside damage at ({x}, {y})"
                    );
                }
            }
        }

        // Incremental state update: start from `full`, mutate one view within its rect,
        // update via damage = view's rect, and verify whole-frame equals local byte-for-byte.
        let updated_view = ViewKey::new(1);
        let placed_rect = tree.view(updated_view).unwrap().placement.unwrap().rect;
        copies.insert(
            updated_view,
            make_premul_buffer(&mut rng, placed_rect.width, placed_rect.height).unwrap(),
        );
        let mut view_damage = Damage::new(out_desc);
        view_damage.add(
            placed_rect.x,
            placed_rect.y,
            placed_rect.width,
            placed_rect.height,
        );
        let mut incremental = full.clone();
        compose_tree_scene(&tree, output, &copies, bg, &view_damage, &mut incremental).unwrap();

        let mut recomposed = prior.clone();
        compose_tree_scene(&tree, output, &copies, bg, &whole, &mut recomposed).unwrap();

        assert_eq!(
            incremental.bytes(),
            recomposed.bytes(),
            "seed {seed_idx} incremental update diverged from full recomposition"
        );
    }
}
