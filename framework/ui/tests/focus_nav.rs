//! Integration tests for two-level focus generations, runtime-integrated
//! Tab and spatial navigation, deterministic random navigation, page-switch
//! focus restoration, focus-chain permissions, pure-integer spatial navigation
//! boundary cases, and keyboard reachability of all framework commands.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]

use kosmo_platform::{PixelSize, accesskit};
use kosmo_text::FontSet;
use kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    Point, Rect, Size,
};
use kosmo_ui::{
    App, Binding, CANCEL_JOB, Command, CommandId, Context, Control, DELETE_BACKWARD,
    DISMISS_OVERLAY, DrawContext, EVALUATE_SELECTION, EffectiveGen, Event, FOCUS_DOWN, FOCUS_LEFT,
    FOCUS_NAV_BINDINGS, FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT, FOCUS_UP, FocusError, FocusEvent,
    FocusManager, FocusNode, FocusTree, Handling, INSERT_TEXT, Input, JobPort, Key, Kind,
    LayoutBox, LayoutError, LayoutInput, LayoutResult, MINIMAL_KEY_MAP, MOVE_LEFT, MOVE_RIGHT,
    Message, NavDirection, NavPolicy, Node, OVERLAY_BINDINGS, Out, PageId, Phase, REDO, RegionGen,
    RegionId, Row, Runtime, ScopeId, ScopeWrap, Stamp, SurfaceId, TOKENS, UNDO, View, WidgetId,
    check_table, filter_focus_chain, spatial_navigate, tab_next, tab_prev,
};

const SEED_RANDOM_NAV: u64 = 0x6b6f_736d_6f02_0302;
const GROUPS_RANDOM_NAV: u64 = 1_000;
const STEPS_PER_GROUP: usize = 64;

#[derive(Default)]
struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = u64;
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<u64, ()> {
        Err(())
    }

    fn cancel(&mut self, _: &u64) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NodeCtrl {
    name: &'static str,
    table: &'static [Binding],
    advance_on: Option<CommandId>,
    switch_page_on: Option<(CommandId, PageId, ScopeId)>,
    record_commands: bool,
    fixed_size: Option<(i32, i32)>,
    is_row: bool,
}

impl NodeCtrl {
    fn plain(name: &'static str) -> NodeCtrl {
        NodeCtrl {
            name,
            table: &[],
            advance_on: None,
            switch_page_on: None,
            record_commands: false,
            fixed_size: None,
            is_row: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct NodeState {
    commands: Vec<CommandId>,
    focus_events: Vec<bool>,
}

impl Control<NavApp> for NodeCtrl {
    type State = NodeState;

    fn kind(&self) -> Kind {
        Kind::new(self.name)
    }

    fn bindings(&self) -> &'static [Binding] {
        self.table
    }

    fn layout(&self, _: &Self::State) -> Node<'_> {
        if self.is_row {
            return Node::Row(Row::new());
        }
        if let Some((w, h)) = self.fixed_size {
            return Node::Fixed(Size::new(px(w), px(h)).unwrap());
        }
        Node::Empty
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, NavApp, Self::State>) {
        // Page switch is only valid on key-dispatch paths, never inside focus callbacks.
        assert!(!cx.request_page_switch(PageId::new(99), ScopeId::new(99)));
        cx.state_mut().focus_events.push(holds);
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, NavApp, Self::State>,
    ) -> Handling {
        if phase == Phase::Target {
            if let Some((cmd_id, page, scope)) = self.switch_page_on
                && command.id == cmd_id
            {
                assert!(cx.request_page_switch(page, scope));
                cx.state_mut().commands.push(command.id);
                cx.message(*command);
                return Handling::Handled;
            }
            if self.advance_on == Some(command.id) {
                assert!(cx.advance_region_focus());
                cx.state_mut().commands.push(command.id);
                cx.message(*command);
                return Handling::Handled;
            }
            if self.record_commands && command.id == INSERT_TEXT {
                cx.state_mut().commands.push(command.id);
                cx.message(*command);
                return Handling::Handled;
            }
        }
        Handling::Unhandled
    }

    fn draw(&self, _: &mut DrawContext<'_, Self::State>) {}
}

struct NavApp {
    table: &'static [Binding],
    overlay_active: bool,
    advance_on: Option<CommandId>,
    switch_page_on: Option<(CommandId, PageId, ScopeId)>,
    record_commands: bool,
    use_row_layout: bool,
    seen: Vec<Command>,
    node_count: usize,
}

impl NavApp {
    fn new(table: &'static [Binding], overlay_active: bool) -> NavApp {
        NavApp {
            table,
            overlay_active,
            advance_on: None,
            switch_page_on: None,
            record_commands: false,
            use_row_layout: false,
            seen: Vec::new(),
            node_count: 1,
        }
    }
}

impl App for NavApp {
    type Message = Command;
    type Control = NodeCtrl;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(cmd) = message {
            self.seen.push(cmd);
        }
    }

    fn view(&self) -> View<NodeCtrl> {
        let leaf_table = if self.overlay_active {
            OVERLAY_BINDINGS
        } else {
            &[]
        };
        let mut root_ctrl = NodeCtrl::plain("root");
        root_ctrl.is_row = self.use_row_layout;
        let mut root = View::new(Key::new(0), root_ctrl).region();
        for idx in 1..self.node_count {
            let mut item = NodeCtrl::plain("item");
            item.record_commands = self.record_commands;
            item.switch_page_on = self.switch_page_on;
            if self.use_row_layout {
                item.fixed_size = Some((40, 30));
            }
            root.push(View::new(Key::new(idx as u64), item));
        }
        let mut leaf = NodeCtrl::plain("leaf");
        leaf.table = leaf_table;
        leaf.advance_on = self.advance_on;
        leaf.record_commands = self.record_commands;
        if self.use_row_layout {
            leaf.fixed_size = Some((40, 30));
        }
        root.push(View::new(Key::new(99), leaf).focused());
        root
    }

    fn bindings(&self) -> &'static [Binding] {
        self.table
    }

    fn command(&self, command: &Command) -> Option<Command> {
        Some(*command)
    }
}

fn make_key(meaning: KeyMeaning, mods: u16, action: KeyAction, usage_id: u16) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, usage_id),
        meaning,
        mods: ModSet::from_bits(mods),
        action,
        time: MonoTime::ZERO,
        synthetic: false,
    }
}

/// Allocates `count` real [`WidgetId`]s from a live [`Runtime`] tree.
fn alloc_widget_ids(count: usize) -> Vec<WidgetId> {
    let mut app = NavApp::new(&[], false);
    app.node_count = count;
    let mut rt = Runtime::new();
    rt.round(&mut app, Input::new(MonoTime::ZERO)).finish(&app);
    let ids = rt.tree().preorder();
    assert_eq!(ids.len(), count + 1);
    ids
}

fn px(v: i32) -> Fx {
    Fx::from_pixels(v).unwrap()
}

fn rect_px(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(Point::new(px(x), px(y)), Size::new(px(w), px(h)).unwrap())
}

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> SplitMix64 {
        SplitMix64 { state: seed }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next() % bound as u64) as usize
        }
    }
}

