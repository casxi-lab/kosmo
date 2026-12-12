//! Contract tests for `kosmo-clipboard`: eager snapshot sealing, focus and
//! fresh-serial gating, type negotiation, monotonic versions, atomic
//! overwrite, provider exit survival, explicit revocation, restricted-mode
//! clearing, pending-read lifecycle and total determinism.

use std::collections::BTreeMap;

use kosmo_clipboard::{
    ClearReason, Clipboard, DenyReason, Input, InputSerial, Limits, Outcome, Output, SessionKey,
    SnapshotMeta, SnapshotVersion, TypeTag,
};
use kosmo_types::Epoch;

fn set_input(
    session: u64,
    focused: Option<u64>,
    serial: u64,
    min_serial: u64,
    types: &[&str],
    payload: &[u8],
) -> Input {
    Input::SetSnapshot {
        session: SessionKey::new(session),
        focused_session: focused.map(SessionKey::new),
        input_serial: InputSerial::new(serial),
        min_fresh_serial: InputSerial::new(min_serial),
        types: types.iter().map(|t| (*t).to_string()).collect(),
        payload: payload.to_vec(),
    }
}

fn read_input(
    session: u64,
    focused: Option<u64>,
    serial: u64,
    min_serial: u64,
    wanted_type: &str,
    expected_version: Option<u64>,
) -> Input {
    Input::ReadSnapshot {
        session: SessionKey::new(session),
        focused_session: focused.map(SessionKey::new),
        input_serial: InputSerial::new(serial),
        min_fresh_serial: InputSerial::new(min_serial),
        wanted_type: wanted_type.to_string(),
        expected_version: expected_version.map(SnapshotVersion::new),
    }
}

#[test]
fn eager_snapshot_seals_immutably_and_denied_set_preserves_existing() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let mut caller_buf = b"x^2 + 1".to_vec();

    let out = core.step(Input::SetSnapshot {
        session: SessionKey::new(1),
        focused_session: Some(SessionKey::new(1)),
        input_serial: InputSerial::new(5),
        min_fresh_serial: InputSerial::new(5),
        types: vec!["text/plain".to_string()],
        payload: caller_buf.clone(),
    });
    assert_eq!(
        out,
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 7,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 7,
            },
        ])
    );

    assert!(core.has_snapshot());

    // Mutating caller's buffer after copy has no effect on the sealed snapshot.
    caller_buf.fill(b'Z');

    // A denied SetSnapshot leaves the sealed snapshot untouched.
    let before_denied = core.clone();
    let denied = core.step(set_input(2, Some(1), 6, 6, &["text/plain"], b"tamper"));
    assert_eq!(
        denied,
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(core, before_denied);

    // Synchronous paste returns the originally sealed bytes without provider callback.
    let read = core.step(read_input(2, Some(2), 7, 7, "text/plain", Some(1)));
    assert_eq!(
        read,
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("text/plain").unwrap(),
            version: SnapshotVersion::new(1),
            payload: b"x^2 + 1".to_vec(),
        }])
    );
}

