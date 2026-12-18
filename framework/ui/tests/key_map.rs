//! The bindings of the minimal key map, reached after the tables of the
//! focus chain have no match.

mod support;

use std::collections::BTreeSet;

use kosmo_types::{KeyAction, KeyMeaning, NamedKey};
use kosmo_ui::{
    Binding, CANCEL_JOB, CommandId, Conflict, DEVICE_FOCUS_NAV_BINDINGS, DEVICE_KEY_MAP,
    DEVICE_TEXT_EDIT_BINDINGS, DISMISS_OVERLAY, EVALUATE_SELECTION, FOCUS_DOWN, FOCUS_LEFT,
    FOCUS_NAV_BINDINGS, FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT, FOCUS_UP, HOST_KEY_MAP,
    HOST_TEXT_EDIT_BINDINGS, INSERT_TEXT, KeyMapProfile, MENU_ACTIVATE, MENU_CLOSE_SUBMENU,
    MENU_NAV_BINDINGS, MENU_NEXT, MENU_OPEN_SUBMENU, MENU_PREV, MINIMAL_KEY_MAP, MOVE_LEFT,
    MOVE_RIGHT, Mods, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OVERLAY_BINDINGS,
    PALETTE_NAV_BINDINGS, REDO, SCROLL_BINDINGS, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP,
    SCROLL_UP, Trigger, UNDO, check_table, resolve, shortcut_for_profile,
};
use support::{ALL, Calc, Driver, Shape, UNRELATED, focus_in, key, key_on, stamp};

/// A calculator whose focused control has a binding table that matches no
/// test key and handles nothing, and whose application handles every
/// command of the minimal key map. Its first round has run with focus.
fn calculator() -> Driver {
    let mut calc = Calc::new(Shape::Line);
    calc.parts[3].bindings = UNRELATED;
    calc.handles = ALL.to_vec();
    let mut driver = Driver::new(calc);
    driver.events(vec![focus_in(stamp(1, 1))]);
    driver
}

/// The outcomes of a key of `meaning` with the modifiers `mods`, pressed and
/// then with `then`.
fn outcomes(meaning: KeyMeaning, mods: u16, then: KeyAction) -> Vec<String> {
    let mut driver = calculator();
    let mut found = Vec::new();
    for action in [KeyAction::Press, then] {
        let output = driver.events(vec![key_on(stamp(1, 1), key(meaning, action, mods))]);
        found.extend(Driver::outcomes(&output));
    }
    found
}

fn named(key: NamedKey) -> KeyMeaning {
    KeyMeaning::Named(key)
}

#[test]
fn left_moves_left_on_press_and_repeat() {
    assert_eq!(
        outcomes(named(NamedKey::LEFT), 0, KeyAction::Repeat),
        [
            "handled kosmo.MoveLeft by app",
            "handled kosmo.MoveLeft by app"
        ]
    );
}

#[test]
fn right_moves_right_on_press_and_repeat() {
    assert_eq!(
        outcomes(named(NamedKey::RIGHT), 0, KeyAction::Repeat),
        [
            "handled kosmo.MoveRight by app",
            "handled kosmo.MoveRight by app"
        ]
    );
}

#[test]
fn delete_deletes_backwards_on_press_and_repeat() {
    assert_eq!(
        outcomes(named(NamedKey::DELETE), 0, KeyAction::Repeat),
        [
            "handled kosmo.DeleteBackward by app",
            "handled kosmo.DeleteBackward by app"
        ]
    );
}

#[test]
fn execute_evaluates_the_selection_on_press_only() {
    assert_eq!(
        outcomes(named(NamedKey::EXECUTE), 0, KeyAction::Repeat),
        ["handled kosmo.EvaluateSelection by app", "unhandled"]
    );
}

#[test]
fn cancel_cancels_the_job_on_press_only() {
    assert_eq!(
        outcomes(named(NamedKey::CANCEL), 0, KeyAction::Repeat),
        ["handled kosmo.CancelJob by app", "unhandled"]
    );
}

#[test]
fn a_character_inserts_itself_whatever_its_shift_and_not_on_release() {
    // 0x02 is the left Shift key.
    assert_eq!(
        outcomes(KeyMeaning::Char('@'), 0x02, KeyAction::Release),
        ["handled kosmo.InsertText '@' by app", "unhandled"]
    );
}

