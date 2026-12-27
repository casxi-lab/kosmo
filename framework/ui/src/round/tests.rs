use kosmo_types::{KeyAction, KeyMeaning, MonoTime, NamedKey};

use super::*;
use crate::command::{EVALUATE_SELECTION, MOVE_LEFT};
use crate::port::execute;
use crate::testing::{
    Logged, Note, Reply, SURFACE, TestApp, TestPort, Widget, key_event, node, press, stamp,
};
use crate::tree::{Key, View};

mod defer;
mod draw;
mod layout;

/// A view of a root, which is the region's root, and one focused control
/// that handles `MoveLeft` with `reply`.
fn focused_view(reply: Reply) -> View<Widget> {
    let mut focused = node(1, "line", 0);
    focused = View::new(
        Key::new(1),
        Widget {
            handles: Some(MOVE_LEFT),
            reply,
            ..focused.control().clone()
        },
    )
    .focused();
    node(0, "root", 0).region().child(focused)
}

fn input(time: u64) -> Input<TestPort> {
    Input::new(MonoTime::from_nanos(time))
}

/// Runs a round at `time` with `events` and returns its output.
fn round(
    runtime: &mut Runtime<TestApp>,
    app: &mut TestApp,
    time: u64,
    events: Vec<Event>,
) -> Output {
    let mut input = input(time);
    input.events = events;
    runtime.round(app, input).finish(app)
}

#[test]
fn a_timer_of_a_removed_control_is_dropped_and_counted() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Timer(100))),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    let focused = runtime.tree().focused().unwrap();
    let set = round(
        &mut runtime,
        &mut app,
        10,
        vec![press(NamedKey::LEFT, stamp(1, 1))],
    );
    assert!(set.record.lines().contains(&format!(
        "timer set control {focused} deadline 100 label 100"
    )));
    assert_eq!(set.next_deadline, Some(MonoTime::from_nanos(100)));

    // A receipt is a message, so the round rebuilds the view without the
    // control.
    app.view = Some(node(0, "root", 0));
    let mut removal = input(50);
    removal.receipts.push(Receipt::Accepted(1));
    let removed = runtime.round(&mut app, removal).finish(&app);
    assert_eq!(removed.view, ViewPass::Rebuilt);
    assert!(!runtime.tree().contains(focused));

    let due = round(&mut runtime, &mut app, 100, Vec::new());
    assert!(due.record.lines().contains(&format!(
        "timer dropped missing control {focused} deadline 100 label 100"
    )));
    assert_eq!(runtime.counts().dropped_missing, 1);
    assert!(!app.log.contains(&Logged::Own(Note::ControlTimer(100))));
}

#[test]
fn a_full_timer_table_refuses_the_next_timer_distinctly() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Timer(5))),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    let mut out: Out<TestApp> = Out::new(MonoTime::ZERO);
    for label in 0..=crate::TIMER_CAPACITY as u64 {
        out.timer(
            MonoTime::from_nanos(1_000 + label),
            crate::TimerLabel::new(label),
        );
    }
    for request in out.timers {
        let _ = runtime.timers.register(request);
    }
    assert_eq!(runtime.timers.len(), crate::TIMER_CAPACITY);

    // A control's request in a round goes to the full table.
    let refused = round(
        &mut runtime,
        &mut app,
        2,
        vec![press(NamedKey::LEFT, stamp(1, 1))],
    );
    let focused = runtime.tree().focused().unwrap();
    assert!(refused.record.lines().contains(&format!(
        "timer refused full control {focused} deadline 5 label 5"
    )));
    assert_eq!(runtime.counts().timers_refused, 1);
    assert_eq!(runtime.timers.len(), crate::TIMER_CAPACITY);
    assert_eq!(refused.next_deadline, Some(MonoTime::from_nanos(1_000)));
}

#[test]
fn the_next_deadline_is_the_earlier_of_polling_and_the_timers() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Timer(500))),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    let mut polling = input(10);
    polling.unfinished_jobs = 1;
    let first = runtime.round(&mut app, polling).finish(&app);
    assert_eq!(
        first.next_deadline,
        Some(MonoTime::from_nanos(10 + crate::JOB_POLL_INTERVAL))
    );

    round(
        &mut runtime,
        &mut app,
        20,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    let mut timer = input(30);
    timer.events = vec![press(NamedKey::LEFT, stamp(1, 1))];
    timer.unfinished_jobs = 1;
    let timer = runtime.round(&mut app, timer).finish(&app);
    // The timer is earlier than the polling deadline.
    assert_eq!(timer.next_deadline, Some(MonoTime::from_nanos(500)));
    let timer = round(&mut runtime, &mut app, 40, Vec::new());
    assert_eq!(timer.next_deadline, Some(MonoTime::from_nanos(500)));
    assert_eq!(timer.record.lines().last().unwrap(), "deadline 500");

    let due = round(&mut runtime, &mut app, 600, Vec::new());
    assert_eq!(due.next_deadline, None);
    assert_eq!(due.record.lines().last().unwrap(), "deadline none");
    assert!(app.log.contains(&Logged::Own(Note::ControlTimer(500))));

    // The polling deadline is earlier than a distant timer.
    let mut out: Out<TestApp> = Out::new(MonoTime::ZERO);
    out.timer(
        MonoTime::from_nanos(1_000_000_000),
        crate::TimerLabel::new(9),
    );
    for request in out.timers {
        let _ = runtime.timers.register(request);
    }
    assert_eq!(runtime.timers.len(), 1);
    let mut both = input(700);
    both.unfinished_jobs = 1;
    let both = runtime.round(&mut app, both).finish(&app);
    let polling = 700 + crate::JOB_POLL_INTERVAL;
    assert_eq!(both.next_deadline, Some(MonoTime::from_nanos(polling)));
    assert_eq!(
        *both.record.lines().last().unwrap(),
        format!("deadline {polling}")
    );
}

