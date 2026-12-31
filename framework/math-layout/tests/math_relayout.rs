//! Laying a formula out again after a change: the boxes are those of a layout
//! without an earlier one, and only what changed is laid out. Every build
//! checks the boxes, and one with the feature `call-probes` the counts too.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a check fails the test that calls it"
)]

#[path = "../src/tests/font.rs"]
mod font;
#[path = "support/formulas.rs"]
#[allow(dead_code, reason = "each test file uses some of the helpers")]
mod formulas;
#[path = "support/trees.rs"]
#[allow(dead_code, reason = "each test file uses some of the helpers")]
mod trees;

use std::thread;

use font::Font;
use formulas::FORMULAS;
#[cfg(feature = "call-probes")]
use kosmo_math_layout::MathWork;
use kosmo_math_layout::{
    MAX_DEPTH, MAX_GLYPHS, MathBoxes, MathConstant, MathDraw, MathSizes, TooLarge, fit, layout,
};
use kosmo_math_model::Origin;
use kosmo_math_model::presentation::{
    Elided, Node, NodeKind, Operator, PresentationTree, Symbol, Table,
};
use kosmo_types::Fx;
use trees::{Binary, Expr, binary, up_to, write};

/// The size of the formulas, at which a design unit of the font is 1/64
/// pixel.
const SIZE: i32 = 1000;

/// The boxes of `root` at the size `size`, after `previous` if there is any.
fn lay_out(root: &Node, size: i32, previous: Option<&MathBoxes>) -> Result<MathBoxes, TooLarge> {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(size), &font);
    let tree = PresentationTree::new(root.clone());
    layout(&tree, sizes, &mut font, previous)
}

fn set(root: &Node) -> MathBoxes {
    lay_out(root, SIZE, None).unwrap()
}

/// The boxes of `root` after those of `previous`, which are the same as
/// without them.
fn set_after(root: &Node, previous: &MathBoxes) -> MathBoxes {
    let boxes = lay_out(root, SIZE, Some(previous)).unwrap();
    let fresh = set(root);
    let line = root.linear_text();
    assert_eq!(boxes.text(), fresh.text(), "{line}");
    assert_eq!(boxes, fresh, "{line}");
    boxes
}

/// Turns the leaf of `expr` with the number `leaf` from 1 to x or from x to 1.
/// Whether there is one, and otherwise `leaf` less the leaves there are.
fn turn(expr: &mut Expr, leaf: &mut usize) -> bool {
    match expr {
        Expr::One | Expr::X if *leaf > 0 => {
            *leaf -= 1;
            false
        }
        Expr::One => {
            *expr = Expr::X;
            true
        }
        Expr::X => {
            *expr = Expr::One;
            true
        }
        Expr::Negate(inside) => turn(inside, leaf),
        Expr::Binary(_, left, right) => turn(left, leaf) || turn(right, leaf),
        _ => false,
    }
}

#[test]
fn a_leaf_that_changes_leaves_the_rest_as_it_is() {
    let formulas = up_to(3);
    assert_eq!(formulas.len(), 2906);
    let part = formulas.len().div_ceil(4);
    let changes: usize = thread::scope(|scope| {
        let parts: Vec<_> = formulas
            .chunks(part)
            .map(|formulas| scope.spawn(move || formulas.iter().map(turn_each).sum::<usize>()))
            .collect();
        parts.into_iter().map(|part| part.join().unwrap()).sum()
    });
    assert_eq!(changes, 10_606);
}

/// Checks the layout after each change of one leaf of `formula`, and tells how
/// many leaves there are.
fn turn_each(formula: &Expr) -> usize {
    let before = write(formula).root;
    let previous = set(&before);
    let mut leaves = 0;
    loop {
        let mut changed = formula.clone();
        if !turn(&mut changed, &mut leaves.clone()) {
            return leaves;
        }
        let after = write(&changed).root;
        let boxes = set_after(&after, &previous);
        #[cfg(feature = "call-probes")]
        check_work(&before, &after, boxes.work());
        #[cfg(not(feature = "call-probes"))]
        drop(boxes);
        leaves += 1;
    }
}

