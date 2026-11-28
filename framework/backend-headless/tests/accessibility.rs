//! The accessibility tree that rounds of the shell push on the headless
//! backend, read back through the test hooks and queried by role and name:
//! a round pushes the tree and presents its frame; a query finds the one
//! node of a role and a name and tells a missing node from several; there
//! is no tree to query before the first push.

// These tests need the test hooks: the check builds this package once
// more with them, and a build without them compiles this file empty.
#![cfg(feature = "test-hooks")]

use std::collections::BTreeMap;

use kosmo_backend_headless::HeadlessBackend;
use kosmo_platform::accesskit::{self, NodeId, Role};
use kosmo_platform::{
    AccessibilityTree, PixelSize, PlatformCaps, PlatformTestHooks, ResourceId, SurfaceId,
    SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_testkit::query::{QueryError, find};
use kosmo_text::{MONO_FILE, SANS_FILE};
use kosmo_types::{PixelFormat, Point};
use kosmo_ui::{
    App, Column, Command, Control, DrawContext, EVALUATE_SELECTION, Font, FontSize, JobPort, Key,
    Kind, Message, Node, Out, RoundEnd, Shell, Text, View, WidgetId,
};

/// The two fonts as resources, named by their files in the asset manifest
/// of `kosmo-text`, and their bytes from its asset directory.
const SANS_RESOURCE: ResourceId = ResourceId::new(SANS_FILE);
const MONO_RESOURCE: ResourceId = ResourceId::new(MONO_FILE);
const SANS_BYTES: &[u8] = include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
const MONO_BYTES: &[u8] = include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");

/// The width and height of the main surface in pixels.
const WIDTH: u32 = 100;
const HEIGHT: u32 = 60;

/// The two lines of the history list.
const ITEMS: [&str; 2] = ["1+2 = 3", "2*3 = 6"];

/// The most rounds that [`run_until_idle`] runs.
const MAX_ROUNDS: usize = 16;

/// A calculator's window: a one-line input, a result line and a list of
/// two earlier lines. The view marks the input as focused until the
/// application handles Execute, which moves the mark to the result line.
struct Calculator {
    items: [&'static str; 2],
    on_result: bool,
}

enum Msg {
    Evaluate,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    /// A column, the window named `Main`.
    Window,
    /// A text leaf, the one-line input named `Input` with its text as its
    /// value.
    Input(&'static str),
    /// A text leaf, the result line named `Result` with its text as its
    /// value.
    Result(&'static str),
    /// A column, the list named `History`.
    List,
    /// A text leaf, a list item named by its text.
    Item(&'static str),
}

impl Control<Calculator> for Part {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Part::Window => "window",
            Part::Input(_) => "input",
            Part::Result(_) => "result",
            Part::List => "list",
            Part::Item(_) => "item",
        })
    }

    fn layout(&self, _: &()) -> Node<'_> {
        match self {
            Part::Window | Part::List => Node::Column(Column::new()),
            Part::Input(text) | Part::Result(text) | Part::Item(text) => {
                Node::Text(Text::new(text, Font::Sans, FontSize::Small))
            }
        }
    }

    fn accessibility(&self, _: &(), node: &mut accesskit::Node) {
        match self {
            Part::Window => {
                node.set_role(Role::Window);
                node.set_label("Main");
            }
            Part::Input(text) => {
                node.set_role(Role::TextInput);
                node.set_label("Input");
                node.set_value(*text);
            }
            Part::Result(text) => {
                node.set_role(Role::Status);
                node.set_label("Result");
                node.set_value(*text);
            }
            Part::List => {
                node.set_role(Role::List);
                node.set_label("History");
            }
            Part::Item(_) => node.set_role(Role::ListItem),
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        if let Some(text) = cx.text()
            && let Ok(run) = text.paragraph.run(Point::default(), cx.color(text.color))
        {
            cx.draw(run);
        }
    }
}

impl App for Calculator {
    type Message = Msg;
    type Control = Part;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(Msg::Evaluate) = message {
            self.on_result = true;
        }
    }

    fn view(&self) -> View<Part> {
        let input = View::new(Key::new(1), Part::Input("1+2"));
        let result = View::new(Key::new(2), Part::Result("3"));
        let (input, result) = if self.on_result {
            (input, result.focused())
        } else {
            (input.focused(), result)
        };
        let list = View::new(Key::new(3), Part::List)
            .child(View::new(Key::new(4), Part::Item(self.items[0])))
            .child(View::new(Key::new(5), Part::Item(self.items[1])));
        View::new(Key::new(0), Part::Window)
            .child(input)
            .child(result)
            .child(list)
    }

    fn command(&self, command: &Command) -> Option<Msg> {
        (command.id == EVALUATE_SELECTION).then_some(Msg::Evaluate)
    }
}

/// An execution port that runs no jobs.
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

/// The shell of a calculator whose history holds `items`.
fn calculator(items: [&'static str; 2]) -> Shell<Calculator> {
    let app = Calculator {
        items,
        on_result: false,
    };
    Shell::new(app, NoJobs)
}

/// A headless backend with the two fonts as resources and its main
/// surface of 100 × 60 pixels, for which it queues `Configure` and
/// `FocusIn`.
#[allow(clippy::unwrap_used, reason = "a fixed size that is valid")]
fn backend() -> (HeadlessBackend, SurfaceId) {
    let size = PixelSize::new(WIDTH, HEIGHT).unwrap();
    let caps = PlatformCaps::new(vec![PixelFormat::Rgba8Premul], size);
    let fonts = BTreeMap::from([
        (SANS_RESOURCE, SANS_BYTES.to_vec()),
        (MONO_RESOURCE, MONO_BYTES.to_vec()),
    ]);
    let mut backend = HeadlessBackend::new(caps, fonts);
    let request = SurfaceRequest {
        role: SurfaceRole::Main,
        size,
        format: PixelFormat::Rgba8Premul,
    };
    let main = backend.create_surface(request).unwrap();
    (backend, main)
}

/// Runs rounds of `shell` on `backend`, each with the deadline that the
/// round before left, until a wait finds the backend idle, and returns how
/// each ended.
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed round, or a backend that never becomes idle, fails the calling test"
)]
fn run_until_idle(shell: &mut Shell<Calculator>, backend: &mut HeadlessBackend) -> Vec<RoundEnd> {
    let mut ends = Vec::new();
    for _ in 0..MAX_ROUNDS {
        let end = shell.run_round(backend, shell.next_deadline()).unwrap();
        let idle = end.wait == WaitEnd::Idle;
        ends.push(end);
        if idle {
            return ends;
        }
    }
    panic!("the backend is not idle after {MAX_ROUNDS} rounds");
}