#[test]
fn focus_gating_allows_focused_and_rejects_unfocused_or_no_focus() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();

    // Unfocused set and no-focus set are denied with state unchanged.
    let initial = core.clone();
    assert_eq!(
        core.step(set_input(1, Some(2), 10, 10, &["text/plain"], b"abc")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(core, initial);

    assert_eq!(
        core.step(set_input(1, None, 10, 10, &["text/plain"], b"abc")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(core, initial);

    // Focused set succeeds.
    assert!(matches!(
        core.step(set_input(1, Some(1), 10, 10, &["text/plain"], b"abc")),
        Outcome::Accepted(_)
    ));

    // Unfocused read and no-focus read are denied with state unchanged.
    let after_set = core.clone();
    assert_eq!(
        core.step(read_input(2, Some(1), 11, 11, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(core, after_set);

    assert_eq!(
        core.step(read_input(1, None, 11, 11, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(core, after_set);

    // Focused read succeeds.
    assert!(matches!(
        core.step(read_input(2, Some(2), 11, 11, "text/plain", None)),
        Outcome::Accepted(_)
    ));
}

#[test]
fn fresh_input_serial_gating_enforces_exact_boundary() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();

    // Stale serial on set (`9 < 10`) is denied.
    let before = core.clone();
    assert_eq!(
        core.step(set_input(1, Some(1), 9, 10, &["text/plain"], b"hi")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::StaleInputSerial,
        }
    );
    assert_eq!(core, before);

    // Exact boundary (`10 == 10`) succeeds on set.
    assert!(matches!(
        core.step(set_input(1, Some(1), 10, 10, &["text/plain"], b"hi")),
        Outcome::Accepted(_)
    ));

    // Strictly newer (`15 > 10`) succeeds on set.
    assert!(matches!(
        core.step(set_input(1, Some(1), 15, 10, &["text/plain"], b"hi2")),
        Outcome::Accepted(_)
    ));

    // Stale serial on read (`19 < 20`) is denied.
    let after_set = core.clone();
    assert_eq!(
        core.step(read_input(2, Some(2), 19, 20, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::StaleInputSerial,
        }
    );
    assert_eq!(core, after_set);

    // Exact boundary (`20 == 20`) and strictly newer (`21 > 20`) succeed on read.
    assert!(matches!(
        core.step(read_input(2, Some(2), 20, 20, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 21, 20, "text/plain", None)),
        Outcome::Accepted(_)
    ));
}

#[test]
fn type_validation_and_negotiation_positive_and_negative() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let initial = core.clone();

    // Empty type list rejected.
    assert_eq!(
        core.step(set_input(1, Some(1), 1, 1, &[], b"data")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::EmptyTypes,
        }
    );
    assert_eq!(core, initial);

    // Invalid tags (empty, space, control, DEL, non-ASCII) rejected on set.
    for bad in [
        "",
        "text/plain; charset=utf-8",
        "text/plain\n",
        "text/plain\0",
        "text/\x7f",
        "text/π",
    ] {
        assert_eq!(
            core.step(set_input(1, Some(1), 1, 1, &[bad], b"data")),
            Outcome::Denied {
                session: Some(SessionKey::new(1)),
                reason: DenyReason::InvalidTypeTag,
            }
        );
        assert_eq!(core, initial);
    }

    // Duplicate tags rejected on set.
    assert_eq!(
        core.step(set_input(
            1,
            Some(1),
            1,
            1,
            &["text/plain", "application/x-kosmo-math", "text/plain"],
            b"data",
        )),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::DuplicateTypeTag,
        }
    );
    assert_eq!(core, initial);

    // Store multi-type snapshot preserving offered order.
    let offered = [
        "application/x-kosmo-math;v=1",
        "text/x-kalyx",
        "text/plain;charset=utf-8",
    ];
    assert!(matches!(
        core.step(set_input(1, Some(1), 1, 1, &offered, b"sin(x)")),
        Outcome::Accepted(_)
    ));
    let meta = core.snapshot_meta().unwrap();
    assert_eq!(
        meta,
        SnapshotMeta {
            version: SnapshotVersion::new(1),
            provider: Some(SessionKey::new(1)),
            types: &[
                TypeTag::parse("application/x-kosmo-math;v=1").unwrap(),
                TypeTag::parse("text/x-kalyx").unwrap(),
                TypeTag::parse("text/plain;charset=utf-8").unwrap(),
            ],
            byte_len: 6,
        }
    );

    // Negotiating every offered type succeeds.
    for wanted in offered {
        let out = core.step(read_input(2, Some(2), 2, 2, wanted, None));
        assert_eq!(
            out,
            Outcome::Accepted(vec![Output::SnapshotDelivered {
                session: SessionKey::new(2),
                type_tag: TypeTag::parse(wanted).unwrap(),
                version: SnapshotVersion::new(1),
                payload: b"sin(x)".to_vec(),
            }])
        );
    }

    // Unoffered type and invalid wanted type rejected with state unchanged.
    let before_bad_read = core.clone();
    assert_eq!(
        core.step(read_input(2, Some(2), 3, 3, "image/png", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::TypeNotOffered,
        }
    );
    assert_eq!(core, before_bad_read);

    assert_eq!(
        core.step(read_input(2, Some(2), 3, 3, "bad type", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::InvalidTypeTag,
        }
    );
    assert_eq!(core, before_bad_read);

    // Tag comparison and duplicate detection are byte-exact and case-sensitive.
    assert_eq!(
        core.step(set_input(
            1,
            Some(1),
            4,
            4,
            &["text/plain", "TEXT/PLAIN"],
            b"case",
        )),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -6,
            },
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 4,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(2),
                charged_bytes: 4,
            },
        ])
    );
    assert_eq!(
        core.step(read_input(2, Some(2), 5, 5, "TEXT/PLAIN", Some(2))),
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("TEXT/PLAIN").unwrap(),
            version: SnapshotVersion::new(2),
            payload: b"case".to_vec(),
        }])
    );
    let before_case_miss = core.clone();
    assert_eq!(
        core.step(read_input(2, Some(2), 6, 6, "Text/Plain", Some(2))),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::TypeNotOffered,
        }
    );
    assert_eq!(core, before_case_miss);
}

#[test]
fn version_increments_monotonically_checks_expected_and_saturates_at_u64_max() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();

    // Store -> v1, revoke (version stays 1), store -> v2, restricted clear (stays 2), store -> v3.
    assert_eq!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"a")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 1,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 1,
            },
        ])
    );
    assert_eq!(core.version(), SnapshotVersion::new(1));

    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -1,
            },
            Output::Cleared {
                reason: ClearReason::ProviderRevoked,
            },
        ])
    );
    assert_eq!(core.version(), SnapshotVersion::new(1));

    assert_eq!(
        core.step(set_input(1, Some(1), 2, 2, &["text/plain"], b"b")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 1,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(2),
                charged_bytes: 1,
            },
        ])
    );
    assert_eq!(core.version(), SnapshotVersion::new(2));

    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -1,
            },
            Output::Cleared {
                reason: ClearReason::RestrictedModeEntered,
            },
        ])
    );
    assert_eq!(core.version(), SnapshotVersion::new(2));

    assert_eq!(
        core.step(set_input(2, Some(2), 3, 3, &["text/plain"], b"c")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: 1,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(3),
                charged_bytes: 1,
            },
        ])
    );
    assert_eq!(core.version(), SnapshotVersion::new(3));

    // Matching expected_version and None succeed; stale (2) and future (4) are denied.
    // VersionMismatch is also checked before TypeNotOffered when both fail.
    let before = core.clone();
    assert_eq!(
        core.step(read_input(2, Some(2), 4, 4, "text/plain", Some(2))),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::VersionMismatch,
        }
    );
    assert_eq!(core, before);

    assert_eq!(
        core.step(read_input(2, Some(2), 4, 4, "image/png", Some(4))),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::VersionMismatch,
        }
    );
    assert_eq!(core, before);

    assert_eq!(
        core.step(read_input(2, Some(2), 4, 4, "text/plain", Some(3))),
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("text/plain").unwrap(),
            version: SnapshotVersion::new(3),
            payload: b"c".to_vec(),
        }])
    );
    assert_eq!(
        core.step(read_input(2, Some(2), 4, 4, "text/plain", None)),
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("text/plain").unwrap(),
            version: SnapshotVersion::new(3),
            payload: b"c".to_vec(),
        }])
    );

    // Direct initialization at u64::MAX denies SetSnapshot immediately with state unchanged.
    let mut direct_max = Clipboard::with_initial_version(
        Epoch::new(2),
        SnapshotVersion::new(u64::MAX),
        Limits::DEFAULT,
    )
    .unwrap();
    let direct_before = direct_max.clone();
    assert_eq!(
        direct_max.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"x")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::VersionExhausted,
        }
    );
    assert_eq!(direct_max, direct_before);

    // Saturation at u64::MAX: starting at u64::MAX - 1 permits one store to u64::MAX,
    // then denies further SetSnapshot without wrapping or mutating state.
    let mut sat = Clipboard::with_initial_version(
        Epoch::new(2),
        SnapshotVersion::new(u64::MAX - 1),
        Limits::DEFAULT,
    )
    .unwrap();
    assert!(matches!(
        sat.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"last")),
        Outcome::Accepted(_)
    ));
    assert_eq!(sat.version(), SnapshotVersion::new(u64::MAX));

    let at_max = sat.clone();
    assert_eq!(
        sat.step(set_input(1, Some(1), 2, 2, &["text/plain"], b"wrap")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::VersionExhausted,
        }
    );
    assert_eq!(sat, at_max);

    // Existing snapshot at u64::MAX remains readable.
    assert!(matches!(
        sat.step(read_input(2, Some(2), 3, 3, "text/plain", Some(u64::MAX))),
        Outcome::Accepted(_)
    ));
}