#[test]
fn effects_keep_their_order_and_receipts_come_first_in_the_next_round() {
    let mut app = TestApp {
        handles: Some(EVALUATE_SELECTION),
        submits: vec!["first", "second"],
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    let mut port = TestPort::default();
    let mut first = input(0);
    first.events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        },
        press(NamedKey::EXECUTE, stamp(1, 1)),
    ];
    let mut step = runtime.round(&mut app, first);
    let requests: Vec<&str> = step
        .effects()
        .iter()
        .map(|effect| match effect {
            Effect::Submit(request) => *request,
            Effect::Cancel(_) => "cancel",
        })
        .collect();
    assert_eq!(requests, ["first", "second"]);
    let receipts = execute(&mut port, step.take_effects());
    let output = step.finish(&app);
    assert!(output.record.lines().ends_with(&[
        "effect submit \"first\"".to_string(),
        "effect submit \"second\"".to_string(),
        "view rebuilt controls 1".to_string(),
        "deadline none".to_string(),
    ]));

    app.log.clear();
    app.submits.clear();
    let mut second = input(1);
    second.receipts = receipts;
    second.events = vec![press(NamedKey::EXECUTE, stamp(1, 1))];
    let output = runtime.round(&mut app, second).finish(&app);
    assert_eq!(
        app.log,
        [
            Logged::Accepted(1),
            Logged::Accepted(2),
            Logged::Own(Note::App(EVALUATE_SELECTION)),
        ]
    );
    assert_eq!(output.record.lines()[1], "receipt accepted 1");
    assert_eq!(output.record.lines()[2], "receipt accepted 2");
    assert!(output.record.lines()[3].starts_with("key "));
}

#[test]
fn a_round_that_changes_only_presentation_state_skips_the_view() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::StateOnly)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    let views = app.views.get();
    let before = runtime.tree().preorder();
    let focused = runtime.tree().focused().unwrap();
    assert_eq!(runtime.tree().state(focused), Some(&0));

    let output = round(
        &mut runtime,
        &mut app,
        1,
        vec![press(NamedKey::LEFT, stamp(1, 1))],
    );
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(app.views.get(), views);
    assert_eq!(runtime.tree().preorder(), before);
    assert_eq!(runtime.tree().state(focused), Some(&1));
    assert!(app.log.is_empty());
}