/// Checks that after the change of one leaf from `before` to `after` no more
/// nodes were laid out than the slot has in which the leaf stands, and one for
/// each node around that slot. In fact it is only the leaf and what is around
/// it.
#[cfg(feature = "call-probes")]
fn check_work(before: &Node, after: &Node, work: MathWork) {
    let line = after.linear_text();
    let (old, new) = (nodes_of(before), nodes_of(after));
    let is_changed = |index: &usize| old[*index].0.kind() != new[*index].0.kind();
    // Everything around the leaf differs too, but comes before it.
    let leaf = (0..new.len()).rfind(is_changed).unwrap();
    let around: Vec<usize> = std::iter::successors(Some(leaf), |index| new[*index].1).collect();
    let block = |index: usize| match new[index].0.origin() {
        Origin::Fragment(items) => Some(items.block()),
        _ => None,
    };
    let slot = around
        .iter()
        .rposition(|index| block(*index) == block(leaf))
        .unwrap();
    let bound = new[around[slot]].0.count() + around.len() - 1 - slot;
    assert!(work.laid_out <= bound, "{line}: {work:?}, not {bound}");

    // A row in a row gives way to its nodes, but not one in brackets, whose
    // two signs grow.
    let is_row = |index: usize| matches!(new[index].0.kind(), NodeKind::Row(_));
    let in_brackets = |index: usize| {
        let first = new[index].0.children().next().map(Node::kind);
        matches!(first, Some(NodeKind::Operator(sign)) if sign.is_stretchy())
    };
    let gives_way = |index: usize| {
        let parent = new[index].1;
        is_row(index) && !in_brackets(index) && parent.is_some_and(is_row)
    };
    let units = around.iter().filter(|index| in_brackets(**index)).count();
    let expected = MathWork {
        // Each node once for its partner and once for its place.
        visited: 2 * new.len(),
        laid_out: around.iter().filter(|index| !gives_way(**index)).count(),
        glyphs: 1 + 2 * units,
    };
    assert_eq!(work, expected, "{line}");
}

/// The nodes below `root` and itself in reading order, each with the number of
/// its parent.
#[cfg(feature = "call-probes")]
fn nodes_of(root: &Node) -> Vec<(Node, Option<usize>)> {
    let mut nodes = Vec::new();
    let mut waiting = vec![(root.clone(), None)];
    while let Some((node, parent)) = waiting.pop() {
        let first = waiting.len();
        let index = nodes.len();
        waiting.extend(node.children().map(|child| (child.clone(), Some(index))));
        waiting[first..].reverse();
        nodes.push((node, parent));
    }
    nodes
}

/// Checks the layout of `after` after `before`, of which `laid_out` nodes are
/// new or around what is new, and the way back.
fn check(before: &Node, after: &Node, laid_out: usize) -> MathBoxes {
    let boxes = set_after(after, &set(before));
    set_after(before, &boxes);
    #[cfg(feature = "call-probes")]
    assert_eq!(boxes.work().laid_out, laid_out, "{}", after.linear_text());
    // The counts are not compiled without the feature.
    #[cfg(not(feature = "call-probes"))]
    let _ = laid_out;
    boxes
}

fn half() -> Expr {
    binary(Binary::Divide, &Expr::One, &Expr::X)
}

fn plus() -> Expr {
    Expr::Sign(Symbol::Plus)
}

fn line(parts: Vec<Expr>) -> Node {
    write(&Expr::Line(parts)).root
}

/// A formula with a pair of bars that are assembled from parts.
fn tall() -> Expr {
    let deep = (0..4).fold(half(), |inside, _| {
        binary(Binary::Divide, &inside, &Expr::Token("37"))
    });
    Expr::Absolute(Box::new(deep))
}

