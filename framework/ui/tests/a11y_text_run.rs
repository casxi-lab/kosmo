//! Integration tests for synthetic `Role::TextRun` accessibility children
//! emitted for `Role::TextInput` controls.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]

use kosmo_platform::accesskit::{Node as A11yNode, NodeId, Role, TextPosition, TextSelection};
use kosmo_platform::{AccessibilityTree, MAX_A11Y_NODES, PixelSize};
use kosmo_text::FontSet;
use kosmo_types::{Fx, MonoTime, Size};
use kosmo_ui::{
    App, Column, Control, DrawContext, Input, JobPort, Key, Kind, LayoutInput, MAX_WIDGETS,
    Message, Node, Out, Runtime, SurfaceId, TEXT_RUN_NODE_ID_BIT, TOKENS, TextRunA11y, View,
    WidgetId, text_run_node_id,
};

const SANS_BYTES: &[u8] = include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
const MONO_BYTES: &[u8] = include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");

const SURFACE: SurfaceId = SurfaceId::new(1);

#[derive(Default)]
struct NoopPort;

impl JobPort for NoopPort {
    type Request = ();
    type Submission = u64;
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<u64, ()> {
        Ok(0)
    }

    fn cancel(&mut self, _: &u64) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Window,
    Input {
        label: &'static str,
        run: Option<TextRunA11y>,
    },
    LabelWithRun(TextRunA11y),
    Spacer,
}

impl Control<TestApp> for Part {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Part::Window => "window",
            Part::Input { .. } => "input",
            Part::LabelWithRun(_) => "label-with-run",
            Part::Spacer => "spacer",
        })
    }

    fn layout(&self, _: &()) -> Node<'_> {
        match self {
            Part::Window => Node::Column(Column::new()),
            Part::Input { .. } | Part::LabelWithRun(_) => {
                let w = Fx::from_pixels(120).unwrap();
                let h = Fx::from_pixels(24).unwrap();
                Node::Fixed(Size::new(w, h).unwrap())
            }
            Part::Spacer => Node::Empty,
        }
    }

    fn accessibility(&self, _: &(), node: &mut A11yNode) {
        match self {
            Part::Window => {
                node.set_role(Role::Window);
                node.set_label("Main");
            }
            Part::Input { label, run } => {
                node.set_role(Role::TextInput);
                node.set_label(*label);
                if let Some(run) = run {
                    node.set_value(run.text.as_str());
                }
            }
            Part::LabelWithRun(run) => {
                node.set_role(Role::Label);
                node.set_label(run.text.as_str());
            }
            Part::Spacer => {}
        }
    }

    fn accessibility_text_run(&self, _: &()) -> Option<TextRunA11y> {
        match self {
            Part::Input { run, .. } => run.clone(),
            Part::LabelWithRun(run) => Some(run.clone()),
            Part::Window | Part::Spacer => None,
        }
    }

    fn draw(&self, _: &mut DrawContext<'_, ()>) {}
}

struct TestApp {
    view: View<Part>,
}

impl App for TestApp {
    type Message = ();
    type Control = Part;
    type Port = NoopPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Part> {
        self.view.clone()
    }
}

fn fonts() -> FontSet {
    FontSet::new(SANS_BYTES, MONO_BYTES).unwrap()
}

fn run_a11y_round(
    runtime: &mut Runtime<TestApp>,
    app: &mut TestApp,
    fonts: &mut FontSet,
) -> Vec<kosmo_platform::accesskit::TreeUpdate> {
    let layout =
        LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, PixelSize::new(200, 100).unwrap());
    let output = runtime
        .round(app, Input::new(MonoTime::ZERO))
        .finish_with(app, layout);
    output
        .accessibility
        .into_iter()
        .map(|(surface, update)| {
            assert_eq!(surface, SURFACE);
            update
        })
        .collect()
}

fn find_input_widget(runtime: &Runtime<TestApp>) -> WidgetId {
    runtime
        .tree()
        .preorder()
        .into_iter()
        .find(|&id| matches!(runtime.tree().control(id), Some(Part::Input { .. })))
        .expect("input control must exist in tree")
}

