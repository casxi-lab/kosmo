//! What the boxes of a formula answer about cursor positions, selections and
//! points: over every formula with up to three levels, 2,906 of them, and
//! over formulas with holes, typed spaces, roots and an absolute value.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a check fails the test that calls it"
)]

#[path = "../src/tests/font.rs"]
mod font;
#[path = "support/trees.rs"]
mod trees;

use std::collections::BTreeMap;
use std::thread;

use font::Font;
use kosmo_math_layout::{MAX_DEPTH, MathBoxes, MathSizes, TooLarge, layout};
use kosmo_math_model::presentation::{Node, NodeKind, Operator, PresentationTree, Symbol};
use kosmo_math_model::{Fragment, HoleKind, NodeId, Origin, Position};
use kosmo_types::{Fx, Point, Rect};
use trees::{Binary, Expr, Written, binary, negate, up_to, write};

/// The size of the formulas, at which a design unit of the font is 1/64
/// pixel. The scripts have 700 and 550.
const SIZE: i32 = 1000;

/// A formula that is laid out.
struct Case {
    written: Written,
    boxes: MathBoxes,
    /// For the messages of the checks.
    name: String,
}

fn set(root: &Node, mut font: Font) -> MathBoxes {
    let sizes = MathSizes::scaled(Fx::from_units(SIZE), &font);
    layout(&PresentationTree::new(root.clone()), sizes, &mut font).unwrap()
}

fn case_in(expr: &Expr, font: Font) -> Case {
    let written = write(expr);
    Case {
        boxes: set(&written.root, font),
        name: written.root.linear_text(),
        written,
    }
}

fn case(expr: &Expr) -> Case {
    case_in(expr, Font::default())
}

/// The left, the top, the right and the bottom edge of `rect`.
fn edges(rect: Rect) -> [i32; 4] {
    let (corner, size) = (rect.origin(), rect.size());
    let (left, top) = (corner.x.units(), corner.y.units());
    let (width, height) = (size.width().units(), size.height().units());
    [left, top, left + width, top + height]
}

fn point(x: i32, y: i32) -> Point {
    Point::new(Fx::from_units(x), Fx::from_units(y))
}

fn at(block: NodeId, index: usize) -> Position {
    Position { block, index }
}

/// The nodes below `root` and itself in reading order.
fn nodes_of(root: &Node) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut waiting = vec![root.clone()];
    while let Some(node) = waiting.pop() {
        let mut children: Vec<Node> = node.children().cloned().collect();
        children.reverse();
        waiting.append(&mut children);
        nodes.push(node);
    }
    nodes
}

/// What the checks of a formula counted.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counted {
    positions: usize,
    /// Positions whose cursor stands on that of an earlier one, because only
    /// typed spaces are between them that take nothing.
    shared: usize,
    moves: usize,
    nodes: usize,
    /// By kind, the nodes of which no point is their own: nodes with a source
    /// cover all of their box, or it has no area.
    covered: BTreeMap<&'static str, usize>,
}

impl Case {
    fn positions(&self) -> Vec<Position> {
        let blocks = self.written.blocks.iter();
        blocks
            .flat_map(|(block, items)| (0..=*items).map(|index| at(*block, index)))
            .collect()
    }

    fn caret(&self, at: Position) -> [i32; 4] {
        let Some(caret) = self.boxes.caret(at) else {
            panic!("{}: no cursor at {at:?}", self.name);
        };
        edges(caret)
    }

    /// Checks every position, a grid of points, every selection and every
    /// origin, and adds up what there was to check.
    fn check(&self, counted: &mut Counted) {
        counted.shared += self.check_carets();
        self.check_grid();
        counted.moves += self.check_moves();
        self.check_selections();
        counted.positions += self.positions().len();
        self.check_origins(counted);
    }