#[test]
fn what_is_put_in_or_taken_out_moves_the_rest() {
    let root = || Expr::Root(Box::new(half()));
    let both = || vec![half(), plus(), root()];
    let with = |place: usize, parts: [Expr; 2]| {
        let mut all = both();
        all.splice(place..place, parts);
        line(all)
    };
    let before = line(both());
    // The row and the two new nodes, at the start, in the middle and at the
    // end. All origins after the place are new.
    let first = with(0, [Expr::X, plus()]);
    let middle = with(2, [Expr::X, plus()]);
    let last = with(3, [plus(), Expr::X]);
    for after in [&first, &middle, &last] {
        check(&before, after, 3);
        // The row alone.
        check(after, &before, 1);
    }
    // Another fraction is not taken for the first one. It is new with its two
    // slots.
    let upside_down = binary(Binary::Divide, &Expr::X, &Expr::One);
    check(&before, &with(0, [upside_down, plus()]), 5);
    // An assembled sign is the same in its new place.
    let bars = |parts: Vec<Expr>| line([parts, vec![tall()]].concat());
    let boxes = check(&bars(vec![]), &bars(vec![Expr::X, plus()]), 3);
    let assembled = |draw: &MathDraw| matches!(draw, MathDraw::Assembly { .. });
    assert_eq!(
        boxes.draws().iter().filter(|draw| assembled(draw)).count(),
        2
    );
    // Also after another one that has other parts.
    let two = |second: Expr| {
        line(vec![
            tall(),
            plus(),
            Expr::Absolute(Box::new(second)),
            tall(),
        ])
    };
    check(&two(half()), &two(Expr::X), 3);
}

#[test]
fn one_node_and_a_row_with_it_share_the_node() {
    let one = write(&Expr::One).root;
    let sum = line(vec![Expr::One, plus(), Expr::X]);
    // The row, the sign and the x; and then nothing at all.
    check(&one, &sum, 3);
    check(&sum, &one, 0);
    // In a slot, with the fraction and the row of the block around it.
    let over = |below: Expr| write(&binary(Binary::Divide, &Expr::X, &below)).root;
    let sum = binary(Binary::Plus, &Expr::X, &half());
    check(&over(half()), &over(sum), 5);
    check(&over(Expr::X), &over(Expr::Line(vec![])), 3);
    // A pair of bars is one item, not a row of three.
    let bars = Expr::Absolute(Box::new(half()));
    let inside = |part: Expr| write(&Expr::Root(Box::new(part))).root;
    let sum = binary(Binary::Plus, &bars, &Expr::X);
    check(&inside(bars), &inside(sum), 5);
    // So is a pair of brackets, whose row is the slot when it stands alone.
    let bracket = |sign| formulas::node(NodeKind::Operator(sign), Origin::Frame);
    let row = |nodes| formulas::node(NodeKind::Row(nodes), Origin::Frame);
    let brackets = row(vec![
        bracket(Operator::opening(Symbol::LeftBracket)),
        write(&half()).root,
        bracket(Operator::closing(Symbol::RightBracket)),
    ]);
    let nodes = [plus(), Expr::X].map(|part| write(&part).root);
    let sum = row([vec![brackets.clone()], nodes.to_vec()].concat());
    check(&brackets, &sum, 3);
    check(&sum, &brackets, 0);
    // A row draws the signs in it that grow, so one that is alone after that
    // is new.
    let alone = bracket(Operator::opening(Symbol::LeftBracket));
    let over = |numerator| {
        let kind = NodeKind::Fraction {
            numerator,
            denominator: write(&Expr::X).root,
        };
        formulas::node(kind, Origin::Frame)
    };
    let open = row(vec![alone.clone(), write(&Expr::One).root]);
    check(&over(open), &over(alone), 2);
}

#[test]
fn a_row_in_a_row_does_not_change_what_is_compared() {
    // From both ends as far as they are the same: only the 1 is, since there
    // is one more node at the end. That the x stands in the same row of three
    // does not count.
    let row = |nodes| formulas::node(NodeKind::Row(nodes), Origin::Frame);
    let part = |expr: Expr| write(&expr).root;
    let sum = |sign| {
        let parts = [Expr::One, Expr::Sign(sign), Expr::X];
        row(parts.map(part).to_vec())
    };
    let before = row(vec![sum(Symbol::Plus), part(Expr::Token("37"))]);
    let last = ["ln", "xy"].map(|name| part(Expr::Token(name)));
    let after = row([vec![sum(Symbol::Minus)], last.to_vec()].concat());
    check(&before, &after, 5);
    // The numerator is a row in a row in a row, and each of them stays: only the
    // new leaf, the fraction and the row around it are laid out.
    let plus = |left: &Expr, right: &Expr| binary(Binary::Plus, left, right);
    let sum = plus(&plus(&plus(&Expr::One, &Expr::X), &Expr::X), &Expr::One);
    let over = |below: &Expr| part(binary(Binary::Divide, &sum, below));
    check(&over(&Expr::One), &over(&Expr::X), 3);
}

