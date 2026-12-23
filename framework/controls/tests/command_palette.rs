//! Integration tests for [`CommandPalette`], [`PaletteList`], and
//! [`PaletteOption`]: AccessKit roles and states (`Role::Dialog`,
//! `Role::TextInput` + `Role::TextRun`, `Role::ListBox`, `Role::ListBoxOption`),
//! high-contrast + large font-tier zero-overflow layout, and
//! `PALETTE_NAV_BINDINGS` non-interference with query editing keys.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]

mod support;

use std::collections::{BTreeMap, VecDeque};

use kosmo_controls::{
    CARET_BLINK_PERIOD_NS, CommandPalette, State as ControlState, TextEdit, TextInput,
};
use kosmo_platform::accesskit::{NodeId, Role, Toggled, TreeUpdate};
use kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, FrameHint, PixelBufferMut, PixelSize, Platform, PlatformCaps, PlatformError,
    PlatformEvent, PresentationOutcome, Presenter, ResourceId, ResourceProvider, SurfaceId,
    SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
use kosmo_types::{
    BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
    MonoTime, NamedKey, PixelFormat,
};
use kosmo_ui::{
    App, Appearance, Binding, Command, CommandId, CommandPaletteModel, Context, ContrastMode,
    Control, DELETE_BACKWARD, DISMISS_OVERLAY, DrawContext, EffectiveGen, Event, FontTier,
    HOST_KEY_MAP, Handling, INSERT_TEXT, Input, Key, KeyMapProfile, Kind, MENU_ACTIVATE, MENU_NEXT,
    MENU_PREV, MOVE_LEFT, MOVE_RIGHT, MenuTarget, Message, Mods, Node, OpenPalette, Out,
    PALETTE_NAV_BINDINGS, Phase, REDO, RegionGen, Runtime, Shell, Stamp, TextModel, TextRunA11y,
    TimerLabel, Tokens, Trigger, UNDO, View, resolve, text_run_node_id,
};

use support::{
    MATH_BYTES, MONO_BYTES, NoJobs, Ran, SANS_BYTES, SURFACE, Scene, command_palette_scene,
    command_palette_scene_matches, font_set, lay_out_and_draw, scene,
};

const CTRL_MOD: ModSet = ModSet::from_bits(0x01);
const CTRL_SHIFT_MOD: ModSet = ModSet::from_bits(0x03);
const ALT_MOD: ModSet = ModSet::from_bits(0x04);
const FRAME_INTERVAL_NS: u64 = 16_666_667;

