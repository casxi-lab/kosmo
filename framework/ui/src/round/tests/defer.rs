//! Keys that a control puts off until the next round: the boxes of a
//! measured leaf that a key handler sees, when they are missing, which
//! keys wait and for how long, what becomes of them when focus, region or
//! surface change meanwhile, and what the record and the next deadline say.

use kosmo_platform::PixelSize;
use kosmo_text::FontSet;
use kosmo_types::{Fx, HidUsage, KeyAction, KeyMeaning, ModSet, MonoTime, NamedKey, Size};

use super::super::*;
use crate::app::{Context, DrawContext, Handling, Message, Out, Phase};
use crate::command::{
    Command, DELETE_BACKWARD, EVALUATE_SELECTION, FOCUS_NEXT, INSERT_TEXT, MOVE_LEFT,
};
use crate::layout::{Column, Node};
use crate::measure::{Leaf, Measure, MeasureContext, Measured};
use crate::nav::{FocusNode, RegionId};
use crate::random::SplitMix64;
use crate::testing::{SURFACE, TestPort, font_set, key_event, press, stamp};
use crate::timer::{TimerLabel, TimerRequest};
use crate::tokens::{FontSize, TOKENS};
use crate::tree::{Key, Kind, View};

fn px(pixels: i32) -> Fx {
    Fx::from_pixels(pixels).unwrap()
}

/// A line of words that measures itself: each character is 10 pixels wide,
/// and the boxes are the left edges of the characters.
#[derive(Debug, PartialEq, Eq)]
struct Words(String);

impl Measure for Words {
    type Boxes = Vec<Fx>;

    fn measure(&self, _: FontSize, _: &mut MeasureContext<'_>) -> Measured<Vec<Fx>> {
        let edges = edges(&self.0);
        let width = px(10 * i32::try_from(edges.len()).unwrap());
        Measured {
            size: Size::new(width, px(10)).unwrap(),
            baseline: px(8),
            boxes: edges,
        }
    }
}

/// The left edge of each character of `words`.
fn edges(words: &str) -> Vec<Fx> {
    (0..)
        .zip(words.chars())
        .map(|(index, _)| px(10 * index))
        .collect()
}

/// The messages of the pad.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Note {
    /// The line takes this character at its end.
    Typed(char),
    /// The line loses its last character.
    Erased,
    /// The line has not looked at its boxes yet.
    Tried,
    /// The line handled `MoveLeft` and saw this content with these edges.
    Moved(String, Vec<Fx>),
    /// The sheet or the application handled `MoveLeft` after the line.
    Taken,
    /// The application handled `EvaluateSelection`.
    Asked,
    /// A control received a focus change or a timer.
    Told,
    /// Whether the line was told that its boxes may be out of date, and how many
    /// messages it was told of.
    Outdated(bool, usize),
}

/// The message of a line that saw `words` and their edges.
fn moved(words: &str) -> Note {
    Note::Moved(words.to_string(), edges(words))
}

/// What the controls of a pad do besides what every pad does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Way {
    #[default]
    Plain,
    /// Before the line looks at its boxes, it changes its presentation
    /// state, requests a frame and outputs a message, a job and a timer.
    Eager,
    /// The line outputs a message for `MoveLeft` and leaves the key to the
    /// sheet, which puts it off.
    Passing,
    /// The sheet and the line output a message for each focus change and
    /// timer.
    Telling,
    /// The line outputs for `DeleteBackward` whether its boxes may be out of
    /// date, and how many messages the round has.
    Wondering,
}

/// A control of the pad. Its presentation state counts the focus changes
/// and timers that it received; it calls `Context::defer` in both, where
/// that does nothing.
#[derive(Clone, Debug)]
enum Part {
    /// The root, a column, which handles `MoveLeft` after the line when it
    /// `takes` it.
    Sheet { takes: bool, way: Way },
    /// The focused line. For `MoveLeft` and `FocusNext` it needs its boxes
    /// and puts the key off without them, though it says that it handled
    /// the key.
    Line { words: Leaf, way: Way },
}

impl Part {
    /// Counts a focus change or a timer, for which it cannot wait.
    fn told(&self, cx: &mut Context<'_, Pad, u32>) {
        let (Part::Sheet { way, .. } | Part::Line { way, .. }) = self;
        *cx.state_mut() += 1;
        if *way == Way::Telling {
            cx.message(Note::Told);
        }
        cx.defer();
    }
}

impl Control<Pad> for Part {
    type State = u32;

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Part::Sheet { .. } => "sheet",
            Part::Line { .. } => "line",
        })
    }

    fn handle(&self, _: Phase, command: &Command, cx: &mut Context<'_, Pad, u32>) -> Handling {
        match self {
            Part::Sheet { takes, way } if command.id == MOVE_LEFT => {
                if *way == Way::Passing {
                    cx.defer();
                } else if *takes {
                    cx.message(Note::Taken);
                } else {
                    return Handling::Unhandled;
                }
            }
            Part::Sheet { .. } => return Handling::Unhandled,
            Part::Line { way, .. } => match (command.id, command.text) {
                (INSERT_TEXT, Some(character)) => cx.message(Note::Typed(character)),
                (DELETE_BACKWARD, _) if *way == Way::Wondering => {
                    let earlier = cx.messages().count();
                    cx.message(Note::Outdated(cx.is_outdated(), earlier));
                }
                (DELETE_BACKWARD, _) => cx.message(Note::Erased),
                (MOVE_LEFT, _) if *way == Way::Passing => {
                    cx.message(Note::Tried);
                    return Handling::Unhandled;
                }
                (MOVE_LEFT | FOCUS_NEXT, _) => {
                    if *way == Way::Eager {
                        *cx.state_mut() += 1;
                        cx.request_frame();
                        cx.message(Note::Tried);
                        cx.submit("try");
                        cx.timer(MonoTime::from_nanos(1_000), TimerLabel::new(5));
                    }
                    let seen = cx
                        .measured::<Words>()
                        .map(|(words, edges)| Note::Moved(words.0.clone(), edges.clone()));
                    match seen {
                        Some(note) => cx.message(note),
                        None => cx.defer(),
                    }
                }
                _ => return Handling::Unhandled,
            },
        }
        Handling::Handled
    }

    fn focus(&self, _: bool, cx: &mut Context<'_, Pad, u32>) {
        self.told(cx);
    }

    fn timer(&self, _: TimerLabel, cx: &mut Context<'_, Pad, u32>) {
        self.told(cx);
    }

    fn layout(&self, _: &u32) -> Node<'_> {
        match self {
            Part::Sheet { .. } => Node::Column(Column::new()),
            Part::Line { words, .. } => Node::Measured {
                leaf: words,
                size: FontSize::Body,
            },
        }
    }

    fn draw(&self, _: &mut DrawContext<'_, u32>) {}
}