/// Independent naive reference scan for valid focus targets on `(page, scope)`
/// without calling `FocusTree::tab_order`.
fn naive_valid_targets(tree: &FocusTree, page: PageId, scope: ScopeId) -> Vec<WidgetId> {
    tree.nodes()
        .iter()
        .filter(|n| n.page == page && n.scope == scope && n.focusable && n.visible && n.enabled)
        .map(FocusNode::widget)
        .collect()
}

#[test]
fn effective_gen_synthesizes_window_and_region_and_drops_stale_events() {
    let surface = SurfaceId::new(1);
    let s1 = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let s2 = Stamp::new(Epoch::new(1), FocusGen::new(2));
    let mut app = NavApp::new(FOCUS_NAV_BINDINGS, false);
    app.advance_on = Some(FOCUS_NEXT);
    let mut rt = Runtime::new();

    // Round 1: focus in with stamp (1, 1), region gen 0.
    let mut in1 = Input::new(MonoTime::from_nanos(1));
    in1.events.push(Event::FocusIn { surface, stamp: s1 });
    rt.round(&mut app, in1).finish(&app);
    assert_eq!(
        rt.effective_gen(surface),
        Some((
            EffectiveGen::new(Epoch::new(1), FocusGen::new(1), RegionGen::INITIAL),
            true
        ))
    );

    // Round 2: same-round prior key (Ctrl+]) advances RegionGen; trailing key
    // buffered in the same round carries old round-entry RegionGen and drops.
    // Also verify held keys clear on RegionGen advance (zero stuck keys).
    let mut in2 = Input::new(MonoTime::from_nanos(2));
    in2.events.push(Event::Key {
        surface,
        stamp: s1,
        event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, 0x04),
    });
    in2.events.push(Event::Key {
        surface,
        stamp: s1,
        event: make_key(KeyMeaning::Char(']'), 0x01, KeyAction::Press, 0x30),
    });
    in2.events.push(Event::Key {
        surface,
        stamp: s1,
        event: make_key(KeyMeaning::Char('b'), 0, KeyAction::Press, 0x05),
    });
    let out2 = rt.round(&mut app, in2).finish(&app);
    assert_eq!(rt.counts().dropped_region_generation, 1);
    assert!(rt.held_keys(surface).is_empty());
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.contains("synthetic-release surface 1 usage 7:4"))
    );
    assert_eq!(
        rt.effective_gen(surface),
        Some((
            EffectiveGen::new(Epoch::new(1), FocusGen::new(1), RegionGen::new(1)),
            true
        ))
    );
    assert_eq!(app.seen.len(), 2);
    assert_eq!(app.seen[0].id, INSERT_TEXT);
    assert_eq!(app.seen[1].id, FOCUS_NEXT);

    // Round 3: server advances FocusGen to 2; stale FocusGen=1 and stale
    // Epoch=0 keys are both dropped, while current (1, 2, 1) key succeeds.
    let mut in3 = Input::new(MonoTime::from_nanos(3));
    in3.events.push(Event::FocusOut { surface, stamp: s1 });
    in3.events.push(Event::FocusIn { surface, stamp: s2 });
    in3.events.push(Event::Key {
        surface,
        stamp: Stamp::new(Epoch::new(0), FocusGen::new(2)),
        event: make_key(KeyMeaning::Char('x'), 0, KeyAction::Press, 0x1b),
    });
    in3.events.push(Event::Key {
        surface,
        stamp: s1,
        event: make_key(KeyMeaning::Char('y'), 0, KeyAction::Press, 0x1c),
    });
    in3.events.push(Event::Key {
        surface,
        stamp: s2,
        event: make_key(KeyMeaning::Char('z'), 0, KeyAction::Press, 0x1d),
    });
    rt.round(&mut app, in3).finish(&app);
    assert_eq!(rt.counts().dropped_epoch, 1);
    assert_eq!(rt.counts().dropped_generation, 1);
    assert_eq!(app.seen.last().and_then(|c| c.text), Some('z'));
}