#[test]
fn a_focus_change_before_the_first_view_reaches_no_control() {
    let mut app = TestApp::default();
    let mut runtime = Runtime::new();
    let first = round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert_eq!(
        first.record.lines()[1],
        "focus-in surface 1 epoch 1 generation 1 no-region"
    );
    assert_eq!(first.view, ViewPass::Rebuilt);

    // Once a view has been applied, the region's root receives the change.
    let second = round(
        &mut runtime,
        &mut app,
        1,
        vec![Event::FocusOut {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert_eq!(
        second.record.lines()[1],
        "focus-out surface 1 epoch 1 generation 1"
    );
}

#[test]
fn a_rejected_view_leaves_the_tree_and_is_recorded() {
    let mut app = TestApp::default();
    let mut runtime = Runtime::new();
    round(&mut runtime, &mut app, 0, Vec::new());
    let before = runtime.tree().preorder();
    app.view = Some(
        node(0, "root", 0)
            .child(node(1, "a", 0))
            .child(node(1, "b", 0)),
    );
    let mut again = input(1);
    again.receipts.push(Receipt::Rejected("busy"));
    let output = runtime.round(&mut app, again).finish(&app);
    assert_eq!(
        output.view,
        ViewPass::Rejected(RebuildError::DuplicateKey(Key::new(1)))
    );
    assert!(
        output
            .record
            .lines()
            .contains(&"view rejected duplicate-key 1".to_string())
    );
    assert_eq!(runtime.tree().preorder(), before);
    assert_eq!(app.log, [Logged::Rejected("busy")]);
}

#[test]
fn the_runtime_reports_the_latest_focus_of_a_surface() {
    let mut app = TestApp::default();
    let mut runtime = Runtime::new();
    assert_eq!(runtime.focus(SURFACE), None);
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert_eq!(runtime.focus(SURFACE), Some((stamp(1, 1), true)));
    round(
        &mut runtime,
        &mut app,
        1,
        vec![
            Event::FocusOut {
                surface: SURFACE,
                stamp: stamp(1, 1),
            },
            Event::FocusIn {
                surface: SURFACE,
                stamp: stamp(1, 2),
            },
            Event::FocusOut {
                surface: SURFACE,
                stamp: stamp(1, 2),
            },
        ],
    );
    assert_eq!(runtime.focus(SURFACE), Some((stamp(1, 2), false)));
    // A focus out with another stamp than the latest focus in changes
    // nothing.
    round(
        &mut runtime,
        &mut app,
        2,
        vec![Event::FocusOut {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert_eq!(runtime.focus(SURFACE), Some((stamp(1, 2), false)));
}

#[test]
fn advancing_region_focus_drops_remaining_buffered_keys_in_same_round() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::MoveRegionFocus)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::INITIAL);

    // Three buffered keys arrive in the same round. The first handles the
    // command and advances region focus; the trailing two must be dropped
    // with Dropped::RegionGeneration rather than re-tagged to the new gen.
    let output = round(
        &mut runtime,
        &mut app,
        10,
        vec![
            press(NamedKey::LEFT, stamp(1, 1)),
            press(NamedKey::LEFT, stamp(1, 1)),
            press(NamedKey::LEFT, stamp(1, 1)),
        ],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(1));
    assert_eq!(
        runtime.effective_focus(SURFACE),
        Some((Epoch::new(1), FocusGen::new(1), RegionGen::new(1), true))
    );
    assert_eq!(app.log, [Logged::Own(Note::Handled(MOVE_LEFT))]);
    assert_eq!(runtime.counts().dropped_region_generation, 2);
    assert!(
        output
            .record
            .lines()
            .contains(&"region-focus surface 1 region-gen 1".to_string())
    );
    let dropped_lines = output
        .record
        .lines()
        .iter()
        .filter(|line| line.ends_with("dropped region-generation"))
        .count();
    assert_eq!(dropped_lines, 2);

    // A fresh key in the next round starts at RegionGen(1) and is delivered.
    app.log.clear();
    let next = round(
        &mut runtime,
        &mut app,
        20,
        vec![press(NamedKey::LEFT, stamp(1, 1))],
    );
    assert_eq!(app.log, [Logged::Own(Note::Handled(MOVE_LEFT))]);
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(2));
    assert_eq!(runtime.counts().dropped_region_generation, 2);
    assert!(
        next.record
            .lines()
            .contains(&"region-focus surface 1 region-gen 2".to_string())
    );
}

#[test]
fn region_focus_event_drops_same_surface_tail_keys_but_not_other_surface() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Message)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    let other = SurfaceId::new(2);
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    let other_key = Event::Key {
        surface: other,
        stamp: stamp(1, 2),
        event: crate::testing::key_event(
            kosmo_types::KeyMeaning::Named(NamedKey::LEFT),
            kosmo_types::KeyAction::Press,
        ),
    };
    let output = round(
        &mut runtime,
        &mut app,
        5,
        vec![
            press(NamedKey::LEFT, stamp(1, 1)),
            Event::RegionFocusChanged { surface: SURFACE },
            press(NamedKey::LEFT, stamp(1, 1)),
            Event::FocusIn {
                surface: other,
                stamp: stamp(1, 2),
            },
            other_key,
        ],
    );
    // First key on SURFACE and key on `other` are delivered; trailing key on
    // SURFACE after RegionFocusChanged is dropped.
    assert_eq!(
        app.log,
        [
            Logged::Own(Note::Handled(MOVE_LEFT)),
            Logged::Own(Note::Handled(MOVE_LEFT)),
        ]
    );
    assert_eq!(runtime.counts().dropped_region_generation, 1);
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(1));
    assert_eq!(runtime.region_gen(other), RegionGen::INITIAL);
    assert!(
        output
            .record
            .lines()
            .iter()
            .any(|line| line.ends_with("dropped region-generation"))
    );
}

#[test]
fn region_gen_saturation_at_u64_max_refuses_wrap_in_runtime() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::MoveRegionFocus)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );

    // At u64::MAX - 1: first key succeeds and advances to u64::MAX, dropping
    // the second buffered key in the same round with Dropped::RegionGeneration.
    runtime
        .focus
        .set_region_gen(SURFACE, RegionGen::new(u64::MAX - 1));
    let at_penultimate = round(
        &mut runtime,
        &mut app,
        10,
        vec![
            press(NamedKey::LEFT, stamp(1, 1)),
            press(NamedKey::LEFT, stamp(1, 1)),
        ],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(u64::MAX));
    assert_eq!(app.log, [Logged::Own(Note::Handled(MOVE_LEFT))]);
    assert_eq!(runtime.counts().dropped_region_generation, 1);
    assert!(
        at_penultimate
            .record
            .lines()
            .contains(&format!("region-focus surface 1 region-gen {}", u64::MAX))
    );

    // At u64::MAX: advance_region_gen returns None, and a 2-key round sees
    // Context::advance_region_focus() return false so the handler declines the
    // move, RegionGen never wraps, and the second key stays in the same region.
    assert_eq!(runtime.advance_region_gen(SURFACE), None);
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(u64::MAX));
    app.log.clear();
    let saturated_keys = round(
        &mut runtime,
        &mut app,
        20,
        vec![
            press(NamedKey::LEFT, stamp(1, 1)),
            press(NamedKey::LEFT, stamp(1, 1)),
        ],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(u64::MAX));
    assert_eq!(
        app.log,
        [
            Logged::Own(Note::RegionMoveDeclined),
            Logged::Own(Note::RegionMoveDeclined),
        ]
    );
    assert_eq!(runtime.counts().dropped_region_generation, 1);
    assert!(
        !saturated_keys
            .record
            .lines()
            .iter()
            .any(|line| line.starts_with("region-focus "))
    );

    // An explicit RegionFocusChanged event at u64::MAX records saturation
    // without wrapping.
    let explicit = round(
        &mut runtime,
        &mut app,
        30,
        vec![Event::RegionFocusChanged { surface: SURFACE }],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(u64::MAX));
    assert!(
        explicit
            .record
            .lines()
            .contains(&"region-focus saturated surface 1".to_string())
    );
}