    /// Each position has one cursor, one em high and inside the formula, and
    /// its middle leads back to the position, or to the first one with the
    /// same cursor. No other position has any. Returns how many positions are
    /// not the first one.
    fn check_carets(&self) -> usize {
        let name = &self.name;
        let mut shared = 0;
        let [_, _, width, height] = edges(Rect::new(point(0, 0), self.boxes.size()));
        for position in self.positions() {
            let [left, top, right, bottom] = self.caret(position);
            assert_eq!(left, right, "{name}: {position:?}");
            let em = bottom - top;
            assert!([1000, 700, 550].contains(&em), "{name}: {position:?} {em}");
            assert!(0 <= left && left <= width, "{name}: {position:?}");
            assert!(0 <= top && bottom <= height, "{name}: {position:?}");
            let middle = point(left, i32::midpoint(top, bottom));
            let found = self.boxes.hit(middle);
            if found != position {
                assert_eq!(found.block, position.block, "{name}: {position:?}");
                assert!(found.index < position.index, "{name}: {position:?}");
                assert_eq!(self.caret(found), self.caret(position), "{name}");
                shared += 1;
            }
        }
        for (block, items) in &self.written.blocks {
            assert_eq!(self.boxes.caret(at(*block, items + 1)), None, "{name}");
        }
        assert_eq!(self.boxes.caret(at(NodeId::new(999), 0)), None, "{name}");
        shared
    }

    /// Seven by seven points, from an em outside of the formula on one side
    /// to an em on the other, all lead to a position that there is.
    fn check_grid(&self) {
        let positions = self.positions();
        let [_, _, width, height] = edges(Rect::new(point(0, 0), self.boxes.size()));
        let along = |end: i32| [-SIZE, 0, end / 4, end / 2, 3 * end / 4, end, end + SIZE];
        for x in along(width) {
            for y in along(height) {
                let found = self.boxes.hit(point(x, y));
                assert!(positions.contains(&found), "{}: {x} {y}", self.name);
            }
        }
    }

    /// From every position the cursor goes up line by line and leaves the
    /// formula in the end, and so it does down. Returns the number of moves.
    fn check_moves(&self) -> usize {
        let positions = self.positions();
        // The baseline is three quarters of an em below the top.
        let baseline = |at: Position| {
            let [_, top, _, bottom] = self.caret(at);
            top + (3 * (bottom - top) + 2) / 4
        };
        let mut moves = 0;
        for up in [true, false] {
            for start in &positions {
                let x = Fx::from_units(self.caret(*start)[0]);
                let mut from = *start;
                while let Some(to) = self.boxes.vertical(from, x, up) {
                    let name = &self.name;
                    assert!(positions.contains(&to), "{name}: {from:?} to {to:?}");
                    let far = baseline(to) - baseline(from);
                    let far = if up { -far } else { far };
                    assert!(far >= 64, "{name}: {from:?} to {to:?} goes {far}");
                    from = to;
                    moves += 1;
                }
            }
        }
        moves
    }

    /// The selection of any items is one rectangle that reaches from the
    /// cursor at their start to that at their end, and the selection of what a
    /// node shows holds the box of the node.
    fn check_selections(&self) {
        let name = &self.name;
        let selection = |items: Fragment| {
            let found = self.boxes.selection(items);
            assert_eq!(found.len(), 1, "{name}: {items:?}");
            edges(found[0])
        };
        let [_, _, width, height] = edges(Rect::new(point(0, 0), self.boxes.size()));
        for (block, items) in &self.written.blocks {
            for start in 0..=*items {
                let none = Fragment::new(*block, start..start).unwrap();
                assert_eq!(self.boxes.selection(none), [], "{name}: {none:?}");
                for end in start + 1..=*items {
                    let selected = Fragment::new(*block, start..end).unwrap();
                    let [left, top, right, bottom] = selection(selected);
                    let [first, over, _, under] = self.caret(at(*block, start));
                    let last = self.caret(at(*block, end))[0];
                    assert!(left <= first && last <= right, "{name}: {selected:?}");
                    assert!(top <= over && under <= bottom, "{name}: {selected:?}");
                    assert!(0 <= left && right <= width, "{name}: {selected:?}");
                    assert!(0 <= top && bottom <= height, "{name}: {selected:?}");
                }
            }
        }
        for node in nodes_of(&self.written.root) {
            let origin = node.origin();
            let items = match origin {
                Origin::Fragment(items) => items,
                Origin::Template(id) => {
                    let mut templates = self.written.templates.iter();
                    templates.find(|(own, _)| *own == id).unwrap().1
                }
                Origin::Frame => continue,
            };
            if items.is_empty() {
                continue;
            }
            let [left, top, right, bottom] = selection(items);
            for own in self.boxes.boxes_of(&origin) {
                let own = edges(own);
                assert!(left <= own[0] && own[2] <= right, "{name}: {origin:?}");
                assert!(top <= own[1] && own[3] <= bottom, "{name}: {origin:?}");
            }
        }
    }