#[test]
fn runtime_integrated_focus_nav_moves_focus_bubbles_and_isolates_background_pages() {
    let surface = SurfaceId::new(1);
    let st = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let page_a = PageId::new(1);
    let page_b = PageId::new(2);
    let scope_a = ScopeId::new(1);
    let scope_b = ScopeId::new(2);
    let reg_a1 = RegionId::new(10);
    let reg_a2 = RegionId::new(11);
    let reg_b1 = RegionId::new(20);

    let mut app = NavApp::new(&[], false);
    app.node_count = 4; // root + 3 items + 1 leaf = 5 widgets in row
    app.record_commands = true;
    app.use_row_layout = true;
    app.switch_page_on = Some((EVALUATE_SELECTION, page_b, scope_b));

    let mut rt = Runtime::new();
    const SANS: &[u8] = include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
    const MONO: &[u8] = include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
    const MATH: &[u8] = include_bytes!("../../text/assets/fonts/firamath/FiraMath-Regular.otf");
    let mut fonts = FontSet::new(SANS, MONO, MATH).unwrap();
    let size = PixelSize::new(300, 100).unwrap();

    // Round 1: build control tree and real layout via finish_with, gain focus.
    let mut in1 = Input::new(MonoTime::from_nanos(1));
    in1.events.push(Event::FocusIn { surface, stamp: st });
    rt.round(&mut app, in1).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    let ids = rt.tree().preorder();
    assert_eq!(ids.len(), 5);
    // Row layout: ids[0]=root, ids[1]=Page A reg_a1, ids[2]=Page A reg_a2,
    // ids[3]=Page B reg_b1, ids[4]=leaf on Page B reg_b1.
    let mut tree = FocusTree::new();
    tree.push(
        FocusNode::new(ids[0], Key::new(0), None, page_a, reg_a1, scope_a).with_focusable(false),
    )
    .unwrap();
    tree.push(FocusNode::new(
        ids[1],
        Key::new(1),
        Some(ids[0]),
        page_a,
        reg_a1,
        scope_a,
    ))
    .unwrap();
    tree.push(FocusNode::new(
        ids[2],
        Key::new(2),
        Some(ids[0]),
        page_a,
        reg_a2,
        scope_a,
    ))
    .unwrap();
    tree.push(FocusNode::new(
        ids[3],
        Key::new(3),
        Some(ids[0]),
        page_b,
        reg_b1,
        scope_b,
    ))
    .unwrap();
    tree.push(FocusNode::new(
        ids[4],
        Key::new(99),
        Some(ids[0]),
        page_b,
        reg_b1,
        scope_b,
    ))
    .unwrap();

    let mut mgr = FocusManager::new(page_a, scope_a, st);
    mgr.request_focus(&tree, ids[0], ids[1]).unwrap();
    rt.attach_focus_nav(surface, tree, mgr);
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(ids[1]));
    assert_eq!(
        rt.region_gen(surface),
        rt.focus_manager(surface).unwrap().region_gen()
    );

    // Round 2: Hold key 'a', then press Ctrl+] (FOCUS_NEXT) crossing reg_a1 -> reg_a2,
    // followed by a trailing key 'b' in the same round.
    // Default framework-nav must move focus ids[1] -> ids[2], advance the
    // single shared RegionGen (0 -> 1), release held key 'a', and drop 'b'.
    let mut in2 = Input::new(MonoTime::from_nanos(2));
    in2.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, 0x04),
    });
    in2.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(KeyMeaning::Char(']'), 0x01, KeyAction::Press, 0x30),
    });
    in2.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(KeyMeaning::Char('b'), 0, KeyAction::Press, 0x05),
    });
    let out2 = rt.round(&mut app, in2).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(ids[2]));
    assert_eq!(rt.region_gen(surface), RegionGen::new(1));
    assert_eq!(
        rt.focus_manager(surface).unwrap().region_gen(),
        rt.region_gen(surface)
    );
    assert_eq!(rt.counts().dropped_region_generation, 1);
    assert!(rt.held_keys(surface).is_empty());
    assert_eq!(rt.tree().state(ids[1]).unwrap().focus_events, vec![false]);
    assert_eq!(rt.tree().state(ids[2]).unwrap().focus_events, vec![true]);
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.contains("handled kosmo.FocusNext by framework-nav"))
    );
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.contains(&format!("focus-lost surface 1 widget {}", ids[1])))
    );
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.contains(&format!("focus-gained surface 1 widget {}", ids[2])))
    );
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.contains("synthetic-release surface 1 usage 7:4"))
    );
    assert_eq!(
        out2.accessibility
            .iter()
            .find(|(s, _)| *s == surface)
            .map(|(_, u)| u.focus),
        Some(accesskit::NodeId(ids[2].to_bits()))
    );

    // Round 3: Spatial navigation via real Runtime layout:
    // - Alt+Left from ids[2] moves back to ids[1] (crossing reg_a2 -> reg_a1, RegionGen 1 -> 2).
    let mut in3 = Input::new(MonoTime::from_nanos(3));
    in3.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(
            KeyMeaning::Named(NamedKey::LEFT),
            0x04,
            KeyAction::Press,
            0x50,
        ),
    });
    rt.round(&mut app, in3).finish(&app);
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(ids[1]));
    assert_eq!(rt.region_gen(surface), RegionGen::new(2));
    assert_eq!(
        rt.focus_manager(surface).unwrap().region_gen(),
        rt.region_gen(surface)
    );

    // Round 4: Alt+Up at top edge has no candidate -> framework-nav declines
    // (Unhandled) and bubbles FOCUS_UP to app.command!
    app.seen.clear();
    let mut in4 = Input::new(MonoTime::from_nanos(4));
    in4.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(
            KeyMeaning::Named(NamedKey::UP),
            0x04,
            KeyAction::Press,
            0x52,
        ),
    });
    let out4 = rt.round(&mut app, in4).finish(&app);
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(ids[1]));
    assert_eq!(app.seen.len(), 1);
    assert_eq!(app.seen[0].id, FOCUS_UP);
    assert!(
        out4.record
            .lines()
            .iter()
            .any(|l| l.contains("handled kosmo.FocusUp by app"))
    );

    // Round 5: Control on Page A triggers page switch (Execute -> page_b, scope_b)
    // followed by a trailing key 'x' in the same round:
    // Runtime::region_gen advances (2 -> 3), trailing key drops with
    // Dropped::RegionGeneration, and focus lands on Page B (ids[3]).
    let page_a_state_before = rt.tree().state(ids[1]).unwrap().commands.len();
    let page_a2_state_before = rt.tree().state(ids[2]).unwrap().commands.len();
    let mut in5 = Input::new(MonoTime::from_nanos(5));
    in5.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(
            KeyMeaning::Named(NamedKey::EXECUTE),
            0,
            KeyAction::Press,
            0x28,
        ),
    });
    in5.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(KeyMeaning::Char('x'), 0, KeyAction::Press, 0x1b),
    });
    let out5 = rt.round(&mut app, in5).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    assert_eq!(rt.focus_manager(surface).unwrap().active_page(), page_b);
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(ids[3]));
    assert_eq!(rt.region_gen(surface), RegionGen::new(3));
    assert_eq!(
        rt.focus_manager(surface).unwrap().region_gen(),
        rt.region_gen(surface)
    );
    assert_eq!(rt.counts().dropped_region_generation, 2);
    assert_eq!(
        rt.tree()
            .state(ids[1])
            .unwrap()
            .focus_events
            .last()
            .copied(),
        Some(false)
    );
    assert_eq!(rt.tree().state(ids[3]).unwrap().focus_events, vec![true]);
    assert!(
        out5.record
            .lines()
            .iter()
            .any(|l| l.contains(&format!("focus-lost surface 1 widget {}", ids[1])))
    );
    assert!(
        out5.record
            .lines()
            .iter()
            .any(|l| l.contains(&format!("focus-gained surface 1 widget {}", ids[3])))
    );
    assert_eq!(
        out5.accessibility
            .iter()
            .find(|(s, _)| *s == surface)
            .map(|(_, u)| u.focus),
        Some(accesskit::NodeId(ids[3].to_bits()))
    );

    // Round 6: While Page B is active, typing 'z' goes ONLY to Page B's focused
    // control (ids[3]); background Page A controls (ids[1], ids[2]) receive 0 commands.
    let mut in6 = Input::new(MonoTime::from_nanos(6));
    in6.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(KeyMeaning::Char('z'), 0, KeyAction::Press, 0x1d),
    });
    rt.round(&mut app, in6).finish(&app);
    assert_eq!(rt.tree().state(ids[3]).unwrap().commands, &[INSERT_TEXT]);
    assert_eq!(
        rt.tree().state(ids[1]).unwrap().commands.len(),
        page_a_state_before + 1
    ); // only Execute from round 5
    assert_eq!(
        rt.tree().state(ids[2]).unwrap().commands.len(),
        page_a2_state_before
    );

    // Switching back to Page A via Runtime::switch_page restores saved ids[1],
    // keeps FocusTable & FocusManager RegionGen equal (3 -> 4), clears any held
    // keys, and drains queued synthetic-release lines into the next round record.
    let mut press_in = Input::new(MonoTime::from_nanos(7));
    press_in.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(KeyMeaning::Char('k'), 0, KeyAction::Press, 0x0e),
    });
    rt.round(&mut app, press_in).finish(&app);
    assert_eq!(
        rt.held_keys(surface),
        vec![HidUsage::new(0x07, 0x0e), HidUsage::new(0x07, 0x1d)]
    );

    let restored = rt.switch_page(surface, page_a, scope_a).unwrap().unwrap();
    assert_eq!(restored.current_widget, Some(ids[1]));
    assert_eq!(rt.region_gen(surface), RegionGen::new(4));
    assert_eq!(
        rt.focus_manager(surface).unwrap().region_gen(),
        rt.region_gen(surface)
    );
    assert!(rt.held_keys(surface).is_empty());

    let out_after_switch = rt
        .round(&mut app, Input::new(MonoTime::from_nanos(8)))
        .finish(&app);
    assert!(
        out_after_switch
            .record
            .lines()
            .iter()
            .any(|l| l.contains("synthetic-release surface 1 usage 7:e"))
    );
    assert!(
        out_after_switch
            .record
            .lines()
            .iter()
            .any(|l| l.contains("synthetic-release surface 1 usage 7:1d"))
    );
}

