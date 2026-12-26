//! What the boxes of a formula answer about cursor positions, selections and
//! points: over every formula with up to three levels, 9,182 of them with the
//! roots, the absolute value and the piecewise value, in one line, over the
//! 2,906 without these broken at every sign that they can be broken at, and over
//! formulas with holes and typed spaces.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a check fails the test that calls it"
)]

#[path = "../src/tests/font.rs"]
mod font;
#[path = "support/formulas.rs"]
mod formulas;
#[path = "support/trees.rs"]
mod trees;

use std::collections::{BTreeMap, BTreeSet};
use std::thread;

use font::Font;
use formulas::{FORMULAS, Formula};
use kosmo_math_layout::{MAX_DEPTH, MathBoxes, MathSizes, TooLarge, fit, layout};
use kosmo_math_model::presentation::{
    Elided, Ellipsis, Node, NodeKind, Operator, PresentationTree, Symbol, Table,
};
use kosmo_math_model::{
    EditBuffer, Fragment, HoleKind, NodeId, Origin, Position, Start, TemplateKind,
};
use kosmo_types::{Fx, Point, Rect};
use trees::{Binary, Expr, Written, binary, negate, up_to, up_to_with_functions, write};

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
    layout(&PresentationTree::new(root.clone()), sizes, &mut font, None).unwrap()
}