    /// Every origin has its box, and every point of the formula leads to the
    /// innermost origin whose box it is in, the last one drawn of them. One
    /// point is taken from each field between the edges of all boxes.
    fn check_origins(&self, counted: &mut Counted) {
        let name = &self.name;
        assert_eq!(self.boxes.boxes_of(&Origin::Frame), [], "{name}");
        // The boxes with a source in the order in which they are drawn.
        let mut found: Vec<(Node, [i32; 4])> = Vec::new();
        for node in nodes_of(&self.written.root) {
            let origin = node.origin();
            let is_hole = |node: &Node| matches!(node.kind(), NodeKind::Hole(_));
            let same = found
                .iter()
                .filter(|(other, _)| other.origin() == origin && is_hole(other) == is_hole(&node));
            let before = same.count();
            // Of two nodes with an origin that are no holes the outer one, a
            // row, has the name.
            if origin == Origin::Frame || before > 0 && !is_hole(&node) {
                continue;
            }
            let boxes = self.boxes.boxes_of(&origin);
            // A row or a sign with the origin of holes is not among these.
            let own = boxes.get(before).copied();
            let own = own.unwrap_or_else(|| panic!("{name}: no box of {origin:?}"));
            found.push((node, edges(own)));
        }
        let mut xs: Vec<i32> = found.iter().flat_map(|(_, own)| [own[0], own[2]]).collect();
        let mut ys: Vec<i32> = found.iter().flat_map(|(_, own)| [own[1], own[3]]).collect();
        for along in [&mut xs, &mut ys] {
            along.sort_unstable();
            along.dedup();
        }
        let holds =
            |own: &[i32; 4], x: i32, y: i32| own[0] <= x && x < own[2] && own[1] <= y && y < own[3];
        let mut has_own = vec![false; found.len()];
        for x in &xs {
            for y in &ys {
                let last = found.iter().rposition(|(_, own)| holds(own, *x, *y));
                let last = last.filter(|_| holds(&found[0].1, *x, *y));
                let expected = last.map(|last| found[last].0.origin());
                let origin = self.boxes.origin_at(point(*x, *y));
                assert_eq!(origin, expected, "{name}: {x} {y}");
                if let Some(last) = last {
                    has_own[last] = true;
                }
            }
        }
        counted.nodes += found.len();
        for ((node, _), has_own) in found.iter().zip(has_own) {
            if !has_own {
                *counted.covered.entry(node.kind().name()).or_default() += 1;
            }
        }
    }
}

/// The formulas whose blocks have what no formula of [`up_to`] has.
fn others() -> Vec<Expr> {
    let plus = || Expr::Sign(Symbol::Plus);
    let empty = || Expr::Missing(HoleKind::MissingOperand);
    let half = || binary(Binary::Divide, &Expr::One, &Expr::X);
    let line = |parts: Vec<Expr>| Expr::Line(parts);
    vec![
        Expr::Missing(HoleKind::EmptyLine),
        Expr::Spaces(2),
        binary(Binary::Divide, &empty(), &empty()),
        binary(Binary::Power, &empty(), &empty()),
        line(vec![Expr::One, plus(), empty()]),
        line(vec![empty(), plus(), half()]),
        line(vec![
            half(),
            Expr::Missing(HoleKind::MissingOperator),
            half(),
        ]),
        line(vec![
            Expr::One,
            Expr::Spaces(1),
            plus(),
            Expr::Spaces(1),
            Expr::X,
        ]),
        line(vec![half(), Expr::Spaces(2)]),
        line(vec![Expr::X, Expr::Sign(Symbol::Equal), Expr::Token("37")]),
        line(vec![Expr::Token("1.5"), plus(), Expr::Token("ln")]),
        root(Expr::One),
        root(Expr::X),
        line(vec![root(Expr::X), Expr::Spaces(2)]),
        root(root(root(Expr::One))),
        binary(Binary::Power, &root(Expr::X), &half()),
        Expr::RootOf(Box::new(half()), Box::new(Expr::Token("37"))),
        Expr::Absolute(Box::new(half())),
        cases(half(), Expr::X, Expr::One),
        cases(empty(), empty(), half()),
        line(vec![cases(Expr::One, half(), Expr::X), plus(), half()]),
    ]
}

