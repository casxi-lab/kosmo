use kosmo_indicator::{
    AppId, AssetKey, ConfigError, Indicator, Input, Limits, MAX_SHORT_CODE_LEN_CAP, Outcome,
    OutputKey, PolicyState, PolicyUpdate, Rejection, ReservedRect, ShellHealth, ShortCodeError,
    TrustedState,
};

#[test]
fn valid_limits_initialize_fail_closed_unknown_state() {
    let core = Indicator::new(Limits::DEFAULT).unwrap();
    assert_eq!(core.limits(), Limits::DEFAULT);
    assert_eq!(core.output_count(), 0);
    assert!(core.outputs().is_empty());
    assert_eq!(
        core.trusted_state(),
        TrustedState {
            policy: PolicyState::Unknown,
            capture_active: false,
            foreground_app: None,
            shell_health: ShellHealth::Healthy,
            check_key_held: false,
        }
    );
    assert!(core.draw_plan().outputs.is_empty());
}

#[test]
fn invalid_limits_are_rejected_at_construction() {
    assert_eq!(
        Indicator::new(Limits {
            outputs: 0,
            max_short_code_len: 8,
        }),
        Err(ConfigError::ZeroOutputsLimit)
    );
    assert_eq!(
        Indicator::new(Limits {
            outputs: 2,
            max_short_code_len: 0,
        }),
        Err(ConfigError::ZeroShortCodeLimit)
    );
    assert_eq!(
        Indicator::new(Limits {
            outputs: 2,
            max_short_code_len: MAX_SHORT_CODE_LEN_CAP + 1,
        }),
        Err(ConfigError::ShortCodeLimitTooLarge)
    );
    assert!(
        Indicator::new(Limits {
            outputs: 1,
            max_short_code_len: MAX_SHORT_CODE_LEN_CAP,
        })
        .is_ok()
    );
}

#[test]
fn draw_plan_is_pure_deterministic_and_history_independent() {
    let rect = ReservedRect::new(0, 0, 320, 24);
    let out = OutputKey::new(1);

    let mut path_a = Indicator::new(Limits::DEFAULT).unwrap();
    let _ = path_a.step(Input::OutputReservedConfigured { output: out, rect });
    let _ = path_a.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"7F3A".to_vec(),
        elapsed_s: 42,
    }));
    let _ = path_a.step(Input::CaptureActiveChanged(true));
    let _ = path_a.step(Input::ForegroundAppChanged(Some(AppId::new(9))));
    let _ = path_a.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
    let _ = path_a.step(Input::CheckKeyChanged(true));

    let plan_first = path_a.draw_plan();
    let plan_second = path_a.draw_plan();
    assert_eq!(plan_first, plan_second);
    assert_eq!(
        path_a.draw_plan_for(out).as_ref(),
        plan_first.for_output(out)
    );

    // Reach the exact same logical state via a different, longer input history.
    let mut path_b = Indicator::new(Limits::DEFAULT).unwrap();
    let _ = path_b.step(Input::CheckKeyChanged(true));
    let _ = path_b.step(Input::PolicyUpdated(PolicyUpdate::Normal));
    let _ = path_b.step(Input::PolicyDisconnected);
    let _ = path_b.step(Input::ForegroundAppChanged(Some(AppId::new(1))));
    let _ = path_b.step(Input::OutputReservedConfigured {
        output: OutputKey::new(2),
        rect: ReservedRect::new(0, 0, 64, 16),
    });
    let _ = path_b.step(Input::OutputRemoved {
        output: OutputKey::new(2),
    });
    let _ = path_b.step(Input::CaptureActiveChanged(true));
    let _ = path_b.step(Input::CaptureActiveChanged(false));
    let _ = path_b.step(Input::CaptureActiveChanged(true));
    let _ = path_b.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
    let _ = path_b.step(Input::ForegroundAppChanged(Some(AppId::new(9))));
    let _ = path_b.step(Input::OutputReservedConfigured { output: out, rect });
    let _ = path_b.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
        short_code: b"7F3A".to_vec(),
        elapsed_s: 42,
    }));

    assert_eq!(path_a, path_b);
    assert_eq!(path_a.draw_plan(), path_b.draw_plan());
}

