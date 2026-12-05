//! Integration tests for copy-on-latch sealing and `copy_rows` /
//! `copy_rect_rows`: client buffer mutation after latch copy and before
//! `CompleteCopy` (`Released`) leaves the private snapshot unchanged.

mod support;

use kosmo_surface::{CopyError, Output, copy_rect_rows, copy_rows};
use kosmo_types::{BufferDesc, Damage, DamageRect, PixelFormat};
use support::{
    Checked, accept, accept_all, attach_view, buffer, commit, complete_copy, core, create_buffer,
    create_session, create_surface, latch, rect_damage, rgba_desc,
};

#[test]
fn client_mutation_after_latch_copy_and_before_released_preserves_private_snapshot() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(4, 4)?;
    let view_desc = rgba_desc(4, 4)?;
    let damage = rect_damage(desc, 1, 1, 2, 2);

    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 4, 4),
            create_buffer(1, 1, desc),
            commit(1, 1, 1, 1, damage),
        ],
    )?;

    let outputs = accept(&mut c, latch(1))?;
    let [
        Output::CopyTask {
            desc: task_desc,
            damage: task_damage,
            ..
        },
    ] = outputs.as_slice()
    else {
        return Err(format!("expected single CopyTask, got {outputs:?}"));
    };

    // Client buffer holds original pixels before copy.
    let mut client_bytes = vec![0x11_u8; desc.byte_len() as usize];
    for y in 1..3_usize {
        for x in 1..3_usize {
            let off = y * (desc.stride() as usize) + x * 4;
            client_bytes[off..off + 4].copy_from_slice(&[0x20, 0x40, 0x80, 0xFF]);
        }
    }

    // Opaque black initial private copy.
    let mut private_copy = vec![0_u8; view_desc.byte_len() as usize];
    for px in private_copy.as_chunks_mut::<4>().0 {
        *px = [0, 0, 0, 255];
    }

    copy_rows(
        *task_desc,
        &client_bytes,
        task_damage,
        view_desc,
        &mut private_copy,
    )
    .map_err(|e| format!("{e:?}"))?;
    let expected_snapshot = private_copy.clone();

    // Client overwrites its shared buffer BEFORE CompleteCopy / Released.
    client_bytes.fill(0xFE);

    // Private snapshot remains bit-for-bit identical to pre-mutation content,
    // and undamaged pixels stay opaque black.
    assert_eq!(private_copy, expected_snapshot);
    for y in 0..4_usize {
        for x in 0..4_usize {
            let off = y * 16 + x * 4;
            let got = &private_copy[off..off + 4];
            if (1..3).contains(&x) && (1..3).contains(&y) {
                assert_eq!(got, &[0x20, 0x40, 0x80, 0xFF]);
            } else {
                assert_eq!(got, &[0, 0, 0, 255]);
            }
        }
    }

    let released = accept(&mut c, complete_copy(1))?;
    assert!(matches!(
        released.as_slice(),
        [Output::CopyCompleted { .. }, Output::Released { buffer: b, seq: 1, .. }] if *b == buffer(1)
    ));
    assert_eq!(private_copy, expected_snapshot);
    Ok(())
}

#[test]
fn copy_rows_clips_beyond_target_and_converts_other_formats() -> Checked {
    // 3x2 Rgb565 source copied into 2x1 Rgba8Premul private copy.
    let src_desc = BufferDesc::new(3, 2, 6, PixelFormat::Rgb565).map_err(|e| format!("{e:?}"))?;
    let dst_desc = rgba_desc(2, 1)?;
    // Pixel (0, 0): max R/G/B (0xFFFF LE -> [0xFF, 0xFF]) -> [255, 255, 255, 255].
    // Pixel (1, 0): 0x0000 -> [0, 0, 0, 255].
    // Pixels outside 2x1 are clipped without error.
    let mut src_bytes = vec![0_u8; src_desc.byte_len() as usize];
    src_bytes[0] = 0xFF;
    src_bytes[1] = 0xFF;
    src_bytes[4..6].copy_from_slice(&[0xAA, 0xAA]);
    let mut dst_bytes = vec![0x42_u8; dst_desc.byte_len() as usize];

    let mut damage = Damage::new(src_desc);
    damage.add(0, 0, 3, 2);
    copy_rows(src_desc, &src_bytes, &damage, dst_desc, &mut dst_bytes)
        .map_err(|e| format!("{e:?}"))?;

    assert_eq!(dst_bytes, [255, 255, 255, 255, 0, 0, 0, 255]);

    // Offset damage rect crossing both right and bottom target edges clips cleanly.
    let offset_src = rgba_desc(4, 3)?;
    let offset_dst = rgba_desc(2, 2)?;
    let mut offset_src_bytes = vec![0x10_u8; offset_src.byte_len() as usize];
    let target_cell = offset_src.stride() as usize + 4;
    offset_src_bytes[target_cell..target_cell + 4].copy_from_slice(&[11, 22, 33, 255]);
    let mut offset_dst_bytes = vec![0x77_u8; offset_dst.byte_len() as usize];
    let offset_dmg = rect_damage(offset_src, 1, 1, 3, 2);
    copy_rows(
        offset_src,
        &offset_src_bytes,
        &offset_dmg,
        offset_dst,
        &mut offset_dst_bytes,
    )
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        offset_dst_bytes,
        [
            0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 11, 22, 33, 255
        ]
    );
    Ok(())
}

#[test]
fn copy_rows_rejects_mismatched_lengths_formats_and_damage() -> Checked {
    let src_desc = rgba_desc(2, 2)?;
    let dst_desc = rgba_desc(2, 2)?;
    let src = [0_u8; 16];
    let mut dst = [0_u8; 16];
    let damage = rect_damage(src_desc, 0, 0, 1, 1);

    assert_eq!(
        copy_rows(src_desc, &src[..15], &damage, dst_desc, &mut dst),
        Err(CopyError::SourceLength)
    );
    assert_eq!(
        copy_rows(src_desc, &src, &damage, dst_desc, &mut dst[..15]),
        Err(CopyError::TargetLength)
    );

    let non_rgba = BufferDesc::new(2, 2, 8, PixelFormat::Xrgb8888).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        copy_rows(src_desc, &src, &damage, non_rgba, &mut dst),
        Err(CopyError::UnsupportedTargetFormat)
    );

    let wrong_damage = rect_damage(rgba_desc(4, 4)?, 0, 0, 1, 1);
    assert_eq!(
        copy_rows(src_desc, &src, &wrong_damage, dst_desc, &mut dst),
        Err(CopyError::DamageMismatch)
    );

    let out_of_bounds = DamageRect::new(2, 0, 1, 1).ok_or("rect")?;
    assert_eq!(
        copy_rect_rows(src_desc, &src, out_of_bounds, dst_desc, &mut dst),
        Err(CopyError::OutsideSource)
    );
    Ok(())
}
