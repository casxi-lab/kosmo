//! Integration tests for two-level focus generations, deterministic random
//! navigation, page-switch focus restoration, focus-chain permissions, Tab
//! order, pure-integer spatial navigation, and keyboard reachability of all
//! framework commands.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]

use kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    Point, Rect, Size,
};
use kosmo_ui::{
    App, Binding, CANCEL_JOB, Command, CommandId, Context, Control, DELETE_BACKWARD,
    DISMISS_OVERLAY, DrawContext, EVALUATE_SELECTION, EffectiveGen, Event, FOCUS_DOWN, FOCUS_LEFT,
    FOCUS_NAV_BINDINGS, FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT, FOCUS_UP, FocusError, FocusEvent,
    FocusManager, FocusNode, FocusTree, Handling, INSERT_TEXT, Input, JobPort, Key, Kind,
    LayoutBox, LayoutResult, MINIMAL_KEY_MAP, MOVE_LEFT, MOVE_RIGHT, Message, NavDirection,
    OVERLAY_BINDINGS, Out, PageId, Phase, REDO, RegionGen, RegionId, Runtime, ScopeId, ScopeWrap,
    Stamp, SurfaceId, UNDO, View, WidgetId, check_table, filter_focus_chain, spatial_navigate,
    tab_next, tab_prev,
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
}

impl Control<NavApp> for NodeCtrl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new(self.name)
    }

    fn bindings(&self) -> &'static [Binding] {
        self.table
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, NavApp, ()>,
    ) -> Handling {
        if phase == Phase::Target && self.advance_on == Some(command.id) {
            assert!(cx.advance_region_focus());
            cx.message(*command);
            return Handling::Handled;
        }
        Handling::Unhandled
    }

    fn draw(&self, _: &mut DrawContext<'_, ()>) {}
}

struct NavApp {
    table: &'static [Binding],
    overlay_active: bool,
    advance_on: Option<CommandId>,
    seen: Vec<Command>,
    node_count: usize,
}