/// `root` broken at every sign that it can be broken at. It has the sizes of
/// [`set`], which are here those one step smaller.
fn set_broken(root: &Node, mut font: Font) -> MathBoxes {
    let sizes = MathSizes::new([2 * SIZE, SIZE, 700].map(Fx::from_units));
    let tree = PresentationTree::new(root.clone());
    let set = fit(&[&tree], sizes, Fx::ZERO, &mut font, &[]).unwrap();
    let boxes = set.formulas.into_iter().next().unwrap();
    assert_eq!(boxes.breaks(), tree.line_breaks().len());
    boxes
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

/// The formulas with up to three levels, with those of the functions.
const FORMULAS_WITH_FUNCTIONS: usize = 9_182;

/// The positions of all blocks of these formulas together.
const POSITIONS: usize = 110_338;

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

impl Counted {
    fn add(&mut self, other: Counted) {
        self.positions += other.positions;
        self.shared += other.shared;
        self.moves += other.moves;
        self.nodes += other.nodes;
        for (name, covered) in other.covered {
            *self.covered.entry(name).or_default() += covered;
        }
    }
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
    /// cursor at their start to that at their end, or one on each line of a
    /// formula that is broken, of which the first and the last do. The
    /// selection of what a node shows holds the box of the node on each line.
    fn check_selections(&self) {
        let name = &self.name;
        let selection = |items: Fragment| -> Vec<[i32; 4]> {
            let found = self.boxes.selection(items);
            let most = self.boxes.breaks() + 1;
            assert!((1..=most).contains(&found.len()), "{name}: {items:?}");
            let found: Vec<[i32; 4]> = found.into_iter().map(edges).collect();
            // Each is below the one before.
            let mut pairs = found.iter().zip(&found[1..]);
            assert!(pairs.all(|(one, next)| one[3] <= next[1] + 1000), "{name}");
            found
        };
        let [_, _, width, height] = edges(Rect::new(point(0, 0), self.boxes.size()));
        let is_broken = self.boxes.breaks() > 0;
        for (block, items) in &self.written.blocks {
            for start in 0..=*items {
                let none = Fragment::new(*block, start..start).unwrap();
                assert_eq!(self.boxes.selection(none), [], "{name}: {none:?}");
                for end in start + 1..=*items {
                    let selected = Fragment::new(*block, start..end).unwrap();
                    let found = selection(selected);
                    for [left, top, right, bottom] in &found {
                        assert!(0 <= *left && *right <= width, "{name}: {selected:?}");
                        assert!(0 <= *top && *bottom <= height, "{name}: {selected:?}");
                    }
                    // A cursor before a sign that starts a line stands at the
                    // end of the line before it, where nothing is selected.
                    let [first, over, _, under] = self.caret(at(*block, start));
                    let [left, top, right, bottom] = found[0];
                    let is_there = top <= over && under <= bottom;
                    assert!(is_there || is_broken, "{name}: {selected:?}");
                    assert!(!is_there || left <= first, "{name}: {selected:?}");
                    assert!(is_there || under <= top + 1000, "{name}: {selected:?}");
                    let [last, over, _, under] = self.caret(at(*block, end));
                    let [_, top, end, bottom] = found.last().copied().unwrap_or_default();
                    assert!(found.len() > 1 || last <= right, "{name}: {selected:?}");
                    assert!(last <= end, "{name}: {selected:?}");
                    assert!(top <= over && under <= bottom, "{name}: {selected:?}");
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
            let found = selection(items);
            for own in self.boxes.boxes_of(&origin) {
                let own = edges(own);
                let holds = |[left, top, right, bottom]: &[i32; 4]| {
                    *left <= own[0] && own[2] <= *right && *top <= own[1] && own[3] <= *bottom
                };
                assert!(found.iter().any(holds), "{name}: {origin:?}");
            }
        }
    }

    /// Every origin has its box, or one on each line, and every point of the
    /// formula leads to the innermost origin whose box it is in, the last one
    /// drawn of them, and between two lines to that of the formula. One point is
    /// taken from each field between the edges of all boxes.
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
            if is_hole(&node) {
                found.push((node, edges(own)));
            } else {
                assert!(boxes.len() <= self.boxes.breaks() + 1, "{name}: {origin:?}");
                found.extend(boxes.into_iter().map(|own| (node.clone(), edges(own))));
            }
        }
        // The box of the whole formula, which is around those on its lines.
        let of_root = |own: &&(Node, [i32; 4])| own.0.origin() == found[0].0.origin();
        let whole = found.iter().filter(of_root).map(|(_, own)| *own);
        let whole = whole.reduce(|one, other| {
            let (left, top) = (one[0].min(other[0]), one[1].min(other[1]));
            [left, top, one[2].max(other[2]), one[3].max(other[3])]
        });
        let whole = whole.unwrap_or_default();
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
                let last = last.filter(|_| holds(&whole, *x, *y));
                let between = holds(&whole, *x, *y).then(|| found[0].0.origin());
                let expected = last.map(|last| found[last].0.origin()).or(between);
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

/// The counts of the checks of all `formulas` in `font`, or `None` when one
/// failed. Four threads share the work.
fn count(formulas: &[Expr], font: Font) -> Option<Counted> {
    thread::scope(|scope| {
        let parts = formulas.chunks(formulas.len().div_ceil(4));
        let parts: Vec<_> = parts
            .map(|part| {
                scope.spawn(move || {
                    let mut counted = Counted::default();
                    for formula in part {
                        case_in(formula, font).check(&mut counted);
                    }
                    counted
                })
            })
            .collect();
        let mut counted = Counted::default();
        for part in parts {
            counted.add(part.join().ok()?);
        }
        Some(counted)
    })
}

#[test]
fn every_formula_with_three_levels_answers() {
    let formulas = up_to_with_functions(3);
    assert_eq!(formulas.len(), FORMULAS_WITH_FUNCTIONS);
    let counted = count(&formulas, Font::default());
    let expected = Counted {
        positions: 110_910,
        shared: 0,
        moves: 130_922,
        nodes: 100_248,
        // The rows of a single template, whose box they share: 5,256 are whole
        // formulas and 5,080 are in a slot.
        covered: BTreeMap::from([("Row", 10_336)]),
    };
    assert_eq!(counted, Some(expected));
}

#[test]
fn every_formula_that_is_broken_answers() {
    let mut counted = Counted::default();
    let mut broken = 0;
    for formula in up_to(3) {
        let written = write(&formula);
        let case = Case {
            boxes: set_broken(&written.root, Font::default()),
            name: written.root.linear_text(),
            written,
        };
        broken += usize::from(case.boxes.breaks() > 0);
        case.check(&mut counted);
    }
    // The sums, differences and products of 24 formulas each, and the products
    // of two leaves after a minus sign.
    assert_eq!(broken, 3 * 24 * 24 + 4);
    // As many positions as in one line, and more moves, from line to line.
    assert_eq!((counted.positions, counted.shared), (29_142, 0));
    assert_eq!(counted.moves, 53_086);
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
    assert_eq!(count(&up_to(3), font), Some(expected));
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

/// How tightly the parts of a typed line hold together, the loosest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Binds {
    Sum,
    Product,
    Negation,
    /// One item or one pair of brackets.
    One,
}

/// The keys that type `expr` in two dimensions, and how tightly they bind. A
/// division is a fraction, which takes in the brackets of its numerator, and a
/// power a superscript. `←` and `→` are the arrow keys, and `S`, `N`, `A` and `P`
/// insert a square root, an nth root, an absolute value and a piecewise value.
fn keys_of(expr: &Expr) -> (String, Binds) {
    let beside = |expr: &Expr, least: Binds| {
        let (keys, binds) = keys_of(expr);
        if binds < least {
            format!("({keys})")
        } else {
            keys
        }
    };
    let (left, sign, right, binds, right_needs) = match expr {
        Expr::One => return ("1".into(), Binds::One),
        Expr::X => return ("x".into(), Binds::One),
        Expr::Negate(inside) => {
            let inside = beside(inside, Binds::Negation);
            return (format!("-{inside}"), Binds::Negation);
        }
        Expr::Binary(Binary::Divide, left, right) => {
            let (left, right) = (keys_of(left).0, keys_of(right).0);
            return (format!("({left})/{right}→"), Binds::One);
        }
        Expr::Binary(Binary::Power, left, right) => {
            let (left, right) = (beside(left, Binds::One), keys_of(right).0);
            return (format!("{left}^{right}→"), Binds::One);
        }
        Expr::Root(inside) => return (format!("S{}→", keys_of(inside).0), Binds::One),
        Expr::Absolute(inside) => return (format!("A{}→", keys_of(inside).0), Binds::One),
        // The cursor starts in the radicand and in the condition, before which
        // are the degree and the value.
        Expr::RootOf(radicand, degree) => {
            let (radicand, degree) = (keys_of(radicand).0, keys_of(degree).0);
            return (format!("N←{degree}→{radicand}→"), Binds::One);
        }
        Expr::Cases(parts) => {
            let [value, _, otherwise] = parts.each_ref();
            let (value, otherwise) = (keys_of(value).0, keys_of(otherwise).0);
            return (format!("P←{value}→x>1→{otherwise}→"), Binds::One);
        }
        Expr::Binary(Binary::Plus, left, right) => (left, '+', right, Binds::Sum, Binds::Product),
        Expr::Binary(Binary::Minus, left, right) => (left, '-', right, Binds::Sum, Binds::Product),
        Expr::Binary(Binary::Times, left, right) => {
            (left, '*', right, Binds::Product, Binds::Negation)
        }
        // `up_to_with_functions` has no other, and no key types this one.
        _ => return ("?".into(), Binds::One),
    };
    let (left, right) = (beside(left, binds), beside(right, right_needs));
    (format!("{left}{sign}{right}"), binds)
}

/// The cursor goes through each formula with the arrow keys, from its start to
/// its end, and every position that it has on the way is one of the layout.
#[test]
fn the_positions_of_typed_formulas_are_those_of_their_cursors() {
    let mut passed = 0;
    let formulas = up_to_with_functions(3);
    assert_eq!(formulas.len(), FORMULAS_WITH_FUNCTIONS);
    for (keys, _) in formulas.iter().map(keys_of) {
        let mut line = EditBuffer::new();
        for key in keys.chars() {
            match key {
                '←' => line.move_left(),
                '→' => line.move_right(),
                'S' => line.insert_template(TemplateKind::SquareRoot).unwrap(),
                'N' => line.insert_template(TemplateKind::NthRoot).unwrap(),
                'A' => line.insert_template(TemplateKind::Absolute).unwrap(),
                'P' => line.insert_template(TemplateKind::Piecewise).unwrap(),
                key => line.type_char(key).unwrap(),
            }
        }
        let tree = PresentationTree::of_structure(&line.snapshot().content(), Start::Input);
        let boxes = set(tree.unwrap().root(), Font::default());
        let end = line.cursor();
        line.move_to_start();
        let mut positions = vec![line.cursor()];
        while line.cursor() != end {
            line.move_right();
            positions.push(line.cursor());
        }
        let mut carets = BTreeSet::new();
        for &position in &positions {
            let caret = boxes.caret(position).map(edges);
            let [x, top, _, bottom] = caret.unwrap_or_else(|| panic!("{keys}: {position:?}"));
            assert!(carets.insert([x, top, bottom]), "{keys}: {position:?}");
            let middle = point(x, top + (bottom - top) / 2);
            assert_eq!(boxes.hit(middle), position, "{keys}");
            // The next index is a position too, or the block ends here.
            let next = at(position.block, position.index + 1);
            assert_eq!(
                boxes.caret(next).is_some(),
                positions.contains(&next),
                "{keys}"
            );
        }
        passed += positions.len();
    }
    assert_eq!(passed, POSITIONS);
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
    assert_eq!(count(&others(), Font::default()), Some(expected));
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
    // The B is 620 wide and the x 520.
    let tokens = vec![Expr::Token("Bx"), plus(), Expr::Token("xB")];
    assert_eq!(lefts(tokens, 5), some(&[0, 620, 1251, 2073, 2704, 3324]));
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
fn a_cursor_is_one_em_of_the_size_of_its_line_high() {
    // In x^(x^x) the innermost one is 550 high, of which 412.5 are above the
    // baseline, rounded to 413, and touches the top of the formula.
    let power = binary(Binary::Power, &Expr::X, &Expr::X);
    let boxes = case(&binary(Binary::Power, &Expr::X, &power)).boxes;
    let caret = |block| edges(boxes.caret(at(NodeId::new(block), 0)).unwrap());
    assert_eq!(caret(0), [0, 303, 0, 1303]);
    assert_eq!(caret(2), [570, 144, 570, 844]);
    assert_eq!(caret(4), [983, 0, 983, 550]);
}

#[test]
fn the_last_index_that_there_is_has_a_cursor() {
    let last = usize::MAX;
    let left = |boxes: &MathBoxes, index| {
        let caret = boxes.caret(at(NodeId::new(0), index));
        caret.map(|caret| edges(caret)[0])
    };
    let letter = set(&x(items(0, last - 1..last)), Font::default());
    let found = [0, last - 2, last - 1, last].map(|index| left(&letter, index));
    assert_eq!(found, [None, None, Some(0), Some(540)]);
    let from = at(NodeId::new(0), last);
    assert_eq!(letter.vertical(from, Fx::ZERO, true), None);
    let all = Fragment::new(NodeId::new(0), last - 1..last).unwrap();
    assert_eq!(letter.selection(all).len(), 1);
    // A template there would end behind it. The row has no source, so it does
    // not say that it ends there itself.
    let nodes = vec![x(items(0, last - 1..last)), half_x(1)];
    let sum = made(NodeKind::Row(nodes), Origin::Frame);
    let sum = set(&sum, Font::default());
    let found = [last - 1, last].map(|index| left(&sum, index));
    assert_eq!(found, [0, 555].map(Some));
}

#[test]
fn a_cursor_after_a_root_is_apart_from_one_at_the_end_of_its_radicand() {
    let of = |expr: &Expr| case(expr).boxes;
    // The sign is 500 wide and the 1 is 560; 1/18 em is 56.
    let digit = of(&root(Expr::One));
    assert_eq!(lefts(&digit, 2, 1), [500, 1060].map(Some));
    assert_eq!(lefts(&digit, 0, 1), [0, 1116].map(Some));
    // The formula is as wide as this cursor needs it.
    assert_eq!(digit.size().width().units(), 1116);
    // The x ends at 1040 and the root, after its lean, at 1070. Typed spaces
    // take nothing, so the cursors around them are where the first one is.
    let spaces = Expr::Line(vec![root(Expr::X), Expr::Spaces(2)]);
    let letter = of(&spaces);
    assert_eq!(lefts(&letter, 2, 1), [500, 1040].map(Some));
    assert_eq!(lefts(&letter, 0, 3), [0, 1096, 1096, 1096].map(Some));
    // Where more space follows, the middle of that is far enough.
    let sum = Expr::Line(vec![root(Expr::X), Expr::Sign(Symbol::Plus), Expr::One]);
    assert_eq!(lefts(&of(&sum), 0, 3), [0, 1181, 2003, 2674].map(Some));
    // A multiplication sign that is not drawn takes nothing either.
    let times = shown(
        NodeKind::Operator(Operator::infix(Symbol::InvisibleTimes)),
        1..2,
    );
    let inside = made(NodeKind::SquareRoot(x(items(2, 0..1))), template(1));
    let nodes = vec![inside, times, x(items(0, 2..3))];
    let product = set(&shown(NodeKind::Row(nodes), 0..3), Font::default());
    assert_eq!(lefts(&product, 0, 3), [0, 1096, 1096, 1610].map(Some));
    // Of two roots the last one counts, also in a row of its own: its x ends
    // at 2114 + 1040.
    let square_root = |id| {
        let inside = x(items(id + 1, 0..1));
        made(NodeKind::SquareRoot(inside), template(id))
    };
    let second = vec![square_root(3), shown(NodeKind::Text(" ".into()), 3..4)];
    let nodes = vec![
        square_root(1),
        plus(1..2),
        shown(NodeKind::Row(second), 2..4),
    ];
    let sum = set(&shown(NodeKind::Row(nodes), 0..4), Font::default());
    assert_eq!(lefts(&sum, 0, 4)[3..], [3210, 3210].map(Some));
    // In an exponent it is less: the 1 ends at 910 + 406, and 39 are 1/18 of
    // the 700 there.
    let power = of(&binary(Binary::Power, &Expr::One, &root(Expr::One)));
    assert_eq!(lefts(&power, 2, 1), [560, 1355].map(Some));
    assert_eq!(lefts(&power, 4, 1), [910, 1316].map(Some));
    // In 1^(sqrt(x) + 1) the space is not drawn, and the sign has none before
    // it in an exponent. The x is at 910 and 392 wide.
    let inside = NodeKind::SquareRoot(x(items(0, 8..9)));
    let nodes = vec![shown(inside, 3..10), plus(11..12), one(items(0, 13..14))];
    let kind = NodeKind::Superscript {
        base: one(items(0, 0..1)),
        exponent: shown(NodeKind::Row(nodes), 2..15),
    };
    let typed = set(&shown(kind, 0..15), Font::default());
    assert_eq!(lefts(&typed, 0, 15)[9..12], [1302, 1341, 1341].map(Some));
    // Each root around another one adds its own.
    let two = of(&root(root(Expr::X)));
    assert_eq!(lefts(&two, 4, 1), [1060, 1600].map(Some));
    assert_eq!(lefts(&two, 2, 1), [560, 1656].map(Some));
    assert_eq!(lefts(&two, 0, 1), [0, 1712].map(Some));
}

#[test]
fn a_cursor_after_a_table_is_apart_from_those_at_the_ends_of_its_cells() {
    // Three rows, of which the second one has a wide condition in the block 5.
    let piecewise = |condition: Node| {
        let brace = NodeKind::Operator(Operator::opening(Symbol::LeftBrace));
        let word = made(NodeKind::Text("otherwise".into()), Origin::Frame);
        let first = [one(items(2, 0..1)), x(items(3, 0..1))];
        let last = [one(items(6, 0..1)), word];
        let cells = [first, [one(items(4, 0..1)), condition], last].concat();
        let table = NodeKind::Table(Table::new(2, cells).unwrap());
        let nodes = vec![made(brace, Origin::Frame), made(table, Origin::Frame)];
        made(NodeKind::Row(nodes), template(1))
    };
    let digits = |block| made(NodeKind::Number("1234567890".into()), items(block, 0..10));
    let spaces = shown(NodeKind::Text("  ".into()), 1..3);
    let nodes = vec![piecewise(digits(5)), spaces];
    let boxes = set(&shown(NodeKind::Row(nodes), 0..3), Font::default());
    let caret = |block, index| edges(boxes.caret(at(NodeId::new(block), index)).unwrap());
    // The condition ends where the table does, two pixels lower than the line
    // of the table, so without the 56 the two would look like one.
    assert_eq!(caret(5, 10), [7807, 1216, 7807, 2216]);
    assert_eq!(caret(0, 1), [7863, 1088, 7863, 2088]);
    assert_eq!(lefts(&boxes, 0, 3)[1..], [7863; 3].map(Some));
    assert_eq!(lefts(&boxes, 3, 1), [2207, 2747].map(Some));
    assert_eq!(boxes.size().width().units(), 7863);
    // A root at the end of the condition adds its own.
    let inside = made(NodeKind::SquareRoot(digits(8)), template(7));
    let inside = made(NodeKind::Row(vec![inside]), items(5, 0..1));
    let nodes = vec![piecewise(inside)];
    let boxes = set(&shown(NodeKind::Row(nodes), 0..1), Font::default());
    assert_eq!(lefts(&boxes, 8, 10)[10], Some(8307));
    assert_eq!(lefts(&boxes, 5, 1), [2207, 8363].map(Some));
    assert_eq!(lefts(&boxes, 0, 1), [0, 8419].map(Some));
    // So does a root around the table: the condition is the block 5, the row
    // in the root the block 2.
    let long = || Expr::Token("1234567890");
    let around = case(&root(cases(Expr::One, long(), Expr::One))).boxes;
    assert_eq!(lefts(&around, 5, 10)[10], Some(8487));
    assert_eq!(lefts(&around, 2, 1), [700, 8543].map(Some));
    assert_eq!(lefts(&around, 0, 1), [0, 8599].map(Some));
    // Typed spaces after a table with two rows take nothing.
    let spaces = Expr::Line(vec![cases(Expr::One, long(), Expr::One), Expr::Spaces(2)]);
    let spaces = case(&spaces).boxes;
    assert_eq!(lefts(&spaces, 3, 10)[10], Some(7787));
    assert_eq!(lefts(&spaces, 0, 3), [0, 7843, 7843, 7843].map(Some));
    // Here the condition, `a+b+c>0`, is even on the line of the table, since
    // the value beside it is high.
    let ones = binary(Binary::Divide, &Expr::One, &Expr::One);
    let high = binary(Binary::Divide, &ones, &Expr::One);
    let value = binary(Binary::Power, &Expr::X, &high);
    let plus = || Expr::Sign(Symbol::Plus);
    let condition = vec![
        Expr::Token("a"),
        plus(),
        Expr::Token("b"),
        plus(),
        Expr::Token("c"),
        Expr::Sign(Symbol::Greater),
        Expr::Token("0"),
    ];
    let boxes = case(&cases(value, Expr::Line(condition), Expr::One)).boxes;
    let caret = |block, index| edges(boxes.caret(at(NodeId::new(block), index)).unwrap());
    assert_eq!(caret(11, 7), [8406, 943, 8406, 1943]);
    assert_eq!(caret(0, 1), [8462, 943, 8462, 1943]);
}

#[test]
fn the_cursors_of_a_list_are_those_of_its_conditions() {
    let caret = |boxes: &MathBoxes, index| boxes.caret(at(NodeId::new(0), index)).map(edges);
    // `sqrt(1234567890), x`: at the end of the list the cursor is after the x,
    // and the formula holds the one after the root, which is farther right.
    let root = |digits: &str, range, inside| {
        let digits = shown(NodeKind::Number(digits.into()), inside);
        shown(NodeKind::SquareRoot(digits), range)
    };
    let list = |conditions, count| {
        let list = shown(NodeKind::ConditionList(conditions), 0..count);
        set(&list, Font::default())
    };
    let two = list(
        vec![root("1234567890", 0..16, 5..15), x(items(0, 18..19))],
        19,
    );
    let found = [0, 15, 16, 17, 18, 19].map(|index| caret(&two, index));
    let expected = [
        Some([0, 177, 0, 1177]),
        Some([6100, 177, 6100, 1177]),
        Some([6156, 177, 6156, 1177]),
        None,
        Some([0, 1201, 0, 2201]),
        Some([540, 1201, 540, 2201]),
    ];
    assert_eq!(found, expected);
    assert_eq!(two.size().width().units(), 6156);
    // A list with one condition ends apart from the end of the radicand too.
    let one_root = list(vec![root("2", 0..7, 5..6)], 7);
    assert_eq!(lefts(&one_root, 0, 7)[5..], [500, 1060, 1116].map(Some));
    let all = Fragment::new(NodeId::new(0), 0..7).unwrap();
    let selected = one_root.selection(all).into_iter().map(edges);
    assert_eq!(selected.collect::<Vec<_>>(), [[0, 0, 1116, 1177]]);
    // Up and down go from one condition to the next, also from its ends, and a
    // selection has a rectangle for each: `x, 1/2`.
    let half = NodeKind::Fraction {
        numerator: one(items(0, 3..4)),
        denominator: shown(NodeKind::Number("2".into()), 5..6),
    };
    let boxes = list(vec![x(items(0, 0..1)), shown(half, 3..6)], 6);
    let below = [0, 1].map(|index| moves(&boxes, (0, index)));
    assert_eq!(below, [[None, Some((0, 3))], [None, Some((0, 6))]]);
    assert_eq!(moves(&boxes, (0, 4)), [Some((0, 1)), Some((0, 5))]);
    assert_eq!(moves(&boxes, (0, 6)), [Some((0, 4)), Some((0, 5))]);
    let all = Fragment::new(NodeId::new(0), 0..6).unwrap();
    let selected = boxes.selection(all).into_iter().map(edges);
    let rows = [[0, 0, 540, 1000], [0, 1277, 646, 2606]];
    assert_eq!(selected.collect::<Vec<_>>(), rows);
}

#[test]
fn the_lines_of_a_broken_condition_are_next_to_each_other() {
    // `1+x` and `1+x+1` as conditions, in the block 0 one after the other.
    let one = |start: usize| shown(NodeKind::Number("1".into()), start..start + 1);
    let name = |start: usize| x(items(0, start..start + 1));
    let first = shown(NodeKind::Row(vec![one(0), plus(1..2), name(2)]), 0..3);
    let second = vec![one(4), plus(5..6), name(6), plus(7..8), one(8)];
    let second = shown(NodeKind::Row(second), 4..9);
    let list = shown(NodeKind::ConditionList(vec![first, second]), 0..9);
    let boxes = set_broken(&list, Font::default());
    // Down from the start, line by line, and up again. Of a line that starts
    // an em to the right the place after the sign is the closest, since the one
    // before the sign is at the end of the line above.
    let left = Fx::ZERO;
    let walk = |start: usize, up: bool| {
        let next = |from: &Position| boxes.vertical(*from, left, up);
        let start = at(NodeId::new(0), start);
        let places = core::iter::successors(Some(start), next);
        places.map(|place| place.index).collect::<Vec<_>>()
    };
    assert_eq!(walk(0, false), [0, 2, 4, 6, 8]);
    assert_eq!(walk(8, true), [8, 6, 4, 2, 0]);
    // The list has one box, and each condition one on each of its lines.
    let boxes_of = |range| boxes.boxes_of(&items(0, range)).len();
    assert_eq!([boxes_of(0..9), boxes_of(0..3), boxes_of(4..9)], [1, 2, 3]);
    let Origin::Fragment(all) = items(0, 0..9) else {
        unreachable!();
    };
    assert_eq!(boxes.selection(all).len(), 5);
    // Between two lines of a condition there is that condition, and between two
    // conditions the list.
    let of_second = boxes.boxes_of(&items(0, 4..9));
    let of_first = boxes.boxes_of(&items(0, 0..3));
    let below = |line: &Rect| line.origin().y.units() + line.size().height().units();
    let after = |line: &Rect| boxes.origin_at(point(1, below(line)));
    assert_eq!(after(&of_first[0]), Some(items(0, 0..3)));
    assert_eq!(after(&of_first[1]), Some(items(0, 0..9)));
    assert_eq!(after(&of_second[0]), Some(items(0, 4..9)));
    assert_eq!(after(&of_second[1]), Some(items(0, 4..9)));
}

#[test]
fn a_cursor_at_an_end_of_a_list_is_that_of_the_condition_there() {
    let caret = |boxes: &MathBoxes, index| boxes.caret(at(NodeId::new(0), index)).map(edges);
    // `and(x>0,y!=0,x^2<=2)`: the first condition starts at 4 and the last one
    // ends at 19, and nothing in between is drawn.
    let is_it = |formula: &&Formula| formula.name == "three-conditions";
    let three = FORMULAS.iter().find(is_it).unwrap();
    let boxes = set(&(three.tree)(), Font::default());
    let start = Some([0, 0, 0, 1000]);
    let end = Some([2737, 2816, 2737, 3816]);
    let found = [0, 1, 2, 3, 4].map(|index| caret(&boxes, index));
    assert_eq!(found, [start, None, None, None, start]);
    assert_eq!([19, 20].map(|index| caret(&boxes, index)), [end; 2]);
    assert_eq!(moves(&boxes, (0, 0)), [None, Some((0, 8))]);
    assert_eq!(moves(&boxes, (0, 20)), [Some((0, 12)), None]);
    // Of the two positions the one of the condition is the answer.
    let hit = |x, y| boxes.hit(point(x, y)).index;
    assert_eq!([hit(0, 500), hit(2737, 3316)], [4, 19]);
    assert_eq!(moves(&boxes, (0, 8))[0], Some((0, 4)));
    // `and(1/2,x,sqrt(2))`: up and down enter the fraction, and the cursor at
    // the end is apart from the one in the root as well.
    let two = |range| shown(NodeKind::Number("2".into()), range);
    let half = NodeKind::Fraction {
        numerator: one(items(0, 4..5)),
        denominator: two(6..7),
    };
    let conditions = vec![
        shown(half, 4..7),
        x(items(0, 8..9)),
        shown(NodeKind::SquareRoot(two(15..16)), 10..17),
    ];
    let boxes = set(
        &shown(NodeKind::ConditionList(conditions), 0..18),
        Font::default(),
    );
    for index in [0, 4] {
        assert_eq!(caret(&boxes, index), Some([0, 223, 0, 1223]));
        assert_eq!(moves(&boxes, (0, index)), [Some((0, 5)), Some((0, 6))]);
    }
    let found = [16, 17, 18].map(|index| caret(&boxes, index).map(|edges| edges[0]));
    assert_eq!(found, [1060, 1116, 1116].map(Some));
    // `and(x^2>1,x=1/2)`: from the start of the list the exponent is not
    // entered, as from before its base, and from the end the fraction is.
    let square = NodeKind::Superscript {
        base: x(items(0, 4..5)),
        exponent: two(6..7),
    };
    let half = NodeKind::Fraction {
        numerator: one(items(0, 12..13)),
        denominator: two(14..15),
    };
    let sign = |symbol, range| shown(NodeKind::Operator(Operator::infix(symbol)), range);
    let row = |nodes, range| shown(NodeKind::Row(nodes), range);
    let above = vec![
        shown(square, 4..7),
        sign(Symbol::Greater, 7..8),
        one(items(0, 8..9)),
    ];
    let equal = vec![
        x(items(0, 10..11)),
        sign(Symbol::Equal, 11..12),
        shown(half, 12..15),
    ];
    let conditions = vec![row(above, 4..9), row(equal, 10..15)];
    let boxes = set(
        &shown(NodeKind::ConditionList(conditions), 0..16),
        Font::default(),
    );
    for index in [0, 4] {
        assert_eq!(caret(&boxes, index), Some([0, 159, 0, 1159]));
        assert_eq!(moves(&boxes, (0, index)), [None, Some((0, 10))]);
    }
    for index in [15, 16] {
        assert_eq!(caret(&boxes, index), Some([2372, 1631, 2372, 2631]));
        assert_eq!(moves(&boxes, (0, index)), [Some((0, 13)), Some((0, 14))]);
    }
    // `and(x,1)` with an error mark around each condition.
    let marked = |node| made(NodeKind::ErrorMark(node), Origin::Frame);
    let conditions = vec![marked(x(items(0, 4..5))), marked(one(items(0, 6..7)))];
    let boxes = set(
        &shown(NodeKind::ConditionList(conditions), 0..8),
        Font::default(),
    );
    let found = [0, 4, 7, 8].map(|index| caret(&boxes, index));
    let (start, end) = ([0, 0, 0, 1000], [560, 1216, 560, 2216]);
    assert_eq!(found, [start, start, end, end].map(Some));
    // `and(x,)` with a hole after the comma: the end is before the hole too.
    let hole = shown(NodeKind::Hole(HoleKind::MissingOperand), 6..6);
    let conditions = vec![x(items(0, 4..5)), hole];
    let boxes = set(
        &shown(NodeKind::ConditionList(conditions), 0..7),
        Font::default(),
    );
    let found = [0, 6, 7].map(|index| caret(&boxes, index));
    let before = [0, 1088, 0, 2088];
    assert_eq!(found, [[0, 0, 0, 1000], before, before].map(Some));
}

#[test]
fn a_script_is_not_entered_from_before_its_base() {
    // The exponent of `x^(2^2)` starts at 2 with its bracket and its base at 3.
    // Both cursors are the same, and above them is nothing that they enter.
    let is_it = |formula: &&Formula| formula.name == "twice-raised";
    let raised = FORMULAS.iter().find(is_it).unwrap();
    let boxes = set(&(raised.tree)(), Font::default());
    assert_eq!(lefts(&boxes, 0, 7)[2..5], [570, 570, 976].map(Some));
    for index in [2, 3] {
        assert_eq!(moves(&boxes, (0, index)), [None, Some((0, 1))]);
    }
    assert_eq!(moves(&boxes, (0, 4)), [Some((0, 5)), Some((0, 7))]);
}

#[test]
fn every_block_of_a_golden_has_a_cursor_at_both_ends() {
    for Formula { name, line, tree } in &FORMULAS {
        let root = tree();
        let boxes = set(&root, Font::default());
        let mut ends = BTreeMap::new();
        for node in nodes_of(&root) {
            if let Origin::Fragment(items) = node.origin() {
                let own = (items.start(), items.end());
                let (start, end) = ends.entry(items.block()).or_insert(own);
                *start = own.0.min(*start);
                *end = own.1.max(*end);
            }
        }
        assert!(!ends.is_empty(), "{name}");
        for (block, (start, end)) in ends {
            for index in [start, end] {
                let caret = boxes.caret(at(block, index));
                assert!(caret.is_some(), "{name}: {index} of {line}");
            }
        }
    }
}

fn made(kind: NodeKind, origin: Origin) -> Node {
    Node::new(kind, origin).unwrap()
}

/// The node of `kind` that shows the items `range` of the block 0, which can
/// be a line of text.
fn shown(kind: NodeKind, range: core::ops::Range<usize>) -> Node {
    made(kind, items(0, range))
}

fn template(id: u64) -> Origin {
    Origin::Template(NodeId::new(id))
}

fn one(origin: Origin) -> Node {
    made(NodeKind::Number("1".into()), origin)
}

fn x(origin: Origin) -> Node {
    made(NodeKind::Identifier("x".into()), origin)
}

fn plus(range: core::ops::Range<usize>) -> Node {
    shown(NodeKind::Operator(Operator::infix(Symbol::Plus)), range)
}

/// `1/x` as the template `id`, with the two blocks after it.
fn half_x(id: u64) -> Node {
    let kind = NodeKind::Fraction {
        numerator: one(items(id + 1, 0..1)),
        denominator: x(items(id + 2, 0..1)),
    };
    made(kind, template(id))
}

/// `nodes` between bars or brackets that have no source.
fn between([left, right]: [Operator; 2], nodes: Vec<Node>) -> NodeKind {
    let side = |sign| made(NodeKind::Operator(sign), Origin::Frame);
    let inside = nodes.into_iter();
    NodeKind::Row(
        [side(left)]
            .into_iter()
            .chain(inside)
            .chain([side(right)])
            .collect(),
    )
}

fn brackets() -> [Operator; 2] {
    [
        Operator::opening(Symbol::LeftBracket),
        Operator::closing(Symbol::RightBracket),
    ]
}

fn bars() -> [Operator; 2] {
    [
        Operator::opening(Symbol::Bar),
        Operator::closing(Symbol::Bar),
    ]
}

/// `1/2+x`, read from a line of text.
fn half_plus_x() -> Node {
    let nodes = vec![half_text(), plus(3..4), x(items(0, 4..5))];
    shown(NodeKind::Row(nodes), 0..5)
}

/// `1/2`, read from a line of text.
fn half_text() -> Node {
    let half = NodeKind::Fraction {
        numerator: one(items(0, 0..1)),
        denominator: shown(NodeKind::Number("2".into()), 2..3),
    };
    shown(half, 0..3)
}

#[test]
fn a_line_of_text_has_no_cursor_between_characters_that_are_not_drawn() {
    // `sqrt(1)`: the first five characters and the last one are the sign.
    let kind = NodeKind::SquareRoot(one(items(0, 5..6)));
    let boxes = set(&shown(kind, 0..7), Font::default());
    let ends = [500, 1060, 1116].map(Some);
    let expected = [&[Some(0), None, None, None, None][..], &ends].concat();
    assert_eq!(lefts(&boxes, 0, 7), expected);
    // `pi` is one glyph of 580, whose middle is between the two characters.
    let pi = set(
        &shown(NodeKind::Identifier("pi".into()), 0..2),
        Font::default(),
    );
    assert_eq!(lefts(&pi, 0, 2), [0, 290, 580].map(Some));
    // Of an ellipsis for seven characters each has a seventh of the 900,
    // rounded down.
    let dots = NodeKind::Ellipsis(Ellipsis::new(1, Elided::Terms));
    let dots = set(&shown(dots, 0..7), Font::default());
    let expected = [0, 128, 257, 385, 514, 642, 771, 900].map(Some);
    assert_eq!(lefts(&dots, 0, 7), expected);
    // The `/` is between a cursor in the numerator and one in the denominator.
    let boxes = set(&half_plus_x(), Font::default());
    let expected = [0, 680, 120, 911, 1733, 2384].map(Some);
    assert_eq!(lefts(&boxes, 0, 5), expected);
    let height = |index| edges(boxes.caret(at(NodeId::new(0), index)).unwrap())[1];
    assert_eq!([0, 1, 2, 3].map(height), [704, 0, 1408, 704]);
    // At the end of `1/` the cursor stands at the hole and not behind the
    // fraction.
    let half = NodeKind::Fraction {
        numerator: one(items(0, 0..1)),
        denominator: shown(NodeKind::Hole(HoleKind::MissingOperand), 2..2),
    };
    let boxes = set(&shown(half, 0..2), Font::default());
    assert_eq!(lefts(&boxes, 0, 2), [0, 705, 120].map(Some));
    // `x^sqrt(2)` ends 45 behind its exponent, and not 56 behind the 2, which
    // the cursor after the root is.
    let exponent = NodeKind::SquareRoot(shown(NodeKind::Number("2".into()), 7..8));
    let power = NodeKind::Superscript {
        base: x(items(0, 0..1)),
        exponent: shown(exponent, 2..9),
    };
    let boxes = set(&shown(power, 0..9), Font::default());
    let ends = [Some(920), Some(1326), Some(1371)];
    let expected = [&[0, 540, 570].map(Some)[..], &[None; 4], &ends].concat();
    assert_eq!(lefts(&boxes, 0, 9), expected);
    // In `x²` the place before the exponent is on the line of the x.
    let square = NodeKind::Superscript {
        base: x(items(0, 0..1)),
        exponent: shown(NodeKind::Number("2".into()), 1..2),
    };
    let boxes = set(&shown(square, 0..2), Font::default());
    assert_eq!(lefts(&boxes, 0, 2), [0, 540, 1021].map(Some));
}

#[test]
fn a_cursor_beside_a_hole_is_on_the_line_of_the_hole() {
    let two = |range| shown(NodeKind::Number("2".into()), range);
    let hole = |index| shown(NodeKind::Hole(HoleKind::MissingOperand), index..index);
    let quotient = |numerator, denominator, range| {
        let kind = NodeKind::Fraction {
            numerator,
            denominator,
        };
        shown(kind, range)
    };
    let tops = |boxes: &MathBoxes, count| {
        let top = |index| edges(boxes.caret(at(NodeId::new(0), index)).unwrap())[1];
        (0..=count).map(top).collect::<Vec<_>>()
    };
    // At the start of `/2` it is in the numerator, although the fraction
    // starts there as well.
    let boxes = set(&quotient(hole(0), two(1..2), 0..2), Font::default());
    assert_eq!(lefts(&boxes, 0, 2), [120, 145, 851].map(Some));
    assert_eq!(tops(&boxes, 2), [0, 1408, 704]);
    let expected = [
        [None, Some((0, 1))],
        [Some((0, 0)), None],
        [Some((0, 0)), Some((0, 1))],
    ];
    assert_eq!([0, 1, 2].map(|index| moves(&boxes, (0, index))), expected);
    // So it is in `1+/2`, where the sign ends there.
    let half = quotient(hole(2), two(3..4), 2..4);
    let nodes = vec![one(items(0, 0..1)), plus(1..2), half];
    let boxes = set(&shown(NodeKind::Row(nodes), 0..4), Font::default());
    assert_eq!(lefts(&boxes, 0, 4), [0, 671, 1724, 1749, 2455].map(Some));
    assert_eq!(tops(&boxes, 4), [704, 704, 0, 1408, 704]);
    assert_eq!(moves(&boxes, (0, 2)), [None, Some((0, 3))]);
    // Nor is it beside a fraction that ends there: down goes to the denominator
    // below the hole, however close to `x` that of the first one is.
    let first = quotient(one(items(0, 0..1)), one(items(0, 2..3)), 0..3);
    let second = quotient(hole(3), two(4..5), 3..5);
    let row = NodeKind::Row(vec![first, second]);
    let boxes = set(&shown(row, 0..5), Font::default());
    let expected = [0, 680, 120, 920, 945, 1651].map(Some);
    assert_eq!(lefts(&boxes, 0, 5), expected);
    assert_eq!(tops(&boxes, 5), [704, 0, 1408, 0, 1408, 704]);
    let block = NodeId::new(0);
    let down = boxes.vertical(at(block, 3), Fx::ZERO, false);
    assert_eq!(down, Some(at(block, 4)));
    // In the denominator of `1/^2` it is not beside the exponent.
    let power = NodeKind::Superscript {
        base: quotient(one(items(0, 0..1)), hole(2), 0..2),
        exponent: two(3..4),
    };
    let boxes = set(&shown(power, 0..4), Font::default());
    assert_eq!(lefts(&boxes, 0, 4), [0, 705, 120, 851, 1302].map(Some));
    assert_eq!(tops(&boxes, 4), [991, 287, 1695, 0, 991]);
    assert_eq!(moves(&boxes, (0, 2)), [Some((0, 1)), None]);
}

#[test]
fn a_left_brace_without_a_table_is_a_sign_like_any_other() {
    let brace = NodeKind::Operator(Operator::opening(Symbol::LeftBrace));
    let row = shown(NodeKind::Row(vec![shown(brace, 0..1)]), 0..1);
    let boxes = set(&row, Font::default());
    assert_eq!(lefts(&boxes, 0, 1), [0, 340].map(Some));
    assert_eq!(moves(&boxes, (0, 1)), [None; 2]);
}

#[test]
fn a_node_without_a_source_does_not_hide_where_the_others_are() {
    let lefts_of = |root: &Node, count| lefts(&set(root, Font::default()), 0, count);
    // The fraction is the item after those in the row, and after the base of
    // a superscript whose exponent has no source.
    let row = made(
        NodeKind::Row(vec![x(items(0, 0..1)), plus(1..2)]),
        Origin::Frame,
    );
    let sum = shown(NodeKind::Row(vec![row, half_x(1)]), 0..3);
    assert_eq!(lefts_of(&sum, 3), [0, 666, 1503, 2424].map(Some));
    let two = || made(NodeKind::Number("2".into()), Origin::Frame);
    let square = NodeKind::Superscript {
        base: x(items(0, 0..1)),
        exponent: two(),
    };
    let square = made(square, Origin::Frame);
    let product = shown(NodeKind::Row(vec![square, half_x(1)]), 0..2);
    assert_eq!(lefts_of(&product, 2), [0, 780, 1831].map(Some));
    // A hole without a source is no place, nor is a text of no items.
    let hole = made(NodeKind::Hole(HoleKind::MissingOperator), Origin::Frame);
    let nodes = vec![one(items(0, 0..1)), hole, x(items(0, 1..2))];
    let holed = shown(NodeKind::Row(nodes), 0..2);
    assert_eq!(lefts_of(&holed, 2), [0, 696, 1372].map(Some));
    let empty = shown(NodeKind::Text(String::new()), 1..1);
    let nodes = vec![x(items(0, 0..1)), empty, plus(1..2), one(items(0, 2..3))];
    let sum = shown(NodeKind::Row(nodes), 0..3);
    assert_eq!(lefts_of(&sum, 3), [0, 666, 1503, 2174].map(Some));
    // Brackets that are only added are selected with what is around them.
    let bracketed = made(between(brackets(), vec![x(items(0, 2..3))]), Origin::Frame);
    let nodes = vec![one(items(0, 0..1)), plus(1..2), bracketed];
    let boxes = set(&shown(NodeKind::Row(nodes), 0..3), Font::default());
    assert_eq!(lefts(&boxes, 0, 3), [0, 671, 1663, 2854].map(Some));
    let last = Fragment::new(NodeId::new(0), 2..3).unwrap();
    let selected: Vec<_> = boxes.selection(last).into_iter().map(edges).collect();
    assert_eq!(selected, [[1663, 0, 2854, 1000]]);
    // An error mark changes neither the places nor the line.
    let inside = shown(NodeKind::Row(vec![plus(1..2), x(items(0, 2..3))]), 1..3);
    let marked = made(NodeKind::ErrorMark(inside), Origin::Frame);
    let nodes = vec![one(items(0, 0..1)), marked];
    let boxes = set(&shown(NodeKind::Row(nodes), 0..3), Font::default());
    assert_eq!(lefts(&boxes, 0, 3), [0, 671, 1493, 2144].map(Some));
    let first = Fragment::new(NodeId::new(0), 0..2).unwrap();
    let selected: Vec<_> = boxes.selection(first).into_iter().map(edges).collect();
    assert_eq!(selected, [[0, 0, 1493, 1000]]);
}

#[test]
fn a_template_that_no_block_shows_has_no_place() {
    // Between the bars stands a template instead of the row of a block.
    let bare = made(between(bars(), vec![half_x(3)]), template(1));
    let boxes = set(&shown(NodeKind::Row(vec![bare]), 0..1), Font::default());
    assert_eq!(lefts(&boxes, 0, 1), [0, 1330].map(Some));
    assert_eq!(
        [0, 1].map(|index| moves(&boxes, (0, index))),
        [[None; 2]; 2]
    );
    assert_eq!(moves(&boxes, (4, 0)), [None, Some((5, 0))]);
    // Here it follows the only node of the block 2.
    let nodes = vec![x(items(2, 0..1)), half_x(3)];
    let beside = made(between(bars(), nodes), template(1));
    let boxes = set(&shown(NodeKind::Row(vec![beside]), 0..1), Font::default());
    assert_eq!(lefts(&boxes, 2, 2), [Some(260), Some(800), None]);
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
    // `1+sqrt(1)` without the 1 and the last bracket: the rest of the root is
    // drawn, but not by a node of its own.
    let nodes = vec![
        one(items(0, 0..1)),
        plus(1..2),
        shown(NodeKind::SquareRoot(one(items(0, 7..8))), 2..9),
    ];
    let boxes = set(&shown(NodeKind::Row(nodes), 0..9), Font::default());
    assert_eq!(select(&boxes, 0, 0..4), [[0, 241, 1382, 1241]]);
    // The rectangle is as high as the highest of the nodes, wherever it is.
    let half = binary(Binary::Divide, &Expr::One, &Expr::X);
    let sign = || Expr::Sign(Symbol::Plus);
    let sum = Expr::Line(vec![Expr::X, sign(), half, sign(), Expr::X]);
    let sum = case(&sum).boxes;
    assert_eq!(select(&sum, 0, 0..3), [[0, 50, 2535, 2158]]);
    assert_eq!(select(&sum, 0, 2..4), [[1503, 50, 3357, 2158]]);
    // From inside the 37 to inside the ln.
    let plus = Expr::Sign(Symbol::Plus);
    let tokens = Expr::Line(vec![Expr::Token("37"), plus, Expr::Token("ln")]);
    let tokens = case(&tokens).boxes;
    assert_eq!(select(&tokens, 0, 1..4), [[560, 0, 2684, 1000]]);
    // The 7 of `37+1/x` is as high as the number and not as the row.
    let sign = Expr::Sign(Symbol::Plus);
    let half = binary(Binary::Divide, &Expr::One, &Expr::X);
    let sum = case(&Expr::Line(vec![Expr::Token("37"), sign, half])).boxes;
    assert_eq!(select(&sum, 0, 1..2), [[560, 704, 1231, 1704]]);
    // The superscript of x¹ without the x: its box, as high as the line.
    let power = case(&binary(Binary::Power, &Expr::X, &Expr::One)).boxes;
    assert_eq!(select(&power, 0, 1..2), [[540, 28, 1021, 1159]]);
    assert_eq!(select(&power, 0, 0..1), [[0, 159, 540, 1159]]);
    // Both scripts of an x without it.
    let boxes = set(&x_with(Some(2), Some(3)), Font::default());
    assert_eq!(select(&boxes, 0, 1..2), [[540, 28, 1021, 1293]]);
}

/// The x with the 1 of the block `below` as its subscript and that of the
/// block `above` as its superscript, a template in the block 0.
fn x_with(below: Option<u64>, above: Option<u64>) -> Node {
    let (base, one) = (x(items(0, 0..1)), |block| one(items(block, 0..1)));
    let kind = match (below, above) {
        (Some(below), Some(above)) => NodeKind::SubSuperscript {
            base,
            subscript: one(below),
            exponent: one(above),
        },
        (Some(below), None) => NodeKind::Subscript {
            base,
            subscript: one(below),
        },
        (_, above) => NodeKind::Superscript {
            base,
            exponent: above.map_or_else(|| x(Origin::Frame), one),
        },
    };
    shown(NodeKind::Row(vec![made(kind, template(1))]), 0..2)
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
    // So is a subscript, and with both the one goes to the other first.
    let below = set(&x_with(Some(2), None), Font::default());
    assert_eq!(lefts(&below, 0, 2), [0, 540, 991].map(Some));
    assert_eq!(moves(&below, (0, 1)), [None, Some((2, 0))]);
    assert_eq!(moves(&below, (0, 2)), [None, Some((2, 1))]);
    assert_eq!(moves(&below, (2, 1)), [Some((0, 2)), None]);
    let both = set(&x_with(Some(2), Some(3)), Font::default());
    assert_eq!(moves(&both, (0, 1)), [Some((3, 0)), Some((2, 0))]);
    assert_eq!(moves(&both, (0, 2)), [Some((3, 1)), Some((2, 1))]);
    assert_eq!(moves(&both, (2, 0)), [Some((3, 0)), None]);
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
    // Of several rows the closest one is next. A table is entered from its own
    // sides and not from before the x that it follows or after the other one.
    let cells = [2, 3, 4].map(|block| one(items(block, 0..1)));
    let column = Table::new(1, cells.to_vec()).unwrap();
    let column = made(NodeKind::Table(column), template(1));
    let nodes = vec![x(items(0, 0..1)), column, x(items(0, 2..3))];
    let table = set(&shown(NodeKind::Row(nodes), 0..3), Font::default());
    assert_eq!(
        [0, 3].map(|index| moves(&table, (0, index))),
        [[None; 2]; 2]
    );
    assert_eq!(moves(&table, (0, 1)), [Some((2, 0)), Some((3, 0))]);
    assert_eq!(moves(&table, (4, 0)), [Some((3, 0)), None]);
    assert_eq!(moves(&table, (3, 0)), [Some((2, 0)), Some((4, 0))]);
    assert_eq!(moves(&table, (2, 0)), [None, Some((3, 0))]);
    // The closest row counts also where a farther one ends closer to `x`.
    let long = made(NodeKind::Number("123".into()), items(4, 0..3));
    let cells = vec![one(items(2, 0..1)), one(items(3, 0..1)), long];
    let column = made(NodeKind::Table(Table::new(1, cells).unwrap()), template(1));
    let nodes = vec![x(items(0, 0..1)), column, x(items(0, 2..3))];
    let table = set(&shown(NodeKind::Row(nodes), 0..3), Font::default());
    assert_eq!(lefts(&table, 0, 3), [0, 555, 2306, 2790].map(Some));
    assert_eq!(moves(&table, (0, 2)), [Some((2, 1)), Some((3, 1))]);
}

#[test]
fn a_place_at_the_end_of_several_nodes_is_beside_the_outermost() {
    // The last condition ends where the list does, which has no cursor of its
    // own, so the cursor is beside the fraction.
    let last = NodeKind::Fraction {
        numerator: one(items(0, 1..2)),
        denominator: shown(NodeKind::Number("2".into()), 2..3),
    };
    let conditions = vec![x(items(0, 0..1)), shown(last, 1..3)];
    let list = set(
        &shown(NodeKind::ConditionList(conditions), 0..3),
        Font::default(),
    );
    assert_eq!(moves(&list, (0, 3)), [Some((0, 2)), None]);
    // So does a base with its superscript, which has no place here.
    let square = NodeKind::Superscript {
        base: half_text(),
        exponent: made(NodeKind::Number("2".into()), Origin::Frame),
    };
    let square = set(&shown(square, 0..3), Font::default());
    assert_eq!(lefts(&square, 0, 3), [0, 680, 120, 1251].map(Some));
    assert_eq!(moves(&square, (0, 3)), [None; 2]);
    // Brackets that are only added belong to the base that they are around.
    let half = binary(Binary::Divide, &Expr::One, &Expr::X);
    let power = binary(Binary::Power, &half, &Expr::X);
    let sum = case(&binary(Binary::Plus, &Expr::One, &power)).boxes;
    let expected = [0, 671, 1493, 3294, 3752].map(Some);
    assert_eq!(lefts(&sum, 0, 4), expected);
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
    // The numerator of (1/1)^1 has the closer baseline, but the exponent
    // starts right at the cursor between them.
    let ones = binary(Binary::Divide, &Expr::One, &Expr::One);
    let power = case(&binary(Binary::Power, &ones, &Expr::One)).boxes;
    assert_eq!(moves(&power, (0, 1)), [Some((5, 0)), Some((3, 1))]);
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
    // The closest one is the one with the shortest line to the point, and of
    // two on whose height it is, the one with the closer middle.
    let closest = [(250, 1200), (900, 1900), (0, 700), (100, 900)];
    let expected = [(2, 0), (0, 1), (0, 0), (2, 0)];
    assert_eq!(closest.map(|(x, y)| hit(&half, x, y)), expected);
    // Between two characters of a token it is as anywhere.
    let digits = case(&Expr::Token("123")).boxes;
    let found = [280, 281, 840, 841].map(|x| hit(&digits, x, 500).1);
    assert_eq!(found, [0, 1, 1, 2]);
    // Two typed spaces take nothing: the cursors stand on each other, and the
    // first one is found.
    let spaces = case(&Expr::Line(vec![Expr::One, Expr::Spaces(2)])).boxes;
    assert_eq!(hit(&spaces, 1000, 0), (0, 1));
    // The three places between four of them are at 671, the next at 726.
    let sign = Expr::Sign(Symbol::Plus);
    let spaces = vec![Expr::One, Expr::Spaces(4), sign, Expr::X];
    let spaces = case(&Expr::Line(spaces)).boxes;
    let found = [660, 672, 698, 699].map(|x| hit(&spaces, x, 0).1);
    assert_eq!(found, [2, 2, 2, 5]);
    // A formula without a source has no position.
    let boxes = set(&one(Origin::Frame), Font::default());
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
        let refused = layout(&deeper, sizes, &mut font, None).err();
        assert_eq!(refused, Some(TooLarge::Depth));
    }
}

fn square(base: Expr) -> Expr {
    binary(Binary::Power, &base, &Expr::X)
}