#[test]
fn focus_and_timer_handlers_can_advance_region_focus() {
    // 1. Control::focus calling advance_region_focus() advances RegionGen and
    // drops a buffered key in the same round.
    let focused = View::new(
        Key::new(1),
        Widget {
            handles: Some(MOVE_LEFT),
            reply: Reply::Message,
            ..node(1, "line", 0).control().clone()
        },
    )
    .focused();
    let root = View::new(
        Key::new(0),
        Widget {
            move_region_on_focus: true,
            ..node(0, "root", 0).control().clone()
        },
    )
    .region()
    .child(focused);
    let mut app = TestApp {
        view: Some(root),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    // Build initial view so region root exists.
    round(&mut runtime, &mut app, 0, Vec::new());
    let output = round(
        &mut runtime,
        &mut app,
        5,
        vec![
            Event::FocusIn {
                surface: SURFACE,
                stamp: stamp(1, 1),
            },
            press(NamedKey::LEFT, stamp(1, 1)),
        ],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(1));
    assert_eq!(runtime.counts().dropped_region_generation, 1);
    assert!(app.log.is_empty());
    assert!(
        output
            .record
            .lines()
            .contains(&"region-focus surface 1 region-gen 1".to_string())
    );

    // FocusOut handler also advances RegionGen when focus leaves.
    let leave_out = round(
        &mut runtime,
        &mut app,
        6,
        vec![Event::FocusOut {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert_eq!(runtime.region_gen(SURFACE), RegionGen::new(2));
    assert!(
        leave_out
            .record
            .lines()
            .contains(&"region-focus surface 1 region-gen 2".to_string())
    );

    // 2. Control::timer calling advance_region_focus() advances the active
    // focused surface's RegionGen, and declines when no surface holds focus.
    let timer_focused = View::new(
        Key::new(1),
        Widget {
            handles: Some(MOVE_LEFT),
            reply: Reply::Timer(100),
            move_region_on_timer: true,
            ..node(1, "line", 0).control().clone()
        },
    )
    .focused();
    let timer_root = node(0, "root", 0).region().child(timer_focused);
    let mut app2 = TestApp {
        view: Some(timer_root),
        ..TestApp::default()
    };
    let mut rt2 = Runtime::new();
    round(
        &mut rt2,
        &mut app2,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    round(
        &mut rt2,
        &mut app2,
        10,
        vec![press(NamedKey::LEFT, stamp(1, 1))],
    );
    assert_eq!(rt2.region_gen(SURFACE), RegionGen::INITIAL);
    let fired = round(&mut rt2, &mut app2, 100, Vec::new());
    assert_eq!(rt2.region_gen(SURFACE), RegionGen::new(1));
    assert!(
        fired
            .record
            .lines()
            .contains(&"region-focus surface 1 region-gen 1".to_string())
    );
    assert_eq!(app2.log, [Logged::Own(Note::ControlTimer(100))]);

    // Register another timer, then lose focus before it fires: no active
    // surface -> advance_region_focus() returns false and RegionGen stays 1.
    app2.log.clear();
    round(
        &mut rt2,
        &mut app2,
        110,
        vec![
            press(NamedKey::LEFT, stamp(1, 1)),
            Event::FocusOut {
                surface: SURFACE,
                stamp: stamp(1, 1),
            },
        ],
    );
    let unfocused_fire = round(&mut rt2, &mut app2, 200, Vec::new());
    assert_eq!(rt2.region_gen(SURFACE), RegionGen::new(1));
    assert_eq!(
        app2.log,
        [
            Logged::Own(Note::RegionMoveDeclined),
            Logged::Own(Note::ControlTimer(100)),
        ]
    );
    assert!(
        !unfocused_fire
            .record
            .lines()
            .iter()
            .any(|line| line.starts_with("region-focus "))
    );
}

#[test]
fn surface_lost_and_rebuild_drops_old_epoch_keys_and_delivers_new_epoch() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Message)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut app,
        0,
        vec![Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );

    // Server restarts to epoch 2: SurfaceLost invalidates old surface under
    // epoch 2, so an old-epoch key for it drops with Dropped::Epoch.
    let lost = round(
        &mut runtime,
        &mut app,
        10,
        vec![
            Event::SurfaceLost {
                surface: SURFACE,
                new_epoch: Epoch::new(2),
            },
            press(NamedKey::LEFT, stamp(1, 1)),
        ],
    );
    assert_eq!(runtime.counts().dropped_epoch, 1);
    assert!(app.log.is_empty());
    assert!(
        lost.record
            .lines()
            .contains(&"surface-lost surface 1 epoch 2".to_string())
    );

    // Rebuilt surface 2 receives FocusIn under epoch 2: stale epoch 1 key
    // drops with Dropped::Epoch while epoch 2 key is delivered.
    let rebuilt = SurfaceId::new(2);
    let key_for = |surface, st| Event::Key {
        surface,
        stamp: st,
        event: crate::testing::key_event(
            kosmo_types::KeyMeaning::Named(NamedKey::LEFT),
            kosmo_types::KeyAction::Press,
        ),
    };
    round(
        &mut runtime,
        &mut app,
        20,
        vec![
            Event::FocusIn {
                surface: rebuilt,
                stamp: stamp(2, 1),
            },
            key_for(rebuilt, stamp(1, 1)),
            key_for(rebuilt, stamp(2, 1)),
        ],
    );
    assert_eq!(runtime.counts().dropped_epoch, 2);
    assert_eq!(app.log, [Logged::Own(Note::Handled(MOVE_LEFT))]);
}

#[test]
fn surface_lost_clears_cached_layout_without_layout_pass_and_forces_redraw_same_round() {
    let mut app = TestApp::default();
    let mut runtime = Runtime::new();
    let mut fonts = crate::testing::font_set();
    let size = PixelSize::new(32, 16).unwrap();

    // Round 1 lays out and draws SURFACE.
    let first = runtime.round(&mut app, input(0)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS).surface(SURFACE, size),
    );
    assert!(runtime.layout(SURFACE).is_some());
    assert_eq!(first.frames.len(), 1);

    // Round 2 receives SurfaceLost and finishes WITHOUT a layout pass:
    // cached layout must still be cleared immediately.
    let mut lost_only = input(5);
    lost_only.events = vec![Event::SurfaceLost {
        surface: SURFACE,
        new_epoch: Epoch::new(2),
    }];
    runtime.round(&mut app, lost_only).finish(&app);
    assert!(runtime.layout(SURFACE).is_none());

    // Round 3 lays out and draws SURFACE again, then Round 4 receives
    // SurfaceLost in a round that STILL lays out SURFACE with unchanged view:
    // clearing `drawn` must force a fresh whole-surface frame.
    let r3 = runtime.round(&mut app, input(10)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS).surface(SURFACE, size),
    );
    assert_eq!(r3.frames.len(), 1);

    let mut lost_and_redraw = input(15);
    lost_and_redraw.events = vec![Event::SurfaceLost {
        surface: SURFACE,
        new_epoch: Epoch::new(3),
    }];
    let r4 = runtime.round(&mut app, lost_and_redraw).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS).surface(SURFACE, size),
    );
    assert_eq!(r4.view, ViewPass::Skipped);
    assert_eq!(r4.frames.len(), 1);
}