#[test]
fn page_switch_restores_saved_focus_and_falls_back_when_target_gone() {
    let ids = alloc_widget_ids(8);
    let page_a = PageId::new(1);
    let page_b = PageId::new(2);
    let scope_a = ScopeId::new(1);
    let scope_b = ScopeId::new(2);
    let reg_a1 = RegionId::new(10);
    let reg_a2 = RegionId::new(11);
    let reg_b1 = RegionId::new(20);

    let mut tree = FocusTree::new();
    tree.push(
        FocusNode::new(ids[0], Key::new(0), None, page_a, reg_a1, scope_a).with_focusable(false),
    )
    .unwrap();
    for (idx, (key_v, reg)) in [(1, reg_a1), (2, reg_a1), (3, reg_a2)]
        .into_iter()
        .enumerate()
    {
        tree.push(FocusNode::new(
            ids[idx + 1],
            Key::new(key_v),
            Some(ids[0]),
            page_a,
            reg,
            scope_a,
        ))
        .unwrap();
    }
    for (idx, key_v) in [10, 11].into_iter().enumerate() {
        tree.push(FocusNode::new(
            ids[idx + 4],
            Key::new(key_v),
            Some(ids[0]),
            page_b,
            reg_b1,
            scope_b,
        ))
        .unwrap();
    }

    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut mgr = FocusManager::new(page_a, scope_a, stamp);
    mgr.set_region_default(reg_a1, Key::new(1));

    let tr = mgr.request_focus(&tree, ids[0], ids[2]).unwrap();
    assert_eq!(tr.current_widget, Some(ids[2]));
    assert_eq!(tr.current_region, Some(reg_a1));

    // Background page B cannot receive focus requests while page A is active.
    assert_eq!(
        mgr.request_focus(&tree, ids[0], ids[4]),
        Err(FocusError::OutsideScope)
    );
    assert!(filter_focus_chain(&tree, page_a, scope_a, None, Some(ids[4])).is_empty());

    // Switch to Page B -> focuses first valid control on Page B (ids[4]), saves (reg_a1, key=2).
    let sw_b = mgr.switch_page(&tree, page_b, scope_b).unwrap();
    assert_eq!(sw_b.current_widget, Some(ids[4]));
    assert!(sw_b.region_changed);
    assert_eq!(mgr.saved_for_page(page_a), Some((reg_a1, Key::new(2))));
    assert!(matches!(sw_b.events.first(), Some(FocusEvent::Lost(_))));
    assert!(matches!(sw_b.events.last(), Some(FocusEvent::Gained(_))));

    // Move to second control on Page B (ids[5]).
    mgr.focus_tab(&tree, true).unwrap();
    assert_eq!(mgr.focused(), Some(ids[5]));

    // Switch back to Page A -> exact saved focus ids[2] restored!
    let sw_a = mgr.switch_page(&tree, page_a, scope_a).unwrap();
    assert_eq!(sw_a.current_widget, Some(ids[2]));
    assert_eq!(mgr.active_region(), Some(reg_a1));

    // Switch to Page B, then disable ids[2] on Page A and switch back:
    // must fall back deterministically to reg_a1's default (key=1 -> ids[1]).
    mgr.switch_page(&tree, page_b, scope_b).unwrap();
    assert_eq!(mgr.focused(), Some(ids[5]));
    tree.get_mut(ids[2]).unwrap().enabled = false;
    let sw_a_fallback = mgr.switch_page(&tree, page_a, scope_a).unwrap();
    assert_eq!(sw_a_fallback.current_widget, Some(ids[1]));
    assert_eq!(mgr.active_region(), Some(reg_a1));
}

#[test]
fn focus_chain_permissions_enforce_subtree_reclaim_handoff_and_requester_state() {
    let ids = alloc_widget_ids(8);
    // ids[0] (root, scope_a)
    // ├── ids[1] (branch A, scope_a)
    // │   ├── ids[2] (leaf A1, scope_a)
    // │   └── ids[3] (leaf A2, scope_a)
    // └── ids[4] (branch B, scope_a)
    //     ├── ids[5] (leaf B1, scope_a)
    //     └── ids[6] (foreign-scope node, scope_other)
    let page = PageId::new(1);
    let scope_a = ScopeId::new(1);
    let scope_other = ScopeId::new(2);
    let reg_a = RegionId::new(1);
    let reg_b = RegionId::new(2);

    let mut tree = FocusTree::new();
    let specs = [
        (ids[0], None, reg_a, scope_a),
        (ids[1], Some(ids[0]), reg_a, scope_a),
        (ids[2], Some(ids[1]), reg_a, scope_a),
        (ids[3], Some(ids[1]), reg_a, scope_a),
        (ids[4], Some(ids[0]), reg_b, scope_a),
        (ids[5], Some(ids[4]), reg_b, scope_a),
        (ids[6], Some(ids[4]), reg_b, scope_other),
    ];
    for (idx, (w, parent, reg, sc)) in specs.into_iter().enumerate() {
        tree.push(FocusNode::new(
            w,
            Key::new(idx as u64),
            parent,
            page,
            reg,
            sc,
        ))
        .unwrap();
    }

    let mut mgr = FocusManager::new(page, scope_a, Stamp::new(Epoch::new(1), FocusGen::new(1)));
    mgr.request_focus(&tree, ids[0], ids[1]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[1]));

    // Current holder hands off focus to descendant.
    mgr.request_focus(&tree, ids[1], ids[2]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[2]));

    // Sibling branch B tries to steal focus -> PermissionDenied.
    let gen_before = mgr.region_gen();
    assert_eq!(
        mgr.request_focus(&tree, ids[4], ids[5]),
        Err(FocusError::PermissionDenied)
    );
    assert_eq!(mgr.focused(), Some(ids[2]));
    assert_eq!(mgr.region_gen(), gen_before);

    // Foreign-scope node cannot transfer focus into active scope -> PermissionDenied.
    assert_eq!(
        mgr.request_focus(&tree, ids[6], ids[5]),
        Err(FocusError::PermissionDenied)
    );

    // Hidden or disabled ancestor cannot transfer focus -> PermissionDenied.
    tree.get_mut(ids[1]).unwrap().visible = false;
    assert_eq!(
        mgr.request_focus(&tree, ids[1], ids[3]),
        Err(FocusError::PermissionDenied)
    );
    tree.get_mut(ids[1]).unwrap().visible = true;
    tree.get_mut(ids[1]).unwrap().enabled = false;
    assert_eq!(
        mgr.request_focus(&tree, ids[1], ids[3]),
        Err(FocusError::PermissionDenied)
    );
    tree.get_mut(ids[1]).unwrap().enabled = true;

    // Non-direct ancestor jump denied; direct ancestor return allowed.
    assert_eq!(
        mgr.request_focus(&tree, ids[2], ids[0]),
        Err(FocusError::PermissionDenied)
    );
    mgr.request_focus(&tree, ids[2], ids[1]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[1]));

    // Ancestor root reclaims focus to branch B.
    mgr.request_focus(&tree, ids[1], ids[2]).unwrap();
    mgr.request_focus(&tree, ids[0], ids[5]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[5]));
    assert_eq!(mgr.active_region(), Some(reg_b));

    // Permission-filtered focus chain respects permitted_root.
    assert_eq!(
        filter_focus_chain(&tree, page, scope_a, Some(ids[4]), Some(ids[5])),
        vec![ids[5], ids[4]]
    );
    assert!(filter_focus_chain(&tree, page, scope_a, Some(ids[1]), Some(ids[5])).is_empty());
}