#[test]
fn text_input_emits_deterministic_text_run_child_and_selection() {
    // "a" (1 byte), "é" (2 bytes), "👨‍👩‍👧" (18 UTF-8 bytes), "z" (1 byte)
    let text = "aé👨‍👩‍👧z";
    let grapheme_lengths = vec![1, 2, 18, 1];
    assert_eq!(grapheme_lengths.iter().sum::<usize>(), text.len());

    let mut app = TestApp {
        view: View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Expression",
                    run: Some(TextRunA11y::new(text, grapheme_lengths, 3, 1)),
                },
            )
            .focused(),
        ),
    };
    let mut fonts = fonts();
    let mut runtime = Runtime::new();

    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    let tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();

    let widget_id = find_input_widget(&runtime);
    let input_node_id = NodeId(widget_id.to_bits());
    let run_node_id = text_run_node_id(widget_id);
    assert_eq!(run_node_id, NodeId(widget_id.to_bits() | (1_u64 << 63)));
    assert_eq!(run_node_id.0 & TEXT_RUN_NODE_ID_BIT, TEXT_RUN_NODE_ID_BIT);
    assert_ne!(input_node_id, run_node_id);
    assert_eq!(tree.focus(), input_node_id);
    assert_eq!(tree.node_count(), 3);

    let input_node = tree.node(input_node_id).unwrap();
    assert_eq!(input_node.role(), Role::TextInput);
    assert_eq!(input_node.label(), Some("Expression"));
    assert_eq!(input_node.value(), Some(text));
    assert_eq!(input_node.children(), &[run_node_id]);
    assert_eq!(
        input_node.text_selection(),
        Some(&TextSelection {
            anchor: TextPosition {
                node: run_node_id,
                character_index: 3,
            },
            focus: TextPosition {
                node: run_node_id,
                character_index: 1,
            },
        })
    );

    let run_node = tree.node(run_node_id).unwrap();
    assert_eq!(run_node.role(), Role::TextRun);
    assert_eq!(run_node.value(), Some(text));
    assert_eq!(run_node.character_lengths(), &[1_u8, 2, 18, 1]);
    assert_eq!(run_node.bounds(), input_node.bounds());
    assert!(run_node.children().is_empty());
}