impl NavApp {
    fn new(table: &'static [Binding], overlay_active: bool) -> NavApp {
        NavApp {
            table,
            overlay_active,
            advance_on: None,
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
        let mut root = View::new(
            Key::new(0),
            NodeCtrl {
                name: "root",
                table: &[],
                advance_on: None,
            },
        )
        .region();
        for idx in 1..self.node_count {
            root.push(View::new(
                Key::new(idx as u64),
                NodeCtrl {
                    name: "item",
                    table: &[],
                    advance_on: None,
                },
            ));
        }
        root.push(
            View::new(
                Key::new(99),
                NodeCtrl {
                    name: "leaf",
                    table: leaf_table,
                    advance_on: self.advance_on,
                },
            )
            .focused(),
        );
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
    // Root
    tree.push(FocusNode {
        widget: ids[0],
        key: Key::new(0),
        parent: None,
        page: page_a,
        region: reg_a1,
        scope: scope_a,
        focusable: false,
        visible: true,
        enabled: true,
        tab_index: None,
        preorder: 0,
    });
    // Page A: two controls in reg_a1 (default key=1, second key=2) and one in reg_a2 (key=3)
    for (idx, (key_v, reg)) in [(1, reg_a1), (2, reg_a1), (3, reg_a2)]
        .into_iter()
        .enumerate()
    {
        tree.push(FocusNode {
            widget: ids[idx + 1],
            key: Key::new(key_v),
            parent: Some(ids[0]),
            page: page_a,
            region: reg,
            scope: scope_a,
            focusable: true,
            visible: true,
            enabled: true,
            tab_index: None,
            preorder: 0,
        });
    }
    // Page B: two controls in reg_b1 (key=10, key=11)
    for (idx, key_v) in [10, 11].into_iter().enumerate() {
        tree.push(FocusNode {
            widget: ids[idx + 4],
            key: Key::new(key_v),
            parent: Some(ids[0]),
            page: page_b,
            region: reg_b1,
            scope: scope_b,
            focusable: true,
            visible: true,
            enabled: true,
            tab_index: None,
            preorder: 0,
        });
    }

    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut mgr = FocusManager::new(page_a, scope_a, stamp);
    mgr.set_region_default(reg_a1, Key::new(1));

    // Focus second control on Page A (ids[2], key=2 in reg_a1).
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
    assert_eq!(mgr.saved_for_page(page_a), Some((reg_a1, Key::new(2))));
    assert!(matches!(sw_b.events.first(), Some(FocusEvent::Lost(_))));
    assert!(matches!(sw_b.events.last(), Some(FocusEvent::Gained(_))));

    // Move to second control on Page B (ids[5]).
    mgr.focus_tab(&tree, true, ScopeWrap::Wrap).unwrap();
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
fn focus_chain_permissions_enforce_subtree_reclaim_handoff_and_deny_cross_subtree() {
    let ids = alloc_widget_ids(8);
    // Tree layout:
    // ids[0] (root, focusable)
    // ├── ids[1] (branch A, focusable)
    // │   ├── ids[2] (leaf A1, focusable)
    // │   └── ids[3] (leaf A2, focusable)
    // └── ids[4] (branch B, focusable)
    //     └── ids[5] (leaf B1, focusable)
    let page = PageId::new(1);
    let scope = ScopeId::new(1);
    let reg_a = RegionId::new(1);
    let reg_b = RegionId::new(2);

    let mut tree = FocusTree::new();
    let specs = [
        (ids[0], None, reg_a),
        (ids[1], Some(ids[0]), reg_a),
        (ids[2], Some(ids[1]), reg_a),
        (ids[3], Some(ids[1]), reg_a),
        (ids[4], Some(ids[0]), reg_b),
        (ids[5], Some(ids[4]), reg_b),
    ];
    for (idx, (w, parent, reg)) in specs.into_iter().enumerate() {
        tree.push(FocusNode {
            widget: w,
            key: Key::new(idx as u64),
            parent,
            page,
            region: reg,
            scope,
            focusable: true,
            visible: true,
            enabled: true,
            tab_index: None,
            preorder: 0,
        });
    }

    let mut mgr = FocusManager::new(page, scope, Stamp::new(Epoch::new(1), FocusGen::new(1)));
    // Root focuses branch A.
    mgr.request_focus(&tree, ids[0], ids[1]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[1]));

    // Current holder (branch A) hands off focus to its descendant (leaf A1).
    mgr.request_focus(&tree, ids[1], ids[2]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[2]));

    // Sibling branch B tries to steal focus to leaf B1 -> PermissionDenied!
    let gen_before = mgr.region_gen();
    assert_eq!(
        mgr.request_focus(&tree, ids[4], ids[5]),
        Err(FocusError::PermissionDenied)
    );
    assert_eq!(mgr.focused(), Some(ids[2]));
    assert_eq!(mgr.region_gen(), gen_before);

    // Leaf A1 tries to jump directly to non-direct ancestor root -> PermissionDenied!
    assert_eq!(
        mgr.request_focus(&tree, ids[2], ids[0]),
        Err(FocusError::PermissionDenied)
    );
    assert_eq!(mgr.focused(), Some(ids[2]));

    // Leaf A1 (holder) returns focus to its direct ancestor branch A -> allowed!
    mgr.request_focus(&tree, ids[2], ids[1]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[1]));

    // Hand back to leaf A1, then ancestor root reclaims focus to branch B -> allowed!
    mgr.request_focus(&tree, ids[1], ids[2]).unwrap();
    mgr.request_focus(&tree, ids[0], ids[5]).unwrap();
    assert_eq!(mgr.focused(), Some(ids[5]));
    assert_eq!(mgr.active_region(), Some(reg_b));