#[test]
fn command_palette_accesskit_exposes_dialog_query_text_run_listbox_and_options() {
    let mut fonts = font_set().unwrap();

    let (ran, output) = Ran::first(command_palette_scene(), 340, 480, Vec::new(), &mut fonts)
        .expect("command palette scene runs");

    #[cfg(feature = "call-probes")]
    {
        let probes = kosmo_testkit::probes::recorded();
        assert!(
            probes.contains(&"kosmo-controls::command_palette"),
            "expected kosmo-controls::command_palette probe, got {probes:?}"
        );
        assert!(
            probes.contains(&"kosmo-controls::text_input"),
            "expected kosmo-controls::text_input probe, got {probes:?}"
        );
    }

    let dialog_w = ran.control(&[]).unwrap();
    let query_w = ran.control(&[0]).unwrap();
    let list_w = ran.control(&[1]).unwrap();
    let (_, tree) = output
        .accessibility
        .into_iter()
        .find(|(s, _)| *s == SURFACE)
        .expect("accessibility update emitted");
    assert_eq!(tree.focus, NodeId(query_w.to_bits()));

    let nodes: BTreeMap<NodeId, &kosmo_platform::accesskit::Node> =
        tree.nodes.iter().map(|(id, node)| (*id, node)).collect();

    let dialog = nodes.get(&NodeId(dialog_w.to_bits())).unwrap();
    assert_eq!(dialog.role(), Role::Dialog);
    assert_eq!(dialog.label(), Some("Command Palette"));
    assert!(dialog.is_modal());

    let query = nodes.get(&NodeId(query_w.to_bits())).unwrap();
    assert_eq!(query.role(), Role::TextInput);
    assert_eq!(query.value(), Some("e"));
    let run_id = text_run_node_id(query_w);
    assert!(query.children().contains(&run_id));
    let sel = query.text_selection().expect("query text_selection");
    assert_eq!(sel.anchor.node, run_id);
    assert_eq!(sel.focus.node, run_id);
    assert_eq!(
        (sel.anchor.character_index, sel.focus.character_index),
        (1, 1)
    );
    let run = nodes.get(&run_id).expect("query TextRun child");
    assert_eq!(run.role(), Role::TextRun);
    assert_eq!(run.value(), Some("e"));
    assert_eq!(run.character_lengths(), &[1]);

    let list = nodes.get(&NodeId(list_w.to_bits())).unwrap();
    assert_eq!(list.role(), Role::ListBox);
    assert_eq!(list.label(), Some("Command Palette"));
    let expected_matches = command_palette_scene_matches();
    assert_eq!(list.children().len(), expected_matches.len());

    let mut saw_disabled = false;
    let mut saw_checked = false;
    let mut saw_shortcut = false;
    for (idx, (child_id, expected)) in list
        .children()
        .iter()
        .zip(expected_matches.iter())
        .enumerate()
    {
        let opt = nodes.get(child_id).expect("ListBoxOption node");
        assert_eq!(opt.role(), Role::ListBoxOption);
        assert_eq!(opt.label(), Some(expected.label.as_str()));
        assert_eq!(opt.is_selected(), Some(idx == 0));
        assert_eq!(
            opt.is_disabled(),
            !expected.enabled,
            "option {idx} ({}) disabled mismatch",
            expected.label
        );
        assert_eq!(
            opt.toggled(),
            expected.checked.map(Toggled::from),
            "option {idx} ({}) toggled mismatch",
            expected.label
        );
        assert_eq!(
            opt.keyboard_shortcut(),
            expected.shortcut.as_deref(),
            "option {idx} ({}) shortcut mismatch",
            expected.label
        );
        if opt.is_disabled() {
            saw_disabled = true;
        }
        if opt.toggled() == Some(Toggled::True) {
            saw_checked = true;
        }
        if opt.keyboard_shortcut().is_some() {
            saw_shortcut = true;
        }
    }
    assert!(
        saw_disabled,
        "query 'e' must list disabled entry (Clear Line)"
    );
    assert!(saw_checked, "query 'e' must list checked entry (OpEval)");
    assert!(saw_shortcut, "query 'e' must expose keyboard shortcuts");
}

#[test]
fn command_palette_high_contrast_large_font_has_zero_overflow() {
    let mut fonts = font_set().unwrap();
    let std_case = scene("command-palette").unwrap();
    let hc_case = scene("command-palette-high-contrast").unwrap();

    let (std_laid, std_px) = lay_out_and_draw(std_case, &mut fonts).unwrap();
    let (hc_laid, hc_px) = lay_out_and_draw(hc_case, &mut fonts).unwrap();

    for b in std_laid.boxes() {
        assert!(!b.overflow.x && !b.overflow.y, "standard overflow: {b:?}");
    }
    for b in hc_laid.boxes() {
        assert!(
            !b.overflow.x && !b.overflow.y,
            "high-contrast overflow: {b:?}"
        );
    }
    // High-contrast + Large font tier visibly grows the query input and result
    // list while remaining overflow-free and changing rendered pixels.
    assert!(hc_laid.boxes()[1].size.height() > std_laid.boxes()[1].size.height());
    assert!(hc_laid.boxes()[2].size.height() > std_laid.boxes()[2].size.height());
    assert_ne!(std_px, hc_px);

    // Tokens::for_appearance yields distinct colors and sizes.
    let t_std = Tokens::for_appearance(Appearance::STANDARD);
    let t_hc = Tokens::for_appearance(Appearance::new(ContrastMode::HighContrast, FontTier::Large));
    assert_ne!(t_std, t_hc);
}