#[test]
fn empty_clipboard_read_denied_until_populated() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let initial = core.clone();

    assert_eq!(
        core.step(read_input(1, Some(1), 1, 1, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::Empty,
        }
    );
    assert_eq!(core, initial);

    // Populating restores readability; revoking returns to Empty.
    assert!(matches!(
        core.step(set_input(1, Some(1), 2, 2, &["text/plain"], b"ok")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(1, Some(1), 3, 3, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(_)
    ));
    let after_revoke = core.clone();
    assert_eq!(
        core.step(read_input(1, Some(1), 4, 4, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::Empty,
        }
    );
    assert_eq!(core, after_revoke);
}

#[test]
fn overwrite_transfers_quota_atomically_and_handles_zero_byte_payloads() {
    let limits = Limits {
        max_payload_bytes: 16,
        provider_quota_bytes: 8,
        ..Limits::DEFAULT
    };
    let mut core = Clipboard::new(Epoch::new(1), limits).unwrap();

    // Session 1 stores 8 bytes (exact quota limit).
    assert_eq!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"12345678")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 8,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 8,
            },
        ])
    );

    // Same-session overwrite at full quota refunds -8 BEFORE charging +8.
    assert_eq!(
        core.step(set_input(1, Some(1), 2, 2, &["text/plain"], b"abcdefgh")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -8,
            },
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 8,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(2),
                charged_bytes: 8,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 8);

    // Cross-session overwrite refunds session 1 (-8) BEFORE charging session 2 (+3).
    assert_eq!(
        core.step(set_input(2, Some(2), 3, 3, &["text/plain"], b"xyz")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -8,
            },
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: 3,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(3),
                charged_bytes: 3,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 0);
    assert_eq!(core.provider_quota_used(SessionKey::new(2)), 3);
    assert_eq!(core.total_quota_used(), 3);

    // Failed overwrite (over quota: 9 > 8) leaves session 2's snapshot and quota intact.
    let before_fail = core.clone();
    assert_eq!(
        core.step(set_input(1, Some(1), 4, 4, &["text/plain"], b"123456789")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::QuotaExceeded,
        }
    );
    assert_eq!(core, before_fail);

    // Overwrite to 0-byte payload refunds session 2 (-3) and emits no zero-delta.
    assert_eq!(
        core.step(set_input(3, Some(3), 5, 5, &["text/plain"], b"")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: -3,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(4),
                charged_bytes: 0,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(2)), 0);
    assert_eq!(core.provider_quota_used(SessionKey::new(3)), 0);

    // Overwriting a 0-byte snapshot with another 0-byte snapshot emits no QuotaDelta.
    assert_eq!(
        core.step(set_input(1, Some(1), 6, 6, &["text/plain"], b"")),
        Outcome::Accepted(vec![Output::SnapshotStored {
            version: SnapshotVersion::new(5),
            charged_bytes: 0,
        }])
    );
}