fn root(inside: Expr) -> Expr {
    Expr::Root(Box::new(inside))
}

fn cases(value: Expr, condition: Expr, other: Expr) -> Expr {
    Expr::Cases(Box::new([value, condition, other]))
}

/// The counts of the checks of all `formulas` in `font`.
fn count(formulas: &[Expr], font: Font) -> Counted {
    let mut counted = Counted::default();
    for formula in formulas {
        case_in(formula, font).check(&mut counted);
    }
    counted
}

#[test]
fn every_formula_with_three_levels_answers() {
    let formulas = up_to(3);
    assert_eq!(formulas.len(), 2906);
    let counted = count(&formulas, Font::default());
    let expected = Counted {
        positions: 29_142,
        shared: 0,
        moves: 24_246,
        nodes: 30_064,
        // The rows of a single template, whose box they share.
        covered: BTreeMap::from([("Row", 1728)]),
    };
    assert_eq!(counted, expected);
}

#[test]
fn every_formula_answers_where_a_superscript_covers_its_base() {
    let font = Font {
        overlapping: true,
        ..Font::default()
    };
    let expected = Counted {
        positions: 29_142,
        shared: 0,
        moves: 24_219,
        nodes: 30_064,
        covered: BTreeMap::from([("Row", 1728)]),
    };
    assert_eq!(count(&up_to(3), font), expected);
    // The x ends at 540, and its superscript starts 270 before that and the
    // lean of 30.
    let own = case_in(&binary(Binary::Power, &Expr::X, &Expr::One), font);
    let [base, script] = [items(0, 0..1), items(2, 0..1)];
    let [[_, top, end, _], [start, _, _, bottom]] =
        [&base, &script].map(|origin| edges(own.boxes.boxes_of(origin)[0]));
    assert_eq!((start, end), (270, 540));
    assert!(top < bottom, "{top} {bottom}");
    let origin = |x| own.boxes.origin_at(point(x, top));
    assert_eq!(
        [269, 270, 539].map(origin),
        [base, script, script].map(Some)
    );
}

#[test]
fn holes_spaces_roots_and_tables_answer() {
    let expected = Counted {
        positions: 150,
        // After the typed spaces at the end of a block, or alone in it.
        shared: 6,
        moves: 158,
        nodes: 113,
        covered: BTreeMap::from([("Row", 20), ("Text", 5)]),
    };
    assert_eq!(count(&others(), Font::default()), expected);
}

/// The items `range` of the block `block`.
fn items(block: u64, range: core::ops::Range<usize>) -> Origin {
    Origin::Fragment(Fragment::new(NodeId::new(block), range).unwrap())
}

/// How far to the right the cursors of the block `block` are, which has
/// `count` items.
fn lefts(boxes: &MathBoxes, block: u64, count: usize) -> Vec<Option<i32>> {
    let block = NodeId::new(block);
    let left = |index| boxes.caret(at(block, index)).map(|caret| edges(caret)[0]);
    (0..=count).map(left).collect()
}

#[test]
fn a_cursor_is_in_the_middle_of_the_space_between_two_nodes() {
    let plus = || Expr::Sign(Symbol::Plus);
    let missing = |kind| Expr::Missing(kind);
    let line = |parts: Vec<Expr>| case(&Expr::Line(parts)).boxes;
    let lefts = |parts: Vec<Expr>, count| lefts(&line(parts), 0, count);
    let some = |lefts: &[i32]| lefts.iter().copied().map(Some).collect::<Vec<_>>();
    // The 1 is 560 wide, the sign 600 with 222 on each side, and the x 540.
    let sum = vec![Expr::One, plus(), Expr::X];
    assert_eq!(lefts(sum, 3), some(&[0, 671, 1493, 2144]));
    // A typed space stands in the middle of the 222 and takes nothing.
    let spaced = vec![Expr::One, Expr::Spaces(1), plus(), Expr::Spaces(1), Expr::X];
    assert_eq!(lefts(spaced, 5), some(&[0, 615, 726, 1437, 1548, 2144]));
    // Inside a token it is between two characters.
    let tokens = vec![Expr::Token("37"), plus(), Expr::Token("ln")];
    assert_eq!(lefts(tokens, 5), some(&[0, 560, 1231, 2053, 2684, 3204]));
    // Beside a hole it is before the hole and not in the middle.
    let operand = vec![Expr::One, plus(), missing(HoleKind::MissingOperand)];
    assert_eq!(lefts(operand, 2), some(&[0, 671, 1604]));
    let operator = vec![Expr::One, missing(HoleKind::MissingOperator), Expr::X];
    assert_eq!(lefts(operator, 2), some(&[0, 560, 1372]));
    let both = vec![
        negate(Expr::X),
        plus(),
        missing(HoleKind::MissingOperand),
        missing(HoleKind::MissingRightBracket),
    ];
    // −x is 1140 wide and leans by 30.
    assert_eq!(lefts(both, 3), some(&[0, 600, 1140 + 126, 1992 + 222]));
}