#[test]
fn palette_nav_bindings_preserve_query_text_input_keys() {
    let palette = CommandPalette::new("Command Palette");
    assert_eq!(Control::<Scene>::bindings(&palette), PALETTE_NAV_BINDINGS);
    assert!(Control::<Scene>::isolates_background_commands(&palette));

    let key = |meaning: KeyMeaning, mods: ModSet| KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning,
        mods,
        action: KeyAction::Press,
        time: MonoTime::ZERO,
        synthetic: false,
    };

    // Palette navigation keys resolve in PALETTE_NAV_BINDINGS.
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::UP), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        MENU_PREV
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::DOWN), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        MENU_NEXT
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::EXECUTE), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        MENU_ACTIVATE
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::CANCEL), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        DISMISS_OVERLAY
    );

    // Editing keys fall through PALETTE_NAV_BINDINGS to HOST_KEY_MAP for the query TextInput.
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::LEFT), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        MOVE_LEFT
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::RIGHT), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        MOVE_RIGHT
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Named(NamedKey::DELETE), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        DELETE_BACKWARD
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Char('z'), CTRL_MOD),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        UNDO
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Char('y'), CTRL_MOD),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        REDO
    );
    assert_eq!(
        resolve(
            &key(KeyMeaning::Char('e'), ModSet::EMPTY),
            [PALETTE_NAV_BINDINGS, HOST_KEY_MAP]
        )
        .unwrap()
        .id,
        INSERT_TEXT
    );
}