#[test]
fn provider_exit_preserves_sealed_snapshot_refunds_quota_and_isolates_peers() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();

    assert!(matches!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"sealed")),
        Outcome::Accepted(_)
    ));
    // Both session 1 and session 2 have an active pending read.
    assert!(matches!(
        core.step(read_input(1, Some(1), 2, 2, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 3, 3, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads(), 2);

    // Non-provider session 3 exiting leaves snapshot, provider quota and peer reads untouched.
    assert_eq!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(3),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 6);
    assert_eq!(core.pending_reads(), 2);

    // Provider session 1 exits: quota refunded (-6), session 1's pending read dropped,
    // session 2's pending read preserved, snapshot becomes detached but survives.
    assert_eq!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(vec![Output::QuotaDelta {
            session: SessionKey::new(1),
            delta_bytes: -6,
        }])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 0);
    assert_eq!(core.total_quota_used(), 0);
    assert_eq!(core.pending_reads_for(SessionKey::new(1)), 0);
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 1);
    assert!(core.has_snapshot());
    assert_eq!(core.snapshot_meta().unwrap().provider, None);

    // Repeated exit emits no second refund.
    assert_eq!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(vec![])
    );

    // Exited provider can no longer revoke the detached snapshot.
    let before_revoke = core.clone();
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotProvider,
        }
    );
    assert_eq!(core, before_revoke);

    // Focused session 2 still reads the detached sealed snapshot cleanly.
    assert_eq!(
        core.step(read_input(2, Some(2), 4, 4, "text/plain", Some(1))),
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("text/plain").unwrap(),
            version: SnapshotVersion::new(1),
            payload: b"sealed".to_vec(),
        }])
    );

    // Overwriting a detached snapshot emits no stale refund for session 1.
    assert_eq!(
        core.step(set_input(2, Some(2), 5, 5, &["text/plain"], b"new")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: 3,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(2),
                charged_bytes: 3,
            },
        ])
    );

    // Zero-byte provider exiting detaches ownership without emitting a zero-delta,
    // and denies subsequent revocation by the exited session.
    assert_eq!(
        core.step(set_input(3, Some(3), 6, 6, &["text/plain"], b"")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: -3,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(3),
                charged_bytes: 0,
            },
        ])
    );
    assert_eq!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(3),
        }),
        Outcome::Accepted(vec![])
    );
    assert!(core.has_snapshot());
    assert_eq!(core.snapshot_meta().unwrap().provider, None);
    let before_zero_revoke = core.clone();
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(3),
        }),
        Outcome::Denied {
            session: Some(SessionKey::new(3)),
            reason: DenyReason::NotProvider,
        }
    );
    assert_eq!(core, before_zero_revoke);
}