/// Who handles `MoveLeft` when the line does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Taker {
    #[default]
    Nobody,
    Sheet,
    App,
}

/// The application: the words of its line, the words of a second line that
/// the surface `ASIDE` shows, if any, and a log of its own messages.
#[derive(Default)]
struct Pad {
    line: String,
    aside: Option<String>,
    taker: Taker,
    way: Way,
    log: Vec<Note>,
}

impl Pad {
    /// The view of a sheet with a focused line of `words`.
    fn sheet(&self, words: &str) -> View<Part> {
        let sheet = Part::Sheet {
            takes: self.taker == Taker::Sheet,
            way: self.way,
        };
        let line = Part::Line {
            words: Leaf::new(Words(words.to_string())),
            way: self.way,
        };
        View::new(Key::new(0), sheet).child(View::new(Key::new(1), line).focused())
    }
}

impl App for Pad {
    type Message = Note;
    type Control = Part;
    type Port = TestPort;

    fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
        if let Message::Own(note) = message {
            match note {
                Note::Typed(character) => self.line.push(character),
                Note::Erased => {
                    self.line.pop();
                }
                Note::Asked => out.submit("job"),
                _ => {}
            }
            self.log.push(note);
        }
    }

    fn view(&self) -> View<Part> {
        self.sheet(&self.line)
    }

    fn surface_view(&self, surface: SurfaceId) -> Option<View<Part>> {
        self.aside
            .as_deref()
            .filter(|_| surface == ASIDE)
            .map(|words| self.sheet(words))
    }

    fn command(&self, command: &Command) -> Option<Note> {
        match command.id {
            MOVE_LEFT if self.taker == Taker::App => Some(Note::Taken),
            EVALUATE_SELECTION => Some(Note::Asked),
            _ => None,
        }
    }
}

/// The second surface.
const ASIDE: SurfaceId = SurfaceId::new(2);

/// A pad whose line is "ab".
fn pad() -> Pad {
    Pad {
        line: "ab".to_string(),
        ..Pad::default()
    }
}

/// What a batch of keys gave over the rounds until none waited.
#[derive(Default)]
struct Settled {
    /// The record lines of the keys, in the order of their outcomes.
    decided: Vec<String>,
    /// How many times a key waited.
    waits: usize,
    /// How many parts of the batch came while a key waited.
    behind: usize,
}

/// A pad with its runtime, its font set and the surfaces that have a size.
struct Desk {
    runtime: Runtime<Pad>,
    app: Pad,
    fonts: FontSet,
    sized: Vec<SurfaceId>,
}

impl Desk {
    /// The desk of `app` after its first round, at time 0, in which the
    /// test surface gains focus and the surfaces of `sized` are laid out.
    fn new(app: Pad, sized: &[SurfaceId]) -> Desk {
        Desk::with_layout_bytes(app, sized, MAX_LAYOUT_BYTES)
    }

    /// The desk of [`Desk::new`] whose runtime keeps at most `most` bytes of
    /// layouts.
    fn with_layout_bytes(app: Pad, sized: &[SurfaceId], most: usize) -> Desk {
        let mut desk = Desk {
            runtime: Runtime::new().with_layout_byte_limit(most),
            app,
            fonts: font_set(),
            sized: sized.to_vec(),
        };
        desk.round(0, vec![focus_in(1)]);
        desk
    }

    /// Runs a round with `input` and the layout pass.
    fn run(&mut self, input: Input<TestPort>) -> Output {
        let size = PixelSize::new(200, 40).unwrap();
        let mut layout = LayoutInput::new(&mut self.fonts, 0, TOKENS);
        for &surface in &self.sized {
            layout = layout.surface(surface, size);
        }
        self.runtime
            .round(&mut self.app, input)
            .finish_with(&self.app, layout)
    }

    /// Runs a round at `time` with `events`.
    fn round(&mut self, time: u64, events: Vec<Event>) -> Output {
        let mut input = Input::new(MonoTime::from_nanos(time));
        input.events = events;
        self.run(input)
    }

    /// Runs a round at `time` with `events`, and returns the lines of its
    /// record for keys and its next deadline in nanoseconds.
    fn keys(&mut self, time: u64, events: Vec<Event>) -> (Vec<String>, Option<u64>) {
        let output = self.round(time, events);
        let deadline = output.next_deadline.map(MonoTime::as_nanos);
        (key_lines(&output), deadline)
    }

    /// Runs a round with each of the `parts` of a batch of keys, none of
    /// them empty, and then rounds without events until no key waits. Each
    /// of these rounds has to decide a key.
    fn settle(&mut self, parts: Vec<Vec<Event>>) -> Settled {
        let mut settled = Settled::default();
        let mut parts = parts.into_iter();
        let mut waiting = false;
        while waiting || parts.len() > 0 {
            let part = parts.next().unwrap_or_default();
            settled.behind += usize::from(waiting && !part.is_empty());
            let decided = settled.decided.len();
            let (lines, deadline) = self.keys(10, part);
            for line in lines {
                if line.starts_with("deferred ") {
                    settled.waits += 1;
                } else {
                    settled.decided.push(line);
                }
            }
            assert!(settled.decided.len() > decided, "a round decided no key");
            waiting = deadline.is_some();
        }
        settled
    }

    /// Gives the test surface a focus manager in which `focused`, the sheet
    /// or its line, has the focus and the other can get it.
    fn attach_manager(&mut self, focused: WidgetId) {
        let sheet = self.runtime.tree().root().unwrap();
        let line = self.runtime.tree().focused().unwrap();
        let (page, region, scope) = (PageId::new(1), RegionId::new(1), ScopeId::new(1));
        let node = |id, key, parent| FocusNode::new(id, Key::new(key), parent, page, region, scope);
        let mut tree = FocusTree::new();
        tree.push(node(sheet, 0, None)).unwrap();
        tree.push(node(line, 1, Some(sheet))).unwrap();
        let mut manager = FocusManager::new(page, scope, stamp(1, 1));
        manager.request_focus(&tree, sheet, focused).unwrap();
        self.runtime.attach_focus_nav(SURFACE, tree, manager);
    }
}