#[test]
fn overlong_grapheme_clusters_split_into_u8_chunks_and_adjust_selection() {
    // Cluster 0: 'a' (1 byte)
    // Cluster 1: 'e' + 150 combining acute accents (1 + 300 = 301 bytes -> [255, 46])
    // Cluster 2: 'b' + 255 combining acute accents (1 + 510 = 511 bytes -> [255, 255, 1])
    // Cluster 3: 'z' (1 byte)
    let mut long_text = String::from("a");
    long_text.push('e');
    for _ in 0..150 {
        long_text.push('\u{0301}');
    }
    long_text.push('b');
    for _ in 0..255 {
        long_text.push('\u{0301}');
    }
    long_text.push('z');
    let grapheme_lengths = vec![1, 301, 511, 1];
    assert_eq!(grapheme_lengths.iter().sum::<usize>(), long_text.len());

    // Selection spans from grapheme 2 (after 301-byte cluster -> chunk index 3)
    // to grapheme 3 (after 511-byte cluster -> chunk index 6).
    let mut app = TestApp {
        view: View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Long",
                    run: Some(TextRunA11y::new(long_text.clone(), grapheme_lengths, 2, 3)),
                },
            )
            .focused(),
        ),
    };
    let mut fonts = fonts();
    let mut runtime = Runtime::new();

    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    let tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
    let widget_id = find_input_widget(&runtime);
    let input_node = tree.node(NodeId(widget_id.to_bits())).unwrap();
    let run_node_id = text_run_node_id(widget_id);
    let run_node = tree.node(run_node_id).unwrap();

    assert_eq!(run_node.value(), Some(long_text.as_str()));
    assert_eq!(
        run_node.character_lengths(),
        &[1_u8, 255, 46, 255, 254, 2, 1]
    );
    let mut offset = 0usize;
    for &len in run_node.character_lengths() {
        offset += usize::from(len);
        assert!(
            long_text.is_char_boundary(offset),
            "chunk ended at non-UTF-8 boundary {offset}"
        );
    }
    assert_eq!(offset, long_text.len());
    assert_eq!(
        input_node.text_selection(),
        Some(&TextSelection {
            anchor: TextPosition {
                node: run_node_id,
                character_index: 3,
            },
            focus: TextPosition {
                node: run_node_id,
                character_index: 6,
            },
        })
    );

    // 3-byte combining marks (`U+20D0`, 100 copies -> 301 bytes) split at 253 + 48
    // on UTF-8 char boundaries rather than cutting mid-codepoint at 255.
    let mut three_byte = String::from("a");
    for _ in 0..100 {
        three_byte.push('\u{20D0}');
    }
    assert_eq!(three_byte.len(), 301);
    app.view = View::new(Key::new(0), Part::Window).child(
        View::new(
            Key::new(1),
            Part::Input {
                label: "ThreeByte",
                run: Some(TextRunA11y::new(three_byte.clone(), vec![301], 0, 1)),
            },
        )
        .focused(),
    );
    runtime.mark_view_dirty();
    let mut tree = tree;
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    tree.apply(updates.into_iter().next().unwrap()).unwrap();
    let run_node = tree.node(run_node_id).unwrap();
    assert_eq!(run_node.character_lengths(), &[253_u8, 48]);
    let mut offset = 0usize;
    for &len in run_node.character_lengths() {
        offset += usize::from(len);
        assert!(three_byte.is_char_boundary(offset));
    }
    assert_eq!(offset, three_byte.len());

    // Mismatched or mid-codepoint grapheme lengths fall back safely to per-char
    // UTF-8 lengths without panicking and clamp selection to the fallback range.
    let fallback_text = "e\u{0301}x";
    app.view = View::new(Key::new(0), Part::Window).child(
        View::new(
            Key::new(1),
            Part::Input {
                label: "Fallback",
                run: Some(TextRunA11y::new(fallback_text, vec![2, 2], 1, 9)),
            },
        )
        .focused(),
    );
    runtime.mark_view_dirty();
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    tree.apply(updates.into_iter().next().unwrap()).unwrap();
    let run_node = tree.node(run_node_id).unwrap();
    assert_eq!(run_node.character_lengths(), &[1_u8, 2, 1]);
    let input_node = tree.node(NodeId(widget_id.to_bits())).unwrap();
    assert_eq!(
        input_node.text_selection(),
        Some(&TextSelection {
            anchor: TextPosition {
                node: run_node_id,
                character_index: 1,
            },
            focus: TextPosition {
                node: run_node_id,
                character_index: 3,
            },
        })
    );

    // Out-of-range selection indices clamp cleanly to the end without panicking.
    app.view = View::new(Key::new(0), Part::Window).child(
        View::new(
            Key::new(1),
            Part::Input {
                label: "Long",
                run: Some(TextRunA11y::new("x", vec![1], 42, 99)),
            },
        )
        .focused(),
    );
    runtime.mark_view_dirty();
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    tree.apply(updates.into_iter().next().unwrap()).unwrap();
    let input_node = tree.node(NodeId(widget_id.to_bits())).unwrap();
    assert_eq!(
        input_node.text_selection(),
        Some(&TextSelection {
            anchor: TextPosition {
                node: run_node_id,
                character_index: 1,
            },
            focus: TextPosition {
                node: run_node_id,
                character_index: 1,
            },
        })
    );
}