#[test]
fn isolated_command_palette_runtime_dispatches_query_edits_and_isolates_background_keys() {
    const BG_SWITCH_OP: CommandId = CommandId::new("calc", "SwitchOperation", false);
    const BG_BINDINGS: &[Binding] = &[Binding {
        trigger: Trigger::Char('d'),
        mods: Mods::CTRL,
        command: BG_SWITCH_OP,
    }];

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum PaletteMsg {
        QueryEdit(TextEdit),
        AppCommand(CommandId),
    }

    #[derive(Clone)]
    enum PaletteControl {
        Palette(CommandPalette),
        Query(TextInput),
    }

    impl Control<PaletteDispatchApp> for PaletteControl {
        type State = ControlState;

        fn kind(&self) -> Kind {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::kind(c),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::kind(c),
            }
        }

        fn bindings(&self) -> &'static [Binding] {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::bindings(c),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::bindings(c),
            }
        }

        fn accepts_text_input(&self) -> bool {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::accepts_text_input(c),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::accepts_text_input(c),
            }
        }

        fn handle(
            &self,
            phase: Phase,
            command: &Command,
            cx: &mut Context<'_, PaletteDispatchApp, ControlState>,
        ) -> Handling {
            match self {
                PaletteControl::Palette(c) => {
                    Control::<PaletteDispatchApp>::handle(c, phase, command, cx)
                }
                PaletteControl::Query(c) => {
                    c.handle_with(phase, command, cx, PaletteMsg::QueryEdit)
                }
            }
        }

        fn receives_focused_notifications(&self) -> bool {
            match self {
                PaletteControl::Palette(c) => {
                    Control::<PaletteDispatchApp>::receives_focused_notifications(c)
                }
                PaletteControl::Query(c) => {
                    Control::<PaletteDispatchApp>::receives_focused_notifications(c)
                }
            }
        }

        fn focus(&self, holds: bool, cx: &mut Context<'_, PaletteDispatchApp, ControlState>) {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::focus(c, holds, cx),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::focus(c, holds, cx),
            }
        }

        fn timer(&self, label: TimerLabel, cx: &mut Context<'_, PaletteDispatchApp, ControlState>) {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::timer(c, label, cx),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::timer(c, label, cx),
            }
        }

        fn layout(&self, state: &ControlState) -> Node<'_> {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::layout(c, state),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::layout(c, state),
            }
        }

        fn isolates_background_commands(&self) -> bool {
            match self {
                PaletteControl::Palette(c) => {
                    Control::<PaletteDispatchApp>::isolates_background_commands(c)
                }
                PaletteControl::Query(c) => {
                    Control::<PaletteDispatchApp>::isolates_background_commands(c)
                }
            }
        }

        fn accessibility(&self, state: &ControlState, node: &mut kosmo_platform::accesskit::Node) {
            match self {
                PaletteControl::Palette(c) => {
                    Control::<PaletteDispatchApp>::accessibility(c, state, node)
                }
                PaletteControl::Query(c) => {
                    Control::<PaletteDispatchApp>::accessibility(c, state, node)
                }
            }
        }

        fn accessibility_text_run(&self, state: &ControlState) -> Option<TextRunA11y> {
            match self {
                PaletteControl::Palette(c) => {
                    Control::<PaletteDispatchApp>::accessibility_text_run(c, state)
                }
                PaletteControl::Query(c) => {
                    Control::<PaletteDispatchApp>::accessibility_text_run(c, state)
                }
            }
        }

        fn draw(&self, cx: &mut DrawContext<'_, ControlState>) {
            match self {
                PaletteControl::Palette(c) => Control::<PaletteDispatchApp>::draw(c, cx),
                PaletteControl::Query(c) => Control::<PaletteDispatchApp>::draw(c, cx),
            }
        }
    }

    struct PaletteDispatchApp {
        query: TextModel,
        open: OpenPalette,
        app_commands: Vec<CommandId>,
    }

    impl App for PaletteDispatchApp {
        type Message = PaletteMsg;
        type Control = PaletteControl;
        type Port = NoJobs;

        fn bindings(&self) -> &'static [Binding] {
            BG_BINDINGS
        }

        fn command(&self, command: &Command) -> Option<PaletteMsg> {
            Some(PaletteMsg::AppCommand(command.id))
        }

        fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
            match message {
                Message::Own(PaletteMsg::QueryEdit(edit)) => {
                    let _ = edit.apply(&mut self.query, out.time());
                    self.open.set_query(self.query.text().as_ref());
                }
                Message::Own(PaletteMsg::AppCommand(id)) => {
                    self.app_commands.push(id);
                }
                _ => {}
            }
        }

        fn view(&self) -> View<PaletteControl> {
            let query = View::new(
                Key::new(0),
                PaletteControl::Query(TextInput::from_model("Query", &self.query).focused(true)),
            )
            .focused();
            View::new(
                Key::new(0),
                PaletteControl::Palette(CommandPalette::new("Command Palette")),
            )
            .child(query)
            .region()
        }
    }

    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let press = |usage: u16, meaning: KeyMeaning, mods: ModSet| Event::Key {
        surface: SURFACE,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, usage),
            meaning,
            mods,
            action: KeyAction::Press,
            time: MonoTime::ZERO,
            synthetic: false,
        },
    };

    for (profile, undo_mod) in [
        (KeyMapProfile::Host, CTRL_MOD),
        (KeyMapProfile::Device, ALT_MOD),
    ] {
        let model = CommandPaletteModel::new("Command Palette", command_palette_scene_matches());
        let target = MenuTarget::new(
            SURFACE,
            None,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(1), RegionGen::new(0)),
        );
        let mut app = PaletteDispatchApp {
            query: TextModel::new(),
            open: OpenPalette::open(model, target),
            app_commands: Vec::new(),
        };
        let mut rt = Runtime::new();
        // Profile is configured ONLY on Runtime (TextInput follows automatically).
        rt.set_keymap_profile(profile);

        let mut init = Input::new(MonoTime::ZERO);
        init.events.push(Event::FocusIn {
            surface: SURFACE,
            stamp,
        });
        rt.round(&mut app, init).finish(&app);

        // Multi-key batch in a SINGLE round: 'u' + 'n' + Backspace -> "u" with 0 dropped edits.
        let mut batch = Input::new(MonoTime::from_nanos(100_000_000));
        batch.events.extend([
            press(0x18, KeyMeaning::Char('u'), ModSet::EMPTY),
            press(0x11, KeyMeaning::Char('n'), ModSet::EMPTY),
            press(0x2a, KeyMeaning::Named(NamedKey::DELETE), ModSet::EMPTY),
        ]);
        rt.round(&mut app, batch).finish(&app);
        assert_eq!(app.query.text().as_ref(), "u");
        assert_eq!(app.open.query(), "u");
        assert!(app.app_commands.is_empty());

        // Left, Right, insert 'n' (new group after arrow move), Undo, Redo.
        let mut move_and_type = Input::new(MonoTime::from_nanos(200_000_000));
        move_and_type.events.extend([
            press(0x50, KeyMeaning::Named(NamedKey::LEFT), ModSet::EMPTY),
            press(0x4f, KeyMeaning::Named(NamedKey::RIGHT), ModSet::EMPTY),
            press(0x11, KeyMeaning::Char('n'), ModSet::EMPTY),
        ]);
        rt.round(&mut app, move_and_type).finish(&app);
        assert_eq!(app.query.text().as_ref(), "un");
        assert!(app.app_commands.is_empty());

        let mut undo_ev = Input::new(MonoTime::from_nanos(300_000_000));
        undo_ev
            .events
            .push(press(0x1d, KeyMeaning::Char('z'), undo_mod));
        rt.round(&mut app, undo_ev).finish(&app);
        assert_eq!(app.query.text().as_ref(), "u");
        assert!(app.app_commands.is_empty());

        let mut redo_ev = Input::new(MonoTime::from_nanos(310_000_000));
        redo_ev
            .events
            .push(press(0x1c, KeyMeaning::Char('y'), undo_mod));
        rt.round(&mut app, redo_ev).finish(&app);
        assert_eq!(app.query.text().as_ref(), "un");
        assert!(app.app_commands.is_empty());

        // Host profile also supports Ctrl+Shift+Z for Redo inside isolated palette.
        if profile == KeyMapProfile::Host {
            let mut undo_and_shift_redo = Input::new(MonoTime::from_nanos(320_000_000));
            undo_and_shift_redo.events.extend([
                press(0x1d, KeyMeaning::Char('z'), CTRL_MOD),
                press(0x1d, KeyMeaning::Char('Z'), CTRL_SHIFT_MOD),
            ]);
            rt.round(&mut app, undo_and_shift_redo).finish(&app);
            assert_eq!(app.query.text().as_ref(), "un");
            assert!(app.app_commands.is_empty());
        }

        // Background application binding Ctrl+D stays isolated while palette is open.
        let mut bg = Input::new(MonoTime::from_nanos(400_000_000));
        bg.events.push(press(0x07, KeyMeaning::Char('d'), CTRL_MOD));
        rt.round(&mut app, bg).finish(&app);
        assert!(
            app.app_commands.is_empty(),
            "Ctrl+D leaked through isolated CommandPalette: {:?}",
            app.app_commands
        );

        // Palette navigation keys resolve through PALETTE_NAV_BINDINGS and reach the app.
        let mut nav = Input::new(MonoTime::from_nanos(410_000_000));
        nav.events.extend([
            press(0x52, KeyMeaning::Named(NamedKey::UP), ModSet::EMPTY),
            press(0x51, KeyMeaning::Named(NamedKey::DOWN), ModSet::EMPTY),
            press(0x28, KeyMeaning::Named(NamedKey::EXECUTE), ModSet::EMPTY),
            press(0x29, KeyMeaning::Named(NamedKey::CANCEL), ModSet::EMPTY),
        ]);
        rt.round(&mut app, nav).finish(&app);
        assert_eq!(
            app.app_commands,
            vec![MENU_PREV, MENU_NEXT, MENU_ACTIVATE, DISMISS_OVERLAY]
        );
    }
}