#[test]
fn surface_closed_clears_focus_layout_drawn_pushed_and_returns_focus() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Message)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    let mut fonts = crate::testing::font_set();
    let size = PixelSize::new(32, 16).unwrap();
    let popup = SurfaceId::new(2);

    runtime.register_surface_parent(popup, SURFACE);

    // Round 1: main gains focus, then popup gains focus; both are laid out,
    // drawn, and push full accessibility trees.
    let mut r1_in = input(0);
    r1_in.events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        },
        Event::FocusIn {
            surface: popup,
            stamp: stamp(1, 2),
        },
        Event::Key {
            surface: popup,
            stamp: stamp(1, 2),
            event: crate::testing::key_event(
                kosmo_types::KeyMeaning::Named(NamedKey::LEFT),
                kosmo_types::KeyAction::Press,
            ),
        },
    ];
    let r1 = runtime.round(&mut app, r1_in).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(popup, size),
    );
    assert!(runtime.layout(popup).is_some());
    assert_eq!(r1.frames.len(), 2);
    assert!(
        r1.accessibility
            .iter()
            .any(|(s, u)| *s == popup && u.tree.is_some())
    );
    assert_eq!(runtime.held_keys(popup).len(), 1);

    // Round 2: SurfaceClosed arrives for popup followed by a key for popup,
    // finishing WITHOUT a layout pass. Focus, held keys, and cached layout must
    // clear immediately, the trailing key drops with Dropped::NoFocus, and
    // focus returns to parent SURFACE with RegionGen advanced.
    let mut r2_in = input(5);
    r2_in.events = vec![
        Event::SurfaceClosed { surface: popup },
        Event::Key {
            surface: popup,
            stamp: stamp(1, 2),
            event: crate::testing::key_event(
                kosmo_types::KeyMeaning::Named(NamedKey::RIGHT),
                kosmo_types::KeyAction::Press,
            ),
        },
    ];
    let r2 = runtime.round(&mut app, r2_in).finish(&app);
    assert!(runtime.layout(popup).is_none());
    assert!(runtime.focus(popup).is_none());
    assert!(runtime.held_keys(popup).is_empty());
    assert_eq!(runtime.counts().dropped_no_focus, 1);
    assert_eq!(runtime.focus(SURFACE), Some((stamp(1, 1), true)));
    assert_eq!(runtime.region_gen(SURFACE), crate::RegionGen::new(1));
    assert!(
        r2.record
            .lines()
            .iter()
            .any(|l| l.starts_with("synthetic-release surface 2 "))
    );
    assert!(
        r2.record
            .lines()
            .contains(&"surface-closed surface 2".to_string())
    );
    assert!(
        r2.record
            .lines()
            .contains(&"focus-returned surface 1 region-gen 1".to_string())
    );

    // Round 3: re-laying out popup with an unchanged view (`ViewPass::Skipped`)
    // must draw a fresh frame (proving `drawn.remove`) and emit a full
    // accessibility TreeUpdate (proving `pushed.remove`).
    let r3 = runtime.round(&mut app, input(10)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(popup, size),
    );
    assert_eq!(r3.view, ViewPass::Skipped);
    assert!(r3.frames.iter().any(|(s, _, _)| *s == popup));
    assert!(
        r3.accessibility
            .iter()
            .any(|(s, u)| *s == popup && u.tree.is_some())
    );
}