    // Permission-filtered focus chain stops at permitted_root (branch B) and
    // returns empty if permitted_root is an unrelated subtree (branch A).
    assert_eq!(
        filter_focus_chain(&tree, page, scope, Some(ids[4]), Some(ids[5])),
        vec![ids[5], ids[4]]
    );
    assert!(filter_focus_chain(&tree, page, scope, Some(ids[1]), Some(ids[5])).is_empty());
}

#[test]
fn tab_order_follows_explicit_index_then_preorder_and_traps_modal_scope() {
    let ids = alloc_widget_ids(8);
    let page = PageId::new(1);
    let scope_main = ScopeId::new(1);
    let scope_modal = ScopeId::new(2);
    let reg = RegionId::new(1);

    let mut tree = FocusTree::new();
    // Main scope controls:
    // ids[0]: non-focusable container
    // ids[1]: implicit preorder #1
    // ids[2]: hidden (skipped)
    // ids[3]: disabled (skipped)
    // ids[4]: tab_index = 2
    // ids[5]: tab_index = 1
    // ids[6], ids[7]: modal scope controls
    let rows = [
        (ids[0], None, scope_main, false, true, true, None),
        (ids[1], Some(ids[0]), scope_main, true, true, true, None),
        (ids[2], Some(ids[0]), scope_main, true, false, true, Some(0)),
        (ids[3], Some(ids[0]), scope_main, true, true, false, Some(0)),
        (ids[4], Some(ids[0]), scope_main, true, true, true, Some(2)),
        (ids[5], Some(ids[0]), scope_main, true, true, true, Some(1)),
        (ids[6], Some(ids[0]), scope_modal, true, true, true, None),
        (ids[7], Some(ids[0]), scope_modal, true, true, true, None),
    ];
    for (idx, (w, parent, sc, foc, vis, en, ti)) in rows.into_iter().enumerate() {
        tree.push(FocusNode {
            widget: w,
            key: Key::new(idx as u64),
            parent,
            page,
            region: reg,
            scope: sc,
            focusable: foc,
            visible: vis,
            enabled: en,
            tab_index: ti,
            preorder: 0,
        });
    }

    // Expected Tab order in scope_main: tab_index 1 (ids[5]), tab_index 2 (ids[4]), implicit (ids[1]).
    assert_eq!(
        tree.tab_order(page, scope_main),
        vec![ids[5], ids[4], ids[1]]
    );

    // Forward and backward are exact inverses under ScopeWrap::Wrap.
    let expected = [ids[5], ids[4], ids[1]];
    for i in 0..expected.len() {
        let next = tab_next(&tree, page, scope_main, Some(expected[i]), ScopeWrap::Wrap).unwrap();
        assert_eq!(next, expected[(i + 1) % expected.len()]);
        let back = tab_prev(&tree, page, scope_main, Some(next), ScopeWrap::Wrap).unwrap();
        assert_eq!(back, expected[i]);
    }

    // Clamp stops at ends.
    assert_eq!(
        tab_next(&tree, page, scope_main, Some(ids[1]), ScopeWrap::Clamp),
        None
    );
    assert_eq!(
        tab_prev(&tree, page, scope_main, Some(ids[5]), ScopeWrap::Clamp),
        None
    );

    // Modal scope traps focus strictly within [ids[6], ids[7]].
    assert_eq!(
        tab_next(&tree, page, scope_modal, Some(ids[6]), ScopeWrap::Wrap),
        Some(ids[7])
    );
    assert_eq!(
        tab_next(&tree, page, scope_modal, Some(ids[7]), ScopeWrap::Wrap),
        Some(ids[6])
    );
}