#[test]
fn long_press_and_synthetic_releases_are_unhandled() {
    let mut driver = calculator();
    let left = named(NamedKey::LEFT);
    let mut release = key(left, KeyAction::Release, 0);
    release.synthetic = true;
    let output = driver.events(vec![
        key_on(stamp(1, 1), key(left, KeyAction::LongPress, 0)),
        key_on(stamp(1, 1), release),
    ]);
    assert_eq!(Driver::outcomes(&output), ["unhandled", "unhandled"]);
    assert!(output.record.lines()[2].contains(" release synthetic "));
    assert!(driver.app.log.is_empty());
}

#[test]
fn ctrl_z_triggers_undo_and_ctrl_y_or_ctrl_shift_z_triggers_redo_on_press_only() {
    // 0x01 is left Ctrl; 0x03 is left Ctrl + left Shift.
    assert_eq!(
        outcomes(KeyMeaning::Char('z'), 0x01, KeyAction::Repeat),
        ["handled kosmo.Undo by app", "unhandled"]
    );
    assert_eq!(
        outcomes(KeyMeaning::Char('y'), 0x01, KeyAction::Repeat),
        ["handled kosmo.Redo by app", "unhandled"]
    );
    assert_eq!(
        outcomes(KeyMeaning::Char('Z'), 0x03, KeyAction::Repeat),
        ["handled kosmo.Redo by app", "unhandled"]
    );
}

#[test]
fn the_minimal_key_map_has_nine_bindings_without_conflict() {
    assert_eq!(MINIMAL_KEY_MAP.len(), 9);
    assert_eq!(FOCUS_NAV_BINDINGS.len(), 6);
    assert_eq!(DEVICE_FOCUS_NAV_BINDINGS.len(), 6);
    assert_eq!(OVERLAY_BINDINGS.len(), 1);
    assert_eq!(SCROLL_BINDINGS.len(), 4);
    assert_eq!(MENU_NAV_BINDINGS.len(), 6);
    assert_eq!(PALETTE_NAV_BINDINGS.len(), 4);
    assert_eq!(check_table(MINIMAL_KEY_MAP), Ok(()));
    assert_eq!(check_table(FOCUS_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(DEVICE_FOCUS_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(OVERLAY_BINDINGS), Ok(()));
    assert_eq!(check_table(SCROLL_BINDINGS), Ok(()));
    assert_eq!(check_table(MENU_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(PALETTE_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(UNRELATED), Ok(()));
}

#[test]
fn host_and_device_key_maps_share_exact_command_set_without_conflict() {
    assert_eq!(check_table(HOST_KEY_MAP), Ok(()));
    assert_eq!(check_table(DEVICE_KEY_MAP), Ok(()));

    let host_cmds: BTreeSet<CommandId> = HOST_KEY_MAP.iter().map(|b| b.command).collect();
    let device_cmds: BTreeSet<CommandId> = DEVICE_KEY_MAP.iter().map(|b| b.command).collect();
    assert_eq!(host_cmds, device_cmds);
    for cmd in [
        EVALUATE_SELECTION,
        CANCEL_JOB,
        UNDO,
        REDO,
        SCROLL_UP,
        SCROLL_DOWN,
        SCROLL_PAGE_UP,
        SCROLL_PAGE_DOWN,
        OPEN_CONTEXT_MENU,
        OPEN_COMMAND_PALETTE,
        INSERT_TEXT,
    ] {
        assert!(host_cmds.contains(&cmd), "missing {cmd}");
    }

    let focus_cmds: BTreeSet<CommandId> = [
        FOCUS_NEXT,
        FOCUS_PREV,
        FOCUS_UP,
        FOCUS_DOWN,
        FOCUS_LEFT,
        FOCUS_RIGHT,
    ]
    .into_iter()
    .collect();
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let expected: Vec<Binding> = profile
            .bindings()
            .iter()
            .copied()
            .filter(|b| focus_cmds.contains(&b.command))
            .collect();
        assert_eq!(
            profile.focus_nav_bindings(),
            expected.as_slice(),
            "focus_nav_bindings mismatch for {profile:?}"
        );
    }

    for (cmd, host_sc, dev_sc) in [
        (UNDO, "Ctrl+Z", "Alt+Z"),
        (REDO, "Ctrl+Y", "Alt+Y"),
        (OPEN_CONTEXT_MENU, "Ctrl+M", "Alt+M"),
        (OPEN_COMMAND_PALETTE, "Ctrl+P", "Alt+P"),
    ] {
        assert_eq!(
            shortcut_for_profile(cmd, KeyMapProfile::Host, &[]).as_deref(),
            Some(host_sc)
        );
        assert_eq!(
            shortcut_for_profile(cmd, KeyMapProfile::Device, &[]).as_deref(),
            Some(dev_sc)
        );
    }

    let shift_up = key(named(NamedKey::UP), KeyAction::Press, 0x02);
    let shift_down = key(named(NamedKey::DOWN), KeyAction::Press, 0x02);
    let page_up = key(named(NamedKey::PAGE_UP), KeyAction::Press, 0x00);
    let page_down = key(named(NamedKey::PAGE_DOWN), KeyAction::Press, 0x00);
    assert_eq!(
        resolve(&shift_up, [DEVICE_KEY_MAP]).map(|c| c.id),
        Some(SCROLL_PAGE_UP)
    );
    assert_eq!(
        resolve(&shift_down, [DEVICE_KEY_MAP]).map(|c| c.id),
        Some(SCROLL_PAGE_DOWN)
    );
    assert_eq!(
        resolve(&page_up, [DEVICE_KEY_MAP]).map(|c| c.id),
        Some(SCROLL_PAGE_UP)
    );
    assert_eq!(
        resolve(&page_down, [DEVICE_KEY_MAP]).map(|c| c.id),
        Some(SCROLL_PAGE_DOWN)
    );
    assert_eq!(resolve(&shift_up, [HOST_KEY_MAP]), None);
    assert_eq!(resolve(&shift_down, [HOST_KEY_MAP]), None);

    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let outer = profile.bindings();
        for (nk, expected) in [
            (NamedKey::UP, MENU_PREV),
            (NamedKey::DOWN, MENU_NEXT),
            (NamedKey::RIGHT, MENU_OPEN_SUBMENU),
            (NamedKey::LEFT, MENU_CLOSE_SUBMENU),
            (NamedKey::EXECUTE, MENU_ACTIVATE),
            (NamedKey::CANCEL, DISMISS_OVERLAY),
        ] {
            let ev = key(named(nk), KeyAction::Press, 0);
            assert_eq!(
                resolve(&ev, [MENU_NAV_BINDINGS, outer]).map(|c| c.id),
                Some(expected)
            );
        }
    }
}

#[test]
fn static_conflict_check_rejects_overlapping_bindings() {
    let a = Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::NONE,
        command: SCROLL_UP,
    };
    let b = Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::NONE,
        command: MENU_PREV,
    };
    assert_eq!(
        check_table(&[a, b]),
        Err(Conflict {
            first: a,
            second: b
        })
    );

    let c = Binding {
        trigger: Trigger::Char('a'),
        mods: Mods::NONE,
        command: OPEN_CONTEXT_MENU,
    };
    let d = Binding {
        trigger: Trigger::AnyChar,
        mods: Mods::NONE,
        command: INSERT_TEXT,
    };
    assert_eq!(
        check_table(&[c, d]),
        Err(Conflict {
            first: c,
            second: d
        })
    );
}

