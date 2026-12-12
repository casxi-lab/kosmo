use kosmo_indicator::{
    AssetKey, ConfigError, GlyphKey, Indicator, Input, Limits, Outcome, OutputKey, PolicyState,
    PolicyUpdate, Rejection, ReservedRect, ShortCode, ShortCodeError,
};

fn indicator_with_output(max_short_code_len: usize) -> Result<(Indicator, OutputKey), ConfigError> {
    let mut core = Indicator::new(Limits {
        outputs: 2,
        max_short_code_len,
    })?;
    let out = OutputKey::new(1);
    let _ = core.step(Input::OutputReservedConfigured {
        output: out,
        rect: ReservedRect::new(0, 0, 320, 24),
    });
    Ok((core, out))
}

#[test]
fn policy_normal_and_restricted_emit_matching_badges_and_glyphs() {
    let (mut core, out) = indicator_with_output(8).unwrap();

    let Outcome::Accepted(normal_plan) = core.step(Input::PolicyUpdated(PolicyUpdate::Normal))
    else {
        panic!("expected Normal update accepted");
    };
    let normal_cmds = &normal_plan.for_output(out).unwrap().commands;
    assert!(
        normal_cmds
            .iter()
            .any(|c| c.asset == AssetKey::StatusNormal)
    );
    assert!(!normal_cmds.iter().any(|c| matches!(
        c.asset,
        AssetKey::StatusUnknown | AssetKey::StatusRestricted
    )));

    let Outcome::Accepted(restricted_plan) =
        core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
            short_code: b"09AF".to_vec(),
            elapsed_s: 125, // 02:05
        }))
    else {
        panic!("expected Restricted update accepted");
    };
    let cmds = &restricted_plan.for_output(out).unwrap().commands;
    assert!(cmds.iter().any(|c| c.asset == AssetKey::StatusRestricted));
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c.asset, AssetKey::StatusUnknown | AssetKey::StatusNormal))
    );

    let short_glyphs: Vec<GlyphKey> = cmds
        .iter()
        .filter_map(|c| match c.asset {
            AssetKey::ShortCodeGlyph(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(
        short_glyphs,
        vec![
            GlyphKey::Digit0,
            GlyphKey::Digit9,
            GlyphKey::HexA,
            GlyphKey::HexF,
        ]
    );

    let timer_glyphs: Vec<GlyphKey> = cmds
        .iter()
        .filter_map(|c| match c.asset {
            AssetKey::TimerGlyph(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(
        timer_glyphs,
        vec![
            GlyphKey::Digit0,
            GlyphKey::Digit2,
            GlyphKey::Colon,
            GlyphKey::Digit0,
            GlyphKey::Digit5,
        ]
    );
}

#[test]
fn restricted_all_hex_chars_and_timer_boundaries_format_deterministically() {
    let (mut core, out) = indicator_with_output(16).unwrap();
    let Outcome::Accepted(plan) = core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"0123456789ABCDEF".to_vec(),
        elapsed_s: 0,
    })) else {
        panic!("expected 16-char uppercase hex accepted");
    };
    let cmds = &plan.for_output(out).unwrap().commands;
    let short_glyphs: Vec<GlyphKey> = cmds
        .iter()
        .filter_map(|c| match c.asset {
            AssetKey::ShortCodeGlyph(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(
        short_glyphs,
        vec![
            GlyphKey::Digit0,
            GlyphKey::Digit1,
            GlyphKey::Digit2,
            GlyphKey::Digit3,
            GlyphKey::Digit4,
            GlyphKey::Digit5,
            GlyphKey::Digit6,
            GlyphKey::Digit7,
            GlyphKey::Digit8,
            GlyphKey::Digit9,
            GlyphKey::HexA,
            GlyphKey::HexB,
            GlyphKey::HexC,
            GlyphKey::HexD,
            GlyphKey::HexE,
            GlyphKey::HexF,
        ]
    );

    let timer_zero: Vec<GlyphKey> = cmds
        .iter()
        .filter_map(|c| match c.asset {
            AssetKey::TimerGlyph(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(
        timer_zero,
        vec![
            GlyphKey::Digit0,
            GlyphKey::Digit0,
            GlyphKey::Colon,
            GlyphKey::Digit0,
            GlyphKey::Digit0,
        ]
    );

    // Three-digit minute counter (100:59 = 6059 s).
    let Outcome::Accepted(plan_long) = core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"1".to_vec(),
        elapsed_s: 6059,
    })) else {
        panic!("expected accepted");
    };
    let timer_long: Vec<GlyphKey> = plan_long
        .for_output(out)
        .unwrap()
        .commands
        .iter()
        .filter_map(|c| match c.asset {
            AssetKey::TimerGlyph(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(
        timer_long,
        vec![
            GlyphKey::Digit1,
            GlyphKey::Digit0,
            GlyphKey::Digit0,
            GlyphKey::Colon,
            GlyphKey::Digit5,
            GlyphKey::Digit9,
        ]
    );
}

#[test]
fn invalid_short_codes_are_rejected_without_mutating_state() {
    let (mut core, _out) = indicator_with_output(4).unwrap();
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Normal));
    let before = core.clone();

    let invalid_cases: [(&[u8], ShortCodeError); 6] = [
        (b"", ShortCodeError::Empty),
        (b"12345", ShortCodeError::TooLong),
        (b"7f3a", ShortCodeError::InvalidCharacter),
        (b"7G3A", ShortCodeError::InvalidCharacter),
        (b"7F-A", ShortCodeError::InvalidCharacter),
        (b" 7F3", ShortCodeError::InvalidCharacter),
    ];

    for (raw, expected_err) in invalid_cases {
        assert_eq!(
            core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
                short_code: raw.to_vec(),
                elapsed_s: 10,
            })),
            Outcome::Rejected(Rejection::InvalidShortCode(expected_err)),
            "case {:?}",
            raw
        );
        assert_eq!(core, before);
    }

    assert_eq!(
        ShortCode::from_bytes(b"1234", 4).unwrap().as_bytes(),
        b"1234"
    );
    assert_eq!(ShortCode::from_bytes(b"1234", 4).unwrap().len(), 4);
    assert!(!ShortCode::from_bytes(b"1234", 4).unwrap().is_empty());
    assert_eq!(
        ShortCode::from_bytes(b"1234", 0),
        Err(ShortCodeError::TooLong)
    );
    assert_eq!(
        ShortCode::from_bytes(b"0123456789ABCDEF0", 32),
        Err(ShortCodeError::TooLong)
    );
    assert_eq!(GlyphKey::from_short_code_byte(b'g'), None);
}

#[test]
fn initial_state_and_policy_disconnect_fail_closed_and_never_emit_normal() {
    let (mut core, out) = indicator_with_output(8).unwrap();

    // Initial state is fail-closed Unknown.
    let assert_fail_closed = |core: &Indicator| {
        assert_eq!(core.trusted_state().policy, PolicyState::Unknown);
        let plan = core.draw_plan();
        let cmds = &plan.for_output(out).unwrap().commands;
        assert!(cmds.iter().any(|c| c.asset == AssetKey::StatusUnknown));
        assert!(!cmds.iter().any(|c| c.asset == AssetKey::StatusNormal));
        assert!(!cmds.iter().any(|c| c.asset == AssetKey::StatusRestricted));
        assert!(!cmds.iter().any(|c| matches!(
            c.asset,
            AssetKey::ShortCodeGlyph(_) | AssetKey::TimerGlyph(_)
        )));
    };

    assert_fail_closed(&core);

    // Disconnect from Normal -> Unknown (fail-closed).
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Normal));
    assert_eq!(core.trusted_state().policy, PolicyState::Normal);
    let _ = core.step(Input::PolicyDisconnected);
    assert_fail_closed(&core);

    // Disconnect from Restricted -> Unknown (fail-closed, clears short-code glyphs).
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"7F3A".to_vec(),
        elapsed_s: 42,
    }));
    let _ = core.step(Input::PolicyDisconnected);
    assert_fail_closed(&core);

    // Explicit PolicyUpdated(Unknown) -> Unknown (fail-closed).
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Normal));
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Unknown));
    assert_fail_closed(&core);
}