#[test]
fn spatial_navigation_uses_pure_integer_layout_geometry_and_bubbles_at_edge() {
    let ids = alloc_widget_ids(7);
    let page = PageId::new(1);
    let scope = ScopeId::new(1);
    let reg = RegionId::new(1);

    // 2x2 grid inside a root viewport (200x200) plus a scrolled-out clipped box:
    //   ids[1] (10,10, 40x30)   ids[2] (70,10, 40x30)
    //   ids[3] (10,60, 40x30)   ids[4] (70,60, 40x30)
    //   ids[5] (130,65, 40x20)  -- closer horizontally to ids[4], aligned with ids[4]
    //   ids[6] clipped out of scroll viewport (invisible -> never chosen)
    let mut tree = FocusTree::new();
    tree.push(FocusNode {
        widget: ids[0],
        key: Key::new(0),
        parent: None,
        page,
        region: reg,
        scope,
        focusable: false,
        visible: true,
        enabled: true,
        tab_index: None,
        preorder: 0,
    });
    for idx in 1..=6 {
        tree.push(FocusNode {
            widget: ids[idx],
            key: Key::new(idx as u64),
            parent: Some(ids[0]),
            page,
            region: reg,
            scope,
            focusable: true,
            visible: true,
            enabled: true,
            tab_index: None,
            preorder: 0,
        });
    }

    let mut layout = LayoutResult::new();
    let root_idx = layout
        .push(LayoutBox {
            widget: ids[0],
            parent: None,
            rect: rect_px(0, 0, 200, 200),
            scroll: Point::default(),
            draws: false,
        })
        .unwrap();
    for (widget, rect) in [
        (ids[1], rect_px(10, 10, 40, 30)),
        (ids[2], rect_px(70, 10, 40, 30)),
        (ids[3], rect_px(10, 60, 40, 30)),
        (ids[4], rect_px(70, 60, 40, 30)),
        (ids[5], rect_px(130, 65, 40, 20)),
        // Outside parent's 200x200 clip rect -> empty visible rect!
        (ids[6], rect_px(250, 10, 40, 30)),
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

    // Four cardinal moves from ids[1].
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[1], NavDirection::Right).unwrap(),
        Some(ids[2])
    );
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[1], NavDirection::Down).unwrap(),
        Some(ids[3])
    );
    // Edge bubbling: no candidate Up or Left of ids[1].
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[1], NavDirection::Up).unwrap(),
        None
    );
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[1], NavDirection::Left).unwrap(),
        None
    );

    // From ids[4]: Left -> ids[3], Up -> ids[2], Right -> ids[5], Down -> None.
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[4], NavDirection::Left).unwrap(),
        Some(ids[3])
    );
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[4], NavDirection::Up).unwrap(),
        Some(ids[2])
    );
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[4], NavDirection::Right).unwrap(),
        Some(ids[5])
    );
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[4], NavDirection::Down).unwrap(),
        None
    );
    // From ids[2]: Right skips clipped-out ids[6] and picks ids[5] (non-overlapping fallback).
    assert_eq!(
        spatial_navigate(&layout, &tree, page, scope, ids[2], NavDirection::Right).unwrap(),
        Some(ids[5])
    );
}