/// A calculator whose history holds `items`, run on a new headless
/// backend until it is idle, with the backend and its main surface.
fn settled(items: [&'static str; 2]) -> (HeadlessBackend, SurfaceId, Shell<Calculator>) {
    let (mut backend, main) = backend();
    let mut shell = calculator(items);
    run_until_idle(&mut shell, &mut backend);
    (backend, main, shell)
}

/// The tree that `backend` keeps for `surface`, or why a test cannot query
/// it: before the first push there is none.
fn pushed(backend: &HeadlessBackend, surface: SurfaceId) -> Result<&AccessibilityTree, String> {
    match backend.a11y_tree(surface) {
        Ok(Some(tree)) => Ok(tree),
        Ok(None) => Err(format!(
            "surface {} has no accessibility tree yet",
            surface.get()
        )),
        Err(error) => Err(format!("surface {}: {error:?}", surface.get())),
    }
}

/// The control of `shell` at `path` of child indices from the root.
#[allow(
    clippy::unwrap_used,
    reason = "a missing control fails the calling test"
)]
fn control(shell: &Shell<Calculator>, path: &[usize]) -> WidgetId {
    let tree = shell.runtime().tree();
    path.iter()
        .fold(tree.root().unwrap(), |id, &index| tree.children(id)[index])
}

/// The identifier of the accessibility node of the control `id`.
fn node_of(id: WidgetId) -> NodeId {
    NodeId(id.to_bits())
}