#[test]
fn a_cursor_after_a_root_is_apart_from_one_at_the_end_of_its_radicand() {
    let set = |expr: &Expr| case(expr).boxes;
    // The sign is 500 wide and the 1 is 560; 1/18 em is 56.
    let one = set(&root(Expr::One));
    assert_eq!(lefts(&one, 2, 1), [500, 1060].map(Some));
    assert_eq!(lefts(&one, 0, 1), [0, 1116].map(Some));
    // The formula is as wide as this cursor needs it.
    assert_eq!(one.size().width().units(), 1116);
    // The x ends at 1040 and the root, after its lean, at 1070. Typed spaces
    // take nothing, so the cursors around them are where the first one is.
    let spaces = Expr::Line(vec![root(Expr::X), Expr::Spaces(2)]);
    let x = set(&spaces);
    assert_eq!(lefts(&x, 2, 1), [500, 1040].map(Some));
    assert_eq!(lefts(&x, 0, 3), [0, 1096, 1096, 1096].map(Some));
    // Where more space follows, the middle of that is far enough.
    let sum = Expr::Line(vec![root(Expr::X), Expr::Sign(Symbol::Plus), Expr::One]);
    assert_eq!(lefts(&set(&sum), 0, 3), [0, 1181, 2003, 2674].map(Some));
    // Each root around another one adds its own.
    let two = set(&root(root(Expr::X)));
    assert_eq!(lefts(&two, 4, 1), [1060, 1600].map(Some));
    assert_eq!(lefts(&two, 2, 1), [560, 1656].map(Some));
    assert_eq!(lefts(&two, 0, 1), [0, 1712].map(Some));
}

/// The node of `kind` that shows the items `range` of a line of text.
fn shown(kind: NodeKind, range: core::ops::Range<usize>) -> Node {
    Node::new(kind, items(0, range)).unwrap()
}

/// `1/2+x`, read from a line of text.
fn half_plus_x() -> Node {
    let half = NodeKind::Fraction {
        numerator: shown(NodeKind::Number("1".into()), 0..1),
        denominator: shown(NodeKind::Number("2".into()), 2..3),
    };
    let nodes = vec![
        shown(half, 0..3),
        shown(NodeKind::Operator(Operator::infix(Symbol::Plus)), 3..4),
        shown(NodeKind::Identifier("x".into()), 4..5),
    ];
    shown(NodeKind::Row(nodes), 0..5)
}

#[test]
fn a_line_of_text_has_no_cursor_between_characters_that_are_not_drawn() {
    // `sqrt(1)`: the first six characters and the last one are the sign.
    let one = shown(NodeKind::Number("1".into()), 5..6);
    let boxes = set(&shown(NodeKind::SquareRoot(one), 0..7), Font::default());
    let ends = [500, 1060, 1116].map(Some);
    let expected = [&[Some(0), None, None, None, None][..], &ends].concat();
    assert_eq!(lefts(&boxes, 0, 7), expected);
    // `pi` is one glyph of 580, whose middle is between the two characters.
    let pi = set(
        &shown(NodeKind::Identifier("pi".into()), 0..2),
        Font::default(),
    );
    assert_eq!(lefts(&pi, 0, 2), [0, 290, 580].map(Some));
    // The `/` is between a cursor in the numerator and one in the denominator.
    let boxes = set(&half_plus_x(), Font::default());
    let expected = [0, 680, 120, 911, 1733, 2384].map(Some);
    assert_eq!(lefts(&boxes, 0, 5), expected);
    let height = |index| edges(boxes.caret(at(NodeId::new(0), index)).unwrap())[1];
    assert_eq!([0, 1, 2, 3].map(height), [704, 0, 1408, 704]);
}