#[test]
fn ghost_repeat_long_press_and_orphan_release_drop_after_region_advance() {
    let mut app = TestApp::default();
    let mut runtime = Runtime::new();
    let st = stamp(1, 1);

    let left = |action| {
        let mut ev =
            crate::testing::key_event(kosmo_types::KeyMeaning::Named(NamedKey::LEFT), action);
        ev.usage = kosmo_types::HidUsage::new(0x07, 0x50);
        ev
    };

    // Round 1: FocusIn + Press(Left) -> held, then RegionFocusChanged clears
    // held keys and marks Left as synthetically released.
    let mut r1 = input(1);
    r1.events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: st,
        },
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::Press),
        },
        Event::RegionFocusChanged { surface: SURFACE },
    ];
    let out1 = runtime.round(&mut app, r1).finish(&app);
    assert!(runtime.held_keys(SURFACE).is_empty());
    assert!(
        out1.record
            .lines()
            .iter()
            .any(|l| l.contains("synthetic-release surface 1 usage 7:50"))
    );
    let commands_after_r1 = app.log.len();

    // Round 2 (negative cases): trailing Repeat, LongPress, and physical
    // Release for the synthetically released Left key all drop with
    // Dropped::RegionGeneration and dispatch nothing to the new region.
    let mut r2 = input(2);
    r2.events = vec![
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::Repeat),
        },
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::LongPress),
        },
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::Release),
        },
    ];
    let out2 = runtime.round(&mut app, r2).finish(&app);
    assert_eq!(runtime.counts().dropped_region_generation, 3);
    assert_eq!(app.log.len(), commands_after_r1);
    assert_eq!(
        out2.record
            .lines()
            .iter()
            .filter(|l| l.ends_with("dropped region-generation"))
            .count(),
        3
    );

    // Round 3 (positive case): a fresh Press(Left) in the new region re-arms
    // held_keys so a subsequent Repeat(Left) succeeds and dispatches.
    let mut r3 = input(3);
    r3.events = vec![
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::Press),
        },
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::Repeat),
        },
        Event::Key {
            surface: SURFACE,
            stamp: st,
            event: left(kosmo_types::KeyAction::Release),
        },
    ];
    let out3 = runtime.round(&mut app, r3).finish(&app);
    assert_eq!(runtime.counts().dropped_region_generation, 3);
    assert!(runtime.held_keys(SURFACE).is_empty());
    assert!(
        out3.record
            .lines()
            .iter()
            .filter(|l| l.contains("handled kosmo.MoveLeft"))
            .count()
            == 2
    );
}