#[test]
fn provider_revoke_clears_only_for_live_owner() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();

    // Revoking an empty clipboard returns NotProvider (identical to non-owner),
    // preventing unfocused callers from probing clipboard occupancy.
    let empty = core.clone();
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotProvider,
        }
    );
    assert_eq!(core, empty);

    assert!(matches!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"secret")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 2, 2, "text/plain", None)),
        Outcome::Accepted(_)
    ));

    // Non-provider revocation denied with NotProvider and state unchanged.
    let before_non_owner = core.clone();
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(2),
        }),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::NotProvider,
        }
    );
    assert_eq!(core, before_non_owner);

    // Live provider revokes: quota refunded, Cleared emitted, peer pending read kept.
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -6,
            },
            Output::Cleared {
                reason: ClearReason::ProviderRevoked,
            },
        ])
    );
    assert!(!core.has_snapshot());
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 0);
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 1);

    // Revoking a 0-byte snapshot emits Cleared without a zero QuotaDelta.
    assert!(matches!(
        core.step(set_input(1, Some(1), 3, 3, &["text/plain"], b"")),
        Outcome::Accepted(_)
    ));
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(vec![Output::Cleared {
            reason: ClearReason::ProviderRevoked,
        }])
    );
}

#[test]
fn restricted_mode_clears_both_entry_and_exit_and_ignores_idempotent_repeats() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();

    // Store pre-restricted snapshot and open a pending read.
    assert!(matches!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"pre-mode")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 2, 2, "text/plain", None)),
        Outcome::Accepted(_)
    ));

    // Idempotent `entered: false` while already unrestricted is a no-op.
    let before_noop = core.clone();
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: false }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core, before_noop);

    // Entering restricted mode clears snapshot, all pending reads and refunds quota.
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -8,
            },
            Output::Cleared {
                reason: ClearReason::RestrictedModeEntered,
            },
        ])
    );
    assert!(core.is_restricted());
    assert!(!core.has_snapshot());
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 0);
    assert_eq!(core.pending_reads(), 0);
    assert_eq!(core.pending_read_sessions().count(), 0);
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::NoPendingRead,
        }
    );
    assert_eq!(
        core.step(read_input(2, Some(2), 3, 3, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::Empty,
        }
    );

    // Copying and reading within restricted mode works; idempotent `entered: true` is a no-op.
    assert!(matches!(
        core.step(set_input(2, Some(2), 4, 4, &["text/plain"], b"in-mode")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(1, Some(1), 5, 5, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    let during_restricted = core.clone();
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core, during_restricted);

    // Exiting restricted mode clears restricted snapshot and pending reads and refunds quota.
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: false }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: -7,
            },
            Output::Cleared {
                reason: ClearReason::RestrictedModeExited,
            },
        ])
    );
    assert!(!core.is_restricted());
    assert!(!core.has_snapshot());
    assert_eq!(core.provider_quota_used(SessionKey::new(2)), 0);
    assert_eq!(core.pending_reads(), 0);
    assert_eq!(
        core.step(read_input(1, Some(1), 6, 6, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::Empty,
        }
    );

    // Transitioning with a detached snapshot clears without stale QuotaDelta.
    assert!(matches!(
        core.step(set_input(1, Some(1), 7, 7, &["text/plain"], b"orphan")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(_)
    ));
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![Output::Cleared {
            reason: ClearReason::RestrictedModeEntered,
        }])
    );
    assert!(!core.has_snapshot());

    // Transitioning with an already-empty clipboard still emits Cleared without QuotaDelta.
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: false }),
        Outcome::Accepted(vec![Output::Cleared {
            reason: ClearReason::RestrictedModeExited,
        }])
    );

    // Transitioning with a live 0-byte snapshot emits Cleared without a zero QuotaDelta.
    assert!(matches!(
        core.step(set_input(1, Some(1), 8, 8, &["text/plain"], b"")),
        Outcome::Accepted(_)
    ));
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![Output::Cleared {
            reason: ClearReason::RestrictedModeEntered,
        }])
    );
    assert!(!core.has_snapshot());
}