/// The lines of `output`'s record for keys, decided or waiting.
fn key_lines(output: &Output) -> Vec<String> {
    let lines = output.record.lines().iter();
    lines
        .filter(|line| line.starts_with("key ") || line.starts_with("deferred "))
        .cloned()
        .collect()
}

/// The focus in of the test surface with the focus generation `generation`.
fn focus_in(generation: u64) -> Event {
    Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(1, generation),
    }
}

/// The focus out of the test surface that ends its first focus in.
fn focus_out() -> Event {
    Event::FocusOut {
        surface: SURFACE,
        stamp: stamp(1, 1),
    }
}

/// A press of `character` on the test surface.
fn typed(character: char) -> Event {
    Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 1),
        event: key_event(KeyMeaning::Char(character), KeyAction::Press),
    }
}

/// A press of `Left` on the test surface.
fn left() -> Event {
    press(NamedKey::LEFT, stamp(1, 1))
}

/// The key for `FocusNext`, `]` with a modifier, on the test surface.
fn next() -> Event {
    let mut event = key_event(KeyMeaning::Char(']'), KeyAction::Press);
    event.mods = ModSet::from_bits(0x01);
    Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 1),
        event,
    }
}

/// The record form of [`next`], without an outcome.
const NEXT: &str = "key surface 1 epoch 1 generation 1 char ']' press mods 0x0001 time 0";

/// The record form of [`left`], without an outcome.
const LEFT: &str = "key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0";

/// The record line of [`left`] when the line handled it.
fn left_moved() -> String {
    format!("{LEFT} handled kosmo.MoveLeft by control 1:0")
}

/// The record form of [`typed`], without an outcome.
fn char_line(character: char) -> String {
    format!("key surface 1 epoch 1 generation 1 char {character:?} press mods 0x0000 time 0")
}

/// The record line of [`typed`] when the line handled it.
fn inserted(character: char) -> String {
    let key = char_line(character);
    format!("{key} handled kosmo.InsertText {character:?} by control 1:0")
}

/// The record line of the key of the form `key` in a round that it waits in.
fn waits(key: &str) -> String {
    format!("deferred {key}")
}

/// A key handler sees the content and the boxes that the last layout keeps,
/// and a run in which no key waits has the record that it always had.
#[test]
fn a_key_sees_the_boxes_of_the_last_layout_and_its_record_has_no_line_of_a_wait() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let output = desk.round(10, vec![left()]);
    assert_eq!(
        output.record.lines(),
        [
            "round 2 time 10",
            "key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0 handled kosmo.MoveLeft by control 1:0",
            "view rebuilt controls 2",
            "layout surface 1 boxes 2 laid 0 texts 0",
            "deadline none",
        ]
    );
    assert_eq!(output.next_deadline, None);
    assert_eq!(
        desk.app.log,
        [Note::Moved("ab".to_string(), vec![px(0), px(10)])]
    );
}

/// A key behind one that changed the line waits for the next round, which
/// is due at once, and then sees the new content with its boxes. The
/// record has a line for the wait and the usual line for the outcome.
#[test]
fn a_key_behind_a_change_waits_one_round_and_sees_the_new_content() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let output = desk.round(10, vec![typed('x'), left()]);
    assert_eq!(
        output.record.lines(),
        [
            "round 2 time 10",
            "key surface 1 epoch 1 generation 1 char 'x' press mods 0x0000 time 0 handled kosmo.InsertText 'x' by control 1:0",
            "deferred key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0",
            "view rebuilt controls 2",
            "layout surface 1 boxes 2 laid 2 texts 0",
            "deadline 10",
        ]
    );
    assert_eq!(output.next_deadline, Some(MonoTime::from_nanos(10)));
    assert_eq!(desk.app.log, [Note::Typed('x')]);

    let output = desk.round(20, Vec::new());
    assert_eq!(
        output.record.lines(),
        [
            "round 3 time 20",
            "key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0 handled kosmo.MoveLeft by control 1:0",
            "view rebuilt controls 2",
            "layout surface 1 boxes 2 laid 0 texts 0",
            "deadline none",
        ]
    );
    assert_eq!(output.next_deadline, None);
    assert_eq!(
        desk.app.log,
        [
            Note::Typed('x'),
            Note::Moved("abx".to_string(), vec![px(0), px(10), px(20)]),
        ]
    );
}

/// The keys behind a key that waits wait too, those of the next round
/// among them, and all are decided in the order in which they came.
#[test]
fn keys_that_wait_come_before_new_ones_and_keep_their_order() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    assert_eq!(
        desk.keys(10, vec![typed('x'), left(), typed('y'), left()]),
        (
            vec![
                inserted('x'),
                waits(LEFT),
                waits(&char_line('y')),
                waits(LEFT),
            ],
            Some(10)
        )
    );
    // The first two keys are decided; the second `Left` finds the boxes out
    // of date again, and the new key stays behind it.
    assert_eq!(
        desk.keys(20, vec![typed('z')]),
        (
            vec![
                left_moved(),
                inserted('y'),
                waits(LEFT),
                waits(&char_line('z')),
            ],
            Some(20)
        )
    );
    assert_eq!(
        desk.keys(30, Vec::new()),
        (vec![left_moved(), inserted('z')], None)
    );
    assert_eq!(
        desk.app.log,
        [
            Note::Typed('x'),
            moved("abx"),
            Note::Typed('y'),
            moved("abxy"),
            Note::Typed('z'),
        ]
    );
}

/// A new key may wait as any other, also in a round in which a key that
/// had waited was decided: only that key may not wait again.
#[test]
fn a_new_key_behind_a_key_that_has_waited_waits_for_its_own_boxes() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    assert_eq!(
        desk.keys(10, vec![typed('x'), left()]),
        (vec![inserted('x'), waits(LEFT)], Some(10))
    );
    assert_eq!(
        desk.keys(20, vec![typed('y'), left()]),
        (vec![left_moved(), inserted('y'), waits(LEFT)], Some(20))
    );
    assert_eq!(desk.keys(30, Vec::new()), (vec![left_moved()], None));
    assert_eq!(
        desk.app.log,
        [
            Note::Typed('x'),
            moved("abx"),
            Note::Typed('y'),
            moved("abxy"),
        ]
    );
}