#[test]
fn a_mark_around_nodes_leaves_them_as_they_are() {
    let [first, sign, second] = [half(), plus(), tall()].map(|part| write(&part).root);
    let row = |nodes| formulas::node(NodeKind::Row(nodes), Origin::Frame);
    let mark = |inside| formulas::node(NodeKind::ErrorMark(inside), Origin::Frame);
    let plain = row(vec![first.clone(), sign.clone(), second.clone()]);
    let last = row(vec![
        first.clone(),
        mark(row(vec![sign.clone(), second.clone()])),
    ]);
    let other = row(vec![mark(row(vec![first, sign])), second]);
    // The row draws the line of the mark.
    check(&plain, &last, 1);
    check(&last, &plain, 1);
    check(&last, &other, 1);
    // The same mark around the same nodes.
    let after = row(vec![last.clone(), write(&Expr::X).root]);
    check(&last, &after, 2);
    // Around all of it: the mark and the row, and then the row again.
    let all = mark(plain.clone());
    check(&plain, &all, 2);
    check(&all, &plain, 1);
    check(&all, &mark(last.clone()), 2);
    check(&mark(last), &mark(row(vec![])), 2);
    let x = write(&Expr::X).root;
    check(&x, &mark(mark(x.clone())), 2);
    check(&mark(mark(x.clone())), &x, 0);
    // The same around a row: the marks and the row.
    let sum = line(vec![Expr::One, plus(), Expr::X]);
    check(&sum, &mark(mark(sum.clone())), 3);
}

#[test]
fn a_node_of_another_kind_is_laid_out_with_all_in_it() {
    // A subscript instead of a superscript, with another size of its script.
    let x = write(&Expr::X).root;
    let with = |kind| formulas::node(kind, Origin::Frame);
    let above = with(NodeKind::Superscript {
        base: x.clone(),
        exponent: x.clone(),
    });
    let below = with(NodeKind::Subscript {
        base: x.clone(),
        subscript: x.clone(),
    });
    check(&above, &below, 3);
    // The same cells in one column and in two, and with a row less.
    let table = |columns, count| {
        let cells = Table::new(columns, vec![x.clone(); count]).unwrap();
        with(NodeKind::Table(cells))
    };
    check(&table(1, 4), &table(2, 4), 5);
    check(&table(2, 4), &table(2, 2), 1);
    check(&table(2, 2), &table(2, 4), 3);
    // Another name, and an ellipsis for another number, which is not drawn.
    check(&x, &write(&Expr::Token("xy")).root, 1);
    let left_out = |count| formulas::ellipsis(count, Elided::Terms, Origin::Frame);
    check(&left_out(37), &left_out(36), 1);
}

#[test]
fn an_earlier_layout_of_another_formula_does_no_harm() {
    let trees: Vec<Node> = FORMULAS.iter().map(|formula| (formula.tree)()).collect();
    let boxes: Vec<MathBoxes> = trees.iter().map(set).collect();
    for tree in &trees {
        for previous in &boxes {
            set_after(tree, previous);
        }
    }
    // After itself nothing of a formula is laid out.
    #[cfg(feature = "call-probes")]
    for (tree, previous) in trees.iter().zip(&boxes) {
        let work = set_after(tree, previous).work();
        assert_eq!(work.laid_out, 0, "{}", tree.linear_text());
    }
    // The last fraction begins like the one of the earlier formula, but goes on
    // where that formula has no more nodes.
    let over = |below: &Expr| binary(Binary::Divide, &Expr::One, below);
    let before = line(vec![Expr::One, plus(), over(&half())]);
    let longer = over(&binary(Binary::Plus, &half(), &Expr::One));
    let after = line(vec![Expr::X, plus(), Expr::One, plus(), longer]);
    check(&before, &after, 13);
}

