use kosmo_indicator::{
    AppId, AssetKey, ConfigError, Indicator, Input, Limits, Outcome, OutputKey, PolicyState,
    PolicyUpdate, ReservedRect, ShellHealth,
};

fn indicator_with_output() -> Result<(Indicator, OutputKey), ConfigError> {
    let mut core = Indicator::new(Limits::DEFAULT)?;
    let out = OutputKey::new(1);
    let _ = core.step(Input::OutputReservedConfigured {
        output: out,
        rect: ReservedRect::new(0, 0, 320, 24),
    });
    Ok((core, out))
}

#[test]
fn capture_indicator_matches_capture_active_iff_across_all_policy_states() {
    let (mut core, out) = indicator_with_output().unwrap();

    let policy_inputs = [
        PolicyUpdate::Unknown,
        PolicyUpdate::Normal,
        PolicyUpdate::Restricted {
            short_code: b"ABCD".to_vec(),
            elapsed_s: 15,
        },
    ];

    for policy in policy_inputs {
        let _ = core.step(Input::PolicyUpdated(policy));

        // Capture off: CaptureInactive present, CaptureActive absent.
        let Outcome::Accepted(plan_off) = core.step(Input::CaptureActiveChanged(false)) else {
            panic!("expected accepted");
        };
        let cmds_off = &plan_off.for_output(out).unwrap().commands;
        assert!(
            cmds_off
                .iter()
                .any(|c| c.asset == AssetKey::CaptureInactive)
        );
        assert!(!cmds_off.iter().any(|c| c.asset == AssetKey::CaptureActive));

        // Toggling shell health and check key never falsely enables capture indicator.
        let _ = core.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
        let _ = core.step(Input::CheckKeyChanged(true));
        let plan_still_off = core.draw_plan();
        let cmds_still_off = &plan_still_off.for_output(out).unwrap().commands;
        assert!(
            !cmds_still_off
                .iter()
                .any(|c| c.asset == AssetKey::CaptureActive)
        );
        assert!(
            cmds_still_off
                .iter()
                .any(|c| c.asset == AssetKey::CaptureInactive)
        );

        // Capture on: CaptureActive present, CaptureInactive absent.
        let Outcome::Accepted(plan_on) = core.step(Input::CaptureActiveChanged(true)) else {
            panic!("expected accepted");
        };
        let cmds_on = &plan_on.for_output(out).unwrap().commands;
        assert!(cmds_on.iter().any(|c| c.asset == AssetKey::CaptureActive));
        assert!(!cmds_on.iter().any(|c| c.asset == AssetKey::CaptureInactive));

        // Capture off again.
        let Outcome::Accepted(plan_off2) = core.step(Input::CaptureActiveChanged(false)) else {
            panic!("expected accepted");
        };
        let cmds_off2 = &plan_off2.for_output(out).unwrap().commands;
        assert!(
            cmds_off2
                .iter()
                .any(|c| c.asset == AssetKey::CaptureInactive)
        );
        assert!(!cmds_off2.iter().any(|c| c.asset == AssetKey::CaptureActive));

        let _ = core.step(Input::ShellHealthChanged(ShellHealth::Healthy));
        let _ = core.step(Input::CheckKeyChanged(false));
    }
}