#[test]
fn focus_tree_enforces_preorder_and_tab_order_handles_ties_and_scope_policies() {
    let ids = alloc_widget_ids(10);
    let page = PageId::new(1);
    let scope_main = ScopeId::new(1);
    let scope_modal = ScopeId::new(2);
    let scope_custom = ScopeId::new(3);
    let reg = RegionId::new(1);

    let mut tree = FocusTree::new();
    // Out-of-order parent rejected with InvalidTreeOrder.
    assert_eq!(
        tree.push(FocusNode::new(
            ids[1],
            Key::new(1),
            Some(ids[0]),
            page,
            reg,
            scope_main
        )),
        Err(FocusError::InvalidTreeOrder)
    );

    // True tree-preorder violation: adding a child of an earlier sibling after
    // a later sibling has already been inserted must be rejected.
    let mut preorder_check = FocusTree::new();
    preorder_check
        .push(FocusNode::new(
            ids[0],
            Key::new(0),
            None,
            page,
            reg,
            scope_main,
        ))
        .unwrap();
    preorder_check
        .push(FocusNode::new(
            ids[1],
            Key::new(1),
            Some(ids[0]),
            page,
            reg,
            scope_main,
        ))
        .unwrap();
    preorder_check
        .push(FocusNode::new(
            ids[2],
            Key::new(2),
            Some(ids[0]),
            page,
            reg,
            scope_main,
        ))
        .unwrap();
    assert_eq!(
        preorder_check.push(FocusNode::new(
            ids[3],
            Key::new(3),
            Some(ids[1]),
            page,
            reg,
            scope_main,
        )),
        Err(FocusError::InvalidTreeOrder)
    );

    // Valid preorder insertions including tab_index = Some(0) and two equal
    // valid controls sharing tab_index = Some(1) to test preorder tie-break.
    tree.push(
        FocusNode::new(ids[0], Key::new(0), None, page, reg, scope_main).with_focusable(false),
    )
    .unwrap();
    // Duplicate widget rejected with InvalidTreeOrder.
    assert_eq!(
        tree.push(FocusNode::new(
            ids[0],
            Key::new(0),
            None,
            page,
            reg,
            scope_main
        )),
        Err(FocusError::InvalidTreeOrder)
    );

    let rows = [
        (ids[1], scope_main, true, true, true, None), // implicit preorder
        (ids[2], scope_main, true, false, true, Some(0)), // hidden (skipped)
        (ids[3], scope_main, true, true, false, Some(0)), // disabled (skipped)
        (ids[4], scope_main, true, true, true, Some(1)), // tab_index=1 (first in preorder)
        (ids[5], scope_main, true, true, true, Some(0)), // tab_index=0 (valid -> first!)
        (ids[6], scope_main, true, true, true, Some(1)), // tab_index=1 (second in preorder)
        (ids[7], scope_modal, true, true, true, None), // modal #1
        (ids[8], scope_modal, true, true, true, None), // modal #2
        (ids[9], scope_custom, true, true, true, None), // custom policy scope
    ];
    for (idx, (w, sc, foc, vis, en, ti)) in rows.into_iter().enumerate() {
        tree.push(
            FocusNode::new(w, Key::new((idx + 1) as u64), Some(ids[0]), page, reg, sc)
                .with_focusable(foc)
                .with_visible(vis)
                .with_enabled(en)
                .with_tab_index(ti),
        )
        .unwrap();
    }

    // Expected Tab order in scope_main:
    // Some(0) (ids[5]), Some(1) preorder #1 (ids[4]), Some(1) preorder #2 (ids[6]), implicit (ids[1]).
    let expected = [ids[5], ids[4], ids[6], ids[1]];
    assert_eq!(tree.tab_order(page, scope_main), expected);

    // Forward and backward are exact inverses under Wrap.
    for i in 0..expected.len() {
        let next = tab_next(&tree, page, scope_main, Some(expected[i]), ScopeWrap::Wrap).unwrap();
        assert_eq!(next, expected[(i + 1) % expected.len()]);
        let back = tab_prev(&tree, page, scope_main, Some(next), ScopeWrap::Wrap).unwrap();
        assert_eq!(back, expected[i]);
    }

    // FocusManager scope policy table enforces Clamp on main, Wrap on modal,
    // and Custom bubbling on custom scope without caller passing wrap flags.
    let st = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut mgr = FocusManager::new(page, scope_main, st);
    mgr.set_scope_wrap(scope_main, ScopeWrap::Clamp);
    mgr.set_scope_policy(scope_modal, NavPolicy::TabOrder, ScopeWrap::Wrap);
    mgr.set_scope_policy(scope_custom, NavPolicy::Custom, ScopeWrap::Clamp);

    mgr.request_focus(&tree, ids[0], ids[1]).unwrap();
    assert_eq!(mgr.focus_tab(&tree, true).unwrap(), None); // clamped at end
    mgr.request_focus(&tree, ids[0], ids[5]).unwrap();
    assert_eq!(mgr.focus_tab(&tree, false).unwrap(), None); // clamped at start

    mgr.switch_page(&tree, page, scope_modal).unwrap();
    assert_eq!(mgr.focused(), Some(ids[7]));
    assert_eq!(
        mgr.focus_tab(&tree, true).unwrap().unwrap().current_widget,
        Some(ids[8])
    );
    assert_eq!(
        mgr.focus_tab(&tree, true).unwrap().unwrap().current_widget,
        Some(ids[7])
    );

    mgr.switch_page(&tree, page, scope_custom).unwrap();
    assert_eq!(mgr.focus_tab(&tree, true).unwrap(), None);
}