#[cfg(feature = "call-probes")]
#[test]
fn a_node_is_compared_three_times_at_most() {
    let visited = |before: &Node, after: &Node| set_after(after, &set(before)).work().visited;
    let with = |kind| formulas::node(kind, Origin::Frame);
    // Each of the four nodes gets a place. The 1 is compared once to find out
    // how far the rows are the same, and once as the partner of the other 1.
    let [one, x] = [Expr::One, Expr::X].map(|part| write(&part).root);
    let sum = line(vec![Expr::One, plus(), Expr::X]);
    assert_eq!(visited(&one, &sum), 4 + 2);
    // The row, and twice all that was there: a fraction, a sign and a root.
    let root = || Expr::Root(Box::new(half()));
    let before = line(vec![half(), plus(), root()]);
    let after = line(vec![half(), plus(), Expr::X, plus(), root()]);
    assert_eq!(visited(&before, &after), 12 + 1 + 2 * 9);
    // In rows with as many nodes each is compared once. The mark and the row in
    // it are compared with none, since the old row has none in this place.
    let end = with(NodeKind::Row(vec![write(&plus()).root, x.clone()]));
    let marked = vec![one, with(NodeKind::ErrorMark(end))];
    assert_eq!(visited(&sum, &with(NodeKind::Row(marked))), 6 + 4);
    // These two have the same nodes in reading order, but in each pair of
    // brackets the one has an item more than the other.
    let list = |nodes| with(NodeKind::ConditionList(nodes));
    let around = |nodes: Vec<Node>| {
        let first = with(NodeKind::Operator(Operator::opening(Symbol::LeftBracket)));
        let last = with(NodeKind::Operator(Operator::closing(Symbol::RightBracket)));
        with(NodeKind::Row([vec![first], nodes, vec![last]].concat()))
    };
    let x = || x.clone();
    let (before, after) = (0..10).fold((x(), x()), |(before, after), _| {
        let before = around(vec![before, list(vec![x(), x()])]);
        (before, around(vec![after, list(vec![x()]), x()]))
    });
    let (before, after) = (list(vec![before]), list(vec![after]));
    assert_eq!(before.count(), after.count());
    let (visited, nodes) = (visited(&before, &after), after.count());
    assert!(visited <= 4 * nodes, "{visited} for {nodes} nodes");
}

#[test]
fn in_other_sizes_everything_is_laid_out() {
    let root = line(vec![half(), plus(), tall()]);
    let previous = set(&root);
    let fresh = lay_out(&root, 977, None).unwrap();
    let boxes = lay_out(&root, 977, Some(&previous)).unwrap();
    assert_eq!(boxes, fresh);
    #[cfg(feature = "call-probes")]
    assert_eq!(boxes.work(), fresh.work());
    // In the same ones nothing is.
    let again = set_after(&root, &previous);
    assert_eq!(again, previous);
    #[cfg(feature = "call-probes")]
    {
        let nodes = root.count();
        let work = |visited, laid_out, glyphs| MathWork {
            visited,
            laid_out,
            glyphs,
        };
        // The two bars and the row between them come with the row of the
        // bars. There are 8 digits in five fractions, and 1/x + and the bars.
        assert_eq!(previous.work(), work(nodes, nodes - 3, 15));
        assert_eq!(again.work(), work(2 * nodes, 0, 0));
    }
}

#[test]
fn an_earlier_layout_in_another_width_changes_nothing() {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1024), &font);
    for formula in &FORMULAS {
        let tree = PresentationTree::new((formula.tree)());
        let whole = layout(&tree, sizes, &mut font, None).unwrap();
        let whole = whole.size().width().units();
        let mut set = |width: i32, previous: &[&MathBoxes]| {
            let width = Fx::from_units(width);
            fit(&[&tree], sizes, width, &mut font, previous).unwrap()
        };
        // From a wide window to a narrow one and back.
        let widths = [whole, whole - 64, whole / 2, whole / 4, whole / 2, whole];
        let mut last: Option<MathBoxes> = None;
        for width in widths {
            let previous: Vec<&MathBoxes> = last.iter().collect();
            let after = set(width, &previous);
            assert_eq!(after, set(width, &[]), "{} in {width}", formula.name);
            last = after.formulas.into_iter().next();
        }
        assert_eq!(last, set(whole, &[]).formulas.into_iter().next());
    }
}