#[test]
fn a_selection_has_a_rectangle_for_each_line() {
    let select = |boxes: &MathBoxes, block, range| {
        let Origin::Fragment(items) = items(block, range) else {
            unreachable!();
        };
        let selected = boxes.selection(items);
        selected.into_iter().map(edges).collect::<Vec<_>>()
    };
    // From the 2 to the x: the denominator, and the sign and the x.
    let boxes = set(&half_plus_x(), Font::default());
    let two = [120, 1408, 680, 2408];
    let rest = [1022, 704, 2384, 1704];
    assert_eq!(select(&boxes, 0, 2..5), [two, rest]);
    assert_eq!(select(&boxes, 0, 2..3), [two]);
    // The fraction is higher than a cursor, and the space after it is
    // selected as far as the cursor.
    assert_eq!(select(&boxes, 0, 0..3), [[0, 50, 911, 2158]]);
    // The `/` alone is drawn nowhere, and another block is not there.
    assert_eq!(select(&boxes, 0, 1..2), [[0; 4]; 0]);
    assert_eq!(select(&boxes, 1, 0..5), [[0; 4]; 0]);
    // From inside the 37 to inside the ln.
    let plus = Expr::Sign(Symbol::Plus);
    let tokens = Expr::Line(vec![Expr::Token("37"), plus, Expr::Token("ln")]);
    let tokens = case(&tokens).boxes;
    assert_eq!(select(&tokens, 0, 1..4), [[560, 0, 2684, 1000]]);
    // The superscript of x¹ without the x: its box, as high as the line.
    let power = case(&binary(Binary::Power, &Expr::X, &Expr::One)).boxes;
    assert_eq!(select(&power, 0, 1..2), [[540, 28, 1021, 1159]]);
    assert_eq!(select(&power, 0, 0..1), [[0, 159, 540, 1159]]);
}

/// Where the cursor goes from the position `from`, up and down.
fn moves(boxes: &MathBoxes, from: (u64, usize)) -> [Option<(u64, usize)>; 2] {
    let from = at(NodeId::new(from.0), from.1);
    let x = boxes.caret(from).unwrap().origin().x;
    let place = |to: Position| (to.block.get(), to.index);
    [true, false].map(|up| boxes.vertical(from, x, up).map(place))
}

#[test]
fn up_and_down_enter_what_is_beside_the_cursor() {
    // The fraction is the template 1, with the blocks 2 and 3.
    let half = binary(Binary::Divide, &Expr::One, &Expr::X);
    let boxes = case(&half).boxes;
    assert_eq!(moves(&boxes, (0, 0)), [Some((2, 0)), Some((3, 0))]);
    assert_eq!(moves(&boxes, (0, 1)), [Some((2, 1)), Some((3, 1))]);
    assert_eq!(moves(&boxes, (2, 0)), [None, Some((3, 0))]);
    assert_eq!(moves(&boxes, (3, 1)), [Some((2, 1)), None]);
    // Behind another node the fraction is not entered.
    let sum = binary(Binary::Plus, &half, &Expr::X);
    assert_eq!(moves(&case(&sum).boxes, (0, 3)), [None; 2]);
    // An exponent is entered from both of its sides, but not from before the
    // base, and left to the line of the base.
    let power = case(&binary(Binary::Power, &Expr::One, &Expr::X)).boxes;
    assert_eq!(moves(&power, (0, 0)), [None; 2]);
    assert_eq!(moves(&power, (0, 1)), [Some((2, 0)), None]);
    assert_eq!(moves(&power, (0, 2)), [Some((2, 1)), None]);
    assert_eq!(moves(&power, (2, 0)), [None, Some((0, 1))]);
    assert_eq!(moves(&power, (2, 1)), [None, Some((0, 2))]);
    // Bars and brackets are no line of their own, a radicand is one on the
    // same height, and a degree is above the root but not its radicand.
    let bars = case(&Expr::Absolute(Box::new(half.clone()))).boxes;
    assert_eq!(moves(&bars, (0, 1)), [None; 2]);
    assert_eq!(moves(&bars, (2, 1)), [Some((4, 1)), Some((5, 1))]);
    let degree = Expr::RootOf(Box::new(Expr::X), Box::new(Expr::One));
    let degree = case(&degree).boxes;
    assert_eq!(moves(&degree, (0, 0)), [Some((3, 0)), None]);
    assert_eq!(moves(&degree, (2, 0)), [None; 2]);
    assert_eq!(moves(&degree, (3, 1)), [None, Some((0, 0))]);
}