#[test]
fn shell_unresponsive_emits_degraded_controls_without_altering_other_state() {
    let (mut core, out) = indicator_with_output().unwrap();
    let app = AppId::new(77);
    let _ = core.step(Input::CaptureActiveChanged(true));
    let _ = core.step(Input::ForegroundAppChanged(Some(app)));
    let _ = core.step(Input::CheckKeyChanged(true));

    // Initially Healthy: no degraded controls.
    let initial_plan = core.draw_plan();
    let initial_cmds = &initial_plan.for_output(out).unwrap().commands;
    assert!(
        !initial_cmds
            .iter()
            .any(|c| matches!(c.asset, AssetKey::DegradedStop | AssetKey::DegradedSwitch))
    );

    // Unresponsive: emits both Stop and Switch degradation controls while preserving Unknown,
    // capture_active, and check_key_held.
    let Outcome::Accepted(degraded_plan) =
        core.step(Input::ShellHealthChanged(ShellHealth::Unresponsive))
    else {
        panic!("expected accepted");
    };
    assert_eq!(core.trusted_state().policy, PolicyState::Unknown);
    assert!(core.trusted_state().capture_active);
    assert!(core.trusted_state().check_key_held);
    let degraded_cmds = &degraded_plan.for_output(out).unwrap().commands;
    assert!(
        degraded_cmds
            .iter()
            .any(|c| c.asset == AssetKey::DegradedStop)
    );
    assert!(
        degraded_cmds
            .iter()
            .any(|c| c.asset == AssetKey::DegradedSwitch)
    );
    assert!(
        degraded_cmds
            .iter()
            .any(|c| c.asset == AssetKey::StatusUnknown)
    );
    assert!(
        degraded_cmds
            .iter()
            .any(|c| c.asset == AssetKey::CaptureActive)
    );
    assert!(
        degraded_cmds
            .iter()
            .any(|c| c.asset == AssetKey::ForegroundOwner(app))
    );

    // Recovering to Healthy withdraws degradation controls and preserves Unknown, capture_active,
    // and check_key_held.
    let Outcome::Accepted(healthy_plan) =
        core.step(Input::ShellHealthChanged(ShellHealth::Healthy))
    else {
        panic!("expected accepted");
    };
    assert_eq!(core.trusted_state().policy, PolicyState::Unknown);
    assert!(core.trusted_state().capture_active);
    assert!(core.trusted_state().check_key_held);
    let healthy_cmds = &healthy_plan.for_output(out).unwrap().commands;
    assert!(
        !healthy_cmds
            .iter()
            .any(|c| matches!(c.asset, AssetKey::DegradedStop | AssetKey::DegradedSwitch))
    );
    assert!(
        healthy_cmds
            .iter()
            .any(|c| c.asset == AssetKey::ForegroundOwner(app))
    );
}

#[test]
fn verification_key_reveals_foreground_owner_only_while_held() {
    let (mut core, out) = indicator_with_output().unwrap();
    let app_a = AppId::new(10);
    let app_b = AppId::new(20);

    // Changing foreground while verification key is released never emits owner overlay.
    let _ = core.step(Input::ForegroundAppChanged(Some(app_a)));
    let hidden_plan = core.draw_plan();
    let cmds_hidden = &hidden_plan.for_output(out).unwrap().commands;
    assert!(!cmds_hidden.iter().any(|c| matches!(
        c.asset,
        AssetKey::ForegroundOwner(_) | AssetKey::ForegroundNone
    )));

    // Holding verification key reveals authentic recorded owner.
    let Outcome::Accepted(plan_a) = core.step(Input::CheckKeyChanged(true)) else {
        panic!("expected accepted");
    };
    let cmds_a = &plan_a.for_output(out).unwrap().commands;
    assert!(
        cmds_a
            .iter()
            .any(|c| c.asset == AssetKey::ForegroundOwner(app_a))
    );
    assert!(!cmds_a.iter().any(|c| c.asset == AssetKey::ForegroundNone));

    // Switching foreground while held updates revealed owner immediately.
    let Outcome::Accepted(plan_b) = core.step(Input::ForegroundAppChanged(Some(app_b))) else {
        panic!("expected accepted");
    };
    let cmds_b = &plan_b.for_output(out).unwrap().commands;
    assert!(
        cmds_b
            .iter()
            .any(|c| c.asset == AssetKey::ForegroundOwner(app_b))
    );
    assert!(
        !cmds_b
            .iter()
            .any(|c| c.asset == AssetKey::ForegroundOwner(app_a))
    );

    // Clearing foreground while held emits explicit ForegroundNone.
    let Outcome::Accepted(plan_none) = core.step(Input::ForegroundAppChanged(None)) else {
        panic!("expected accepted");
    };
    let cmds_none = &plan_none.for_output(out).unwrap().commands;
    assert!(
        cmds_none
            .iter()
            .any(|c| c.asset == AssetKey::ForegroundNone)
    );
    assert!(
        !cmds_none
            .iter()
            .any(|c| matches!(c.asset, AssetKey::ForegroundOwner(_)))
    );

    // Releasing verification key hides owner overlay again.
    let Outcome::Accepted(plan_released) = core.step(Input::CheckKeyChanged(false)) else {
        panic!("expected accepted");
    };
    let cmds_released = &plan_released.for_output(out).unwrap().commands;
    assert!(!cmds_released.iter().any(|c| matches!(
        c.asset,
        AssetKey::ForegroundOwner(_) | AssetKey::ForegroundNone
    )));
}