/// A layout in another width takes all shapes from the one before, when the
/// sizes are the same.
#[cfg(feature = "call-probes")]
#[test]
fn another_width_lays_nothing_out_again() {
    let sum = |count: usize| {
        let mut parts = vec![Expr::Token("37")];
        for _ in 1..count {
            parts.extend([Expr::Sign(Symbol::Plus), Expr::Token("37")]);
        }
        PresentationTree::new(line(parts))
    };
    let tree = sum(8);
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(SIZE), &font);
    let narrow = Fx::from_units(6000);
    let first = fit(&[&tree], sizes, narrow, &mut font, &[]).unwrap();
    assert!(first.formulas[0].breaks() > 0 && !first.is_smaller);
    let wide = Fx::from_units(9000);
    let after = fit(&[&tree], sizes, wide, &mut font, &[&first.formulas[0]]).unwrap();
    assert!(after.formulas[0].breaks() > 0);
    let work = after.formulas[0].work();
    assert_eq!((work.laid_out, work.glyphs), (0, 0));

    // Of several formulas each has the one in its place.
    let two = [&sum(3), &tree];
    let first = fit(&two, sizes, narrow, &mut font, &[]).unwrap().formulas;
    let previous: Vec<&MathBoxes> = first.iter().collect();
    let after = fit(&two, sizes, wide, &mut font, &previous).unwrap();
    for boxes in &after.formulas {
        assert_eq!((boxes.work().laid_out, boxes.work().glyphs), (0, 0));
    }
}

#[test]
fn boxes_are_equal_only_when_all_is_the_same() {
    let sum = |left: Expr, right: Expr| line(vec![left, plus(), right]);
    let one = set(&sum(Expr::One, Expr::X));
    assert_eq!(one, set(&sum(Expr::One, Expr::X)));
    // Other nodes, other origins and another size.
    assert_ne!(one, set(&sum(Expr::X, Expr::X)));
    let moved = formulas::node(sum(Expr::One, Expr::X).kind().clone(), Origin::Frame);
    assert_eq!(set(&moved).draws(), one.draws());
    assert_ne!(one, set(&moved));
    assert_ne!(one, lay_out(&sum(Expr::One, Expr::X), 999, None).unwrap());
    // Also when nothing of the formula has the other size.
    let in_sizes = |smallest: i32| {
        let sizes = MathSizes::new([SIZE, 700, smallest].map(Fx::from_units));
        let tree = PresentationTree::new(write(&Expr::X).root);
        layout(&tree, sizes, &mut Font::default(), None).unwrap()
    };
    assert_eq!(in_sizes(550), in_sizes(550));
    assert_ne!(in_sizes(550), in_sizes(549));
}

#[test]
fn boxes_in_two_fonts_are_not_equal() {
    let set_in = |root: &Node, mut font: Font| {
        let sizes = MathSizes::scaled(Fx::from_units(SIZE), &font);
        layout(&PresentationTree::new(root.clone()), sizes, &mut font, None).unwrap()
    };
    let with = |constant, value| Font {
        changed: Some((constant, value)),
        ..Font::default()
    };
    // With a thicker fraction line all nodes are where they were.
    let root = write(&half()).root;
    let thicker = with(MathConstant::FractionRuleThickness, 61);
    assert_ne!(set(&root), set_in(&root, thicker));
    // With another space after a script only the width is another one.
    let root = write(&binary(Binary::Power, &Expr::X, &Expr::X)).root;
    let wider = set_in(&root, with(MathConstant::SpaceAfterScript, 60));
    assert_eq!(set(&root).draws(), wider.draws());
    assert_ne!(set(&root), wider);
    // A typed space as the exponent is not drawn, and is higher here. The bars
    // are higher still, so the formula is as high as it was.
    let square = binary(Binary::Power, &Expr::X, &Expr::Spaces(1));
    let root = line(vec![tall(), plus(), square]);
    let higher = set_in(&root, with(MathConstant::SuperscriptShiftUp, 700));
    assert_eq!(set(&root).draws(), higher.draws());
    assert_ne!(set(&root), higher);
    // Here only the place of the space in the text is another one.
    let root = formulas::node(NodeKind::Text("a b".into()), Origin::Frame);
    let uneven = Font {
        uneven: true,
        ..Font::default()
    };
    let uneven = set_in(&root, uneven);
    assert_eq!(set(&root).draws(), uneven.draws());
    assert_ne!(set(&root), uneven);
    // Of these letters the first one does not lean, so only the formula is less
    // wide, and the second one is higher, but not as high as a cursor.
    let root = write(&Expr::X).root;
    let with_x = |values| Font {
        italic_x: Some(values),
        ..Font::default()
    };
    assert_eq!(set(&root), set_in(&root, with_x([540, 0, 500, 30])));
    for (values, width) in [([540, 0, 500, 0], 540), ([540, 0, 510, 30], 570)] {
        let boxes = set_in(&root, with_x(values));
        assert_eq!(set(&root).draws(), boxes.draws());
        assert_eq!(boxes.size().width().units(), width);
        assert_ne!(set(&root), boxes);
    }
    // And a wider one moves nothing where it stands below a longer value.
    let long = Expr::Token("1234567890");
    let root = write(&Expr::Cases(Box::new([long, Expr::One, Expr::X]))).root;
    let boxes = set_in(&root, with_x([550, 0, 500, 30]));
    assert_eq!(set(&root).draws(), boxes.draws());
    assert_eq!(set(&root).size(), boxes.size());
    assert_ne!(set(&root), boxes);
}

