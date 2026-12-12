use kosmo_indicator::{
    AppId, AssetKey, DrawCommand, GlyphKey, Indicator, Input, Limits, MIN_RESERVED_HEIGHT,
    MIN_RESERVED_WIDTH, Outcome, OutputKey, PolicyUpdate, Rejection, ReservedRect, ShellHealth,
};
use kosmo_types::DamageRect;

#[test]
fn output_configuration_update_at_capacity_and_removal_work_and_reject_invalid() {
    let mut core = Indicator::new(Limits {
        outputs: 2,
        max_short_code_len: 8,
    })
    .unwrap();
    let o0 = OutputKey::new(0);
    let o1 = OutputKey::new(1);
    let o2 = OutputKey::new(2);
    let rect_a = ReservedRect::new(0, 0, MIN_RESERVED_WIDTH, MIN_RESERVED_HEIGHT);
    let rect_b = ReservedRect::new(0, 0, 320, 24);
    let rect_updated = ReservedRect::new(10, 20, 64, 16);

    assert!(matches!(
        core.step(Input::OutputReservedConfigured {
            output: o0,
            rect: rect_a,
        }),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(Input::OutputReservedConfigured {
            output: o1,
            rect: rect_b,
        }),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.output_count(), 2);

    // Updating an existing output while at full capacity succeeds.
    assert!(matches!(
        core.step(Input::OutputReservedConfigured {
            output: o0,
            rect: rect_updated,
        }),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.output_rect(o0), Some(rect_updated));

    // Adding a third distinct output beyond limit is rejected without mutating state.
    let before = core.clone();
    assert_eq!(
        core.step(Input::OutputReservedConfigured {
            output: o2,
            rect: rect_a,
        }),
        Outcome::Rejected(Rejection::OutputsFull)
    );
    assert_eq!(core, before);

    // Empty, undersized, and overflowing rectangles are rejected without mutating state.
    let invalid_rects = [
        (ReservedRect::new(0, 0, 0, 16), Rejection::EmptyRect),
        (ReservedRect::new(0, 0, 64, 0), Rejection::EmptyRect),
        (
            ReservedRect::new(0, 0, MIN_RESERVED_WIDTH - 1, MIN_RESERVED_HEIGHT),
            Rejection::RectTooSmall,
        ),
        (
            ReservedRect::new(0, 0, MIN_RESERVED_WIDTH, MIN_RESERVED_HEIGHT - 1),
            Rejection::RectTooSmall,
        ),
        (
            ReservedRect::new(u32::MAX - MIN_RESERVED_WIDTH + 1, 0, MIN_RESERVED_WIDTH, 16),
            Rejection::RectOverflow,
        ),
        (
            ReservedRect::new(
                0,
                u32::MAX - MIN_RESERVED_HEIGHT + 1,
                64,
                MIN_RESERVED_HEIGHT,
            ),
            Rejection::RectOverflow,
        ),
    ];
    for (bad_rect, expected) in invalid_rects {
        assert_eq!(
            core.step(Input::OutputReservedConfigured {
                output: o0,
                rect: bad_rect,
            }),
            Outcome::Rejected(expected),
            "rect {:?}",
            bad_rect
        );
        assert_eq!(core, before);
    }

    // Removing unknown output is rejected; removing known output frees slot.
    assert_eq!(
        core.step(Input::OutputRemoved { output: o2 }),
        Outcome::Rejected(Rejection::UnknownOutput)
    );
    assert_eq!(core, before);

    assert!(matches!(
        core.step(Input::OutputRemoved { output: o0 }),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.output_rect(o0), None);
    assert_eq!(core.output_count(), 1);
    assert!(matches!(
        core.step(Input::OutputReservedConfigured {
            output: o2,
            rect: rect_a,
        }),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.output_count(), 2);
}

#[test]
fn every_draw_command_stays_strictly_inside_reserved_rect_including_high_origins() {
    let mut core = Indicator::new(Limits {
        outputs: 3,
        max_short_code_len: 16,
    })
    .unwrap();
    let out_min = OutputKey::new(1);
    let out_high = OutputKey::new(2);
    let out_odd = OutputKey::new(3);
    let rect_min = ReservedRect::new(0, 0, MIN_RESERVED_WIDTH, MIN_RESERVED_HEIGHT);
    let rect_high = ReservedRect::new(
        u32::MAX - MIN_RESERVED_WIDTH,
        u32::MAX - MIN_RESERVED_HEIGHT,
        MIN_RESERVED_WIDTH,
        MIN_RESERVED_HEIGHT,
    );
    let rect_odd = ReservedRect::new(7, 5, 33, 9);

    assert!(rect_high.fits_u32_edges());
    assert_eq!(
        rect_min.to_damage_rect(),
        DamageRect::new(0, 0, MIN_RESERVED_WIDTH, MIN_RESERVED_HEIGHT)
    );
    assert_eq!(ReservedRect::new(0, 0, 0, 10).to_damage_rect(), None);

    let _ = core.step(Input::OutputReservedConfigured {
        output: out_min,
        rect: rect_min,
    });
    let _ = core.step(Input::OutputReservedConfigured {
        output: out_high,
        rect: rect_high,
    });
    let _ = core.step(Input::OutputReservedConfigured {
        output: out_odd,
        rect: rect_odd,
    });

    let _ = core.step(Input::CaptureActiveChanged(true));
    let _ = core.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
    let _ = core.step(Input::ForegroundAppChanged(Some(AppId::new(42))));
    let _ = core.step(Input::CheckKeyChanged(true));

    // Check containment, overflow safety, and foreground slot disjointness across all
    // three policy states (Unknown, Normal, and worst-case 16-char + u32::MAX Restricted).
    let policy_cases = [
        PolicyUpdate::Unknown,
        PolicyUpdate::Normal,
        PolicyUpdate::Restricted {
            short_code: b"0123456789ABCDEF".to_vec(),
            elapsed_s: u32::MAX,
        },
    ];
    for policy in policy_cases {
        let _ = core.step(Input::PolicyUpdated(policy));
        let plan = core.draw_plan();
        assert_eq!(plan.outputs.len(), 3);
        for out_plan in &plan.outputs {
            assert!(!out_plan.commands.is_empty());
            assert_eq!(out_plan.commands[0].asset, AssetKey::BackgroundStrip);
            assert_eq!(out_plan.commands[0].rect, out_plan.reserved);
            for cmd in &out_plan.commands {
                assert!(!cmd.rect.is_empty());
                assert!(
                    out_plan.reserved.contains_rect(cmd.rect),
                    "command {:?} escaped reserved {:?}",
                    cmd,
                    out_plan.reserved
                );
                assert!(cmd.rect.fits_u32_edges());
            }
            let fg = &out_plan.commands[1..];
            for i in 0..fg.len() {
                for j in (i + 1)..fg.len() {
                    let a = fg[i].rect;
                    let b = fg[j].rect;
                    let disjoint = a.right() <= b.x as u64
                        || b.right() <= a.x as u64
                        || a.bottom() <= b.y as u64
                        || b.bottom() <= a.y as u64;
                    assert!(
                        disjoint,
                        "foreground commands overlap on {:?}: {:?} vs {:?}",
                        out_plan.reserved, fg[i], fg[j]
                    );
                }
            }
        }
    }

    // Verify u64 overflow safety and exact edge boundaries of contains_rect directly.
    let huge = ReservedRect::new(u32::MAX, u32::MAX, u32::MAX, u32::MAX);
    assert!(!huge.fits_u32_edges());
    assert!(huge.contains_rect(ReservedRect::new(u32::MAX, u32::MAX, 1, 1)));
    assert!(
        !ReservedRect::new(u32::MAX - 10, 0, 10, 10).contains_rect(ReservedRect::new(
            u32::MAX - 10,
            0,
            11,
            10
        ))
    );
    let box_rect = ReservedRect::new(10, 10, 20, 20);
    assert!(box_rect.contains_rect(box_rect));
    assert!(!box_rect.contains_rect(ReservedRect::new(10, 10, 0, 5)));
    assert!(!box_rect.contains_rect(ReservedRect::new(9, 10, 20, 20)));
    assert!(!box_rect.contains_rect(ReservedRect::new(10, 9, 20, 20)));
    assert!(!box_rect.contains_rect(ReservedRect::new(10, 10, 21, 20)));
    assert!(!box_rect.contains_rect(ReservedRect::new(10, 10, 20, 21)));
    assert!(!ReservedRect::new(10, 10, 0, 20).contains_rect(ReservedRect::new(10, 10, 1, 1)));
}

#[test]
fn multi_output_projection_orders_by_output_key_and_projects_consistently() {
    let mut core = Indicator::new(Limits::DEFAULT).unwrap();
    let o_high = OutputKey::new(20);
    let o_low = OutputKey::new(5);
    let r_high = ReservedRect::new(100, 50, 160, 20);
    let r_low = ReservedRect::new(0, 0, 320, 24);

    // Insert in reverse order.
    let _ = core.step(Input::OutputReservedConfigured {
        output: o_high,
        rect: r_high,
    });
    let _ = core.step(Input::OutputReservedConfigured {
        output: o_low,
        rect: r_low,
    });
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"7F3A".to_vec(),
        elapsed_s: 42,
    }));
    let _ = core.step(Input::CaptureActiveChanged(true));
    let _ = core.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
    let _ = core.step(Input::ForegroundAppChanged(Some(AppId::new(3))));
    let _ = core.step(Input::CheckKeyChanged(true));

    let plan = core.draw_plan();
    assert_eq!(plan.outputs.len(), 2);
    assert_eq!(plan.outputs[0].output, o_low);
    assert_eq!(plan.outputs[1].output, o_high);

    let assets_low: Vec<AssetKey> = plan.outputs[0].commands.iter().map(|c| c.asset).collect();
    let assets_high: Vec<AssetKey> = plan.outputs[1].commands.iter().map(|c| c.asset).collect();
    assert_eq!(assets_low, assets_high);
    assert_ne!(
        plan.outputs[0].commands[0].rect,
        plan.outputs[1].commands[0].rect
    );

    // Removing one output preserves the remaining output's draw plan unchanged.
    let saved_high = plan.outputs[1].clone();
    let Outcome::Accepted(after_remove) = core.step(Input::OutputRemoved { output: o_low }) else {
        panic!("expected removal accepted");
    };
    assert_eq!(after_remove.outputs, vec![saved_high]);
    assert_eq!(core.draw_plan_for(o_low), None);
}

#[test]
fn pinned_slot_layout_matches_fixed_geometry_for_reference_rect() {
    let mut core = Indicator::new(Limits::DEFAULT).unwrap();
    let out = OutputKey::new(0);
    let reserved = ReservedRect::new(0, 0, 320, 24);
    let _ = core.step(Input::OutputReservedConfigured {
        output: out,
        rect: reserved,
    });

    // Fail-closed Unknown baseline: full height bands, inactive capture.
    assert_eq!(
        core.draw_plan_for(out).unwrap().commands,
        vec![
            DrawCommand {
                rect: ReservedRect::new(0, 0, 320, 24),
                asset: AssetKey::BackgroundStrip,
            },
            DrawCommand {
                rect: ReservedRect::new(0, 0, 80, 24),
                asset: AssetKey::StatusUnknown,
            },
            DrawCommand {
                rect: ReservedRect::new(80, 0, 80, 24),
                asset: AssetKey::CaptureInactive,
            },
        ]
    );

    // Normal with active capture, shell degradation, and verification key held.
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Normal));
    let _ = core.step(Input::CaptureActiveChanged(true));
    let _ = core.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
    let _ = core.step(Input::ForegroundAppChanged(Some(AppId::new(7))));
    let _ = core.step(Input::CheckKeyChanged(true));
    assert_eq!(
        core.draw_plan_for(out).unwrap().commands,
        vec![
            DrawCommand {
                rect: ReservedRect::new(0, 0, 320, 24),
                asset: AssetKey::BackgroundStrip,
            },
            DrawCommand {
                rect: ReservedRect::new(0, 0, 80, 24),
                asset: AssetKey::StatusNormal,
            },
            DrawCommand {
                rect: ReservedRect::new(80, 0, 80, 24),
                asset: AssetKey::CaptureActive,
            },
            DrawCommand {
                rect: ReservedRect::new(160, 0, 40, 24),
                asset: AssetKey::DegradedStop,
            },
            DrawCommand {
                rect: ReservedRect::new(200, 0, 40, 24),
                asset: AssetKey::DegradedSwitch,
            },
            DrawCommand {
                rect: ReservedRect::new(240, 0, 80, 24),
                asset: AssetKey::ForegroundOwner(AppId::new(7)),
            },
        ]
    );

    // Restricted splits the reserved area into top primary bands (h=12) and
    // bottom glyph strip (y=12, h=12, 9 glyphs * 35 px).
    let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"7F3A".to_vec(),
        elapsed_s: 42,
    }));
    assert_eq!(
        core.draw_plan_for(out).unwrap().commands,
        vec![
            DrawCommand {
                rect: ReservedRect::new(0, 0, 320, 24),
                asset: AssetKey::BackgroundStrip,
            },
            DrawCommand {
                rect: ReservedRect::new(0, 0, 80, 12),
                asset: AssetKey::StatusRestricted,
            },
            DrawCommand {
                rect: ReservedRect::new(0, 12, 35, 12),
                asset: AssetKey::ShortCodeGlyph(GlyphKey::Digit7),
            },
            DrawCommand {
                rect: ReservedRect::new(35, 12, 35, 12),
                asset: AssetKey::ShortCodeGlyph(GlyphKey::HexF),
            },
            DrawCommand {
                rect: ReservedRect::new(70, 12, 35, 12),
                asset: AssetKey::ShortCodeGlyph(GlyphKey::Digit3),
            },
            DrawCommand {
                rect: ReservedRect::new(105, 12, 35, 12),
                asset: AssetKey::ShortCodeGlyph(GlyphKey::HexA),
            },
            DrawCommand {
                rect: ReservedRect::new(140, 12, 35, 12),
                asset: AssetKey::TimerGlyph(GlyphKey::Digit0),
            },
            DrawCommand {
                rect: ReservedRect::new(175, 12, 35, 12),
                asset: AssetKey::TimerGlyph(GlyphKey::Digit0),
            },
            DrawCommand {
                rect: ReservedRect::new(210, 12, 35, 12),
                asset: AssetKey::TimerGlyph(GlyphKey::Colon),
            },
            DrawCommand {
                rect: ReservedRect::new(245, 12, 35, 12),
                asset: AssetKey::TimerGlyph(GlyphKey::Digit4),
            },
            DrawCommand {
                rect: ReservedRect::new(280, 12, 35, 12),
                asset: AssetKey::TimerGlyph(GlyphKey::Digit2),
            },
            DrawCommand {
                rect: ReservedRect::new(80, 0, 80, 12),
                asset: AssetKey::CaptureActive,
            },
            DrawCommand {
                rect: ReservedRect::new(160, 0, 40, 12),
                asset: AssetKey::DegradedStop,
            },
            DrawCommand {
                rect: ReservedRect::new(200, 0, 40, 12),
                asset: AssetKey::DegradedSwitch,
            },
            DrawCommand {
                rect: ReservedRect::new(240, 0, 80, 12),
                asset: AssetKey::ForegroundOwner(AppId::new(7)),
            },
        ]
    );
}