#[test]
fn text_run_updates_incrementally_and_cleans_up_on_removal() {
    let mut app = TestApp {
        view: View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Input",
                    run: Some(TextRunA11y::new("abc", vec![1, 1, 1], 3, 3)),
                },
            )
            .focused(),
        ),
    };
    let mut fonts = fonts();
    let mut runtime = Runtime::new();

    // Round 1: initial full tree.
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    let mut tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
    let widget_id = find_input_widget(&runtime);
    let input_id = NodeId(widget_id.to_bits());
    let run_id = text_run_node_id(widget_id);
    assert_eq!(tree.node_count(), 3);

    // Round 2: only selection moves -> incremental update contains only TextInput, not TextRun.
    app.view = View::new(Key::new(0), Part::Window).child(
        View::new(
            Key::new(1),
            Part::Input {
                label: "Input",
                run: Some(TextRunA11y::new("abc", vec![1, 1, 1], 1, 2)),
            },
        )
        .focused(),
    );
    runtime.mark_view_dirty();
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    let update = updates.into_iter().next().unwrap();
    assert!(update.tree.is_none());
    let updated_ids: Vec<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
    assert_eq!(updated_ids, vec![input_id]);
    tree.apply(update).unwrap();
    assert_eq!(
        tree.node(input_id).unwrap().text_selection(),
        Some(&TextSelection {
            anchor: TextPosition {
                node: run_id,
                character_index: 1,
            },
            focus: TextPosition {
                node: run_id,
                character_index: 2,
            },
        })
    );

    // Round 3: text changes -> incremental update updates both TextInput value and TextRun.
    app.view = View::new(Key::new(0), Part::Window).child(
        View::new(
            Key::new(1),
            Part::Input {
                label: "Input",
                run: Some(TextRunA11y::new("abcd", vec![1, 1, 1, 1], 1, 2)),
            },
        )
        .focused(),
    );
    runtime.mark_view_dirty();
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    let update = updates.into_iter().next().unwrap();
    assert!(update.tree.is_none());
    let updated_ids: Vec<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
    assert_eq!(updated_ids, vec![input_id, run_id]);
    tree.apply(update).unwrap();
    assert_eq!(tree.node(run_id).unwrap().value(), Some("abcd"));
    assert_eq!(
        tree.node(run_id).unwrap().character_lengths(),
        &[1_u8, 1, 1, 1]
    );

    // Round 4: no change -> no update emitted.
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert!(updates.is_empty());

    // Round 5: TextInput removed -> both TextInput and synthetic TextRun disappear.
    app.view = View::new(Key::new(0), Part::Window);
    runtime.mark_view_dirty();
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    tree.apply(updates.into_iter().next().unwrap()).unwrap();
    assert_eq!(tree.node_count(), 1);
    assert!(tree.node(input_id).is_none());
    assert!(tree.node(run_id).is_none());
}

fn build_large_view(total_controls: usize) -> View<Part> {
    assert!((2..=MAX_WIDGETS).contains(&total_controls));
    let mut root = View::new(Key::new(0), Part::Window);
    root.push(
        View::new(
            Key::new(1),
            Part::Input {
                label: "CapTest",
                run: Some(TextRunA11y::new("hi", vec![1, 1], 0, 2)),
            },
        )
        .focused(),
    );
    for key in 2..total_controls as u64 {
        root.push(View::new(Key::new(key), Part::Spacer));
    }
    root
}

#[test]
fn synthetic_text_run_respects_max_a11y_nodes_cap() {
    let mut fonts = fonts();
    let mut runtime = Runtime::new();

    // 4095 controls + 1 synthetic TextRun = 4096 == MAX_A11Y_NODES: synthetic child is emitted.
    let mut app = TestApp {
        view: build_large_view(MAX_A11Y_NODES - 1),
    };
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    let mut tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
    assert_eq!(tree.node_count(), MAX_A11Y_NODES);

    let widget_id = find_input_widget(&runtime);
    let input_id = NodeId(widget_id.to_bits());
    let run_id = text_run_node_id(widget_id);
    assert_eq!(tree.node(input_id).unwrap().children(), &[run_id]);
    assert!(tree.node(input_id).unwrap().text_selection().is_some());
    assert!(tree.node(run_id).is_some());

    // Growing to 4096 controls (at the cap) omits the synthetic TextRun and
    // clears text_selection incrementally so total nodes stay <= MAX_A11Y_NODES.
    app.view = build_large_view(MAX_A11Y_NODES);
    runtime.mark_view_dirty();
    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    assert_eq!(updates.len(), 1);
    tree.apply(updates.into_iter().next().unwrap()).unwrap();
    assert_eq!(tree.node_count(), MAX_A11Y_NODES);
    assert!(tree.node(input_id).unwrap().children().is_empty());
    assert!(tree.node(input_id).unwrap().text_selection().is_none());
    assert!(tree.node(run_id).is_none());
}

#[test]
fn non_text_input_role_does_not_emit_synthetic_text_run() {
    let mut app = TestApp {
        view: View::new(Key::new(0), Part::Window).child(View::new(
            Key::new(1),
            Part::LabelWithRun(TextRunA11y::new("label", vec![1, 1, 1, 1, 1], 0, 5)),
        )),
    };
    let mut fonts = fonts();
    let mut runtime = Runtime::new();

    let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
    let tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
    assert_eq!(tree.node_count(), 2);
    for (id, node) in tree.nodes() {
        assert_eq!(id.0 & TEXT_RUN_NODE_ID_BIT, 0);
        assert_ne!(node.role(), Role::TextRun);
    }
}