/// On a surface without a layout a key waits once. Then it goes on as one
/// that the line did not handle: to the sheet, to the application, or into
/// the record as unhandled; and the key behind it is decided too.
#[test]
fn without_a_layout_a_key_waits_once_and_then_goes_on_as_not_handled() {
    let decided = |taker| {
        let mut desk = Desk::new(Pad { taker, ..pad() }, &[]);
        assert_eq!(
            desk.keys(10, vec![left(), typed('x')]),
            (vec![waits(LEFT), waits(&char_line('x'))], Some(10))
        );
        assert!(desk.app.log.is_empty());
        let decided = desk.keys(20, Vec::new());
        assert_eq!(desk.keys(30, Vec::new()), (Vec::new(), None));
        (decided, desk.app.log)
    };
    let lines = |outcome: &str| (vec![format!("{LEFT} {outcome}"), inserted('x')], None);
    assert_eq!(
        decided(Taker::Sheet),
        (
            lines("handled kosmo.MoveLeft by control 0:0"),
            vec![Note::Taken, Note::Typed('x')]
        )
    );
    assert_eq!(
        decided(Taker::App),
        (
            lines("handled kosmo.MoveLeft by app"),
            vec![Note::Taken, Note::Typed('x')]
        )
    );
    assert_eq!(
        decided(Taker::Nobody),
        (lines("unhandled kosmo.MoveLeft"), vec![Note::Typed('x')])
    );
}

/// Every round decides the first key that waits, so several keys that
/// never get boxes end after as many rounds.
#[test]
fn without_a_layout_each_round_decides_the_first_key_that_waits() {
    let mut desk = Desk::new(pad(), &[]);
    let unhandled = format!("{LEFT} unhandled kosmo.MoveLeft");
    assert_eq!(
        desk.keys(10, vec![left(), left()]),
        (vec![waits(LEFT), waits(LEFT)], Some(10))
    );
    assert_eq!(
        desk.keys(20, Vec::new()),
        (vec![unhandled.clone(), waits(LEFT)], Some(20))
    );
    assert_eq!(desk.keys(30, Vec::new()), (vec![unhandled], None));
    assert!(desk.app.log.is_empty());
}

/// With a focus manager, a focus command that may not wait again reaches
/// the default navigation, which moves the focus.
#[test]
fn a_focus_command_that_may_not_wait_again_reaches_the_default_navigation() {
    let mut desk = Desk::new(pad(), &[]);
    let sheet = desk.runtime.tree().root().unwrap();
    let line = desk.runtime.tree().focused().unwrap();
    desk.attach_manager(line);
    assert_eq!(desk.keys(10, vec![next()]), (vec![waits(NEXT)], Some(10)));
    let output = desk.round(20, Vec::new());
    assert_eq!(
        output.record.lines(),
        [
            "round 3 time 20",
            "key surface 1 epoch 1 generation 1 char ']' press mods 0x0001 time 0 handled kosmo.FocusNext by framework-nav",
            "focus-lost surface 1 widget 1:0",
            "focus-gained surface 1 widget 0:0",
            "view skipped",
            "deadline none",
        ]
    );
    let manager = desk.runtime.focus_manager(SURFACE).unwrap();
    assert_eq!(manager.focused(), Some(sheet));
}

/// Layouts beyond the byte limit are gone after a round. The next key waits
/// for the layout pass of its own round, and the layouts stay until it and the
/// keys behind it are decided, each with the boxes of what it changed.
#[test]
fn a_key_waits_for_layouts_that_were_dropped_for_their_bytes() {
    let mut desk = Desk::with_layout_bytes(pad(), &[SURFACE], 0);
    for time in [10, 20] {
        desk.app.log.clear();
        assert!(desk.runtime.layout(SURFACE).is_none());
        assert_eq!(
            desk.keys(time, vec![left(), typed('x'), left()]),
            (
                vec![waits(LEFT), waits(&char_line('x')), waits(LEFT)],
                Some(time)
            )
        );
        assert!(desk.runtime.layout(SURFACE).is_some());
        let before = desk.app.line.clone();
        assert_eq!(
            desk.keys(time, Vec::new()),
            (vec![left_moved(), inserted('x'), waits(LEFT)], Some(time))
        );
        assert_eq!(
            desk.keys(time, Vec::new()),
            (vec![left_moved()], None),
            "{before}"
        );
        assert_eq!(
            desk.app.log,
            [
                moved(&before),
                Note::Typed('x'),
                moved(&format!("{before}x"))
            ]
        );
    }
    assert!(desk.runtime.layout(SURFACE).is_none());
}

/// The keys that move the focus to a control on one side find it also when the
/// layouts were dropped for their bytes.
#[test]
fn the_focus_moves_to_a_side_when_the_layouts_were_dropped() {
    let ends = |most, from_sheet: bool, named| {
        let mut desk = Desk::with_layout_bytes(pad(), &[SURFACE], most);
        let tree = desk.runtime.tree();
        let (sheet, line) = (tree.root().unwrap(), tree.focused().unwrap());
        desk.attach_manager(if from_sheet { sheet } else { line });
        let mut event = key_event(KeyMeaning::Named(named), KeyAction::Press);
        event.mods = ModSet::from_bits(0x04);
        let event = Event::Key {
            surface: SURFACE,
            stamp: stamp(1, 1),
            event,
        };
        let (mut lines, deadline) = desk.keys(10, vec![event]);
        if deadline.is_some() {
            lines = desk.keys(20, Vec::new()).0;
        }
        let manager = desk.runtime.focus_manager(SURFACE).unwrap();
        (lines, manager.focused() == Some(line))
    };
    let mut moves = 0;
    for from_sheet in [true, false] {
        for named in [
            NamedKey::LEFT,
            NamedKey::RIGHT,
            NamedKey::UP,
            NamedKey::DOWN,
        ] {
            let kept = ends(MAX_LAYOUT_BYTES, from_sheet, named);
            assert_eq!(ends(0, from_sheet, named), kept);
            moves += usize::from(kept.1 == from_sheet);
        }
    }
    assert!(moves > 0, "no key moves the focus");
}

