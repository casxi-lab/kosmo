use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, DenyReason, Input, Limits,
    Outcome, Output, OutputKey, Rejection, SessionKey, SurfaceKey,
};
use kosmo_types::MonoTime;

fn ts(n: u64) -> MonoTime {
    MonoTime::from_nanos(n)
}

#[test]
fn scope_matching_enforces_exact_boundaries() {
    let o0 = OutputKey::new(1);
    let o1 = OutputKey::new(2);
    let u0 = SurfaceKey::new(10);
    let u1 = SurfaceKey::new(11);

    assert!(CaptureScope::AllOutputs.covers(CaptureTarget::AllOutputs));
    assert!(CaptureScope::AllOutputs.covers(CaptureTarget::Output(o0)));
    assert!(CaptureScope::AllOutputs.covers(CaptureTarget::Surface(u0)));

    assert!(CaptureScope::Output(o0).covers(CaptureTarget::Output(o0)));
    assert!(!CaptureScope::Output(o0).covers(CaptureTarget::Output(o1)));
    assert!(!CaptureScope::Output(o0).covers(CaptureTarget::AllOutputs));
    assert!(!CaptureScope::Output(o0).covers(CaptureTarget::Surface(u0)));

    assert!(CaptureScope::Surface(u0).covers(CaptureTarget::Surface(u0)));
    assert!(!CaptureScope::Surface(u0).covers(CaptureTarget::Surface(u1)));
    assert!(!CaptureScope::Surface(u0).covers(CaptureTarget::AllOutputs));
    assert!(!CaptureScope::Surface(u0).covers(CaptureTarget::Output(o0)));

    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::Surface(u0),
        expires_at: ts(50),
        now: ts(10),
    });
    let snapshot = auth.clone();

    for wrong_target in [
        CaptureTarget::Surface(u1),
        CaptureTarget::Output(o0),
        CaptureTarget::AllOutputs,
    ] {
        assert_eq!(
            auth.step(Input::StartCapture {
                session: s0,
                target: wrong_target,
                now: ts(10),
            }),
            Outcome::Accepted(vec![Output::CaptureDenied {
                session: s0,
                reason: DenyReason::ScopeMismatch,
            }])
        );
        assert_eq!(auth, snapshot);
    }

    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::Surface(u0),
            now: ts(10),
        }),
        Outcome::Accepted(vec![
            Output::CaptureAllowed {
                capture_id: CaptureId::FIRST,
                mask_surfaces: vec![],
            },
            Output::IndicatorCaptureActive(true),
        ])
    );

    // Output-scoped grant denies mismatched output, surface, and AllOutputs with unchanged state,
    // and allows exact Output(o0).
    let s1 = SessionKey::new(2);
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::Output(o0),
        expires_at: ts(50),
        now: ts(10),
    });
    let output_snapshot = auth.clone();
    for wrong_target in [
        CaptureTarget::Output(o1),
        CaptureTarget::Surface(u0),
        CaptureTarget::AllOutputs,
    ] {
        assert_eq!(
            auth.step(Input::StartCapture {
                session: s1,
                target: wrong_target,
                now: ts(10),
            }),
            Outcome::Accepted(vec![Output::CaptureDenied {
                session: s1,
                reason: DenyReason::ScopeMismatch,
            }])
        );
        assert_eq!(auth, output_snapshot);
    }
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s1,
            target: CaptureTarget::Output(o0),
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureAllowed {
            capture_id: CaptureId::new(2),
            mask_surfaces: vec![],
        }])
    );

    // AllOutputs grant allows AllOutputs, Output(o0), and Surface(u0) end-to-end.
    let mut all_auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let _ = all_auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    for (idx, target) in [
        CaptureTarget::AllOutputs,
        CaptureTarget::Output(o0),
        CaptureTarget::Surface(u0),
    ]
    .into_iter()
    .enumerate()
    {
        let expected_id = CaptureId::new((idx + 1) as u64);
        let mut expected = vec![Output::CaptureAllowed {
            capture_id: expected_id,
            mask_surfaces: vec![],
        }];
        if idx == 0 {
            expected.push(Output::IndicatorCaptureActive(true));
        }
        assert_eq!(
            all_auth.step(Input::StartCapture {
                session: s0,
                target,
                now: ts(10),
            }),
            Outcome::Accepted(expected)
        );
    }
}

#[test]
fn uncapturable_surfaces_are_masked_sorted_updated_live_and_bounded() {
    let mut auth = CaptureAuth::new(
        BuildProfile::Test,
        Limits {
            grants: 2,
            active_captures: 2,
            uncapturable_surfaces: 2,
        },
    )
    .unwrap();
    let s0 = SessionKey::new(1);
    let u_high = SurfaceKey::new(30);
    let u_low = SurfaceKey::new(10);
    let u_extra = SurfaceKey::new(40);

    // Insert in reverse order while inactive -> no MaskUpdated emitted.
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_high,
            uncapturable: true,
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_low,
            uncapturable: true,
        }),
        Outcome::Accepted(vec![])
    );
    assert!(auth.is_uncapturable(u_low));
    assert!(auth.is_uncapturable(u_high));
    assert_eq!(auth.mask_surfaces(), vec![u_low, u_high]);

    // Idempotent duplicate mark at capacity succeeds without error.
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_low,
            uncapturable: true,
        }),
        Outcome::Accepted(vec![])
    );

    // Exceeding uncapturable_surfaces limit is rejected without mutating state.
    let before = auth.clone();
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_extra,
            uncapturable: true,
        }),
        Outcome::Rejected(Rejection::UncapturableFull)
    );
    assert_eq!(auth, before);

    // Starting capture includes all marked surfaces in ascending SurfaceKey order.
    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![
            Output::CaptureAllowed {
                capture_id: CaptureId::FIRST,
                mask_surfaces: vec![u_low, u_high],
            },
            Output::IndicatorCaptureActive(true),
        ])
    );

    // Unmarking a surface during active capture emits MaskUpdated with remaining set.
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_low,
            uncapturable: false,
        }),
        Outcome::Accepted(vec![Output::MaskUpdated {
            mask_surfaces: vec![u_high],
        }])
    );
    assert!(!auth.is_uncapturable(u_low));

    // Unmarking an already unmarked surface produces no spurious MaskUpdated.
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_low,
            uncapturable: false,
        }),
        Outcome::Accepted(vec![])
    );

    // Marking a newly freed slot during active capture emits MaskUpdated with sorted set.
    assert_eq!(
        auth.step(Input::SetUncapturable {
            surface: u_extra,
            uncapturable: true,
        }),
        Outcome::Accepted(vec![Output::MaskUpdated {
            mask_surfaces: vec![u_high, u_extra],
        }])
    );
}
