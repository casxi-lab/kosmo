//! Resource-boundary and provider-quota tests for `kosmo-clipboard`.

use kosmo_clipboard::{
    ClearReason, Clipboard, DEFAULT_MAX_PENDING_READS, DenyReason, Input, InputSerial, Limits,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, Outcome, Output, SessionKey,
    SnapshotVersion, TypeTag,
};
use kosmo_types::Epoch;

fn set_input(session: u64, serial: u64, types: Vec<String>, payload: Vec<u8>) -> Input {
    Input::SetSnapshot {
        session: SessionKey::new(session),
        focused_session: Some(SessionKey::new(session)),
        input_serial: InputSerial::new(serial),
        min_fresh_serial: InputSerial::new(serial),
        types,
        payload,
    }
}

fn read_input(session: u64, serial: u64, wanted_type: String) -> Input {
    Input::ReadSnapshot {
        session: SessionKey::new(session),
        focused_session: Some(SessionKey::new(session)),
        input_serial: InputSerial::new(serial),
        min_fresh_serial: InputSerial::new(serial),
        wanted_type,
        expected_version: None,
    }
}

#[test]
fn rb01_payload_bytes_at_and_over_limit() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let exact_payload = vec![0x5A_u8; MAX_CLIPBOARD_BYTES];

    // Exact at-limit (4,096 B) succeeds and round-trips byte-for-byte.
    let stored = core.step(set_input(
        1,
        1,
        vec!["text/plain".to_string()],
        exact_payload.clone(),
    ));
    assert_eq!(
        stored,
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 4_096,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 4_096,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 4_096);

    let delivered = core.step(read_input(2, 2, "text/plain".to_string()));
    assert_eq!(
        delivered,
        Outcome::Accepted(vec![Output::SnapshotDelivered {
            session: SessionKey::new(2),
            type_tag: TypeTag::parse("text/plain").unwrap(),
            version: SnapshotVersion::new(1),
            payload: exact_payload,
        }])
    );

    // Over-limit (4,097 B) is denied with PayloadTooLarge and leaves state unchanged.
    let before = core.clone();
    let over = core.step(set_input(
        2,
        3,
        vec!["text/plain".to_string()],
        vec![0xA5_u8; MAX_CLIPBOARD_BYTES + 1],
    ));
    assert_eq!(
        over,
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::PayloadTooLarge,
        }
    );
    assert_eq!(core, before);
}

#[test]
fn rb02_type_count_at_and_over_limit() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let exact_types: Vec<String> = (1..=MAX_CLIPBOARD_TYPES)
        .map(|i| format!("application/x-kosmo-type-{i}"))
        .collect();
    assert_eq!(exact_types.len(), 8);

    // Exact at-limit (8 distinct types) succeeds; both 1st and 8th negotiate.
    assert!(matches!(
        core.step(set_input(1, 1, exact_types.clone(), b"ok".to_vec())),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.snapshot_meta().unwrap().types.len(), 8);
    assert!(matches!(
        core.step(read_input(2, 2, exact_types[0].clone())),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, 3, exact_types[7].clone())),
        Outcome::Accepted(_)
    ));

    // Over-limit (9 distinct types) is denied with TooManyTypes and leaves state unchanged.
    let mut over_types = exact_types;
    over_types.push("application/x-kosmo-type-9".to_string());
    let before = core.clone();
    assert_eq!(
        core.step(set_input(1, 4, over_types, b"over".to_vec())),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::TooManyTypes,
        }
    );
    assert_eq!(core, before);
}

#[test]
fn rb03_type_len_at_and_over_limit() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    let exact_tag = format!("text/{}", "x".repeat(MAX_CLIPBOARD_TYPE_LEN - 5));
    assert_eq!(exact_tag.len(), 64);

    // Exact at-limit (64 B) accepted on both SetSnapshot and ReadSnapshot.
    assert!(matches!(
        core.step(set_input(1, 1, vec![exact_tag.clone()], b"len64".to_vec())),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(2, 2, exact_tag)),
        Outcome::Accepted(_)
    ));

    // Over-limit (65 B) rejected with TypeTagTooLong on both SetSnapshot and ReadSnapshot.
    let over_tag = format!("text/{}", "x".repeat(MAX_CLIPBOARD_TYPE_LEN - 4));
    assert_eq!(over_tag.len(), 65);
    let before = core.clone();

    assert_eq!(
        core.step(set_input(1, 3, vec![over_tag.clone()], b"len65".to_vec())),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::TypeTagTooLong,
        }
    );
    assert_eq!(core, before);

    assert_eq!(
        core.step(read_input(2, 4, over_tag)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::TypeTagTooLong,
        }
    );
    assert_eq!(core, before);

    // Length check precedes byte-content scan: 65 B containing whitespace still yields TypeTagTooLong.
    let over_with_space = format!(" {}", "a".repeat(MAX_CLIPBOARD_TYPE_LEN));
    assert_eq!(
        core.step(read_input(2, 5, over_with_space)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::TypeTagTooLong,
        }
    );
    assert_eq!(core, before);
}