/// The message of a key that the application handles makes a later key
/// wait. The receipt that comes first in the next round does not: the key
/// that has waited sees its boxes.
#[test]
fn a_receipt_does_not_put_the_boxes_out_of_date() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let execute = press(NamedKey::EXECUTE, stamp(1, 1));
    let asked = "key surface 1 epoch 1 generation 1 named 4 press mods 0x0000 time 0 handled kosmo.EvaluateSelection by app";
    assert_eq!(
        desk.keys(10, vec![execute, left()]),
        (vec![asked.to_string(), waits(LEFT)], Some(10))
    );
    let mut input = Input::new(MonoTime::from_nanos(20));
    input.receipts.push(Receipt::Accepted(1));
    let output = desk.run(input);
    assert_eq!(
        output.record.lines()[1..3],
        ["receipt accepted 1".to_string(), left_moved()]
    );
    assert_eq!(output.next_deadline, None);
    assert_eq!(desk.app.log, [Note::Asked, moved("ab")]);
}

/// A key without a message, whether nobody handled it or it was dropped,
/// and a job report, which is handled after the keys, leave the boxes as
/// they are for a key of the same round.
#[test]
fn only_the_message_of_an_earlier_key_puts_the_boxes_out_of_date() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let stale = Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 9),
        event: key_event(KeyMeaning::Char('x'), KeyAction::Press),
    };
    let mut input = Input::new(MonoTime::from_nanos(10));
    input.events = vec![press(NamedKey::CANCEL, stamp(1, 1)), stale, left()];
    input.reports.push(3);
    let output = desk.run(input);
    assert_eq!(
        key_lines(&output),
        [
            "key surface 1 epoch 1 generation 1 named 5 press mods 0x0000 time 0 unhandled kosmo.CancelJob".to_string(),
            "key surface 1 epoch 1 generation 9 char 'x' press mods 0x0000 time 0 dropped generation".to_string(),
            left_moved(),
        ]
    );
    assert_eq!(output.next_deadline, None);
    assert_eq!(desk.app.log, [moved("ab")]);
}

/// A handler can ask whether the boxes may be out of date without a need for
/// them: they are behind a key that output a message, and after the driver has
/// marked the view.
#[test]
fn a_handler_learns_whether_the_boxes_may_be_out_of_date() {
    let way = Way::Wondering;
    let mut desk = Desk::new(Pad { way, ..pad() }, &[SURFACE]);
    let ask = || press(NamedKey::DELETE, stamp(1, 1));
    let cancel = press(NamedKey::CANCEL, stamp(1, 1));
    desk.round(10, vec![cancel, ask(), ask()]);
    desk.round(20, vec![ask()]);
    desk.runtime.mark_view_dirty();
    desk.round(30, vec![ask()]);
    // The messages are those of the round alone, also when the view is rebuilt.
    let answers = [(false, 0), (true, 1), (false, 0), (true, 0)];
    let told = answers.map(|(outdated, earlier)| Note::Outdated(outdated, earlier));
    assert_eq!(desk.app.log, told);
}

/// The messages of focus changes and timers do not make a key of the same
/// round wait, whether the platform or an earlier key moved the focus.
#[test]
fn the_messages_of_focus_changes_and_timers_leave_the_boxes_as_they_are() {
    let telling = || {
        let way = Way::Telling;
        Desk::new(Pad { way, ..pad() }, &[SURFACE])
    };
    let mut desk = telling();
    assert!(desk.app.log.is_empty());
    let line = desk.runtime.tree().focused().unwrap();
    desk.runtime
        .timers
        .register(TimerRequest {
            deadline: MonoTime::from_nanos(10),
            label: TimerLabel::new(1),
            requester: Requester::Control(line),
        })
        .unwrap();
    let handled = "key surface 1 epoch 1 generation 2 named 1 press mods 0x0000 time 0 handled kosmo.MoveLeft by control 1:0";
    let left_again = press(NamedKey::LEFT, stamp(1, 2));
    assert_eq!(
        desk.keys(10, vec![focus_out(), focus_in(2), left_again]),
        (vec![handled.to_string()], None)
    );
    assert_eq!(
        desk.app.log,
        [moved("ab"), Note::Told, Note::Told, Note::Told]
    );

    let mut desk = telling();
    let sheet = desk.runtime.tree().root().unwrap();
    desk.attach_manager(sheet);
    assert_eq!(
        desk.keys(10, vec![next(), left()]),
        (
            vec![
                format!("{NEXT} handled kosmo.FocusNext by framework-nav"),
                left_moved(),
            ],
            None
        )
    );
    assert_eq!(desk.app.log, [moved("ab"), Note::Told, Note::Told]);
}

/// A round that runs no layout pass leaves the boxes of the round before
/// out of date, so a key of the next round waits instead of seeing them,
/// whether a key or the driver changed the application.
#[test]
fn after_a_round_without_a_layout_pass_a_key_waits_for_the_next_one() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let mut input = Input::new(MonoTime::from_nanos(10));
    input.events = vec![typed('x')];
    let output = desk.runtime.round(&mut desk.app, input).finish(&desk.app);
    assert_eq!(output.view, ViewPass::Rebuilt);
    assert_eq!(output.next_deadline, None);
    assert_eq!(desk.keys(20, vec![left()]), (vec![waits(LEFT)], Some(20)));
    assert_eq!(desk.keys(30, Vec::new()), (vec![left_moved()], None));
    assert_eq!(desk.app.log, [Note::Typed('x'), moved("abx")]);

    let mut desk = Desk::new(pad(), &[SURFACE]);
    desk.app.line.push_str("cd");
    desk.runtime.mark_view_dirty();
    let input = Input::new(MonoTime::from_nanos(10));
    let output = desk.runtime.round(&mut desk.app, input).finish(&desk.app);
    assert_eq!(output.view, ViewPass::Rebuilt);
    assert_eq!(desk.keys(20, vec![left()]), (vec![waits(LEFT)], Some(20)));
    assert_eq!(desk.keys(30, Vec::new()), (vec![left_moved()], None));
    assert_eq!(desk.app.log, [moved("abcd")]);
}

/// A key that waits may wait once more in a round that starts with the view
/// marked to be rebuilt, and then sees what the driver changed.
#[test]
fn a_key_that_waits_sees_what_the_driver_changed_between_the_rounds() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    assert_eq!(
        desk.keys(10, vec![typed('x'), left()]),
        (vec![inserted('x'), waits(LEFT)], Some(10))
    );
    desk.app.line.push_str("cd");
    desk.runtime.mark_view_dirty();
    assert_eq!(desk.keys(20, Vec::new()), (vec![waits(LEFT)], Some(20)));
    assert_eq!(desk.app.log, [Note::Typed('x')]);
    assert_eq!(desk.keys(30, Vec::new()), (vec![left_moved()], None));
    assert_eq!(desk.app.log, [Note::Typed('x'), moved("abxcd")]);
    assert_eq!(desk.keys(40, Vec::new()), (Vec::new(), None));
}