/// A backend that lost events, a key release among them, says so with a focus
/// out that carries the stamp of the latest focus in, and gives the focus back
/// with the same stamp.
#[test]
fn a_key_held_when_the_focus_leaves_does_nothing_until_it_is_pressed_again() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Message)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    let key = |action| Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 1),
        event: key_event(KeyMeaning::Named(NamedKey::LEFT), action),
    };
    let late = || {
        vec![
            key(KeyAction::Repeat),
            key(KeyAction::LongPress),
            key(KeyAction::Release),
        ]
    };
    let enter = || Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(1, 1),
    };
    let handled = |app: &TestApp| {
        app.log
            .iter()
            .filter(|entry| **entry == Logged::Own(Note::Handled(MOVE_LEFT)))
            .count()
    };

    round(&mut runtime, &mut app, 0, vec![enter()]);
    round(&mut runtime, &mut app, 1, vec![key(KeyAction::Press)]);
    assert_eq!(handled(&app), 1);
    assert_eq!(runtime.held_keys(SURFACE).len(), 1);

    let left = round(
        &mut runtime,
        &mut app,
        2,
        vec![Event::FocusOut {
            surface: SURFACE,
            stamp: stamp(1, 1),
        }],
    );
    assert!(runtime.held_keys(SURFACE).is_empty());
    assert!(
        left.record
            .lines()
            .contains(&"synthetic-release surface 1 usage 7:4".to_string())
    );

    // Without the focus, and with it again under the same stamp.
    round(&mut runtime, &mut app, 3, late());
    assert_eq!(runtime.counts().dropped_no_focus, 3);
    round(&mut runtime, &mut app, 4, vec![enter()]);
    round(&mut runtime, &mut app, 5, late());
    assert_eq!(runtime.counts().dropped_region_generation, 3);
    assert_eq!(handled(&app), 1);

    round(
        &mut runtime,
        &mut app,
        6,
        vec![key(KeyAction::Press), key(KeyAction::Repeat)],
    );
    assert_eq!(handled(&app), 3);
    assert_eq!(runtime.held_keys(SURFACE).len(), 1);
}

/// An application ends the keys that are held when it takes the focus away from a
/// control that is gone.
#[test]
fn a_key_whose_holding_the_application_ends_does_nothing_until_it_is_pressed_again() {
    let mut app = TestApp {
        view: Some(focused_view(Reply::Message)),
        ..TestApp::default()
    };
    let mut runtime = Runtime::new();
    let key = |action| Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 1),
        event: key_event(KeyMeaning::Named(NamedKey::LEFT), action),
    };
    let enter = Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(1, 1),
    };
    round(&mut runtime, &mut app, 0, vec![enter]);
    round(&mut runtime, &mut app, 1, vec![key(KeyAction::Press)]);
    let region = runtime.region_gen(SURFACE);
    runtime.end_held_keys(SURFACE);
    assert!(runtime.held_keys(SURFACE).is_empty());
    assert_eq!(runtime.region_gen(SURFACE), region);

    let late = [KeyAction::Repeat, KeyAction::LongPress, KeyAction::Release];
    let output = round(&mut runtime, &mut app, 2, late.map(key).to_vec());
    let released = "synthetic-release surface 1 usage 7:4".to_string();
    assert!(output.record.lines().contains(&released));
    assert_eq!(runtime.counts().dropped_region_generation, 3);
    let handled = |app: &TestApp| {
        let is_it = |entry: &&Logged| **entry == Logged::Own(Note::Handled(MOVE_LEFT));
        app.log.iter().filter(is_it).count()
    };
    assert_eq!(handled(&app), 1);
    let again = [KeyAction::Press, KeyAction::Repeat];
    round(&mut runtime, &mut app, 3, again.map(key).to_vec());
    assert_eq!(handled(&app), 3);
}

#[test]
fn surface_closed_records_parent_region_saturation_without_wrapping() {
    let mut app = TestApp::default();
    let mut runtime = Runtime::new();
    let popup = SurfaceId::new(2);
    runtime.register_surface_parent(popup, SURFACE);

    let mut r1 = input(1);
    r1.events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        },
        Event::FocusIn {
            surface: popup,
            stamp: stamp(1, 2),
        },
    ];
    runtime.round(&mut app, r1).finish(&app);
    runtime
        .focus
        .set_region_gen(SURFACE, crate::RegionGen::new(u64::MAX));

    let mut r2 = input(2);
    r2.events = vec![Event::SurfaceClosed { surface: popup }];
    let out2 = runtime.round(&mut app, r2).finish(&app);
    assert_eq!(runtime.region_gen(SURFACE), crate::RegionGen::new(u64::MAX));
    assert!(
        out2.record
            .lines()
            .contains(&"region-focus saturated surface 1".to_string())
    );
    assert!(
        out2.record
            .lines()
            .contains(&format!("focus-returned surface 1 region-gen {}", u64::MAX))
    );
}