#[test]
fn rb04_pending_reads_at_and_over_limit() {
    let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    assert!(matches!(
        core.step(set_input(
            1,
            1,
            vec!["text/plain".to_string()],
            b"data".to_vec(),
        )),
        Outcome::Accepted(_)
    ));

    // Exact at-limit: 16 consecutive reads across multiple sessions succeed.
    for idx in 0..DEFAULT_MAX_PENDING_READS {
        let reader = if idx % 2 == 0 { 2 } else { 3 };
        assert!(matches!(
            core.step(read_input(
                reader,
                10 + idx as u64,
                "text/plain".to_string()
            )),
            Outcome::Accepted(_)
        ));
    }
    assert_eq!(core.pending_reads(), 16);
    assert_eq!(core.pending_reads_for(SessionKey::new(2)), 8);
    assert_eq!(core.pending_reads_for(SessionKey::new(3)), 8);

    // Over-limit: 17th read denied with PendingReadsExceeded and state unchanged.
    let at_limit = core.clone();
    assert_eq!(
        core.step(read_input(4, 100, "text/plain".to_string())),
        Outcome::Denied {
            session: Some(SessionKey::new(4)),
            reason: DenyReason::PendingReadsExceeded,
        }
    );
    assert_eq!(core, at_limit);

    // Completing 1 read lowers count to 15 and allows 1 more read back to 16.
    assert_eq!(
        core.step(Input::CompleteRead {
            session: SessionKey::new(2),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core.pending_reads(), 15);
    assert!(matches!(
        core.step(read_input(4, 101, "text/plain".to_string())),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.pending_reads(), 16);

    // ProviderExit for session 3 frees its 8 slots cleanly.
    assert_eq!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(3),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(core.pending_reads(), 8);
    assert_eq!(core.pending_reads_for(SessionKey::new(3)), 0);
}

#[test]
fn rb05_provider_quota_accounting_and_refunds() {
    // Narrow provider quota (256 B) strictly below max_payload_bytes (4,096 B)
    // to verify QuotaExceeded independently from PayloadTooLarge.
    let limits = Limits {
        provider_quota_bytes: 256,
        ..Limits::DEFAULT
    };
    let mut core = Clipboard::new(Epoch::new(1), limits).unwrap();

    // At-limit (256 B) succeeds and charges session 1 exactly 256 B.
    let at_quota = vec![0x33_u8; 256];
    assert_eq!(
        core.step(set_input(1, 1, vec!["text/plain".to_string()], at_quota)),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 256,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 256,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 256);
    assert_eq!(core.total_quota_used(), 256);

    // Over-quota (257 B <= 4,096 B) denied with QuotaExceeded and state unchanged.
    let before_over = core.clone();
    assert_eq!(
        core.step(set_input(
            2,
            2,
            vec!["text/plain".to_string()],
            vec![0x44_u8; 257],
        )),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::QuotaExceeded,
        }
    );
    assert_eq!(core, before_over);

    // Over-payload-limit (4,097 B) still reports PayloadTooLarge before QuotaExceeded.
    assert_eq!(
        core.step(set_input(
            2,
            3,
            vec!["text/plain".to_string()],
            vec![0x44_u8; MAX_CLIPBOARD_BYTES + 1],
        )),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::PayloadTooLarge,
        }
    );
    assert_eq!(core, before_over);

    // Overwrite by session 2 (100 B) refunds session 1 (-256) and charges session 2 (+100).
    assert_eq!(
        core.step(set_input(
            2,
            4,
            vec!["text/plain".to_string()],
            vec![0x55_u8; 100],
        )),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -256,
            },
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: 100,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(2),
                charged_bytes: 100,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(1)), 0);
    assert_eq!(core.provider_quota_used(SessionKey::new(2)), 100);

    // ProviderRevoke refunds session 2 (-100) to 0.
    assert_eq!(
        core.step(Input::ProviderRevoke {
            session: SessionKey::new(2),
        }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: -100,
            },
            Output::Cleared {
                reason: ClearReason::ProviderRevoked,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(2)), 0);
    assert_eq!(core.total_quota_used(), 0);

    // ProviderExit refunds session 3 (-64) to 0 while keeping snapshot readable.
    assert!(matches!(
        core.step(set_input(
            3,
            5,
            vec!["text/plain".to_string()],
            vec![0x66_u8; 64],
        )),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.provider_quota_used(SessionKey::new(3)), 64);
    assert_eq!(
        core.step(Input::ProviderExit {
            session: SessionKey::new(3),
        }),
        Outcome::Accepted(vec![Output::QuotaDelta {
            session: SessionKey::new(3),
            delta_bytes: -64,
        }])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(3)), 0);
    assert_eq!(core.total_quota_used(), 0);

    // RestrictedModeChanged refunds session 4 (-80) to 0.
    assert!(matches!(
        core.step(set_input(
            4,
            6,
            vec!["text/plain".to_string()],
            vec![0x77_u8; 80],
        )),
        Outcome::Accepted(_)
    ));
    assert_eq!(core.provider_quota_used(SessionKey::new(4)), 80);
    assert_eq!(
        core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(4),
                delta_bytes: -80,
            },
            Output::Cleared {
                reason: ClearReason::RestrictedModeEntered,
            },
        ])
    );
    assert_eq!(core.provider_quota_used(SessionKey::new(4)), 0);
    assert_eq!(core.total_quota_used(), 0);

    // Default quota (4,096 B) acceptance and RestrictedModeChanged(false) exit refund.
    let mut default_core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    assert_eq!(
        default_core.step(set_input(
            1,
            1,
            vec!["text/plain".to_string()],
            vec![0x88_u8; MAX_CLIPBOARD_BYTES],
        )),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: 4_096,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(1),
                charged_bytes: 4_096,
            },
        ])
    );
    assert_eq!(default_core.provider_quota_used(SessionKey::new(1)), 4_096);
    assert_eq!(
        default_core.step(Input::RestrictedModeChanged { entered: true }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(1),
                delta_bytes: -4_096,
            },
            Output::Cleared {
                reason: ClearReason::RestrictedModeEntered,
            },
        ])
    );
    assert_eq!(
        default_core.step(set_input(
            2,
            2,
            vec!["text/plain".to_string()],
            vec![0x99_u8; 512],
        )),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: 512,
            },
            Output::SnapshotStored {
                version: SnapshotVersion::new(2),
                charged_bytes: 512,
            },
        ])
    );
    assert_eq!(
        default_core.step(Input::RestrictedModeChanged { entered: false }),
        Outcome::Accepted(vec![
            Output::QuotaDelta {
                session: SessionKey::new(2),
                delta_bytes: -512,
            },
            Output::Cleared {
                reason: ClearReason::RestrictedModeExited,
            },
        ])
    );
    assert_eq!(default_core.provider_quota_used(SessionKey::new(2)), 0);
    assert_eq!(default_core.total_quota_used(), 0);
}