/// A new key that comes first in a round that starts with the view marked
/// waits too, though no key came before it.
#[test]
fn a_new_key_after_a_change_of_the_driver_waits_for_the_new_view() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    desk.app.line.push_str("cd");
    desk.runtime.mark_view_dirty();
    assert_eq!(desk.keys(10, vec![left()]), (vec![waits(LEFT)], Some(10)));
    assert_eq!(desk.keys(20, Vec::new()), (vec![left_moved()], None));
    assert_eq!(desk.app.log, [moved("abcd")]);
}

/// A key waits in each round that starts with the view marked, and is
/// decided once, in the first that does not: by the line, which sees the
/// latest of the changes that the driver made, or on a surface without a
/// layout as not handled.
#[test]
fn a_key_waits_in_every_round_that_starts_with_the_view_marked() {
    for (sized, outcome) in [
        (vec![SURFACE], "handled kosmo.MoveLeft by control 1:0"),
        (Vec::new(), "unhandled kosmo.MoveLeft"),
    ] {
        let mut desk = Desk::new(pad(), &sized);
        assert_eq!(
            desk.keys(10, vec![typed('x'), left()]),
            (vec![inserted('x'), waits(LEFT)], Some(10))
        );
        for (time, character) in [(20, 'p'), (30, 'q'), (40, 'r')] {
            desk.app.line.push(character);
            desk.runtime.mark_view_dirty();
            assert_eq!(desk.keys(time, Vec::new()), (vec![waits(LEFT)], Some(time)));
        }
        assert_eq!(
            desk.keys(50, Vec::new()),
            (vec![format!("{LEFT} {outcome}")], None)
        );
        assert_eq!(desk.keys(60, Vec::new()), (Vec::new(), None));
        let mut expected = vec![Note::Typed('x')];
        if !sized.is_empty() {
            expected.push(moved("abxpqr"));
        }
        assert_eq!(desk.app.log, expected);
    }
}

/// While a key waits the next round is due at the time of this one, before
/// a timer and the polling of jobs, whose deadlines hold again afterwards.
#[test]
fn while_a_key_waits_the_next_deadline_is_the_time_of_the_round() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    desk.runtime
        .timers
        .register(TimerRequest {
            deadline: MonoTime::from_nanos(500),
            label: TimerLabel::new(1),
            requester: Requester::App,
        })
        .unwrap();
    let mut input = Input::new(MonoTime::from_nanos(10));
    input.events = vec![typed('x'), left()];
    input.unfinished_jobs = 1;
    let output = desk.run(input);
    assert_eq!(output.next_deadline, Some(MonoTime::from_nanos(10)));
    assert_eq!(output.record.lines().last().unwrap(), "deadline 10");
    let mut input = Input::new(MonoTime::from_nanos(20));
    input.unfinished_jobs = 1;
    let output = desk.run(input);
    assert_eq!(key_lines(&output), [left_moved()]);
    assert_eq!(output.next_deadline, Some(MonoTime::from_nanos(500)));
    assert_eq!(output.record.lines().last().unwrap(), "deadline 500");
}

/// The message, the job and the timer that a handler outputs before it puts
/// its key off are discarded, those of the key before it are not, and each
/// comes once from the round that decides the key.
#[test]
fn what_a_handler_outputs_before_it_puts_the_key_off_is_discarded() {
    let way = Way::Eager;
    let mut desk = Desk::new(Pad { way, ..pad() }, &[SURFACE]);
    let output = desk.round(10, vec![left(), left()]);
    assert_eq!(
        output.record.lines(),
        [
            "round 2 time 10",
            "key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0 handled kosmo.MoveLeft by control 1:0",
            "deferred key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0",
            "effect submit \"try\"",
            "timer set control 1:0 deadline 1000 label 5",
            "view rebuilt controls 2",
            "layout surface 1 boxes 2 laid 0 texts 0",
            "deadline 10",
        ]
    );
    assert_eq!(desk.app.log, [Note::Tried, moved("ab")]);
    assert_eq!(desk.runtime.timers.len(), 1);

    desk.app.log.clear();
    let output = desk.round(20, Vec::new());
    assert_eq!(
        output.record.lines(),
        [
            "round 3 time 20",
            "key surface 1 epoch 1 generation 1 named 1 press mods 0x0000 time 0 handled kosmo.MoveLeft by control 1:0",
            "effect submit \"try\"",
            "timer set control 1:0 deadline 1000 label 5",
            "view rebuilt controls 2",
            "layout surface 1 boxes 2 laid 0 texts 0",
            "deadline 1000",
        ]
    );
    assert_eq!(desk.app.log, [Note::Tried, moved("ab")]);
    assert_eq!(desk.runtime.timers.len(), 2);
}

/// A change of the presentation state and a request for a frame stay when
/// the handler puts its key off afterwards, unlike what it outputs.
#[test]
fn a_changed_state_and_a_requested_frame_stay_when_the_key_is_put_off() {
    let way = Way::Eager;
    let mut desk = Desk::new(Pad { way, ..pad() }, &[SURFACE]);
    let line = desk.runtime.tree().focused().unwrap();
    assert_eq!(desk.runtime.tree().state(line), Some(&0));
    let mut input = Input::new(MonoTime::from_nanos(10));
    input.events = vec![typed('x'), left()];
    let mut round = desk.runtime.round(&mut desk.app, input);
    let requests = round.take_frame_requests();
    assert_eq!(requests, (BTreeSet::from([SURFACE]), false));
    let output = round.finish(&desk.app);
    assert_eq!(key_lines(&output), [inserted('x'), waits(LEFT)]);
    assert_eq!(desk.app.log, [Note::Typed('x')]);
    assert_eq!(desk.runtime.tree().state(line), Some(&1));
}