#[test]
fn spatial_navigation_covers_scroll_overlap_partial_clip_tiebreak_zerosize_and_overflow() {
    let ids = alloc_widget_ids(11);
    let page = PageId::new(1);
    let scope = ScopeId::new(1);
    let reg1 = RegionId::new(1);
    let reg2 = RegionId::new(2);

    let mut tree = FocusTree::new();
    tree.push(FocusNode::new(ids[0], Key::new(0), None, page, reg1, scope).with_focusable(false))
        .unwrap();
    for idx in 1..=9 {
        let reg = if idx == 4 { reg2 } else { reg1 };
        tree.push(FocusNode::new(
            ids[idx],
            Key::new(idx as u64),
            Some(ids[0]),
            page,
            reg,
            scope,
        ))
        .unwrap();
    }

    // 1. Scroll container with non-zero scroll offset (scroll.x = 100):
    //    viewport = (0, 0, 200, 200)
    //    ids[1]: content x=20..60   -> scrolled x=-80..-40 (scrolled OUT of viewport!)
    //    ids[2]: content x=110..150 -> scrolled x=10..50   (visible origin)
    //    ids[3]: content x=170..210 -> scrolled x=70..110  (visible right neighbor)
    //    ids[4]: content x=280..340 -> scrolled x=180..240 -> partially clipped to x=180..200!
    //    ids[5]: content x=130..170, y=10..40 -> primary-axis partial overlap with ids[2] on Right
    //    ids[6]: zero-size box (0x30) at x=155, y=10 -> must be skipped
    //    ids[7], ids[8]: symmetric candidates below ids[2] (same gap, same perp dist) -> preorder wins (ids[7])
    let mut layout = LayoutResult::new();
    let root_idx = layout
        .push(LayoutBox {
            widget: ids[0],
            parent: None,
            rect: rect_px(0, 0, 200, 200),
            scroll: Point::new(px(100), px(0)),
            draws: false,
        })
        .unwrap();
    for (widget, rect) in [
        (ids[1], rect_px(20, 10, 40, 30)),  // scrolled out completely
        (ids[2], rect_px(110, 10, 40, 30)), // scrolled visible: (10, 10, 40x30)
        (ids[3], rect_px(170, 10, 40, 30)), // scrolled visible: (70, 10, 40x30)
        (ids[4], rect_px(280, 10, 60, 30)), // partially clipped visible: (180, 10, 20x30)
        (ids[5], rect_px(130, 10, 40, 30)), // overlaps ids[2] on X: primary_gap == 0!
        (ids[6], rect_px(155, 10, 0, 30)),  // zero width -> skipped
        (ids[7], rect_px(110, 80, 15, 20)), // symmetric Down from ids[2] (cx=117.5 vs 130)
        (ids[8], rect_px(135, 80, 15, 20)), // symmetric Down from ids[2] (cx=142.5 vs 130)
    ] {
        layout
            .push(LayoutBox {
                widget,
                parent: Some(root_idx),
                rect,
                scroll: Point::default(),
                draws: true,
            })
            .unwrap();
    }

    // Scrolled-out ids[1] is NEVER selected when moving Left from ids[2] (bubbles None).
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[2], NavDirection::Left).unwrap(),
        None
    );
    // Moving Right from ids[2]: primary-axis overlapping ids[5] has primary_gap=0 < ids[3]'s gap=20
    // and zero-size ids[6] is skipped!
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[2], NavDirection::Right).unwrap(),
        Some(ids[5])
    );
    // From ids[3], moving Right selects partially clipped ids[4] (visible 20x30).
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[3], NavDirection::Right).unwrap(),
        Some(ids[4])
    );
    // Symmetric candidates ids[7] and ids[8] below ids[2]: identical overlap, gap,
    // and perpendicular center distance -> earlier tree preorder (ids[7]) breaks tie!
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[2], NavDirection::Down).unwrap(),
        Some(ids[7])
    );
    // Scrolled-out origin (ids[1]) has empty visible rect -> returns Ok(None) cleanly.
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[1], NavDirection::Right).unwrap(),
        None
    );

    // Isolated zero-width candidate closer than ids[3] (without overlapping ids[5]):
    // zero-width ids[6] at x=155..155 is strictly closer than ids[3] at x=170..210,
    // yet must be skipped so navigation selects ids[3].
    let mut zero_layout = LayoutResult::new();
    let z_root = zero_layout
        .push(LayoutBox {
            widget: ids[0],
            parent: None,
            rect: rect_px(0, 0, 200, 200),
            scroll: Point::new(px(100), px(0)),
            draws: false,
        })
        .unwrap();
    for (widget, rect) in [
        (ids[2], rect_px(110, 10, 40, 30)),
        (ids[6], rect_px(155, 10, 0, 30)),
        (ids[3], rect_px(170, 10, 40, 30)),
    ] {
        zero_layout
            .push(LayoutBox {
                widget,
                parent: Some(z_root),
                rect,
                scroll: Point::default(),
                draws: true,
            })
            .unwrap();
    }
    assert_eq!(
        spatial_navigate(
            &zero_layout,
            &tree,
            page,
            scope,
            ids[2],
            NavDirection::Right
        )
        .unwrap(),
        Some(ids[3])
    );

    // 2. GenerationExhausted propagates cleanly from focus_spatial (consistent with focus_tab).
    let st = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut mgr_sat_prep = FocusManager::from_effective_gen(
        page,
        scope,
        EffectiveGen::from_stamp(st, RegionGen::new(u64::MAX - 1)),
    );
    mgr_sat_prep.request_focus(&tree, ids[0], ids[3]).unwrap();
    assert_eq!(mgr_sat_prep.region_gen(), RegionGen::new(u64::MAX));
    assert_eq!(
        mgr_sat_prep.focus_spatial(&layout, &tree, NavDirection::Right),
        Err(FocusError::GenerationExhausted)
    );
    assert_eq!(mgr_sat_prep.focused(), Some(ids[3]));

    // 3. Coordinates near Fx::MAX trigger LayoutError::Overflow without panic.
    let mut overflow_layout = LayoutResult::new();
    let ov_root = overflow_layout
        .push(LayoutBox {
            widget: ids[0],
            parent: None,
            rect: Rect::new(
                Point::new(Fx::from_units(i32::MAX - 10), Fx::ZERO),
                Size::new(Fx::from_units(10), Fx::from_units(20)).unwrap(),
            ),
            scroll: Point::default(),
            draws: false,
        })
        .unwrap();
    overflow_layout
        .push(LayoutBox {
            widget: ids[2],
            parent: Some(ov_root),
            rect: Rect::new(
                Point::new(Fx::from_units(100), Fx::ZERO),
                Size::new(Fx::from_units(10), Fx::from_units(10)).unwrap(),
            ),
            scroll: Point::default(),
            draws: true,
        })
        .unwrap();
    assert_eq!(
        spatial_navigate(
            &overflow_layout,
            &tree,
            page,
            scope,
            ids[2],
            NavDirection::Right
        ),
        Err(LayoutError::Overflow)
    );
    assert_eq!(
        mgr_sat_prep.focus_spatial(&overflow_layout, &tree, NavDirection::Right),
        Err(FocusError::Layout(LayoutError::Overflow))
    );
}