fn run_seeded_random_nav() -> Vec<u64> {
    let ids = alloc_widget_ids(10);
    let pages = [PageId::new(1), PageId::new(2)];
    let scopes = [ScopeId::new(1), ScopeId::new(2)];
    let regions = [RegionId::new(1), RegionId::new(2), RegionId::new(3)];
    let mut trace = Vec::with_capacity(GROUPS_RANDOM_NAV as usize);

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
        tree.push(FocusNode {
            widget: ids[0],
            key: Key::new(0),
            parent: None,
            page: pages[0],
            region: regions[0],
            scope: scopes[0],
            focusable: false,
            visible: true,
            enabled: true,
            tab_index: None,
            preorder: 0,
        });
        for i in 1..=8 {
            let p_idx = usize::from(i > 4);
            let r_idx = if p_idx == 0 { usize::from(i > 2) } else { 2 };
            let col = ((i - 1) % 2) as i32;
            let row = (((i - 1) / 2) % 2) as i32;
            tree.push(FocusNode {
                widget: ids[i],
                key: Key::new(i as u64),
                parent: Some(ids[0]),
                page: pages[p_idx],
                region: regions[r_idx],
                scope: scopes[p_idx],
                focusable: true,
                visible: true,
                enabled: true,
                tab_index: (i % 3 == 0).then_some(i as u32),
                preorder: 0,
            });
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

        let mut fg = 1_u64;
        let mut mgr = FocusManager::new(
            pages[0],
            scopes[0],
            Stamp::new(Epoch::new(1), FocusGen::new(fg)),
        );
        mgr.set_region_default(regions[0], Key::new(1));
        mgr.reconcile(&tree).unwrap();
        let mut group_hash = 0xcbf2_9ce4_8422_2325_u64;

        for _step in 0..STEPS_PER_GROUP {
            match rng.below(9) {
                0 => {
                    let _ = mgr.focus_tab(&tree, true, ScopeWrap::Wrap);
                }
                1 => {
                    let _ = mgr.focus_tab(&tree, false, ScopeWrap::Wrap);
                }
                2 => {
                    let dir = [
                        NavDirection::Up,
                        NavDirection::Down,
                        NavDirection::Left,
                        NavDirection::Right,
                    ][rng.below(4)];
                    let _ = mgr.focus_spatial(&layout, &tree, dir);
                }
                3 => {
                    // Page switch
                    let next_p = rng.below(2);
                    let _ = mgr.switch_page(&tree, pages[next_p], scopes[next_p]);
                }
                4 => {
                    // Direct focus request (from root or random widget; may be denied)
                    let req = ids[rng.below(9)];
                    let tgt = ids[1 + rng.below(8)];
                    let _ = mgr.request_focus(&tree, req, tgt);
                }
                5 => {
                    // Toggle visibility of a random non-root node and reconcile
                    let idx = 1 + rng.below(8);
                    let node = tree.get_mut(ids[idx]).unwrap();
                    node.visible = !node.visible;
                    mgr.reconcile(&tree).unwrap();
                }
                6 => {
                    // Toggle enabled of a random non-root node and reconcile
                    let idx = 1 + rng.below(8);
                    let node = tree.get_mut(ids[idx]).unwrap();
                    node.enabled = !node.enabled;
                    mgr.reconcile(&tree).unwrap();
                }
                7 => {
                    // Simulate surface FocusIn/FocusOut generation advance
                    fg += 1;
                    mgr.set_stamp(Stamp::new(Epoch::new(1), FocusGen::new(fg)));
                }
                _ => {
                    // Clamp Tab traversal
                    let _ = mgr.focus_tab(&tree, rng.below(2) == 0, ScopeWrap::Clamp);
                }
            }

            // Core navigation invariant: focus ALWAYS lands on a live, visible, enabled,
            // focusable target in the active page & scope, or None ONLY when no
            // valid target exists there.
            let valid_targets = tree.tab_order(mgr.active_page(), mgr.active_scope());
            if valid_targets.is_empty() {
                assert_eq!(mgr.focused(), None, "group {group}");
            } else {
                let focused = mgr.focused().expect("valid target must be focused");
                let node = tree.get(focused).expect("focused widget must exist");
                assert!(node.is_valid_target(), "group {group}");
                assert_eq!(node.page, mgr.active_page(), "group {group}");
                assert_eq!(node.scope, mgr.active_scope(), "group {group}");
                assert!(valid_targets.contains(&focused), "group {group}");
            }
            let bits = mgr.focused().map_or(0, WidgetId::to_bits);
            group_hash = (group_hash ^ bits ^ mgr.region_gen().get()).wrapping_mul(0x100000001b3);
        }
        trace.push(group_hash);
    }
    trace
}

#[test]
fn seeded_random_navigation_always_lands_on_valid_target() {
    let first = run_seeded_random_nav();
    let second = run_seeded_random_nav();
    assert_eq!(first.len(), GROUPS_RANDOM_NAV as usize);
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