#[test]
fn rejected_auxiliary_surface_view_records_rejection_and_removes_tree() {
    #[derive(Clone, Debug, PartialEq)]
    struct AuxCtrl;

    impl Control<AuxRejectApp> for AuxCtrl {
        type State = ();

        fn kind(&self) -> crate::Kind {
            crate::Kind::new("aux")
        }

        fn draw(&self, _: &mut crate::DrawContext<'_, ()>) {}
    }

    struct AuxRejectApp {
        aux: SurfaceId,
        invalid: bool,
    }

    impl App for AuxRejectApp {
        type Message = ();
        type Control = AuxCtrl;
        type Port = TestPort;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<AuxCtrl> {
            View::new(Key::new(0), AuxCtrl).region()
        }

        fn surface_view(&self, surface: SurfaceId) -> Option<View<AuxCtrl>> {
            if surface != self.aux {
                return None;
            }
            if self.invalid {
                Some(
                    View::new(Key::new(0), AuxCtrl)
                        .child(View::new(Key::new(1), AuxCtrl))
                        .child(View::new(Key::new(1), AuxCtrl)),
                )
            } else {
                Some(View::new(Key::new(0), AuxCtrl).child(View::new(Key::new(1), AuxCtrl)))
            }
        }
    }

    let aux = SurfaceId::new(9);
    let mut app = AuxRejectApp {
        aux,
        invalid: false,
    };
    let mut runtime = Runtime::new();
    let mut fonts = crate::testing::font_set();
    let size = PixelSize::new(64, 32).unwrap();

    // Round 1: valid auxiliary view builds and stays tracked.
    let out1 = runtime.round(&mut app, input(0)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(aux, size),
    );
    assert_eq!(out1.view, ViewPass::Rebuilt);
    assert!(runtime.surface_tree(aux).is_some());

    // Round 2: invalid auxiliary view records `view rejected` and removes the stale tree.
    app.invalid = true;
    runtime.mark_view_dirty();
    let out2 = runtime.round(&mut app, input(1)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(aux, size),
    );
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.starts_with("view rejected duplicate-key")),
        "expected view rejected entry in record: {:?}",
        out2.record.lines()
    );
    assert!(runtime.surface_tree(aux).is_none());
    // Rejected auxiliary view must not fall back to the main tree.
    assert!(runtime.layout(aux).is_none());
    assert!(!out2.frames.iter().any(|(s, _, _)| *s == aux));
    assert!(!out2.accessibility.iter().any(|(s, _)| *s == aux));
}

#[test]
fn retired_auxiliary_surface_skips_layout_draw_accessibility_and_dispatch() {
    #[derive(Clone, Debug, PartialEq)]
    struct AuxCtrl;

    impl Control<AuxToggleApp> for AuxCtrl {
        type State = ();

        fn kind(&self) -> crate::Kind {
            crate::Kind::new("aux-toggle")
        }

        fn draw(&self, _: &mut crate::DrawContext<'_, ()>) {}
    }

    struct AuxToggleApp {
        aux: SurfaceId,
        aux_open: bool,
        commands_seen: usize,
    }

    impl App for AuxToggleApp {
        type Message = ();
        type Control = AuxCtrl;
        type Port = TestPort;

        fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
            if matches!(message, Message::Own(())) {
                self.commands_seen += 1;
            }
        }

        fn view(&self) -> View<AuxCtrl> {
            View::new(Key::new(0), AuxCtrl).region().focused()
        }

        fn surface_view(&self, surface: SurfaceId) -> Option<View<AuxCtrl>> {
            (surface == self.aux && self.aux_open)
                .then(|| View::new(Key::new(0), AuxCtrl).region().focused())
        }

        fn command(&self, _: &crate::Command) -> Option<()> {
            Some(())
        }
    }

    let aux = SurfaceId::new(11);
    let mut app = AuxToggleApp {
        aux,
        aux_open: true,
        commands_seen: 0,
    };
    let mut runtime = Runtime::new();
    let mut fonts = crate::testing::font_set();
    let size = PixelSize::new(64, 32).unwrap();

    // Round 1: auxiliary surface builds, lays out, paints, and pushes a11y.
    let mut in1 = input(0);
    in1.events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        },
        Event::FocusIn {
            surface: aux,
            stamp: stamp(1, 2),
        },
    ];
    let out1 = runtime.round(&mut app, in1).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(aux, size),
    );
    assert!(runtime.surface_tree(aux).is_some());
    assert!(runtime.layout(aux).is_some());
    assert!(out1.frames.iter().any(|(s, _, _)| *s == aux));
    assert!(out1.accessibility.iter().any(|(s, _)| *s == aux));

    // Round 2: auxiliary view closes (`surface_view` -> `None`) while `aux` is
    // still listed in `sizes`; runtime must NOT flash the main tree onto `aux`.
    app.aux_open = false;
    runtime.mark_view_dirty();
    let out2 = runtime.round(&mut app, input(1)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(aux, size),
    );
    assert!(runtime.surface_tree(aux).is_none());
    assert!(runtime.layout(aux).is_none());
    assert!(!out2.frames.iter().any(|(s, _, _)| *s == aux));
    assert!(!out2.accessibility.iter().any(|(s, _)| *s == aux));

    // Round 3: key event arriving on retired `aux` before teardown must be
    // ignored instead of dispatching through the main control tree.
    let mut in3 = input(2);
    in3.events = vec![Event::Key {
        surface: aux,
        stamp: stamp(1, 2),
        event: kosmo_types::KeyEvent {
            usage: kosmo_types::HidUsage::new(0x07, 0x28),
            meaning: kosmo_types::KeyMeaning::Named(kosmo_types::NamedKey::EXECUTE),
            mods: kosmo_types::ModSet::EMPTY,
            action: kosmo_types::KeyAction::Press,
            time: MonoTime::from_nanos(2),
            synthetic: false,
        },
    }];
    let out3 = runtime.round(&mut app, in3).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, crate::TOKENS)
            .surface(SURFACE, size)
            .surface(aux, size),
    );
    assert_eq!(app.commands_seen, 0);
    assert!(runtime.layout(aux).is_none());
    assert!(!out3.frames.iter().any(|(s, _, _)| *s == aux));
    assert!(!out3.accessibility.iter().any(|(s, _)| *s == aux));
}