fn run_seeded_random_nav_bytes() -> Vec<u8> {
    let ids = alloc_widget_ids(10);
    let surface = SurfaceId::new(1);
    let pages = [PageId::new(1), PageId::new(2)];
    let scopes = [ScopeId::new(1), ScopeId::new(2)];
    let regions = [RegionId::new(1), RegionId::new(2), RegionId::new(3)];
    // Exact byte trace: 1000 groups * 64 steps * 34 bytes = ~2.18 MB in memory.
    let mut trace = Vec::with_capacity((GROUPS_RANDOM_NAV as usize) * STEPS_PER_GROUP * 34);

    for group in 0..GROUPS_RANDOM_NAV {
        let mut rng = SplitMix64::new(SEED_RANDOM_NAV.wrapping_add(group));
        let mut tree = FocusTree::new();
        let mut layout = LayoutResult::new();
        let root_idx = layout
            .push(LayoutBox {
                widget: ids[0],
                parent: None,
                rect: rect_px(0, 0, 400, 300),
                scroll: Point::default(),
                draws: false,
            })
            .unwrap();
        tree.push(
            FocusNode::new(ids[0], Key::new(0), None, pages[0], regions[0], scopes[0])
                .with_focusable(false),
        )
        .unwrap();
        for i in 1..=8 {
            let p_idx = usize::from(i > 4);
            let r_idx = if p_idx == 0 { usize::from(i > 2) } else { 2 };
            let col = ((i - 1) % 2) as i32;
            let row = (((i - 1) / 2) % 2) as i32;
            tree.push(
                FocusNode::new(
                    ids[i],
                    Key::new(i as u64),
                    Some(ids[0]),
                    pages[p_idx],
                    regions[r_idx],
                    scopes[p_idx],
                )
                .with_tab_index((i % 3 == 0).then_some(i as u32)),
            )
            .unwrap();
            layout
                .push(LayoutBox {
                    widget: ids[i],
                    parent: Some(root_idx),
                    rect: rect_px(10 + col * 80, 10 + row * 60, 60, 40),
                    scroll: Point::default(),
                    draws: true,
                })
                .unwrap();
        }

        // Real Runtime exercises FocusTable + attached FocusTree/FocusManager
        // sharing a single RegionGen source of truth, plus held-key release on
        // both window and region focus transitions.
        let mut app = NavApp::new(&[], false);
        let mut rt = Runtime::new();
        let mut fg = 1_u64;
        let mut surface_holds = true;
        let mut init_in = Input::new(MonoTime::ZERO);
        init_in.events.push(Event::FocusIn {
            surface,
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(fg)),
        });
        rt.round(&mut app, init_in).finish(&app);

        let mut mgr = FocusManager::new(
            pages[0],
            scopes[0],
            Stamp::new(Epoch::new(1), FocusGen::new(fg)),
        );
        mgr.set_region_default(regions[0], Key::new(1));
        mgr.set_scope_wrap(scopes[0], ScopeWrap::Wrap);
        mgr.set_scope_wrap(scopes[1], ScopeWrap::Clamp);
        rt.attach_focus_nav(surface, tree, mgr);
        rt.reconcile_focus(surface).unwrap();

        for step in 0..STEPS_PER_GROUP {
            let cur_st = Stamp::new(Epoch::new(1), FocusGen::new(fg));
            match rng.below(10) {
                0 => {
                    if surface_holds {
                        let mut inp = Input::new(MonoTime::from_nanos((step as u64) * 2 + 1));
                        inp.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, 0x04),
                        });
                        inp.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char(']'), 0x01, KeyAction::Press, 0x30),
                        });
                        rt.round(&mut app, inp).finish(&app);
                    }
                }
                1 => {
                    if surface_holds {
                        let mut inp = Input::new(MonoTime::from_nanos((step as u64) * 2 + 1));
                        inp.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, 0x04),
                        });
                        inp.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char('['), 0x01, KeyAction::Press, 0x2f),
                        });
                        rt.round(&mut app, inp).finish(&app);
                    }
                }
                2 => {
                    let dir = [
                        NavDirection::Up,
                        NavDirection::Down,
                        NavDirection::Left,
                        NavDirection::Right,
                    ][rng.below(4)];
                    // Query spatial target with the synthetic test layout and
                    // apply via Runtime::request_focus so Runtime owns RegionGen
                    // advancement and clears held keys when regions change.
                    let candidate = {
                        let mgr_ref = rt.focus_manager(surface).unwrap();
                        let tree_ref = rt.focus_tree(surface).unwrap();
                        mgr_ref.focused().and_then(|origin| {
                            spatial_navigate(
                                &layout,
                                tree_ref,
                                mgr_ref.active_page(),
                                mgr_ref.active_scope(),
                                origin,
                                dir,
                            )
                            .ok()
                            .flatten()
                        })
                    };
                    if let Some(target) = candidate {
                        let _ = rt.request_focus(surface, ids[0], target);
                    }
                }
                3 => {
                    if surface_holds {
                        let mut press = Input::new(MonoTime::from_nanos((step as u64) * 2 + 1));
                        press.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char('k'), 0, KeyAction::Press, 0x0e),
                        });
                        rt.round(&mut app, press).finish(&app);
                    }
                    let next_p = rng.below(2);
                    let prev_rg = rt.region_gen(surface);
                    let _ = rt.switch_page(surface, pages[next_p], scopes[next_p]);
                    if rt.region_gen(surface) != prev_rg {
                        assert!(rt.held_keys(surface).is_empty(), "group {group}");
                    }
                }
                4 => {
                    let req = ids[rng.below(9)];
                    let tgt = ids[1 + rng.below(8)];
                    let prev_rg = rt.region_gen(surface);
                    let _ = rt.request_focus(surface, req, tgt);
                    if rt.region_gen(surface) != prev_rg {
                        assert!(rt.held_keys(surface).is_empty(), "group {group}");
                    }
                }
                5 => {
                    let idx = 1 + rng.below(8);
                    if let Some(node) = rt.focus_tree_mut(surface).unwrap().get_mut(ids[idx]) {
                        node.visible = !node.visible;
                    }
                    rt.reconcile_focus(surface).unwrap();
                }
                6 => {
                    let idx = 1 + rng.below(8);
                    if let Some(node) = rt.focus_tree_mut(surface).unwrap().get_mut(ids[idx]) {
                        node.enabled = !node.enabled;
                    }
                    rt.reconcile_focus(surface).unwrap();
                }
                7 => {
                    // Remove a random non-root widget and reconcile via Runtime!
                    let idx = 1 + rng.below(8);
                    if rt.focus_tree_mut(surface).unwrap().remove(ids[idx]) {
                        rt.reconcile_focus(surface).unwrap();
                    }
                }
                8 => {
                    // Real FocusTable FocusOut / FocusIn with held key press ->
                    // leaving focus MUST clear held_keys (zero stuck keys).
                    let mut inp = Input::new(MonoTime::from_nanos((step as u64) * 2 + 1));
                    if surface_holds {
                        inp.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char('k'), 0, KeyAction::Press, 0x0e),
                        });
                        inp.events.push(Event::FocusOut {
                            surface,
                            stamp: cur_st,
                        });
                        surface_holds = false;
                    } else {
                        fg += 1;
                        let next_st = Stamp::new(Epoch::new(1), FocusGen::new(fg));
                        inp.events.push(Event::FocusIn {
                            surface,
                            stamp: next_st,
                        });
                        surface_holds = true;
                    }
                    rt.round(&mut app, inp).finish(&app);
                    if !surface_holds {
                        assert!(rt.held_keys(surface).is_empty(), "group {group}");
                    }
                }
                _ => {
                    // Toggle active scope Wrap/Clamp dynamically and invoke Ctrl+]/Ctrl+[.
                    let mgr_mut = rt.focus_manager_mut(surface).unwrap();
                    let cur_sc = mgr_mut.active_scope();
                    let next_wrap = if mgr_mut.scope_wrap(cur_sc) == ScopeWrap::Wrap {
                        ScopeWrap::Clamp
                    } else {
                        ScopeWrap::Wrap
                    };
                    mgr_mut.set_scope_wrap(cur_sc, next_wrap);
                    if surface_holds {
                        let ch = if rng.below(2) == 0 { ']' } else { '[' };
                        let usage = if ch == ']' { 0x30 } else { 0x2f };
                        let mut inp = Input::new(MonoTime::from_nanos((step as u64) * 2 + 1));
                        inp.events.push(Event::Key {
                            surface,
                            stamp: cur_st,
                            event: make_key(KeyMeaning::Char(ch), 0x01, KeyAction::Press, usage),
                        });
                        rt.round(&mut app, inp).finish(&app);
                    }
                }
            }

            // Single source of truth: FocusTable and FocusManager RegionGen must match.
            let mgr_ref = rt.focus_manager(surface).unwrap();
            let tree_ref = rt.focus_tree(surface).unwrap();
            assert_eq!(
                rt.region_gen(surface),
                mgr_ref.region_gen(),
                "group {group}"
            );

            // Independent naive reference check (does NOT call tree.tab_order).
            let valid_targets =
                naive_valid_targets(tree_ref, mgr_ref.active_page(), mgr_ref.active_scope());
            if valid_targets.is_empty() {
                assert_eq!(mgr_ref.focused(), None, "group {group}");
            } else {
                let focused = mgr_ref.focused().expect("valid target must be focused");
                let node = tree_ref.get(focused).expect("focused widget must exist");
                assert!(
                    node.focusable && node.visible && node.enabled,
                    "group {group}"
                );
                assert_eq!(node.page, mgr_ref.active_page(), "group {group}");
                assert_eq!(node.scope, mgr_ref.active_scope(), "group {group}");
                assert!(valid_targets.contains(&focused), "group {group}");
            }

            // Serialize exact step state verbatim for byte-for-byte determinism comparison.
            trace.extend_from_slice(
                &mgr_ref
                    .focused()
                    .map_or(0_u64, WidgetId::to_bits)
                    .to_le_bytes(),
            );
            trace.extend_from_slice(&mgr_ref.active_page().get().to_le_bytes());
            trace.extend_from_slice(&mgr_ref.active_scope().get().to_le_bytes());
            trace.extend_from_slice(&rt.region_gen(surface).get().to_le_bytes());
            trace.push(u8::from(surface_holds));
            trace.push(rt.held_keys(surface).len() as u8);
        }
    }
    trace
}

