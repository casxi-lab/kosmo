//! Construction, configuration validation and type-tag parsing tests for
//! `kosmo-clipboard`.

use kosmo_clipboard::{
    Clipboard, ConfigError, DEFAULT_MAX_PENDING_READS, DEFAULT_PROVIDER_QUOTA_BYTES, Limits,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, SessionKey, SnapshotVersion,
    TypeTag, TypeTagError,
};
use kosmo_types::Epoch;

#[test]
fn default_and_narrowed_limits_construct_empty_core() {
    let default_core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
    assert_eq!(default_core.epoch(), Epoch::new(1));
    assert_eq!(default_core.limits(), Limits::DEFAULT);
    assert_eq!(default_core.version(), SnapshotVersion::new(0));
    assert!(!default_core.is_restricted());
    assert!(!default_core.has_snapshot());
    assert!(default_core.snapshot_meta().is_none());
    assert_eq!(default_core.provider_quota_used(SessionKey::new(1)), 0);
    assert_eq!(default_core.total_quota_used(), 0);
    assert_eq!(default_core.pending_reads(), 0);
    assert_eq!(default_core.pending_reads_for(SessionKey::new(1)), 0);
    assert_eq!(default_core.pending_read_sessions().count(), 0);

    assert_eq!(MAX_CLIPBOARD_BYTES, 4_096);
    assert_eq!(MAX_CLIPBOARD_TYPES, 8);
    assert_eq!(MAX_CLIPBOARD_TYPE_LEN, 64);
    assert_eq!(DEFAULT_MAX_PENDING_READS, 16);
    assert_eq!(DEFAULT_PROVIDER_QUOTA_BYTES, 4_096);

    let narrow = Limits {
        max_payload_bytes: 1,
        max_types: 1,
        max_type_len: 1,
        max_pending_reads: 1,
        provider_quota_bytes: 1,
    };
    let narrow_core =
        Clipboard::with_initial_version(Epoch::new(7), SnapshotVersion::new(42), narrow).unwrap();
    assert_eq!(narrow_core.epoch(), Epoch::new(7));
    assert_eq!(narrow_core.limits(), narrow);
    assert_eq!(narrow_core.version(), SnapshotVersion::new(42));
    assert!(!narrow_core.has_snapshot());
}

#[test]
fn constructor_rejects_zero_epoch() {
    assert_eq!(
        Clipboard::new(Epoch::new(0), Limits::DEFAULT),
        Err(ConfigError::ZeroEpoch)
    );
    assert_eq!(
        Clipboard::with_initial_version(Epoch::new(0), SnapshotVersion::new(1), Limits::DEFAULT),
        Err(ConfigError::ZeroEpoch)
    );
}

#[test]
fn constructor_rejects_zero_bounds_for_every_limit_field() {
    let cases = [
        Limits {
            max_payload_bytes: 0,
            ..Limits::DEFAULT
        },
        Limits {
            max_types: 0,
            ..Limits::DEFAULT
        },
        Limits {
            max_type_len: 0,
            ..Limits::DEFAULT
        },
        Limits {
            max_pending_reads: 0,
            ..Limits::DEFAULT
        },
        Limits {
            provider_quota_bytes: 0,
            ..Limits::DEFAULT
        },
    ];
    for limits in cases {
        assert_eq!(
            Clipboard::new(Epoch::new(1), limits),
            Err(ConfigError::ZeroLimit),
            "expected ZeroLimit for {limits:?}"
        );
    }
}

#[test]
fn constructor_rejects_limits_exceeding_protocol_ceilings() {
    assert_eq!(
        Clipboard::new(
            Epoch::new(1),
            Limits {
                max_payload_bytes: MAX_CLIPBOARD_BYTES + 1,
                ..Limits::DEFAULT
            }
        ),
        Err(ConfigError::PayloadLimitExceedsCeiling)
    );
    assert_eq!(
        Clipboard::new(
            Epoch::new(1),
            Limits {
                max_types: MAX_CLIPBOARD_TYPES + 1,
                ..Limits::DEFAULT
            }
        ),
        Err(ConfigError::TypeCountExceedsCeiling)
    );
    assert_eq!(
        Clipboard::new(
            Epoch::new(1),
            Limits {
                max_type_len: MAX_CLIPBOARD_TYPE_LEN + 1,
                ..Limits::DEFAULT
            }
        ),
        Err(ConfigError::TypeLenExceedsCeiling)
    );
    assert_eq!(
        Clipboard::new(
            Epoch::new(1),
            Limits {
                provider_quota_bytes: MAX_CLIPBOARD_BYTES + 1,
                ..Limits::DEFAULT
            }
        ),
        Err(ConfigError::QuotaExceedsCeiling)
    );
}

#[test]
fn type_tag_parse_accepts_valid_ascii_and_rejects_invalid_or_overlong() {
    let at_limit = "a".repeat(MAX_CLIPBOARD_TYPE_LEN);
    let parsed = TypeTag::parse(&at_limit).unwrap();
    assert_eq!(parsed.as_str(), at_limit);
    assert_eq!(parsed.as_ref(), at_limit.as_str());

    let mime = TypeTag::parse("text/plain;charset=utf-8").unwrap();
    assert_eq!(mime.as_str(), "text/plain;charset=utf-8");

    // Exact printable non-whitespace ASCII endpoints (0x21 '!' and 0x7E '~') are valid.
    let endpoints = TypeTag::parse("!~").unwrap();
    assert_eq!(endpoints.as_str(), "!~");

    // Comparison is byte-exact and case-sensitive.
    assert_ne!(
        TypeTag::parse("text/plain").unwrap(),
        TypeTag::parse("TEXT/PLAIN").unwrap()
    );

    // 33 multi-byte UTF-8 characters = 66 bytes (> 64 B ceiling): byte length checked first.
    let multibyte_over_bytes = "é".repeat(33);
    assert!(multibyte_over_bytes.chars().count() <= MAX_CLIPBOARD_TYPE_LEN);
    assert!(multibyte_over_bytes.len() > MAX_CLIPBOARD_TYPE_LEN);
    assert_eq!(
        TypeTag::parse(&multibyte_over_bytes),
        Err(TypeTagError::TooLong)
    );

    let over_limit = "a".repeat(MAX_CLIPBOARD_TYPE_LEN + 1);
    assert_eq!(TypeTag::parse(&over_limit), Err(TypeTagError::TooLong));

    let over_limit_with_space = format!(" {}", "a".repeat(MAX_CLIPBOARD_TYPE_LEN));
    assert_eq!(
        TypeTag::parse(&over_limit_with_space),
        Err(TypeTagError::TooLong)
    );

    for bad in [
        "",
        "text/plain; charset=utf-8",
        "text/plain\t",
        "text/plain\n",
        "text/plain\r",
        "text/plain\0",
        "text/\x7fplain",
        "text/\x1fplain",
        "text/plain-é",
    ] {
        assert_eq!(
            TypeTag::parse(bad),
            Err(TypeTagError::Invalid),
            "expected Invalid for {bad:?}"
        );
    }
}