#[test]
fn a_round_on_the_headless_backend_pushes_the_tree_and_presents_the_frame() {
    let (mut backend, main) = backend();
    let mut shell = calculator(ITEMS);
    assert!(backend.read_back(main).unwrap().is_none());

    // The first round takes the backend's Configure and FocusIn, builds
    // the view, lays it out and draws it, and in the same round pushes the
    // whole tree and presents the frame.
    let first = shell
        .run_round(&mut backend, shell.next_deadline())
        .unwrap();
    assert_eq!(first.wait, WaitEnd::Events);
    let [(pushed_to, update)] = first.output.accessibility.as_slice() else {
        panic!("one update: {:?}", first.output.accessibility);
    };
    assert_eq!(*pushed_to, main);
    assert_eq!(update.nodes.len(), 6);
    assert_eq!(
        update.tree.as_ref().map(|info| info.root),
        Some(node_of(control(&shell, &[])))
    );
    assert_eq!(first.output.frames.len(), 1);
    let tree = pushed(&backend, main).unwrap().clone();
    assert_eq!(tree.node_count(), 6);
    assert_eq!(tree.root(), node_of(control(&shell, &[])));
    let read = backend.read_back(main).unwrap().unwrap();
    assert_eq!((read.desc.width(), read.desc.height()), (WIDTH, HEIGHT));

    // The rounds until the backend is idle, the one that takes the release
    // among them, push and draw nothing, and the tree stays.
    let rest = run_until_idle(&mut shell, &mut backend);
    assert!(rest.len() >= 2);
    for end in &rest {
        assert!(end.output.accessibility.is_empty());
        assert!(end.output.frames.is_empty());
    }
    assert_eq!(pushed(&backend, main).unwrap(), &tree);
}

#[test]
fn a_query_finds_the_one_node_of_a_role_and_name() {
    let (backend, main, shell) = settled(ITEMS);
    let tree = pushed(&backend, main).unwrap();
    assert_eq!(
        find(tree, Role::TextInput, "Input"),
        Ok(node_of(control(&shell, &[0])))
    );
}

#[test]
fn a_query_for_a_node_that_the_tree_lacks_is_not_found() {
    let (backend, main, _) = settled(ITEMS);
    let tree = pushed(&backend, main).unwrap();
    assert_eq!(
        find(tree, Role::Button, "Evaluate"),
        Err(QueryError::NotFound {
            role: Role::Button,
            name: "Evaluate".to_string(),
        })
    );
}

#[test]
fn a_query_that_matches_two_nodes_is_not_unique_and_differs_from_not_found() {
    let (backend, main, _) = settled(["1+2 = 3", "1+2 = 3"]);
    let tree = pushed(&backend, main).unwrap();
    let not_unique = find(tree, Role::ListItem, "1+2 = 3").unwrap_err();
    assert_eq!(
        not_unique,
        QueryError::NotUnique {
            role: Role::ListItem,
            name: "1+2 = 3".to_string(),
            count: 2,
        }
    );
    let not_found = find(tree, Role::Button, "Evaluate").unwrap_err();
    assert_ne!(not_unique, not_found);
    assert_eq!(
        not_unique.to_string(),
        "2 nodes have the role ListItem and the name \"1+2 = 3\", not one"
    );
    assert_eq!(
        not_found.to_string(),
        "no node has the role Button and the name \"Evaluate\""
    );
}

#[test]
fn a_query_needs_both_the_role_and_the_name_letter_for_letter() {
    let (backend, main, _) = settled(ITEMS);
    let tree = pushed(&backend, main).unwrap();
    // The name of another role.
    assert_eq!(
        find(tree, Role::Label, "Input"),
        Err(QueryError::NotFound {
            role: Role::Label,
            name: "Input".to_string(),
        })
    );
    // The role with the name in another letter case.
    assert_eq!(
        find(tree, Role::TextInput, "input"),
        Err(QueryError::NotFound {
            role: Role::TextInput,
            name: "input".to_string(),
        })
    );
}

#[test]
fn before_the_first_push_there_is_no_tree_to_query() {
    let (mut backend, main) = backend();
    let mut shell = calculator(ITEMS);
    assert_eq!(backend.a11y_tree(main), Ok(None));
    assert_eq!(
        pushed(&backend, main),
        Err("surface 1 has no accessibility tree yet".to_string())
    );
    shell
        .run_round(&mut backend, shell.next_deadline())
        .unwrap();
    assert!(pushed(&backend, main).is_ok());
}