#[test]
fn runtime_dispatches_device_profile_chords_and_scroll_keys() {
    let mut calc = Calc::new(Shape::Line);
    calc.parts[3].bindings = UNRELATED;
    calc.handles = vec![UNDO, REDO, OPEN_CONTEXT_MENU, SCROLL_UP, SCROLL_PAGE_UP];
    let mut driver = Driver::new(calc);
    driver.runtime.set_keymap_profile(KeyMapProfile::Device);
    assert_eq!(driver.runtime.keymap_profile(), KeyMapProfile::Device);
    driver.events(vec![focus_in(stamp(1, 1))]);

    let out = driver.events(vec![
        key_on(
            stamp(1, 1),
            key(KeyMeaning::Char('z'), KeyAction::Press, 0x04),
        ),
        key_on(
            stamp(1, 1),
            key(KeyMeaning::Char('m'), KeyAction::Press, 0x04),
        ),
        key_on(
            stamp(1, 1),
            key(named(NamedKey::UP), KeyAction::Press, 0x00),
        ),
        key_on(
            stamp(1, 1),
            key(named(NamedKey::UP), KeyAction::Repeat, 0x00),
        ),
        key_on(
            stamp(1, 1),
            key(named(NamedKey::UP), KeyAction::Press, 0x02),
        ),
    ]);
    assert_eq!(
        Driver::outcomes(&out),
        [
            "handled kosmo.Undo by app",
            "handled kosmo.OpenContextMenu by app",
            "handled kosmo.ScrollUp by app",
            "handled kosmo.ScrollUp by app",
            "handled kosmo.ScrollPageUp by app",
        ]
    );
}

