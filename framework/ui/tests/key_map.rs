//! The bindings of the minimal key map, reached after the tables of the
//! focus chain have no match.

mod support;

use std::collections::BTreeSet;

use kosmo_platform::{
    ClipboardData, ClipboardPort, ClipboardSnapshot, MAX_CLIPBOARD_BYTES, PlatformError, SurfaceId,
    validate_clipboard_type,
};
use kosmo_types::{KeyAction, KeyMeaning, MonoTime, NamedKey};
use kosmo_ui::{
    Binding, CANCEL_JOB, COPY, CURSOR_LINE_BINDINGS, CUT, Catalog, ClipboardOfferState, CommandId,
    Conflict, CopyError, DEVICE_FOCUS_NAV_BINDINGS, DEVICE_KEY_MAP, DEVICE_TEXT_EDIT_BINDINGS,
    DISMISS_OVERLAY, EVALUATE_SELECTION, EXTEND_LEFT, EXTEND_RIGHT, FOCUS_DOWN, FOCUS_LEFT,
    FOCUS_NAV_BINDINGS, FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT, FOCUS_UP, HOST_KEY_MAP,
    HOST_TEXT_EDIT_BINDINGS, INSERT_TEXT, KeyMapProfile, Locale, MENU_ACTIVATE, MENU_CLOSE_SUBMENU,
    MENU_NAV_BINDINGS, MENU_NEXT, MENU_OPEN_SUBMENU, MENU_PREV, MIME_TEXT_PLAIN, MINIMAL_KEY_MAP,
    MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_TO_END, MOVE_TO_START, MOVE_UP, MessageId, Mods,
    NEXT_HOLE, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OPEN_FUNCTIONS, OPEN_TEMPLATES,
    OVERLAY_BINDINGS, PALETTE_NAV_BINDINGS, PASTE, PREVIOUS_HOLE, PasteError, REDO,
    SCROLL_BINDINGS, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, SELECT_ALL,
    TextModel, Trigger, UNDO, UndoOutcome, check_table, copy_text_model, cut_text_model,
    paste_text_model, resolve, shortcut_for_profile,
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
    assert_eq!(CURSOR_LINE_BINDINGS.len(), 2);
    assert_eq!(MENU_NAV_BINDINGS.len(), 6);
    assert_eq!(PALETTE_NAV_BINDINGS.len(), 4);
    assert_eq!(check_table(MINIMAL_KEY_MAP), Ok(()));
    assert_eq!(check_table(FOCUS_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(DEVICE_FOCUS_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(OVERLAY_BINDINGS), Ok(()));
    assert_eq!(check_table(SCROLL_BINDINGS), Ok(()));
    assert_eq!(check_table(CURSOR_LINE_BINDINGS), Ok(()));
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
        OPEN_TEMPLATES,
        OPEN_FUNCTIONS,
        INSERT_TEXT,
        EXTEND_LEFT,
        EXTEND_RIGHT,
        SELECT_ALL,
        MOVE_TO_START,
        MOVE_TO_END,
        PREVIOUS_HOLE,
        NEXT_HOLE,
    ] {
        assert!(host_cmds.contains(&cmd), "missing {cmd}");
    }

    // Up and Down scroll, except in a control whose cursor moves up and down.
    for command in [MOVE_UP, MOVE_DOWN] {
        assert!(!host_cmds.contains(&command), "{command}");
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

    for (cmd, host_sc, dev_sc, repeats) in [
        (UNDO, "Ctrl+Z", "Alt+Z", false),
        (REDO, "Ctrl+Y", "Alt+Y", false),
        (OPEN_CONTEXT_MENU, "Ctrl+M", "Alt+M", false),
        (OPEN_COMMAND_PALETTE, "Ctrl+P", "Alt+P", false),
        (OPEN_TEMPLATES, "Ctrl+T", "Alt+T", false),
        (OPEN_FUNCTIONS, "Ctrl+F", "Alt+F", false),
        (EXTEND_LEFT, "Shift+Left", "Shift+Left", true),
        (EXTEND_RIGHT, "Shift+Right", "Shift+Right", true),
        (SELECT_ALL, "Ctrl+A", "Alt+A", false),
        (MOVE_TO_START, "Ctrl+Left", "Ctrl+Left", true),
        (MOVE_TO_END, "Ctrl+Right", "Ctrl+Right", true),
        (PREVIOUS_HOLE, "Ctrl+,", "Alt+,", true),
        (NEXT_HOLE, "Ctrl+.", "Alt+.", true),
    ] {
        assert_eq!(cmd.repeats(), repeats, "{cmd}");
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
        for (nk, inside, outside) in [
            (NamedKey::UP, MOVE_UP, SCROLL_UP),
            (NamedKey::DOWN, MOVE_DOWN, SCROLL_DOWN),
        ] {
            for action in [KeyAction::Press, KeyAction::Repeat] {
                let ev = key(named(nk), action, 0);
                assert_eq!(
                    resolve(&ev, [CURSOR_LINE_BINDINGS, outer]).map(|c| c.id),
                    Some(inside)
                );
                assert_eq!(resolve(&ev, [outer]).map(|c| c.id), Some(outside));
            }
        }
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

#[test]
fn clipboard_bindings_conflict_free_and_l10n() {
    // Conflict-free across all standalone and combined tables.
    assert_eq!(check_table(HOST_KEY_MAP), Ok(()));
    assert_eq!(check_table(DEVICE_KEY_MAP), Ok(()));
    assert_eq!(check_table(HOST_TEXT_EDIT_BINDINGS), Ok(()));
    assert_eq!(check_table(DEVICE_TEXT_EDIT_BINDINGS), Ok(()));
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let mut palette_combo = profile.text_edit_bindings().to_vec();
        palette_combo.extend_from_slice(PALETTE_NAV_BINDINGS);
        assert_eq!(check_table(&palette_combo), Ok(()));
    }

    // Minimal key map stays unchanged (9 entries) without clipboard chords.
    assert_eq!(MINIMAL_KEY_MAP.len(), 9);
    for cmd in [COPY, CUT, PASTE] {
        assert!(!cmd.repeats());
        assert!(!MINIMAL_KEY_MAP.iter().any(|b| b.command == cmd));
    }

    // Host uses Ctrl+C/X/V; Device uses Alt+C/X/V; neither repeats.
    for (ch, cmd, host_sc, dev_sc) in [
        ('c', COPY, "Ctrl+C", "Alt+C"),
        ('x', CUT, "Ctrl+X", "Alt+X"),
        ('v', PASTE, "Ctrl+V", "Alt+V"),
    ] {
        let host_ev = key(KeyMeaning::Char(ch), KeyAction::Press, 0x01);
        let host_rep = key(KeyMeaning::Char(ch), KeyAction::Repeat, 0x01);
        let dev_ev = key(KeyMeaning::Char(ch), KeyAction::Press, 0x04);
        let dev_rep = key(KeyMeaning::Char(ch), KeyAction::Repeat, 0x04);

        assert_eq!(resolve(&host_ev, [HOST_KEY_MAP]).map(|c| c.id), Some(cmd));
        assert_eq!(
            resolve(&host_ev, [HOST_TEXT_EDIT_BINDINGS]).map(|c| c.id),
            Some(cmd)
        );
        assert_eq!(resolve(&host_rep, [HOST_KEY_MAP]), None);
        assert_eq!(resolve(&host_ev, [DEVICE_KEY_MAP]), None);

        assert_eq!(resolve(&dev_ev, [DEVICE_KEY_MAP]).map(|c| c.id), Some(cmd));
        assert_eq!(
            resolve(&dev_ev, [DEVICE_TEXT_EDIT_BINDINGS]).map(|c| c.id),
            Some(cmd)
        );
        assert_eq!(resolve(&dev_rep, [DEVICE_KEY_MAP]), None);
        assert_eq!(resolve(&dev_ev, [HOST_KEY_MAP]), None);

        assert_eq!(
            shortcut_for_profile(cmd, KeyMapProfile::Host, &[]).as_deref(),
            Some(host_sc)
        );
        assert_eq!(
            shortcut_for_profile(cmd, KeyMapProfile::Device, &[]).as_deref(),
            Some(dev_sc)
        );
    }

    // Localization completeness across en, de, and qps-ploc.
    let en = Catalog::builtin(Locale::En).expect("en catalog");
    let de = Catalog::builtin(Locale::De).expect("de catalog");
    let qps = Catalog::builtin(Locale::QpsPloc).expect("qps-ploc catalog");
    for (id, want_en, want_de) in [
        (MessageId::CmdCopy, "Copy", "Kopieren"),
        (MessageId::CmdCut, "Cut", "Ausschneiden"),
        (MessageId::CmdPaste, "Paste", "Einfügen"),
    ] {
        assert_eq!(en.format(id, &[]).as_deref(), Ok(want_en));
        assert_eq!(de.format(id, &[]).as_deref(), Ok(want_de));
        let pseudo = qps.format(id, &[]).expect("qps format");
        assert!(pseudo.starts_with('[') && pseudo.ends_with(']'));
    }
}

#[derive(Default)]
struct MemoryClipboard {
    snapshot: Option<ClipboardSnapshot>,
    fail_next_set: Option<PlatformError>,
}

impl MemoryClipboard {
    fn offered(&self) -> &[String] {
        self.snapshot
            .as_ref()
            .map_or(&[], |snap| snap.types.as_slice())
    }
}

impl ClipboardPort for MemoryClipboard {
    fn set_clipboard(
        &mut self,
        _surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        if let Some(err) = self.fail_next_set.take() {
            return Err(err);
        }
        snapshot.validate()?;
        self.snapshot = Some(snapshot);
        Ok(())
    }

    fn get_clipboard(
        &mut self,
        _surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        validate_clipboard_type(wanted_type)?;
        Ok(self.snapshot.as_ref().and_then(|snap| {
            snap.types
                .iter()
                .any(|t| t == wanted_type)
                .then(|| ClipboardData::new(wanted_type.to_owned(), snap.bytes.clone()))
        }))
    }
}

#[test]
fn clipboard_pair_07_text_input_to_text_input() {
    let surf = SurfaceId::new(1);
    let mut clip = MemoryClipboard::default();

    // 1. Copy selected substring from source TextModel and paste into target.
    let mut src: TextModel = TextModel::new();
    src.set_text("alpha beta gamma");
    src.set_selection(6, 10); // "beta"
    copy_text_model(&src, &mut clip, surf).expect("copy selection");
    assert_eq!(clip.offered(), [MIME_TEXT_PLAIN]);
    assert_eq!(src.text(), "alpha beta gamma");

    let mut dst: TextModel = TextModel::new();
    dst.set_text("hello world");
    dst.set_selection(6, 11); // "world"
    let offered = clip.offered().to_vec();
    assert!(
        paste_text_model(
            &mut dst,
            &offered,
            &mut clip,
            surf,
            MonoTime::from_nanos(10)
        )
        .expect("paste selection")
    );
    assert_eq!(dst.text(), "hello beta");
    assert_eq!(dst.undo(), UndoOutcome::Applied);
    assert_eq!(dst.text(), "hello world");

    // Source mutation after Copy does not alter sealed clipboard snapshot.
    src.set_text("mutated");
    let mut dst_re: TextModel = TextModel::new();
    let offered = clip.offered().to_vec();
    assert!(
        paste_text_model(
            &mut dst_re,
            &offered,
            &mut clip,
            surf,
            MonoTime::from_nanos(20)
        )
        .expect("re-paste sealed")
    );
    assert_eq!(dst_re.text(), "beta");

    // 2. Cut commits source deletion as atomic undo ONLY after set_clipboard Ok(()).
    src.set_text("cut-me-now");
    src.set_selection(4, 6); // "me"
    clip.fail_next_set = Some(PlatformError::Exhausted);
    assert_eq!(
        cut_text_model(&mut src, &mut clip, surf, MonoTime::from_nanos(30)),
        Err(CopyError::Platform(PlatformError::Exhausted))
    );
    assert_eq!(
        src.text(),
        "cut-me-now",
        "failed Cut must not mutate source"
    );

    assert_eq!(
        cut_text_model(&mut src, &mut clip, surf, MonoTime::from_nanos(40)),
        Ok(true)
    );
    assert_eq!(src.text(), "cut--now");
    assert_eq!(src.undo(), UndoOutcome::Applied);
    assert_eq!(src.text(), "cut-me-now");

    // Collapsed selection cuts full text atomically.
    src.set_text("whole");
    assert_eq!(
        cut_text_model(&mut src, &mut clip, surf, MonoTime::from_nanos(50)),
        Ok(true)
    );
    assert_eq!(src.text(), "");
    assert_eq!(src.undo(), UndoOutcome::Applied);
    assert_eq!(src.text(), "whole");

    // 3. Paste filters forbidden single-line breaks (U+000A..=U+000D, U+0085, U+2028, U+2029)
    //    while preserving U+0009.
    clip.set_clipboard(
        surf,
        ClipboardSnapshot::new(
            vec![MIME_TEXT_PLAIN.to_owned()],
            "a\tb\u{000A}c\u{000B}d\u{000C}e\u{000D}f\u{0085}g\u{2028}h\u{2029}i"
                .as_bytes()
                .to_vec(),
        ),
    )
    .expect("set multiline payload");
    let mut single: TextModel = TextModel::new();
    let offered = clip.offered().to_vec();
    assert!(
        paste_text_model(
            &mut single,
            &offered,
            &mut clip,
            surf,
            MonoTime::from_nanos(60)
        )
        .expect("paste filtered")
    );
    assert_eq!(single.text(), "a\tbcdefghi");

    // 4. Oversize payload (> MAX_CLIPBOARD_BYTES) is rejected without truncation.
    let mut huge: TextModel = TextModel::new();
    huge.set_text(&"x".repeat(MAX_CLIPBOARD_BYTES + 1));
    assert_eq!(
        copy_text_model(&huge, &mut clip, surf),
        Err(CopyError::TooLarge {
            bytes: MAX_CLIPBOARD_BYTES + 1,
            limit: MAX_CLIPBOARD_BYTES,
        })
    );
    assert_eq!(
        cut_text_model(&mut huge, &mut clip, surf, MonoTime::from_nanos(70)),
        Err(CopyError::TooLarge {
            bytes: MAX_CLIPBOARD_BYTES + 1,
            limit: MAX_CLIPBOARD_BYTES,
        })
    );
    assert_eq!(huge.len(), MAX_CLIPBOARD_BYTES + 1);

    // 5. Unsupported-only offer returns PasteError::UnknownFormat; empty returns Empty.
    let offer_state = ClipboardOfferState::from_types(["application/x-unknown;v=9"]);
    assert!(!offer_state.supports_any(&[MIME_TEXT_PLAIN]));
    assert_eq!(
        paste_text_model(
            &mut single,
            offer_state.types(),
            &mut clip,
            surf,
            MonoTime::from_nanos(80)
        ),
        Err(PasteError::UnknownFormat)
    );
    assert_eq!(
        paste_text_model(&mut single, &[], &mut clip, surf, MonoTime::from_nanos(90)),
        Err(PasteError::Empty)
    );

    // 6. Underlying TextBuffer rejection surfaces as PasteError::Rejected (never Ok(false)).
    struct RejectingBuffer(String);
    impl kosmo_text::TextBuffer for RejectingBuffer {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn text(&self) -> std::borrow::Cow<'_, str> {
            std::borrow::Cow::Borrowed(&self.0)
        }
        fn replace_range(
            &mut self,
            _range: std::ops::Range<usize>,
            _replacement: &str,
        ) -> Result<(), kosmo_text::TextBufferError> {
            Err(kosmo_text::TextBufferError::InvalidRange)
        }
    }
    let mut rejecting = TextModel::with_parts(
        RejectingBuffer("keep".to_owned()),
        kosmo_text::IcuGraphemeSegmenter::new(),
    );
    let offered = clip.offered().to_vec();
    assert_eq!(
        paste_text_model(
            &mut rejecting,
            &offered,
            &mut clip,
            surf,
            MonoTime::from_nanos(100)
        ),
        Err(PasteError::Rejected)
    );
    assert_eq!(rejecting.text(), "keep");
}