/// A control above the focused one puts a key off as that one does, and
/// what the focused control has output for the key is discarded too. When
/// the key may not wait again it goes on, and the output stays.
#[test]
fn a_control_above_the_focused_one_puts_a_key_off() {
    let app = Pad {
        way: Way::Passing,
        taker: Taker::App,
        ..pad()
    };
    let mut desk = Desk::new(app, &[SURFACE]);
    assert_eq!(desk.keys(10, vec![left()]), (vec![waits(LEFT)], Some(10)));
    assert!(desk.app.log.is_empty());
    let handled = format!("{LEFT} handled kosmo.MoveLeft by app");
    assert_eq!(desk.keys(20, Vec::new()), (vec![handled], None));
    assert_eq!(desk.app.log, [Note::Tried, Note::Taken]);
}

/// Outside the handling of a key, `Context::defer` does nothing: a focus
/// change and a due timer reach their control once, and nothing waits.
#[test]
fn putting_off_a_focus_change_or_a_timer_does_nothing() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let sheet = desk.runtime.tree().root().unwrap();
    let line = desk.runtime.tree().focused().unwrap();
    desk.runtime
        .timers
        .register(TimerRequest {
            deadline: MonoTime::from_nanos(10),
            label: TimerLabel::new(1),
            requester: Requester::Control(line),
        })
        .unwrap();
    assert_eq!(
        desk.keys(10, vec![focus_out(), focus_in(2)]),
        (Vec::new(), None)
    );
    assert_eq!(desk.runtime.tree().state(sheet), Some(&2));
    assert_eq!(desk.runtime.tree().state(line), Some(&1));
    let handled = "key surface 1 epoch 1 generation 2 named 1 press mods 0x0000 time 0 handled kosmo.MoveLeft by control 1:0";
    assert_eq!(
        desk.keys(20, vec![press(NamedKey::LEFT, stamp(1, 2))]),
        (vec![handled.to_string()], None)
    );
    assert_eq!(desk.runtime.tree().state(sheet), Some(&2));
    assert_eq!(desk.runtime.tree().state(line), Some(&1));
}

/// Lets `Left` wait behind a character, with the events of `tail` after it
/// in the batch, and changes the runtime with `between` before the next
/// round. Checks that this round drops the key with `reason`, that the
/// counts are `counts`, and that no key is delivered, held or waiting.
fn assert_dropped(
    tail: Vec<Event>,
    between: impl FnOnce(&mut Runtime<Pad>),
    reason: &str,
    counts: Counts,
) {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let mut batch = vec![typed('x'), left()];
    batch.extend(tail);
    assert_eq!(
        desk.keys(10, batch),
        (vec![inserted('x'), waits(LEFT)], Some(10))
    );
    assert_eq!(desk.runtime.counts(), Counts::default());
    between(&mut desk.runtime);
    assert_eq!(
        desk.keys(20, Vec::new()),
        (vec![format!("{LEFT} dropped {reason}")], None)
    );
    assert_eq!(desk.runtime.counts(), counts);
    assert_eq!(desk.app.log, [Note::Typed('x')]);
    assert!(desk.runtime.held_keys(SURFACE).is_empty());
    assert_eq!(desk.keys(30, Vec::new()), (Vec::new(), None));
}

/// A key that waits is dropped and counted as without focus when its
/// surface lost focus meanwhile, and by its generation when the surface has
/// gained focus again since.
#[test]
fn a_key_that_waits_is_dropped_when_the_focus_left_meanwhile() {
    assert_dropped(
        vec![focus_out()],
        |_| {},
        "no-focus",
        Counts {
            dropped_no_focus: 1,
            ..Counts::default()
        },
    );
    assert_dropped(
        vec![focus_out(), focus_in(2)],
        |_| {},
        "generation",
        Counts {
            dropped_generation: 1,
            ..Counts::default()
        },
    );
}

/// A key that waits keeps the region generation of the round that took it,
/// so it is dropped when the region advances meanwhile, through an event of
/// that round or between the rounds; also a key that came after the event
/// and only waits behind another.
#[test]
fn a_key_that_waits_is_dropped_when_the_region_advanced_meanwhile() {
    let counts = Counts {
        dropped_region_generation: 1,
        ..Counts::default()
    };
    assert_dropped(
        vec![Event::RegionFocusChanged { surface: SURFACE }],
        |_| {},
        "region-generation",
        counts,
    );
    assert_dropped(
        Vec::new(),
        |runtime| {
            assert_eq!(runtime.advance_region_gen(SURFACE), Some(RegionGen::new(1)));
        },
        "region-generation",
        counts,
    );

    let mut desk = Desk::new(pad(), &[SURFACE]);
    let changed = Event::RegionFocusChanged { surface: SURFACE };
    assert_eq!(
        desk.keys(10, vec![typed('x'), left(), changed, typed('y')]),
        (
            vec![inserted('x'), waits(LEFT), waits(&char_line('y'))],
            Some(10)
        )
    );
    let dropped = |key: &str| format!("{key} dropped region-generation");
    assert_eq!(
        desk.keys(20, Vec::new()),
        (vec![dropped(LEFT), dropped(&char_line('y'))], None)
    );
    assert_eq!(desk.runtime.counts().dropped_region_generation, 2);
    assert_eq!(desk.app.log, [Note::Typed('x')]);
}

/// A key that waits is dropped when its surface was closed meanwhile, by
/// the platform or by the driver, or lost with its epoch.
#[test]
fn a_key_that_waits_is_dropped_when_its_surface_closed_or_was_lost_meanwhile() {
    let no_focus = Counts {
        dropped_no_focus: 1,
        ..Counts::default()
    };
    assert_dropped(
        vec![Event::SurfaceClosed { surface: SURFACE }],
        |_| {},
        "no-focus",
        no_focus,
    );
    assert_dropped(
        Vec::new(),
        |runtime| runtime.close_surface(SURFACE),
        "no-focus",
        no_focus,
    );
    assert_dropped(
        vec![Event::SurfaceLost {
            surface: SURFACE,
            new_epoch: Epoch::new(2),
        }],
        |_| {},
        "epoch",
        Counts {
            dropped_epoch: 1,
            ..Counts::default()
        },
    );
}