#[test]
fn command_palette_opener_and_dedicated_nav_bindings_preserve_query_editing() {
    let calc_switch = Binding {
        trigger: Trigger::Char('d'),
        mods: Mods::CTRL,
        command: CommandId::new("calc", "SwitchOperation", false),
    };
    for outer in [HOST_KEY_MAP, DEVICE_KEY_MAP] {
        let mut combined = outer.to_vec();
        combined.push(calc_switch);
        assert_eq!(check_table(&combined), Ok(()));
    }

    // Minimal key map stays unchanged and does not bind the command palette opener.
    assert!(
        !MINIMAL_KEY_MAP
            .iter()
            .any(|b| b.command == OPEN_COMMAND_PALETTE)
    );
    let ctrl_p = key(KeyMeaning::Char('p'), KeyAction::Press, 0x01);
    let alt_p = key(KeyMeaning::Char('p'), KeyAction::Press, 0x04);
    assert_eq!(
        resolve(&ctrl_p, [HOST_KEY_MAP]).map(|c| c.id),
        Some(OPEN_COMMAND_PALETTE)
    );
    assert_eq!(resolve(&ctrl_p, [DEVICE_KEY_MAP]), None);
    assert_eq!(
        resolve(&alt_p, [DEVICE_KEY_MAP]).map(|c| c.id),
        Some(OPEN_COMMAND_PALETTE)
    );
    assert_eq!(resolve(&alt_p, [HOST_KEY_MAP]), None);
    assert_eq!(resolve(&ctrl_p, [MINIMAL_KEY_MAP]), None);
    assert_eq!(resolve(&alt_p, [MINIMAL_KEY_MAP]), None);

    // Repeat does not re-trigger OpenCommandPalette.
    let ctrl_p_repeat = key(KeyMeaning::Char('p'), KeyAction::Repeat, 0x01);
    assert_eq!(resolve(&ctrl_p_repeat, [HOST_KEY_MAP]), None);

    // Dedicated PALETTE_NAV_BINDINGS shadows only Up, Down, Execute, and Cancel.
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let outer = profile.bindings();
        for (nk, expected) in [
            (NamedKey::UP, MENU_PREV),
            (NamedKey::DOWN, MENU_NEXT),
            (NamedKey::EXECUTE, MENU_ACTIVATE),
            (NamedKey::CANCEL, DISMISS_OVERLAY),
        ] {
            let ev = key(named(nk), KeyAction::Press, 0);
            assert_eq!(
                resolve(&ev, [PALETTE_NAV_BINDINGS, outer]).map(|c| c.id),
                Some(expected)
            );
        }

        // Text-edit tables are conflict-free both alone and combined with
        // PALETTE_NAV_BINDINGS + OVERLAY_BINDINGS, and resolve all query edit
        // keys without falling back to the outer profile table.
        assert_eq!(check_table(HOST_TEXT_EDIT_BINDINGS), Ok(()));
        assert_eq!(check_table(DEVICE_TEXT_EDIT_BINDINGS), Ok(()));
        let mut combined = profile.text_edit_bindings().to_vec();
        combined.extend_from_slice(PALETTE_NAV_BINDINGS);
        assert_eq!(check_table(&combined), Ok(()));
        let edit_tables = [
            profile.text_edit_bindings(),
            PALETTE_NAV_BINDINGS,
            OVERLAY_BINDINGS,
        ];
        for (meaning, mods, expected) in [
            (named(NamedKey::LEFT), 0x00, MOVE_LEFT),
            (named(NamedKey::RIGHT), 0x00, MOVE_RIGHT),
            (named(NamedKey::DELETE), 0x00, kosmo_ui::DELETE_BACKWARD),
            (KeyMeaning::Char('e'), 0x00, INSERT_TEXT),
            (
                KeyMeaning::Char('z'),
                if profile == KeyMapProfile::Host {
                    0x01
                } else {
                    0x04
                },
                UNDO,
            ),
            (
                KeyMeaning::Char('y'),
                if profile == KeyMapProfile::Host {
                    0x01
                } else {
                    0x04
                },
                REDO,
            ),
        ] {
            let ev = key(meaning, KeyAction::Press, mods);
            assert_eq!(resolve(&ev, [PALETTE_NAV_BINDINGS]), None);
            assert_eq!(resolve(&ev, edit_tables).map(|c| c.id), Some(expected));
            assert_eq!(
                resolve(&ev, [PALETTE_NAV_BINDINGS, outer]).map(|c| c.id),
                Some(expected)
            );
        }
        if profile == KeyMapProfile::Host {
            let ctrl_shift_z = key(KeyMeaning::Char('Z'), KeyAction::Press, 0x03);
            assert_eq!(resolve(&ctrl_shift_z, [PALETTE_NAV_BINDINGS]), None);
            assert_eq!(
                resolve(&ctrl_shift_z, edit_tables).map(|c| c.id),
                Some(REDO)
            );
        }
    }
}