#[test]
fn narrowed_limits_enforced_independently_of_protocol_ceilings() {
    let limits = Limits {
        max_payload_bytes: 10,
        max_types: 2,
        max_type_len: 12,
        max_pending_reads: 2,
        provider_quota_bytes: 10,
    };
    let mut core = Clipboard::new(Epoch::new(1), limits).unwrap();

    // Narrowed max_payload_bytes = 10: 10 B accepted, 11 B denied with PayloadTooLarge.
    let tag12 = "a".repeat(12);
    let tag13 = "a".repeat(13);
    assert!(matches!(
        core.step(set_input(
            1,
            1,
            vec![tag12.clone(), "t2".to_string()],
            vec![0x11; 10],
        )),
        Outcome::Accepted(_)
    ));
    let after_ok = core.clone();
    assert_eq!(
        core.step(set_input(1, 2, vec![tag12.clone()], vec![0x11; 11],)),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::PayloadTooLarge,
        }
    );
    assert_eq!(core, after_ok);

    // Narrowed max_types = 2: 3 distinct types denied with TooManyTypes.
    assert_eq!(
        core.step(set_input(
            1,
            3,
            vec!["t1".to_string(), "t2".to_string(), "t3".to_string()],
            vec![0x11; 4],
        )),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::TooManyTypes,
        }
    );
    assert_eq!(core, after_ok);

    // Narrowed max_type_len = 12: 13 B denied with TypeTagTooLong on both set and read.
    assert_eq!(
        core.step(set_input(1, 4, vec![tag13.clone()], vec![0x11; 4])),
        Outcome::Denied {
            session: Some(SessionKey::new(1)),
            reason: DenyReason::TypeTagTooLong,
        }
    );
    assert_eq!(core, after_ok);

    assert_eq!(
        core.step(read_input(2, 5, tag13)),
        Outcome::Denied {
            session: Some(SessionKey::new(2)),
            reason: DenyReason::TypeTagTooLong,
        }
    );
    assert_eq!(core, after_ok);

    // Narrowed max_pending_reads = 2: 2 reads succeed, 3rd denied with PendingReadsExceeded.
    assert!(matches!(
        core.step(read_input(2, 6, tag12.clone())),
        Outcome::Accepted(_)
    ));
    assert!(matches!(
        core.step(read_input(3, 7, "t2".to_string())),
        Outcome::Accepted(_)
    ));
    let at_pending_cap = core.clone();
    assert_eq!(
        core.step(read_input(4, 8, tag12)),
        Outcome::Denied {
            session: Some(SessionKey::new(4)),
            reason: DenyReason::PendingReadsExceeded,
        }
    );
    assert_eq!(core, at_pending_cap);
}
