use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, DenyReason, Input, Limits,
    Outcome, Output, Rejection, SessionKey, StopReason,
};
use kosmo_types::MonoTime;

fn ts(n: u64) -> MonoTime {
    MonoTime::from_nanos(n)
}

#[test]
fn indicator_tracks_active_captures_iff_across_concurrent_starts_and_stops() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);

    // Denied start never turns indicator on.
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::NoRole,
        }])
    );
    assert!(!auth.capture_active());

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });

    // 0 -> 1 active capture emits IndicatorCaptureActive(true).
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![
            Output::CaptureAllowed {
                capture_id: CaptureId::new(1),
                mask_surfaces: vec![],
            },
            Output::IndicatorCaptureActive(true),
        ])
    );
    assert!(auth.capture_active());

    // 1 -> 2 active captures does not emit duplicate IndicatorCaptureActive.
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s1,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureAllowed {
            capture_id: CaptureId::new(2),
            mask_surfaces: vec![],
        }])
    );
    assert!(auth.capture_active());

    // 2 -> 1 active capture does NOT turn indicator off prematurely.
    assert_eq!(
        auth.step(Input::StopCapture {
            capture_id: CaptureId::new(1),
        }),
        Outcome::Accepted(vec![Output::CaptureStopped {
            capture_id: CaptureId::new(1),
            reason: StopReason::ExplicitStop,
        }])
    );
    assert!(auth.capture_active());

    // Stopping unknown (never-allocated) or already-stopped captures is rejected with state unchanged.
    let before = auth.clone();
    for bad_id in [CaptureId::new(0), CaptureId::new(1), CaptureId::new(99)] {
        assert_eq!(
            auth.step(Input::StopCapture { capture_id: bad_id }),
            Outcome::Rejected(Rejection::UnknownCapture)
        );
        assert_eq!(auth, before);
    }

    // 1 -> 0 active capture turns indicator off immediately.
    assert_eq!(
        auth.step(Input::StopCapture {
            capture_id: CaptureId::new(2),
        }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(2),
                reason: StopReason::ExplicitStop,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert!(!auth.capture_active());
}

#[test]
fn revoke_role_stops_only_target_session_captures_in_ascending_id_order() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);
    let s_none = SessionKey::new(99);

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });

    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    }); // id 1
    let _ = auth.step(Input::StartCapture {
        session: s1,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    }); // id 2
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    }); // id 3

    // Revoking ungranted session is a no-op.
    assert_eq!(
        auth.step(Input::RevokeRole { session: s_none }),
        Outcome::Accepted(vec![])
    );

    // Revoking s0 stops ids 1 and 3 while leaving s1's grant and id 2 intact.
    assert_eq!(
        auth.step(Input::RevokeRole { session: s0 }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(1),
                reason: StopReason::RoleRevoked,
            },
            Output::CaptureStopped {
                capture_id: CaptureId::new(3),
                reason: StopReason::RoleRevoked,
            },
        ])
    );
    assert_eq!(auth.grant(s0), None);
    assert!(auth.grant(s1).is_some());
    assert!(auth.active_capture(CaptureId::new(2)).is_some());
    assert!(auth.capture_active());

    // Revoking s1 stops id 2 and turns indicator off.
    assert_eq!(
        auth.step(Input::RevokeRole { session: s1 }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(2),
                reason: StopReason::RoleRevoked,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert!(!auth.capture_active());
}

#[test]
fn session_closed_clears_grants_and_active_captures_without_affecting_peers() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);
    let s_idle = SessionKey::new(3);

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    }); // id 1
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    }); // id 2
    let _ = auth.step(Input::StartCapture {
        session: s1,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    }); // id 3

    // Closing an idle session with no grant or capture leaves state intact.
    assert_eq!(
        auth.step(Input::SessionClosed { session: s_idle }),
        Outcome::Accepted(vec![])
    );
    assert!(auth.capture_active());

    // Closing s0 clears s0's grant and stops ids 1 and 2; s1 stays active.
    assert_eq!(
        auth.step(Input::SessionClosed { session: s0 }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(1),
                reason: StopReason::SessionClosed,
            },
            Output::CaptureStopped {
                capture_id: CaptureId::new(2),
                reason: StopReason::SessionClosed,
            },
        ])
    );
    assert_eq!(auth.grant(s0), None);
    assert!(auth.grant(s1).is_some());
    assert!(auth.capture_active());

    // Closing s1 stops id 3 and turns indicator off, leaving zero dangling handles.
    assert_eq!(
        auth.step(Input::SessionClosed { session: s1 }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(3),
                reason: StopReason::SessionClosed,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert!(auth.grants().is_empty());
    assert!(auth.active_captures().is_empty());
    assert!(!auth.capture_active());
}