#[test]
fn changing_any_trusted_state_field_changes_draw_plan() {
    let mut base = Indicator::new(Limits::DEFAULT).unwrap();
    let out = OutputKey::new(1);
    let _ = base.step(Input::OutputReservedConfigured {
        output: out,
        rect: ReservedRect::new(0, 0, 320, 24),
    });
    let _ = base.step(Input::CheckKeyChanged(true));
    let base_plan = base.draw_plan();

    let mut policy_changed = base.clone();
    let _ = policy_changed.step(Input::PolicyUpdated(PolicyUpdate::Normal));
    assert_ne!(policy_changed.draw_plan(), base_plan);

    let mut capture_changed = base.clone();
    let _ = capture_changed.step(Input::CaptureActiveChanged(true));
    assert_ne!(capture_changed.draw_plan(), base_plan);

    let mut fg_changed = base.clone();
    let _ = fg_changed.step(Input::ForegroundAppChanged(Some(AppId::new(5))));
    assert_ne!(fg_changed.draw_plan(), base_plan);

    let mut shell_changed = base.clone();
    let _ = shell_changed.step(Input::ShellHealthChanged(ShellHealth::Unresponsive));
    assert_ne!(shell_changed.draw_plan(), base_plan);

    let mut check_changed = base.clone();
    let _ = check_changed.step(Input::CheckKeyChanged(false));
    assert_ne!(check_changed.draw_plan(), base_plan);
}

#[test]
fn rejected_inputs_leave_core_strictly_equal_without_hidden_counters() {
    let mut core = Indicator::new(Limits {
        outputs: 1,
        max_short_code_len: 4,
    })
    .unwrap();
    let _ = core.step(Input::OutputReservedConfigured {
        output: OutputKey::new(1),
        rect: ReservedRect::new(0, 0, 128, 16),
    });
    let snapshot = core.clone();

    assert_eq!(
        core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
            short_code: b"".to_vec(),
            elapsed_s: 0,
        })),
        Outcome::Rejected(Rejection::InvalidShortCode(ShortCodeError::Empty))
    );
    assert_eq!(core, snapshot);

    assert_eq!(
        core.step(Input::OutputReservedConfigured {
            output: OutputKey::new(1),
            rect: ReservedRect::new(0, 0, 0, 16),
        }),
        Outcome::Rejected(Rejection::EmptyRect)
    );
    assert_eq!(core, snapshot);

    assert_eq!(
        core.step(Input::OutputReservedConfigured {
            output: OutputKey::new(2),
            rect: ReservedRect::new(0, 0, 64, 16),
        }),
        Outcome::Rejected(Rejection::OutputsFull)
    );
    assert_eq!(core, snapshot);

    assert_eq!(
        core.step(Input::OutputRemoved {
            output: OutputKey::new(99),
        }),
        Outcome::Rejected(Rejection::UnknownOutput)
    );
    assert_eq!(core, snapshot);
}

#[test]
fn extreme_values_empty_outputs_and_idempotent_repeats_never_panic() {
    let mut core = Indicator::new(Limits::DEFAULT).unwrap();

    // Updates with no configured outputs succeed and yield empty draw plans.
    assert_eq!(
        core.step(Input::PolicyUpdated(PolicyUpdate::Restricted {
            short_code: b"DEADBEEF".to_vec(),
            elapsed_s: u32::MAX,
        })),
        Outcome::Accepted(core.draw_plan())
    );
    assert!(core.draw_plan().outputs.is_empty());

    assert_eq!(
        core.step(Input::ForegroundAppChanged(Some(AppId::new(u64::MAX)))),
        Outcome::Accepted(core.draw_plan())
    );
    assert_eq!(
        core.step(Input::CheckKeyChanged(true)),
        Outcome::Accepted(core.draw_plan())
    );
    assert_eq!(
        core.step(Input::CheckKeyChanged(true)),
        Outcome::Accepted(core.draw_plan())
    );
    assert_eq!(
        core.step(Input::CaptureActiveChanged(true)),
        Outcome::Accepted(core.draw_plan())
    );
    assert_eq!(
        core.step(Input::ShellHealthChanged(ShellHealth::Unresponsive)),
        Outcome::Accepted(core.draw_plan())
    );

    let out = OutputKey::new(u64::MAX);
    let rect = ReservedRect::new(0, 0, 64, 16);
    let Outcome::Accepted(plan) = core.step(Input::OutputReservedConfigured { output: out, rect })
    else {
        panic!("expected valid output configuration");
    };
    let output_plan = plan.for_output(out).unwrap();
    assert!(
        output_plan
            .commands
            .iter()
            .any(|cmd| cmd.asset == AssetKey::ForegroundOwner(AppId::new(u64::MAX)))
    );
    for cmd in &output_plan.commands {
        assert!(rect.contains_rect(cmd.rect));
    }
}