#[test]
fn command_palette_focused_query_input_blinks_on_focus_in_and_stops_on_focus_out() {
    struct PaletteBlinkPlatform {
        clock: MonoTime,
        events: VecDeque<PlatformEvent>,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        desc: BufferDesc,
        buffer: Vec<u8>,
        commit_seq: u64,
        presents: usize,
        frame_requests: usize,
    }

    impl PaletteBlinkPlatform {
        fn new(width: u32, height: u32) -> Self {
            let format = PixelFormat::Rgba8Premul;
            let desc =
                BufferDesc::new(width, height, width * format.bytes_per_pixel(), format).unwrap();
            let resources = BTreeMap::from([
                (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
                (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
                (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
            ]);
            Self {
                clock: MonoTime::ZERO,
                events: VecDeque::new(),
                resources,
                desc,
                buffer: vec![0; desc.byte_len() as usize],
                commit_seq: 0,
                presents: 0,
                frame_requests: 0,
            }
        }
    }

    impl Clock for PaletteBlinkPlatform {
        fn now(&self) -> MonoTime {
            self.clock
        }
    }

    impl EventSource for PaletteBlinkPlatform {
        fn wait(
            &mut self,
            deadline: Option<MonoTime>,
            out: &mut Vec<PlatformEvent>,
        ) -> Result<WaitEnd, PlatformError> {
            if !self.events.is_empty() {
                out.extend(self.events.drain(..));
                return Ok(WaitEnd::Events);
            }
            if deadline.is_some_and(|d| d <= self.clock) {
                Ok(WaitEnd::Deadline)
            } else {
                Ok(WaitEnd::Idle)
            }
        }
    }

    impl SurfacePort for PaletteBlinkPlatform {
        fn create_surface(&mut self, _: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            Ok(SURFACE)
        }
        fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl Presenter for PaletteBlinkPlatform {
        fn buffer(&mut self, _: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
            Ok(PixelBufferMut {
                desc: self.desc,
                bytes: &mut self.buffer,
            })
        }
        fn present(&mut self, surface: SurfaceId, _: &[DamageRect]) -> Result<(), PlatformError> {
            self.commit_seq += 1;
            self.presents += 1;
            self.events.push_back(PlatformEvent::Released { surface });
            self.events.push_back(PlatformEvent::PresentationFeedback {
                surface,
                commit_seq: self.commit_seq,
                outcome: PresentationOutcome::Presented { time: self.clock },
            });
            Ok(())
        }
        fn request_frame(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
            self.frame_requests += 1;
            let hint = FrameHint {
                target_time: self.clock.saturating_add_nanos(FRAME_INTERVAL_NS),
                interval_ns: FRAME_INTERVAL_NS,
            };
            self.events
                .push_back(PlatformEvent::Frame { surface, hint });
            Ok(())
        }
    }

    impl AccessibilitySink for PaletteBlinkPlatform {
        fn update(&mut self, _: SurfaceId, _: TreeUpdate) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl ResourceProvider for PaletteBlinkPlatform {
        fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
            self.resources
                .get(&id)
                .map(Vec::as_slice)
                .ok_or(PlatformError::NotFound)
        }
    }

    impl Capabilities for PaletteBlinkPlatform {
        fn caps(&self) -> PlatformCaps {
            let size = PixelSize::new(self.desc.width(), self.desc.height()).unwrap();
            PlatformCaps::new(vec![self.desc.format()], size)
        }
    }

    impl ClipboardPort for PaletteBlinkPlatform {
        fn set_clipboard(
            &mut self,
            _: SurfaceId,
            _: ClipboardSnapshot,
        ) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported)
        }
        fn get_clipboard(
            &mut self,
            _: SurfaceId,
            _: &str,
        ) -> Result<Option<ClipboardData>, PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }

    impl Platform for PaletteBlinkPlatform {
        fn shutdown(&mut self) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    let mut platform = PaletteBlinkPlatform::new(340, 480);
    let mut shell = Shell::new(
        Scene {
            view: command_palette_scene(),
        },
        NoJobs,
    );

    platform.events.push_back(PlatformEvent::Configure {
        surface: SURFACE,
        size: PixelSize::new(340, 480).unwrap(),
    });
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();

    // CommandPalette is .region(), TextInput is child .focused() -> FocusIn
    // must reach TextInput and arm its 500 ms blink timer.
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    platform.events.push_back(PlatformEvent::FocusIn {
        surface: SURFACE,
        stamp,
    });
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    assert_eq!(
        shell.next_deadline(),
        Some(MonoTime::from_nanos(CARET_BLINK_PERIOD_NS))
    );

    let before = platform.presents;
    platform.clock = platform.clock.saturating_add_nanos(CARET_BLINK_PERIOD_NS);
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    assert_eq!(platform.presents, before + 1);
    let query_w = shell.runtime().tree().focused().unwrap();
    assert!(
        shell
            .runtime()
            .tree()
            .state(query_w)
            .unwrap()
            .caret_hidden()
    );

    // FocusOut disarms the child TextInput's blink timer and stops frames.
    platform.events.push_back(PlatformEvent::FocusOut {
        surface: SURFACE,
        stamp,
    });
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    let after_out = platform.presents;
    for _ in 0..3 {
        platform.clock = platform.clock.saturating_add_nanos(CARET_BLINK_PERIOD_NS);
        shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
    }
    assert_eq!(platform.presents, after_out);
    assert_eq!(shell.next_deadline(), None);
    assert!(shell.frame_clock().is_idle());
}