#[test]
fn security_gates_precede_state_and_type_checks() {
    let limits = Limits {
        max_payload_bytes: 4,
        max_types: 2,
        max_type_len: 12,
        max_pending_reads: 1,
        provider_quota_bytes: 4,
    };
    let mut core =
        Clipboard::with_initial_version(Epoch::new(1), SnapshotVersion::new(u64::MAX), limits)
            .unwrap();
    let overlong_tag = "a".repeat(13);

    // Unfocused caller gets NotFocused even when serial is stale, payload over-limit,
    // type list empty and version exhausted.
    assert_eq!(
        core.step(set_input(1, Some(2), 0, 10, &[], &[0; 100])),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    // Focused caller with stale serial gets StaleInputSerial before payload/type/version checks.
    assert_eq!(
        core.step(set_input(1, Some(1), 9, 10, &[], &[0; 100])),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::StaleInputSerial,
        }
    );
    // Unfocused and stale SetSnapshot carrying valid payload but too-many, overlong,
    // invalid and duplicate tags still fail on focus / serial first.
    let bad_types = [overlong_tag.as_str(), "bad tag", "t1", "t1"];
    assert_eq!(
        core.step(set_input(1, Some(2), 0, 10, &bad_types, b"ok")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(
        core.step(set_input(1, Some(1), 9, 10, &bad_types, b"ok")),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::StaleInputSerial,
        }
    );

    // On an empty ReadSnapshot, unfocused and stale gates precede invalid type and Empty.
    assert_eq!(
        core.step(read_input(1, Some(2), 0, 10, "bad tag", Some(99))),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(
        core.step(read_input(1, Some(1), 9, 10, "bad tag", Some(99))),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::StaleInputSerial,
        }
    );

    // On a populated core whose pending-read cap is full, unfocused and stale callers
    // still receive NotFocused / StaleInputSerial rather than probing backpressure,
    // overlong tags, version mismatch or unoffered types.
    let mut filled = Clipboard::new(Epoch::new(1), limits).unwrap();
    assert_eq!(
        filled.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"ok")),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 2,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 2,
            },
        ])
    );
    assert_eq!(
        filled.step(read_input(2, Some(2), 2, 2, "text/plain", None)),
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("text/plain").unwrap(),
            version: SnapshotVersion::new(1),
            payload: b"ok".to_vec(),
        }])
    );
    assert_eq!(
        filled.step(read_input(
            1,
            Some(2),
            0,
            10,
            overlong_tag.as_str(),
            Some(999),
        )),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::NotFocused,
        }
    );
    assert_eq!(
        filled.step(read_input(2, Some(2), 2, 10, "image/png", Some(999))),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::StaleInputSerial,
        }
    );

    // For focused fresh reads at pending-read cap: tag validation precedes PendingReadsExceeded,
    // and PendingReadsExceeded precedes both populated VersionMismatch/TypeNotOffered and Empty.
    assert_eq!(
        filled.step(read_input(2, Some(2), 3, 3, "bad tag", Some(999))),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::InvalidTypeTag,
        }
    );
    assert_eq!(
        filled.step(read_input(2, Some(2), 3, 3, "image/png", Some(999))),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::PendingReadsExceeded,
        }
    );
    assert_eq!(
        filled.step(Input::ProviderRevoke {
            session: SessionKey::new(1),
        }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -2,
            },
            Output::Cleared {
                reason: ClearReason::ProviderRevoked,
            },
        ])
    );
    assert!(!filled.has_snapshot());
    assert_eq!(filled.pending_reads(), 1);
    assert_eq!(
        filled.step(read_input(2, Some(2), 4, 4, "text/plain", None)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::PendingReadsExceeded,
        }
    );
}