#[test]
fn seeded_random_navigation_always_lands_on_valid_target() {
    let first = run_seeded_random_nav_bytes();
    let second = run_seeded_random_nav_bytes();
    assert_eq!(
        first.len(),
        (GROUPS_RANDOM_NAV as usize) * STEPS_PER_GROUP * 34
    );
    assert_eq!(first, second);
}

#[test]
fn all_framework_commands_are_reachable_by_key() {
    // 0.1 MINIMAL_KEY_MAP remains 9 bindings and conflict-free.
    assert_eq!(MINIMAL_KEY_MAP.len(), 9);
    assert_eq!(FOCUS_NAV_BINDINGS.len(), 6);
    assert_eq!(OVERLAY_BINDINGS.len(), 1);
    assert_eq!(check_table(MINIMAL_KEY_MAP), Ok(()));
    assert_eq!(check_table(FOCUS_NAV_BINDINGS), Ok(()));
    assert_eq!(check_table(OVERLAY_BINDINGS), Ok(()));
    let mut combined = MINIMAL_KEY_MAP.to_vec();
    combined.extend_from_slice(FOCUS_NAV_BINDINGS);
    assert_eq!(check_table(&combined), Ok(()));

    let surface = SurfaceId::new(1);
    let st = Stamp::new(Epoch::new(1), FocusGen::new(1));

    // All 14 non-overlay framework commands reachable through MINIMAL + FOCUS_NAV.
    let mut app = NavApp::new(FOCUS_NAV_BINDINGS, false);
    let mut rt = Runtime::new();
    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn { surface, stamp: st });
    rt.round(&mut app, init).finish(&app);

    let cases: &[(KeyMeaning, u16, CommandId, bool)] = &[
        (KeyMeaning::Named(NamedKey::LEFT), 0x00, MOVE_LEFT, true),
        (KeyMeaning::Named(NamedKey::RIGHT), 0x00, MOVE_RIGHT, true),
        (
            KeyMeaning::Named(NamedKey::DELETE),
            0x00,
            DELETE_BACKWARD,
            true,
        ),
        (
            KeyMeaning::Named(NamedKey::EXECUTE),
            0x00,
            EVALUATE_SELECTION,
            false,
        ),
        (KeyMeaning::Named(NamedKey::CANCEL), 0x00, CANCEL_JOB, false),
        (KeyMeaning::Char('a'), 0x00, INSERT_TEXT, true),
        (KeyMeaning::Char('z'), 0x01, UNDO, false),
        (KeyMeaning::Char('y'), 0x01, REDO, false),
        (KeyMeaning::Char('Z'), 0x03, REDO, false),
        (KeyMeaning::Char(']'), 0x01, FOCUS_NEXT, true),
        (KeyMeaning::Char('['), 0x01, FOCUS_PREV, true),
        (KeyMeaning::Named(NamedKey::UP), 0x04, FOCUS_UP, true),
        (KeyMeaning::Named(NamedKey::DOWN), 0x04, FOCUS_DOWN, true),
        (KeyMeaning::Named(NamedKey::LEFT), 0x04, FOCUS_LEFT, true),
        (KeyMeaning::Named(NamedKey::RIGHT), 0x04, FOCUS_RIGHT, true),
    ];

    for (idx, &(meaning, mods, expected_cmd, repeats)) in cases.iter().enumerate() {
        app.seen.clear();
        let mut inp = Input::new(MonoTime::from_nanos((idx as u64) + 1));
        inp.events.push(Event::Key {
            surface,
            stamp: st,
            event: make_key(meaning, mods, KeyAction::Press, 0x04),
        });
        inp.events.push(Event::Key {
            surface,
            stamp: st,
            event: make_key(meaning, mods, KeyAction::Repeat, 0x04),
        });
        rt.round(&mut app, inp).finish(&app);
        let expected_count = if repeats { 2 } else { 1 };
        assert_eq!(
            app.seen.len(),
            expected_count,
            "command {expected_cmd} repeat mismatch"
        );
        assert!(app.seen.iter().all(|cmd| cmd.id == expected_cmd));
    }

    // 15th framework command: DISMISS_OVERLAY reachable when an overlay scope is active.
    let mut overlay_app = NavApp::new(FOCUS_NAV_BINDINGS, true);
    let mut overlay_rt = Runtime::new();
    let mut ov_init = Input::new(MonoTime::ZERO);
    ov_init.events.push(Event::FocusIn { surface, stamp: st });
    overlay_rt
        .round(&mut overlay_app, ov_init)
        .finish(&overlay_app);

    let mut ov_key = Input::new(MonoTime::from_nanos(1));
    ov_key.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(
            KeyMeaning::Named(NamedKey::CANCEL),
            0x00,
            KeyAction::Press,
            0x29,
        ),
    });
    ov_key.events.push(Event::Key {
        surface,
        stamp: st,
        event: make_key(
            KeyMeaning::Named(NamedKey::CANCEL),
            0x00,
            KeyAction::Repeat,
            0x29,
        ),
    });
    overlay_rt
        .round(&mut overlay_app, ov_key)
        .finish(&overlay_app);
    assert_eq!(overlay_app.seen.len(), 1);
    assert_eq!(overlay_app.seen[0].id, DISMISS_OVERLAY);
}