/// A key of another surface waits behind a key that waits, while the focus
/// change between them applies at once. The key then sees the boxes of its
/// own surface, whose view is another.
#[test]
fn a_key_of_another_surface_waits_behind_and_sees_the_boxes_of_its_own() {
    let app = Pad {
        aside: Some("cde".to_string()),
        ..pad()
    };
    let mut desk = Desk::new(app, &[SURFACE, ASIDE]);
    let enter = Event::FocusIn {
        surface: ASIDE,
        stamp: stamp(1, 2),
    };
    let aside = Event::Key {
        surface: ASIDE,
        stamp: stamp(1, 2),
        event: key_event(KeyMeaning::Named(NamedKey::LEFT), KeyAction::Press),
    };
    let key = "key surface 2 epoch 1 generation 2 named 1 press mods 0x0000 time 0";
    assert_eq!(
        desk.keys(10, vec![typed('x'), left(), enter, aside]),
        (vec![inserted('x'), waits(LEFT), waits(key)], Some(10))
    );
    assert_eq!(desk.runtime.focus(SURFACE), Some((stamp(1, 1), false)));
    assert_eq!(
        desk.keys(20, Vec::new()),
        (
            vec![
                format!("{LEFT} dropped no-focus"),
                format!("{key} handled kosmo.MoveLeft by control 1:0"),
            ],
            None
        )
    );
    assert_eq!(desk.app.log, [Note::Typed('x'), moved("cde")]);
}

/// The press, the repeat and the release of a key that waits keep their
/// order, and the key is held from its press to its release.
#[test]
fn the_repeat_and_the_release_of_a_key_that_waits_stay_behind_its_press() {
    let mut desk = Desk::new(pad(), &[SURFACE]);
    let usage = HidUsage::new(0x07, 0x50);
    let event = |meaning, usage, action| {
        let mut event = key_event(meaning, action);
        event.usage = usage;
        Event::Key {
            surface: SURFACE,
            stamp: stamp(1, 1),
            event,
        }
    };
    let left = |action| event(KeyMeaning::Named(NamedKey::LEFT), usage, action);
    let x = |action| event(KeyMeaning::Char('x'), HidUsage::new(0x07, 0x1b), action);
    let line =
        |action| format!("key surface 1 epoch 1 generation 1 named 1 {action} mods 0x0000 time 0");
    let released =
        "key surface 1 epoch 1 generation 1 char 'x' release mods 0x0000 time 0 unhandled";
    assert_eq!(
        desk.keys(
            10,
            vec![
                x(KeyAction::Press),
                x(KeyAction::Release),
                left(KeyAction::Press),
                left(KeyAction::Repeat),
                left(KeyAction::Release),
            ]
        ),
        (
            vec![
                inserted('x'),
                released.to_string(),
                waits(LEFT),
                waits(&line("repeat")),
                waits(&line("release")),
            ],
            Some(10)
        )
    );
    assert_eq!(desk.runtime.held_keys(SURFACE), [usage]);
    assert_eq!(
        desk.keys(20, Vec::new()),
        (
            vec![
                left_moved(),
                waits(&line("repeat")),
                waits(&line("release")),
            ],
            Some(20)
        )
    );
    assert_eq!(desk.runtime.held_keys(SURFACE), [usage]);
    assert_eq!(
        desk.keys(30, Vec::new()),
        (
            vec![
                format!("{} handled kosmo.MoveLeft by control 1:0", line("repeat")),
                format!("{} unhandled", line("release")),
            ],
            None
        )
    );
    assert!(desk.runtime.held_keys(SURFACE).is_empty());
    assert_eq!(desk.app.log, [Note::Typed('x'), moved("abx"), moved("abx")]);
}

/// The seed of the random keys.
const SEED: u64 = 0x6b6f_736d_6f03_0201;

/// The number of batches of random keys.
const BATCHES: usize = 100;

/// The most keys in one batch.
const MOST_KEYS: usize = 40;

/// A random key at `time` on the test surface: `Left`, a character,
/// `Delete`, or `Cancel`, which nobody handles; mostly a press, otherwise a
/// repeat, a release or a long press, also of a key that is not held.
fn random_key(rng: &mut SplitMix64, time: u64) -> Event {
    let (usage, meaning) = match rng.below(8) {
        0 => (0x04, KeyMeaning::Char('a')),
        1 => (0x05, KeyMeaning::Char('b')),
        2 | 3 => (0x2a, KeyMeaning::Named(NamedKey::DELETE)),
        4 => (0x29, KeyMeaning::Named(NamedKey::CANCEL)),
        _ => (0x50, KeyMeaning::Named(NamedKey::LEFT)),
    };
    let action = match rng.below(8) {
        0 => KeyAction::LongPress,
        1 => KeyAction::Release,
        2 => KeyAction::Repeat,
        _ => KeyAction::Press,
    };
    let mut event = key_event(meaning, action);
    event.usage = HidUsage::new(0x07, usage);
    event.time = MonoTime::from_nanos(time);
    Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 1),
        event,
    }
}

/// Random keys given in a batch, whose parts come in one round after
/// another whether a key waits or not, with rounds until none waits, leave
/// the same model, the same boxes seen and the same outcomes in the same
/// order as the keys given one in each round, where none ever waits.
#[test]
fn a_batch_of_random_keys_ends_like_one_key_in_each_round() {
    let mut rng = SplitMix64::new(SEED);
    let mut together = Desk::new(pad(), &[SURFACE]);
    let mut apart = Desk::new(pad(), &[SURFACE]);
    let (mut waited, mut behind) = (0, 0);
    for batch in 0..BATCHES {
        let mut parts = vec![vec![random_key(&mut rng, 0)]];
        for time in 1..=rng.below(MOST_KEYS) {
            let key = random_key(&mut rng, time as u64);
            match parts.last_mut() {
                Some(part) if rng.below(8) > 0 => part.push(key),
                _ => parts.push(vec![key]),
            }
        }
        let mut one_by_one = Vec::new();
        for &key in parts.iter().flatten() {
            let settled = apart.settle(vec![vec![key]]);
            assert_eq!(settled.waits, 0, "batch {batch}");
            one_by_one.extend(settled.decided);
        }
        let settled = together.settle(parts);
        waited += settled.waits;
        behind += settled.behind;
        assert_eq!(settled.decided, one_by_one, "batch {batch}");
        assert_eq!(together.app.line, apart.app.line, "batch {batch}");
        assert_eq!(together.app.log, apart.app.log, "batch {batch}");
        assert_eq!(
            together.runtime.held_keys(SURFACE),
            apart.runtime.held_keys(SURFACE),
            "batch {batch}"
        );
        assert_eq!(
            together.runtime.counts(),
            apart.runtime.counts(),
            "batch {batch}"
        );
        together.app.log.clear();
        apart.app.log.clear();
    }
    // Keys waited, and some of the parts came while one did.
    assert!(waited > 0);
    assert!(behind > 0);
}
