//! Building a focus core: its epoch, starting generation, reserved key
//! table and limits, and the arguments it refuses.

mod support;

use kosmo_focus::{ConfigError, Focus, Limits, ReservedKey, ReservedKind};
use kosmo_types::{Epoch, FocusGen, HidUsage};
use support::{Checked, EPOCH, K0, LIMITS, RESERVED, STOP, SYSTEM, build, core, core_at, pressed};

/// The problem that [`Focus::new`] reports for these arguments, at
/// generation 0, or `None` when it builds a core.
fn refusal(epoch: Epoch, reserved: &[ReservedKey], limits: Limits) -> Option<ConfigError> {
    Focus::new(epoch, FocusGen::new(0), reserved, limits).err()
}

#[test]
fn a_new_core_has_no_holder_no_foreground_no_session_and_its_start_generation() -> Checked {
    for start in [0, 7, u64::MAX - 2, u64::MAX] {
        let focus = core_at(start)?;
        assert_eq!(focus.holder(), None);
        assert_eq!(focus.holder_session(), None);
        assert_eq!(focus.foreground(), None);
        assert_eq!(focus.generation(), FocusGen::new(start));
        assert_eq!(focus.stamp().generation, FocusGen::new(start));
        assert_eq!(pressed(&focus), []);
        assert_eq!(focus.views().count(), 0);
        assert_eq!(focus.sessions().count(), 0);
    }
    Ok(())
}

#[test]
fn a_new_core_keeps_its_epoch_reserved_key_table_and_limits() -> Checked {
    // The table is given out of order and comes back in order of usage.
    let reserved = [RESERVED[1], RESERVED[0]];
    let focus = build(Epoch::new(9), 0, &reserved, LIMITS)?;
    assert_eq!(focus.epoch(), Epoch::new(9));
    assert_eq!(focus.stamp().epoch, Epoch::new(9));
    assert_eq!(focus.limits(), LIMITS);
    assert_eq!(focus.reserved_keys().collect::<Vec<_>>(), RESERVED);
    assert_eq!(focus.reserved(STOP), Some(ReservedKind::Stop));
    assert_eq!(focus.reserved(SYSTEM), Some(ReservedKind::System));
    assert_eq!(focus.reserved(K0), None);
    assert_eq!(core()?.epoch(), EPOCH);
    Ok(())
}

#[test]
fn an_epoch_of_zero_is_refused() {
    assert_eq!(
        refusal(Epoch::new(0), &RESERVED, LIMITS),
        Some(ConfigError::ZeroEpoch)
    );
    // Before any other problem of the arguments.
    let zero = Limits {
        sessions: 0,
        views: 0,
        pressed_keys: 0,
    };
    let twice = [RESERVED[0], RESERVED[0]];
    assert_eq!(
        refusal(Epoch::new(0), &twice, zero),
        Some(ConfigError::ZeroEpoch)
    );
}

#[test]
fn a_usage_listed_twice_in_the_reserved_key_table_is_refused() {
    let other = HidUsage::new(0x07, 0x43);
    let tables = [
        vec![RESERVED[0], RESERVED[0]],
        // The same usage as a stop key and as a system key.
        vec![
            RESERVED[0],
            ReservedKey {
                usage: STOP,
                kind: ReservedKind::System,
            },
        ],
        // The first usage that comes back is the one reported.
        vec![
            RESERVED[0],
            RESERVED[1],
            ReservedKey {
                usage: other,
                kind: ReservedKind::System,
            },
            RESERVED[1],
            RESERVED[0],
        ],
    ];
    for (table, usage) in tables.iter().zip([STOP, STOP, SYSTEM]) {
        assert_eq!(
            refusal(EPOCH, table, LIMITS),
            Some(ConfigError::DuplicateReservedKey(usage)),
            "{table:?}"
        );
    }
    // Duplicate reserved keys are checked before zero limits.
    let zero = Limits {
        sessions: 0,
        views: 0,
        pressed_keys: 0,
    };
    let twice = [RESERVED[0], RESERVED[0]];
    assert_eq!(
        refusal(EPOCH, &twice, zero),
        Some(ConfigError::DuplicateReservedKey(STOP))
    );
}

#[test]
fn a_limit_of_zero_is_refused() {
    for limits in [
        Limits {
            sessions: 0,
            ..LIMITS
        },
        Limits { views: 0, ..LIMITS },
        Limits {
            pressed_keys: 0,
            ..LIMITS
        },
    ] {
        assert_eq!(
            refusal(EPOCH, &RESERVED, limits),
            Some(ConfigError::ZeroLimit),
            "{limits:?}"
        );
    }
}

#[test]
fn a_core_without_reserved_keys_and_with_limits_of_one_is_built() -> Checked {
    let limits = Limits {
        sessions: 1,
        views: 1,
        pressed_keys: 1,
    };
    let focus = build(EPOCH, 0, &[], limits)?;
    assert_eq!(focus.reserved_keys().count(), 0);
    assert_eq!(focus.limits(), limits);
    Ok(())
}