#[test]
fn up_and_down_leave_a_slot_to_the_next_line_around_it() {
    // In 1/(1/x) the outer slots are 2 and 3 and the inner ones 5 and 6.
    let inner = binary(Binary::Divide, &Expr::One, &Expr::X);
    let deep = case(&binary(Binary::Divide, &Expr::One, &inner)).boxes;
    assert_eq!(moves(&deep, (5, 0)), [Some((2, 0)), Some((6, 0))]);
    assert_eq!(moves(&deep, (6, 1)), [Some((5, 1)), None]);
    assert_eq!(moves(&deep, (3, 0)), [Some((5, 0)), Some((6, 0))]);
    assert_eq!(moves(&deep, (2, 1)), [None, Some((3, 1))]);
    // In 1/(1^x) the exponent is 5.
    let power = binary(Binary::Power, &Expr::One, &Expr::X);
    let power = case(&binary(Binary::Divide, &Expr::One, &power)).boxes;
    assert_eq!(moves(&power, (5, 0)), [Some((2, 1)), Some((3, 1))]);
    // The slots of a table are its cells, here the value 2, the condition 3
    // and the other value 4. The word beside that is no slot.
    let table = case(&cases(Expr::One, Expr::X, Expr::One)).boxes;
    assert_eq!(moves(&table, (0, 0)), [Some((2, 0)), Some((4, 0))]);
    assert_eq!(moves(&table, (0, 1)), [Some((3, 1)), Some((4, 1))]);
    assert_eq!(moves(&table, (2, 1)), [None, Some((4, 1))]);
    assert_eq!(moves(&table, (3, 0)), [None, Some((4, 1))]);
    assert_eq!(moves(&table, (4, 1)), [Some((2, 1)), None]);
}

#[test]
fn up_and_down_go_to_the_closest_position_and_of_two_to_the_left_one() {
    // Between two fractions, with the slots 2 and 3, and 5 and 6.
    let half = || binary(Binary::Divide, &Expr::Token("37"), &Expr::X);
    let gap = Expr::Missing(HoleKind::MissingOperator);
    let boxes = case(&Expr::Line(vec![half(), gap, half()])).boxes;
    let caret = |block, index| {
        let caret = boxes.caret(at(NodeId::new(block), index)).unwrap();
        edges(caret)[0]
    };
    let up = |from: (u64, usize), x: i32| {
        let from = at(NodeId::new(from.0), from.1);
        let to = boxes.vertical(from, Fx::from_units(x), true).unwrap();
        (to.block.get(), to.index)
    };
    let (end, start) = (caret(2, 2), caret(5, 0));
    let middle = i32::midpoint(end, start);
    assert_eq!((start - end) % 2, 0, "{end} {start}");
    assert_eq!(up((0, 1), middle), (2, 2));
    assert_eq!(up((0, 1), middle + 1), (5, 0));
    // The same inside a number, which has a place between its digits.
    let (first, inside) = (caret(2, 0), caret(2, 1));
    let middle = i32::midpoint(first, inside);
    assert_eq!(up((3, 0), middle), (2, 0));
    assert_eq!(up((3, 0), middle + 1), (2, 1));
    let middle = i32::midpoint(inside, end);
    assert_eq!(up((3, 0), middle), (2, 1));
    assert_eq!(up((3, 0), middle + 1), (2, 2));
    // The next cursor to the left and to the right of all.
    assert_eq!(up((3, 0), i32::MIN), (2, 0));
    assert_eq!(up((3, 0), i32::MAX), (2, 2));
    // A position that is not there leads nowhere.
    let nowhere = at(NodeId::new(3), 9);
    assert_eq!(boxes.vertical(nowhere, Fx::ZERO, true), None);
}

