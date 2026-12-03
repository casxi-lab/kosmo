//! Delivered key events: they go only to the holder of focus with the
//! current stamp, and are dropped when no view holds focus, when their
//! usage is reserved, when they press a key twice and when they release,
//! repeat or long-press a key that the holder has not pressed.

mod support;

use kosmo_focus::{DropReason, Limits, Outcome, Output, Rejection};
use kosmo_types::{HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey};
use support::{
    Checked, EPOCH, K0, K1, K2, K3, LIMITS, RESERVED, STOP, SYSTEM, accept_all, build, delivered,
    focus_none, focus_on, focused, key, press, pressed, register_session, register_view, release,
    stamp, two_sessions, view,
};

#[test]
fn a_press_goes_to_the_holder_with_the_current_stamp_and_is_pressed() -> Checked {
    let mut focus = focused()?;
    assert_eq!(
        focus.step(press(K0)),
        Outcome::Accepted(vec![delivered(1, 1, K0, KeyAction::Press)])
    );
    assert_eq!(pressed(&focus), [K0]);
    assert!(focus.is_pressed(K0));
    assert!(!focus.is_pressed(K1));
    Ok(())
}

#[test]
fn repeats_long_presses_and_the_release_of_a_pressed_key_go_to_the_holder() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0), press(K1)])?;
    for action in [KeyAction::Repeat, KeyAction::LongPress] {
        assert_eq!(
            focus.step(key(K0, action)),
            Outcome::Accepted(vec![delivered(1, 1, K0, action)])
        );
        assert_eq!(pressed(&focus), [K0, K1]);
    }
    assert_eq!(
        focus.step(release(K0)),
        Outcome::Accepted(vec![delivered(1, 1, K0, KeyAction::Release)])
    );
    assert_eq!(pressed(&focus), [K1]);
    Ok(())
}

#[test]
fn key_events_with_no_holder_are_dropped() -> Checked {
    let mut focus = two_sessions()?;
    let before = focus.clone();
    for action in [
        KeyAction::Press,
        KeyAction::Release,
        KeyAction::Repeat,
        KeyAction::LongPress,
    ] {
        assert_eq!(
            focus.step(key(K0, action)),
            Outcome::Dropped(DropReason::NoHolder)
        );
        assert_eq!(focus, before);
    }
    // Also after focus has gone to no view.
    let mut focus = focused()?;
    accept_all(&mut focus, [focus_none()])?;
    assert_eq!(
        focus.step(press(K0)),
        Outcome::Dropped(DropReason::NoHolder)
    );
    Ok(())
}

#[test]
fn a_press_of_a_key_that_is_pressed_already_is_dropped() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    let before = focus.clone();
    assert_eq!(
        focus.step(press(K0)),
        Outcome::Dropped(DropReason::AlreadyPressed)
    );
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn releases_repeats_and_long_presses_of_keys_not_pressed_are_dropped() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K1)])?;
    let before = focus.clone();
    for action in [KeyAction::Release, KeyAction::Repeat, KeyAction::LongPress] {
        assert_eq!(
            focus.step(key(K0, action)),
            Outcome::Dropped(DropReason::NotPressed),
            "{action:?}"
        );
        assert_eq!(focus, before);
    }
    // A key released once is no longer pressed.
    accept_all(&mut focus, [release(K1)])?;
    assert_eq!(
        focus.step(release(K1)),
        Outcome::Dropped(DropReason::NotPressed)
    );
    Ok(())
}

#[test]
fn key_events_of_reserved_usages_are_dropped_whatever_the_holder() -> Checked {
    let mut holder = focused()?;
    let mut nobody = two_sessions()?;
    for focus in [&mut holder, &mut nobody] {
        let before = focus.clone();
        for usage in [STOP, SYSTEM] {
            for action in [
                KeyAction::Press,
                KeyAction::Release,
                KeyAction::Repeat,
                KeyAction::LongPress,
            ] {
                assert_eq!(
                    focus.step(key(usage, action)),
                    Outcome::Dropped(DropReason::Reserved)
                );
                assert_eq!(*focus, before);
            }
        }
    }
    Ok(())
}

#[test]
fn a_press_beyond_the_limit_of_pressed_keys_is_rejected() -> Checked {
    let limits = Limits {
        pressed_keys: 2,
        ..LIMITS
    };
    let mut focus = build(EPOCH, 0, &RESERVED, limits)?;
    accept_all(
        &mut focus,
        [
            register_session(1),
            register_view(1, 1),
            focus_on(1),
            press(K0),
            press(K1),
        ],
    )?;
    let before = focus.clone();
    assert_eq!(
        focus.step(press(K2)),
        Outcome::Rejected(Rejection::PressedKeysFull)
    );
    assert_eq!(focus, before);
    // A press of a key pressed already is dropped first.
    assert_eq!(
        focus.step(press(K1)),
        Outcome::Dropped(DropReason::AlreadyPressed)
    );
    // Repeats and releases of the pressed keys still go to the holder.
    assert_eq!(
        focus.step(key(K1, KeyAction::Repeat)),
        Outcome::Accepted(vec![delivered(1, 1, K1, KeyAction::Repeat)])
    );
    accept_all(&mut focus, [release(K0)])?;
    assert_eq!(
        focus.step(press(K2)),
        Outcome::Accepted(vec![delivered(1, 1, K2, KeyAction::Press)])
    );
    Ok(())
}

#[test]
fn a_delivered_key_event_is_passed_on_unchanged() -> Checked {
    let mut focus = focused()?;
    let usage = HidUsage::new(0x07, 0x50);
    let press = KeyEvent {
        usage,
        meaning: KeyMeaning::Named(NamedKey::LEFT),
        mods: ModSet::from_bits(0x0102),
        action: KeyAction::Press,
        time: MonoTime::from_nanos(123),
        synthetic: false,
    };
    // A release that the key map engine synthesized itself, after a loss.
    let release = KeyEvent {
        action: KeyAction::Release,
        time: MonoTime::from_nanos(456),
        synthetic: true,
        ..press
    };
    for event in [press, release] {
        assert_eq!(
            focus.step(kosmo_focus::Input::Key(event)),
            Outcome::Accepted(vec![Output::Key {
                view: view(1),
                stamp: stamp(1),
                event,
            }])
        );
    }
    Ok(())
}

#[test]
fn every_delivered_key_event_carries_the_stamp_of_the_moment() -> Checked {
    let mut focus = focused()?;
    let mut outputs = Vec::new();
    for input in [press(K3), focus_on(2), press(K0), release(K0), focus_none()] {
        if let Outcome::Accepted(list) = focus.step(input) {
            outputs.extend(list);
        }
    }
    let keys: Vec<(u64, u64)> = outputs
        .iter()
        .filter_map(|output| match output {
            Output::Key { view, stamp, .. } => Some((view.get(), stamp.generation.get())),
            _ => None,
        })
        .collect();
    assert_eq!(keys, [(1, 1), (2, 2), (2, 2)]);
    assert!(outputs.iter().all(|output| match output {
        Output::Key { stamp, .. }
        | Output::SyntheticRelease { stamp, .. }
        | Output::Leave { stamp, .. }
        | Output::Enter { stamp, .. } => stamp.epoch == EPOCH,
        _ => true,
    }));
    Ok(())
}
