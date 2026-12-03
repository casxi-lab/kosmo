//! The reserved key table: device records are looked up in it before the
//! key map engine; the records of reserved keys never reach a client,
//! never enter the pressed keys and never change the generation; records
//! that miss it are for the engine; and no input changes it.

mod support;

use kosmo_focus::{DropReason, Input, Limits, Outcome, Output, ReservedKey, ReservedKind};
use kosmo_types::{HidUsage, InputRecord, KeyAction, KeyState, MonoTime, RecordBody};
use support::{
    Checked, EPOCH, K0, K1, LIMITS, RESERVED, STOP, SYSTEM, accept_all, accepted, build, close,
    destroy, focus_none, focus_on, focused, foreground, is_for_a_view, key, press, pressed, record,
    register_session, register_view, release, request, stop_of,
};

#[test]
fn a_system_key_gives_only_global_key_reports_and_cannot_be_grabbed() -> Checked {
    // The table holds the stop key and the system key; view 1 holds focus
    // and has pressed K0.
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    let before = focus.clone();
    let press_outputs = accepted(focus.step(record(SYSTEM, KeyState::Press)))?;
    let release_outputs = accepted(focus.step(record(SYSTEM, KeyState::Release)))?;
    assert_eq!(
        press_outputs,
        [Output::GlobalKey {
            usage: SYSTEM,
            state: KeyState::Press,
        }]
    );
    assert_eq!(
        release_outputs,
        [Output::GlobalKey {
            usage: SYSTEM,
            state: KeyState::Release,
        }]
    );
    assert_eq!(pressed(&focus), [K0]);
    assert_eq!(focus, before);
    // A key event on the system key's usage is not delivered either.
    for action in [KeyAction::Press, KeyAction::Release, KeyAction::Repeat] {
        assert_eq!(
            focus.step(key(SYSTEM, action)),
            Outcome::Dropped(DropReason::Reserved)
        );
    }
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn no_input_changes_the_reserved_key_table() -> Checked {
    // Every kind of input, accepted or not, by a session whose view holds
    // focus and is in the foreground.
    let mut focus = focused()?;
    let inputs = [
        register_session(3),
        register_view(3, 3),
        focus_on(3),
        request(3, 1, 2),
        foreground(3),
        press(STOP),
        press(SYSTEM),
        press(K0),
        key(K0, KeyAction::Repeat),
        record(STOP, KeyState::Press),
        record(SYSTEM, KeyState::Release),
        record(K1, KeyState::Press),
        release(K0),
        destroy(1),
        close(2),
        focus_none(),
    ];
    for input in inputs {
        let _ = focus.step(input);
        assert_eq!(
            focus.reserved_keys().collect::<Vec<_>>(),
            RESERVED,
            "{input:?}"
        );
    }
    assert_eq!(focus.reserved(STOP), Some(ReservedKind::Stop));
    assert_eq!(focus.reserved(SYSTEM), Some(ReservedKind::System));
    assert_eq!(focus.reserved(K0), None);
    Ok(())
}

#[test]
fn records_that_miss_the_table_are_for_the_key_map_engine() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    let before = focus.clone();
    let time = MonoTime::from_nanos(5);
    let records = [
        record(K0, KeyState::Press),
        record(K0, KeyState::Release),
        record(K1, KeyState::Press),
        record(HidUsage::new(0x0c, 0x45), KeyState::Press),
        Input::Record(InputRecord {
            time,
            body: RecordBody::PacketEnd,
        }),
        Input::Record(InputRecord {
            time,
            body: RecordBody::Dropped,
        }),
    ];
    for input in records {
        assert_eq!(
            focus.step(input),
            Outcome::Accepted(vec![Output::NotReserved]),
            "{input:?}"
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn records_of_reserved_keys_never_change_the_core() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0), press(K1)])?;
    let before = focus.clone();
    for usage in [STOP, SYSTEM] {
        for state in [KeyState::Press, KeyState::Release] {
            let outputs = accepted(focus.step(record(usage, state)))?;
            assert!(!outputs.iter().any(is_for_a_view), "{outputs:?}");
            assert_eq!(focus, before);
        }
    }
    Ok(())
}

#[test]
fn records_with_no_holder_give_the_same_outputs() -> Checked {
    // The table is looked up whoever holds focus.
    let mut focus = focused()?;
    accept_all(&mut focus, [focus_none()])?;
    assert_eq!(focus.holder(), None);
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![stop_of(1)])
    );
    assert_eq!(
        focus.step(record(SYSTEM, KeyState::Press)),
        Outcome::Accepted(vec![Output::GlobalKey {
            usage: SYSTEM,
            state: KeyState::Press,
        }])
    );
    Ok(())
}

#[test]
fn every_stop_key_of_the_table_gives_a_stop_decision() -> Checked {
    let second = HidUsage::new(0x0c, 0xb7);
    let reserved = [
        ReservedKey {
            usage: STOP,
            kind: ReservedKind::Stop,
        },
        ReservedKey {
            usage: second,
            kind: ReservedKind::Stop,
        },
    ];
    let mut focus = build(EPOCH, 0, &reserved, LIMITS)?;
    accept_all(&mut focus, [register_session(1), foreground(1)])?;
    for usage in [STOP, second] {
        assert_eq!(
            focus.step(record(usage, KeyState::Press)),
            Outcome::Accepted(vec![stop_of(1)])
        );
        assert_eq!(
            focus.step(record(usage, KeyState::Release)),
            Outcome::Accepted(vec![])
        );
    }
    Ok(())
}

#[test]
fn without_reserved_keys_every_record_is_for_the_key_map_engine() -> Checked {
    let limits = Limits {
        sessions: 1,
        views: 1,
        pressed_keys: 1,
    };
    let mut focus = build(EPOCH, 0, &[], limits)?;
    accept_all(&mut focus, [register_session(1), foreground(1)])?;
    assert_eq!(focus.reserved_keys().count(), 0);
    for usage in [STOP, SYSTEM, K0] {
        assert_eq!(
            focus.step(record(usage, KeyState::Press)),
            Outcome::Accepted(vec![Output::NotReserved])
        );
    }
    Ok(())
}