#[test]
fn glyphs_from_an_earlier_layout_count_too() {
    let text = |count: usize| formulas::node(NodeKind::Text("x".repeat(count)), Origin::Frame);
    let row = |nodes| formulas::node(NodeKind::Row(nodes), Origin::Frame);
    let some = text(MAX_GLYPHS - 1);
    let previous = set(&some);
    let all = row(vec![some.clone(), text(1)]);
    assert!(lay_out(&all, SIZE, Some(&previous)).unwrap() == set(&all));
    let more = row(vec![some, text(2)]);
    let refused = lay_out(&more, SIZE, Some(&previous)).err();
    assert_eq!(refused, Some(TooLarge::Glyphs));
}

/// Puts something around a formula.
type Wrap = fn(Expr) -> Expr;

#[test]
fn the_deepest_formulas_need_little_stack_again() {
    // Each with the number of levels that it adds.
    let around: [(Wrap, usize); 3] = [
        (|inside| binary(Binary::Divide, &inside, &Expr::X), 1),
        (
            |inside| Expr::Root(Box::new(Expr::Absolute(Box::new(inside)))),
            2,
        ),
        (
            |inside| {
                let cases = Expr::Cases(Box::new([inside, Expr::X, Expr::One]));
                binary(Binary::Power, &cases, &Expr::X)
            },
            1,
        ),
    ];
    for (wrap, levels) in around {
        let nested = |innermost| {
            let formula = (0..MAX_DEPTH / levels).fold(innermost, |inside, _| wrap(inside));
            write(&formula).root
        };
        let (before, after) = (nested(Expr::One), nested(Expr::X));
        let work = move || {
            let previous = set(&before);
            let boxes = set_after(&after, &previous);
            assert_ne!(boxes, previous);
        };
        // An eighth of what a thread has by default.
        let small = thread::Builder::new().stack_size(256 * 1024);
        assert!(small.spawn(work).unwrap().join().is_ok());
    }
}

/// When `fit` steps down to smaller sizes, `Fitted::laid_out` counts the nodes
/// laid out in the discarded first pass as well as the second pass, while
/// `PartialEq` ignores `laid_out` just like `MathBoxes`.
#[cfg(feature = "call-probes")]
#[test]
fn fit_laid_out_includes_discarded_first_pass_and_eq_ignores_it() {
    let long = PresentationTree::new(write(&Expr::Token("12345678901234567890")).root);
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(SIZE), &font);
    let first_only = layout(&long, sizes, &mut font, None).unwrap();
    let second_only = layout(&long, sizes.smaller(), &mut font, None).unwrap();
    // Choose a width strictly narrower than the unbreakable token at normal size.
    let narrow = Fx::from_units((first_only.size().width().units() / 2).max(1));
    let fitted = fit(&[&long], sizes, narrow, &mut font, &[]).unwrap();
    assert!(fitted.is_smaller);
    let expected = (first_only.work().laid_out + second_only.work().laid_out) as u64;
    assert_eq!(fitted.laid_out(), expected);
    assert!(fitted.laid_out() > second_only.work().laid_out as u64);

    // Passing `first_only` as previous reuses the entire first pass (0 nodes
    // laid out in pass 1) and lays out only pass 2, yielding identical boxes
    // with a smaller `laid_out` count; `Fitted::eq` must still consider them equal.
    let reused = fit(&[&long], sizes, narrow, &mut font, &[&first_only]).unwrap();
    assert_eq!(reused, fitted);
    assert_eq!(reused.laid_out(), second_only.work().laid_out as u64);
    assert!(reused.laid_out() < fitted.laid_out());
}