#[test]
fn every_point_leads_to_the_closest_cursor() {
    let half = case(&binary(Binary::Divide, &Expr::One, &Expr::X)).boxes;
    let hit = |boxes: &MathBoxes, x, y| {
        let found = boxes.hit(point(x, y));
        (found.block.get(), found.index)
    };
    // As far as a point can be.
    let corners = [(i32::MIN, i32::MIN), (i32::MAX, i32::MIN)];
    assert_eq!(corners.map(|(x, y)| hit(&half, x, y)), [(2, 0), (2, 1)]);
    let corners = [(i32::MIN, i32::MAX), (i32::MAX, i32::MAX)];
    assert_eq!(corners.map(|(x, y)| hit(&half, x, y)), [(3, 0), (3, 1)]);
    // Two typed spaces take nothing: the cursors stand on each other, and the
    // first one is found.
    let spaces = case(&Expr::Line(vec![Expr::One, Expr::Spaces(2)])).boxes;
    assert_eq!(hit(&spaces, 1000, 0), (0, 1));
    // A formula without a source has no position.
    let one = Node::new(NodeKind::Number("1".into()), Origin::Frame).unwrap();
    let boxes = set(&one, Font::default());
    assert_eq!(hit(&boxes, 100, 100), (0, 0));
    assert_eq!(boxes.caret(at(NodeId::new(0), 0)), None);
    assert_eq!(boxes.origin_at(point(100, 100)), None);
}

#[test]
fn an_origin_names_one_node_but_every_hole_at_a_place() {
    let holes = vec![
        Expr::Sign(Symbol::Minus),
        Expr::Missing(HoleKind::MissingOperand),
        Expr::Missing(HoleKind::MissingRightBracket),
    ];
    let boxes = case(&Expr::Line(holes)).boxes;
    let found = |origin| {
        let boxes = boxes.boxes_of(&origin).into_iter();
        boxes.map(edges).collect::<Vec<_>>()
    };
    // The row and the sign in it are both the item 0. The hole after the 822
    // of the sign is 611 wide and the bracket 340.
    assert_eq!(found(items(0, 0..1)), [[0, 0, 1773, 900]]);
    assert_eq!(
        found(items(0, 1..1)),
        [[822, 187, 1433, 750], [1433, 0, 1773, 900]]
    );
    assert_eq!(found(Origin::Frame), [[0; 4]; 0]);
    assert_eq!(found(items(0, 0..2)), [[0; 4]; 0]);
    assert_eq!(found(Origin::Template(NodeId::new(0))), [[0; 4]; 0]);
}

/// Whether the queries answer for the formula of `written` in a thread with
/// 256 KB of stack, an eighth of what a thread has by default.
fn answers_in_a_small_thread(written: Written) -> bool {
    let work = move || {
        let boxes = set(&written.root, Font::default());
        for (block, items) in written.blocks {
            let end = at(block, items);
            let [x, top, _, bottom] = edges(boxes.caret(end).unwrap());
            let middle = point(x, i32::midpoint(top, bottom));
            assert_eq!(boxes.hit(middle), end);
            for up in [true, false] {
                assert_ne!(boxes.vertical(end, middle.x, up), Some(end));
            }
            let all = Fragment::new(block, 0..items).unwrap();
            assert_eq!(boxes.selection(all).len(), 1);
            let shown = boxes.boxes_of(&Origin::Fragment(all));
            assert!(boxes.origin_at(shown[0].origin()).is_some());
        }
    };
    let small = thread::Builder::new().stack_size(256 * 1024);
    small.spawn(work).unwrap().join().is_ok()
}

/// Puts something around a formula.
type Wrap = fn(Expr) -> Expr;

#[test]
fn queries_of_the_deepest_formulas_need_little_stack() {
    // Each with the number of levels that it adds.
    let around: [(Wrap, usize); 4] = [
        (|inside| binary(Binary::Divide, &inside, &Expr::X), 1),
        (|inside| binary(Binary::Power, &Expr::X, &inside), 1),
        (|inside| root(Expr::Absolute(Box::new(inside))), 2),
        (|inside| square(cases(inside, Expr::X, Expr::One)), 1),
    ];
    for (wrap, levels) in around {
        let nested = |times| write(&(0..times).fold(Expr::One, |inside, _| wrap(inside)));
        let deepest = nested(MAX_DEPTH / levels);
        assert!(answers_in_a_small_thread(deepest));
        let deeper = PresentationTree::new(nested(MAX_DEPTH / levels + 1).root);
        let mut font = Font::default();
        let sizes = MathSizes::scaled(Fx::from_units(SIZE), &font);
        let refused = layout(&deeper, sizes, &mut font).err();
        assert_eq!(refused, Some(TooLarge::Depth));
    }
}

fn square(base: Expr) -> Expr {
    binary(Binary::Power, &base, &Expr::X)
}
