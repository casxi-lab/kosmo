use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, ConfigError, DenyReason,
    Input, Limits, Outcome, Output, RELEASE_GRANTABLE_ROLES, SessionKey,
};
use kosmo_types::MonoTime;

#[test]
fn valid_limits_initialize_release_and_test_profiles_correctly() {
    let release = CaptureAuth::for_release(Limits::DEFAULT).unwrap();
    assert_eq!(release.profile(), BuildProfile::Release);
    assert_eq!(release.grantable_roles(), RELEASE_GRANTABLE_ROLES);
    assert_eq!(release.grantable_roles(), 0);
    assert!(!release.capture_active());
    assert!(release.grants().is_empty());
    assert!(release.active_captures().is_empty());
    assert!(release.uncapturable_surfaces().is_empty());
    assert_eq!(release.last_time(), MonoTime::ZERO);
    assert_eq!(release.next_capture_id(), CaptureId::FIRST);

    let test = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    assert_eq!(test.profile(), BuildProfile::Test);
    assert_eq!(test.grantable_roles(), Limits::DEFAULT.grants);
    assert!(!test.capture_active());
}

#[test]
fn zero_limits_or_zero_initial_capture_id_are_rejected() {
    assert_eq!(
        CaptureAuth::new(
            BuildProfile::Test,
            Limits {
                grants: 0,
                active_captures: 2,
                uncapturable_surfaces: 2,
            },
        ),
        Err(ConfigError::ZeroGrantsLimit)
    );
    assert_eq!(
        CaptureAuth::new(
            BuildProfile::Test,
            Limits {
                grants: 2,
                active_captures: 0,
                uncapturable_surfaces: 2,
            },
        ),
        Err(ConfigError::ZeroActiveCapturesLimit)
    );
    assert_eq!(
        CaptureAuth::new(
            BuildProfile::Test,
            Limits {
                grants: 2,
                active_captures: 2,
                uncapturable_surfaces: 0,
            },
        ),
        Err(ConfigError::ZeroUncapturableLimit)
    );
    assert_eq!(
        CaptureAuth::with_initial_capture_id(
            BuildProfile::Test,
            Limits::DEFAULT,
            CaptureId::new(0),
        ),
        Err(ConfigError::ZeroInitialCaptureId)
    );
}

#[test]
fn release_profile_has_zero_grantable_roles_and_denies_all_grants_and_captures() {
    let mut release = CaptureAuth::for_release(Limits::DEFAULT).unwrap();
    assert_eq!(release.grantable_roles(), 0);
    let snapshot = release.clone();

    let s0 = SessionKey::new(1);
    assert_eq!(
        release.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::AllOutputs,
            expires_at: MonoTime::from_nanos(100),
            now: MonoTime::from_nanos(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::ReleaseBuildDisabled,
        }])
    );
    assert_eq!(release, snapshot);

    assert_eq!(
        release.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: MonoTime::from_nanos(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::ReleaseBuildDisabled,
        }])
    );
    assert_eq!(release, snapshot);
    assert!(!release.capture_active());
    assert!(release.active_captures().is_empty());
    assert!(release.grants().is_empty());

    // Positive contrast: Test profile permits granting and starting within limits.
    let mut test = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    assert_eq!(
        test.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::AllOutputs,
            expires_at: MonoTime::from_nanos(100),
            now: MonoTime::from_nanos(10),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(
        test.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: MonoTime::from_nanos(10),
        }),
        Outcome::Accepted(vec![
            Output::CaptureAllowed {
                capture_id: CaptureId::FIRST,
                mask_surfaces: vec![],
            },
            Output::IndicatorCaptureActive(true),
        ])
    );
    assert!(test.capture_active());
}