#[test]
fn debug_formatting_redacts_payload_bytes_in_core_input_and_output() {
    let sentinel = b"S3CR3T-SENTINEL-PAYLOAD";
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let set_inp = set_input(1, Some(1), 1, 1, &["text/plain"], sentinel);
    let set_dbg = format!("{set_inp:?}");
    assert!(
        set_dbg.contains("<23 bytes>"),
        "Input Debug should print redacted byte length: {set_dbg}"
    );
    assert!(
        !set_dbg.contains("S3CR3T") && !set_dbg.contains("83, 51, 67"),
        "Input Debug leaked payload bytes: {set_dbg}"
    );

    assert_eq!(
        core.step(set_inp),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 23,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 23,
            },
        ])
    );
    let core_dbg = format!("{core:?}");
    assert!(
        core_dbg.contains("payload_len: 23"),
        "Clipboard Debug should print payload_len: {core_dbg}"
    );
    assert!(
        !core_dbg.contains("S3CR3T") && !core_dbg.contains("83, 51, 67"),
        "Clipboard Debug leaked payload bytes: {core_dbg}"
    );

    let read_out = core.step(read_input(2, Some(2), 2, 2, "text/plain", Some(1)));
    let out_dbg = format!("{read_out:?}");
    assert!(
        out_dbg.contains("<23 bytes>"),
        "Output Debug should print redacted byte length: {out_dbg}"
    );
    assert!(
        !out_dbg.contains("S3CR3T") && !out_dbg.contains("83, 51, 67"),
        "Output Debug leaked payload bytes: {out_dbg}"
    );
}

#[test]
fn stale_complete_read_after_restricted_clear_decrements_post_clear_slot() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    assert!(matches!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"pre")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 2, 2, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 1);

    // Restricted-mode transition zeroes all pending-read counters.
    assert!(matches!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads(), 0);

    // A new post-clear read opens a fresh slot for session 2; an unguarded
    // stale CompleteRead from before the clear would consume that post-clear
    // slot, which is why outer servers must suppress pre-clear completions.
    assert!(matches!(
        core.step(set_input(1, Some(1), 3, 3, &["text/plain"], b"post")),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 4, 4, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 1);
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 0);
}

#[test]
fn pending_read_lifecycle_isolates_sessions_and_restores_exact_state() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    assert!(matches!(
        core.step(set_input(1, Some(1), 1, 1, &["text/plain"], b"val")),
        Outcome::Accepted(_)
    ));
    let before_reads = core.clone();

    // Completing when no read is pending is denied with state unchanged.
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::NoPendingRead,
        }
    );
    assert_eq!(core, before_reads);

    // Open 2 reads for session 2 and 1 read for session 3.
    assert!(matches!(
        core.step(read_input(2, Some(2), 2, 2, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, Some(2), 3, 2, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(3, Some(3), 4, 4, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads(), 3);
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 2);
    assert_eq!(core.pending_reads_for(SessionKey::new(3)), 1);
    assert_eq!(
        core.pending_read_sessions().collect::<Vec<_>>(),
        vec![(SessionKey::new(2), 2), (SessionKey::new(3), 1)]
    );

    // Overwriting the snapshot does NOT clear in-flight pending reads.
    assert!(matches!(
        core.step(set_input(1, Some(1), 5, 5, &["text/plain"], b"val2")),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads(), 3);

    // Completing one read for session 2 leaves session 2 at 1 and session 3 at 1.
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 1);
    assert_eq!(core.pending_reads_for(SessionKey::new(3)), 1);

    // Completing the remaining reads removes zero-count map entries so Eq stays exact.
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(3),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core.pending_reads(), 0);
    assert_eq!(core.pending_read_sessions().count(), 0);

    // A read-and-complete cycle returns the core to exact equality with the state before it.
    let before_cycle = core.clone();
    assert!(matches!(
        core.step(read_input(2, Some(2), 6, 6, "text/plain", None)),
        Outcome::Accepted(_)
    ));
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core, before_cycle);
}

#[test]
fn deterministic_replay_quota_conservation_and_extreme_values_never_panic() {
    let many_types: Vec<String> = (0..16).map(|i| format!("text/x-t{i}")).collect();
    let overlong_tag = "z".repeat(128);
    let plain = TypeTag::parse("text/plain").unwrap();

    let steps: Vec<(Input, Outcome)> = vec![
        (
            set_input(
                u64::MAX,
                Some(u64::MAX),
                u64::MAX,
                u64::MAX,
                &["text/plain"],
                b"max-session",
            ),
            Outcome::Accepted(vec![
                Output::QuotaDelta {
                    session: SessionKey::new(u64::MAX),
                    delta_bytes: 11,
                },
                Output::SnapshotStored {
                    version: SnapshotVersion::new(1),
                    charged_bytes: 11,
                },
            ]),
        ),
        (
            read_input(
                u64::MAX,
                Some(u64::MAX),
                u64::MAX,
                u64::MAX,
                "text/plain",
                None,
            ),
            Outcome::Accepted(vec![Output::SnapshotDelivered {
                session: SessionKey::new(u64::MAX),
                type_tag: plain.clone(),
                version: SnapshotVersion::new(1),
                payload: b"max-session".to_vec(),
            }]),
        ),
        (
            set_input(1, Some(1), 0, 0, &["text/plain", "text/csv"], b""),
            Outcome::Accepted(vec![
                Output::QuotaDelta {
                    session: SessionKey::new(u64::MAX),
                    delta_bytes: -11,
                },
                Output::SnapshotStored {
                    version: SnapshotVersion::new(2),
                    charged_bytes: 0,
                },
            ]),
        ),
        (
            set_input(2, Some(2), 10, 10, &["text/plain"], &vec![0xAB; 5_000]),
            Outcome::Denied {
                session: Some(SessionKey::new(2)),
                reason: DenyReason::PayloadTooLarge,
            },
        ),
        (
            Input::SetSnapshot {
                session: SessionKey::new(2),
                focused_session: Some(SessionKey::new(2)),
                input_serial: InputSerial::new(10),
                min_fresh_serial: InputSerial::new(10),
                types: many_types,
                payload: b"ok".to_vec(),
            },
            Outcome::Denied {
                session: Some(SessionKey::new(2)),
                reason: DenyReason::TooManyTypes,
            },
        ),
        (
            set_input(2, Some(2), 10, 10, &[overlong_tag.as_str()], b"ok"),
            Outcome::Denied {
                session: Some(SessionKey::new(2)),
                reason: DenyReason::TypeTagTooLong,
            },
        ),
        (
            set_input(2, Some(2), 10, 10, &["text/plain"], b"payload-2"),
            Outcome::Accepted(vec![
                Output::QuotaDelta {
                    session: SessionKey::new(2),
                    delta_bytes: 9,
                },
                Output::SnapshotStored {
                    version: SnapshotVersion::new(3),
                    charged_bytes: 9,
                },
            ]),
        ),
        (
            Input::ProviderExit {
                session: SessionKey::new(2),
            },
            Outcome::Accepted(vec![Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: -9,
            }]),
        ),
        (
            read_input(1, Some(1), 11, 11, "text/plain", None),
            Outcome::Accepted(vec![Output::SnapshotDelivered {
                session: SessionKey::new(1),
                type_tag: plain,
                version: SnapshotVersion::new(3),
                payload: b"payload-2".to_vec(),
            }]),
        ),
        (
            Input::RestrictedModeChanged { entered: true },
            Outcome::Accepted(vec![Output::Cleared {
                reason: ClearReason::RestrictedModeEntered,
            }]),
        ),
        (
            Input::CompleteRead {
                session: SessionKey::new(1),
            },
            Outcome::Denied {
                session: Some(SessionKey::new(1)),
                reason: DenyReason::NoPendingRead,
            },
        ),
        (
            Input::RestrictedModeChanged { entered: false },
            Outcome::Accepted(vec![Output::Cleared {
                reason: ClearReason::RestrictedModeExited,
            }]),
        ),
    ];

    let mut a = Clipboard::new(Epoch::new(3), Limits::DEFAULT).unwrap();
    let mut b = Clipboard::new(Epoch::new(3), Limits::DEFAULT).unwrap();
    let mut ledger: BTreeMap<SessionKey, i64> = BTreeMap::new();

    for (inp, expected) in steps {
        let before = a.clone();
        let out_a = a.step(inp.clone());
        let out_b = b.step(inp);
        assert_eq!(out_a, expected);
        assert_eq!(out_a, out_b);
        assert_eq!(a, b);

        match out_a {
            Outcome::Accepted(outputs) => {
                for item in outputs {
                    if let Output::QuotaDelta {
                        session,
                        delta_bytes,
                    } = item
                    {
                        assert_ne!(delta_bytes, 0, "QuotaDelta must always be non-zero");
                        *ledger.entry(session).or_insert(0) += delta_bytes;
                    }
                }
            }
            Outcome::Denied { .. } => {
                assert_eq!(a, before, "denied step must leave core state unchanged");
            }
        }
        // Conservation invariant: running sum of QuotaDelta equals provider_quota_used.
        for (&session, &tracked) in &ledger {
            assert!(tracked >= 0);
            assert_eq!(
                usize::try_from(tracked).unwrap(),
                a.provider_quota_used(session)
            );
        }
        let ledger_total: i64 = ledger.values().sum();
        assert_eq!(usize::try_from(ledger_total).unwrap(), a.total_quota_used());
    }
}
