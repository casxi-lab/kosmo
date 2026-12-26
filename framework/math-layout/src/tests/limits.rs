//! The limits on a tree, and lengths that are cut.

use kosmo_math_model::presentation::{Elided, Ellipsis};
use kosmo_math_model::{Fragment, HoleKind, NodeId, Position};
use kosmo_types::{Point, Rect, Size};

use super::*;
use crate::{Corner, MAX_DEPTH, MAX_GLYPHS, MAX_NODES, MathConstant, MathGlyph, Part, Variant};

fn try_to_set(root: Node) -> Result<MathBoxes, TooLarge> {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1000), &font);
    lay_out(root, sizes, &mut font)
}

/// Why `root` is not laid out, if it is not.
fn refusal(root: Node) -> Option<TooLarge> {
    try_to_set(root).err()
}

#[test]
fn a_tree_has_at_most_8192_nodes() {
    // The row is a node too.
    let ones = |count| row(vec![number("1"); count]);
    assert_eq!(MAX_NODES, 8192);
    assert_eq!(refusal(ones(8191)), None);
    assert_eq!(refusal(ones(8192)), Some(TooLarge::Nodes));
}

#[test]
fn a_formula_has_at_most_65536_glyphs() {
    assert_eq!(MAX_GLYPHS, 65_536);
    assert_eq!(refusal(text(&"a".repeat(65_536))), None);
    assert_eq!(refusal(text(&"a".repeat(65_537))), Some(TooLarge::Glyphs));
    // The glyphs of all nodes count, and spaces are none.
    let half = "1".repeat(32_768);
    let line = |last: &str| row(vec![number(&half), text("a "), number(last)]);
    assert_eq!(refusal(line(&half[2..])), None);
    assert_eq!(refusal(line(&half[1..])), None);
    assert_eq!(refusal(line(&half)), Some(TooLarge::Glyphs));
    // The line of a fraction is no glyph.
    let digits = number(&"1".repeat(65_535));
    assert_eq!(refusal(fraction(digits, number("2"))), None);
    // Each part of an assembled sign is one: four for each of the brackets
    // around a fraction of two digits.
    let beside = |count| {
        let half = fraction(number("1"), number("2"));
        row(vec![text(&"a".repeat(count)), brackets(vec![half])])
    };
    assert_eq!(refusal(beside(65_526)), None);
    assert_eq!(refusal(beside(65_527)), Some(TooLarge::Glyphs));
}

/// `inside` in brackets that have a source, unlike those that are only added.
fn typed_brackets(inside: Node) -> Node {
    let typed = |sign, at| {
        let items = Fragment::new(NodeId::new(0), at..at + 1).unwrap();
        Node::new(NodeKind::Operator(sign), Origin::Fragment(items)).unwrap()
    };
    row(vec![
        typed(Operator::opening(Symbol::LeftBracket), 0),
        inside,
        typed(Operator::closing(Symbol::RightBracket), 1),
    ])
}

/// `inner` below `levels` levels that `wrap` puts around it.
fn nested(levels: usize, inner: Node, wrap: fn(Node) -> Node) -> Node {
    (0..levels).fold(inner, |node, _| wrap(node))
}

#[test]
fn a_formula_nests_at_most_64_deep() {
    let one = || number("1");
    let wraps: [fn(Node) -> Node; 14] = [
        |node| fraction(node, number("1")),
        |node| fraction(number("1"), node),
        |node| power(number("1"), node),
        |node| indexed(number("1"), node),
        |node| both(number("1"), node, number("1")),
        |node| both(number("1"), number("1"), node),
        // The nodes of a row are as deep as the row.
        |node| fraction(row(vec![number("1"), node]), number("1")),
        root,
        |node| root_of(node, number("1")),
        |node| root_of(number("1"), node),
        typed_brackets,
        |node| bars(vec![node]),
        // A piecewise value counts for its cells, also with marks inside.
        |node| cases(vec![node, text("a")]),
        |node| {
            let brace = sign(Operator::opening(Symbol::LeftBrace));
            row(vec![mark(brace), mark(table(1, vec![number("1"), node]))])
        },
    ];
    assert_eq!(MAX_DEPTH, 64);
    for wrap in wraps {
        assert_eq!(refusal(nested(64, one(), wrap)), None);
        assert_eq!(refusal(nested(65, one(), wrap)), Some(TooLarge::Depth));
    }
    // The base of a script is not deeper than the script, nor is a node of a
    // row deeper than the row, also between brackets without a source.
    let level: [fn(Node) -> Node; 8] = [
        |node| power(node, number("1")),
        |node| indexed(node, number("1")),
        |node| both(node, number("1"), number("1")),
        |node| row(vec![node]),
        |node| brackets(vec![node]),
        // Nor is what kosmo adds a level, nor a table by itself.
        mark,
        |inside| node(NodeKind::ConditionList(vec![inside])),
        |node| table(1, vec![node]),
    ];
    for wrap in level {
        assert_eq!(refusal(nested(200, one(), wrap)), None);
    }
}

#[test]
fn a_prefix_sign_is_a_level_for_its_operand() {
    let minus = || sign(Operator::prefix(Symbol::Minus));
    let not = || sign(Operator::prefix(Symbol::Not));
    let signs = |count: usize| vec![minus(); count];
    let with = |mut nodes: Vec<Node>, more: Vec<Node>| {
        nodes.extend(more);
        row(nodes)
    };
    assert_eq!(refusal(with(signs(64), vec![number("1")])), None);
    let deep = with(signs(65), vec![number("1")]);
    assert_eq!(refusal(deep), Some(TooLarge::Depth));
    let mixed = with(signs(64), vec![not(), number("1")]);
    assert_eq!(refusal(mixed), Some(TooLarge::Depth));
    // The last sign is no deeper than the operand of the one before it.
    assert_eq!(refusal(row(signs(65))), None);
    // What the operand holds is deeper still, and so is a function with its
    // brackets. The operand of a row in the row is the same.
    let half = || fraction(number("1"), number("2"));
    assert_eq!(refusal(with(signs(63), vec![half()])), None);
    assert_eq!(
        refusal(with(signs(64), vec![half()])),
        Some(TooLarge::Depth)
    );
    let call = || vec![name("f"), infix(Symbol::Application), half()];
    assert_eq!(refusal(with(signs(63), call())), None);
    assert_eq!(refusal(with(signs(64), call())), Some(TooLarge::Depth));
    let inner = with(signs(1), vec![number("1")]);
    let folded = with(signs(64), vec![inner]);
    assert_eq!(refusal(folded), Some(TooLarge::Depth));
    // Brackets with a source are a level of their own.
    let inner = || vec![typed_brackets(number("1"))];
    assert_eq!(refusal(with(signs(63), inner())), None);
    assert_eq!(refusal(with(signs(64), inner())), Some(TooLarge::Depth));
    // The next operand starts again, and so does one after a sign that
    // stands between operands. Other signs before an operand do not count.
    let next = vec![number("1"), infix(Symbol::Plus), half()];
    assert_eq!(refusal(with(signs(64), next)), None);
    let bracket = || sign(Operator::prefix(Symbol::LeftBracket));
    assert_eq!(refusal(with(vec![bracket(); 65], vec![half()])), None);
    let open = vec![bracket(), half()];
    assert_eq!(refusal(with(signs(64), open)), Some(TooLarge::Depth));
}

#[test]
fn the_operand_of_a_prefix_sign_ends_where_the_model_ends_it() {
    let minus = || sign(Operator::prefix(Symbol::Minus));
    let half = || fraction(number("1"), number("2"));
    let after = |signs: usize, more: Vec<Node>| {
        let mut nodes = vec![minus(); signs];
        nodes.extend(more);
        refusal(row(nodes))
    };
    // A missing operator ends it, like one that is there.
    let missing = node(NodeKind::Hole(HoleKind::MissingOperator));
    let factors = vec![number("1"), missing, half()];
    assert_eq!(after(64, factors), None);
    // A missing operand is one all the same.
    let empty = || vec![node(NodeKind::Hole(HoleKind::MissingOperand))];
    assert_eq!(after(64, empty()), None);
    assert_eq!(after(65, empty()), Some(TooLarge::Depth));
    // An exponent that is drawn as it is typed belongs to it.
    let power = || vec![number("2"), infix(Symbol::Caret), half()];
    assert_eq!(after(63, power()), None);
    assert_eq!(after(64, power()), Some(TooLarge::Depth));
    let tower = |count: usize| {
        let mut nodes = vec![minus(), number("2")];
        for _ in 1..count {
            nodes.extend([infix(Symbol::Caret), minus(), number("2")]);
        }
        refusal(row(nodes))
    };
    assert_eq!([tower(64), tower(65)], [None, Some(TooLarge::Depth)]);
    // A pair of brackets with all that is in it is one operand, and a sign
    // between two operands in it ends none outside.
    let pair = |nodes: Vec<Node>| {
        let mut inside = vec![sign(Operator::opening(Symbol::LeftBracket))];
        inside.extend(nodes);
        inside.push(sign(Operator::closing(Symbol::RightBracket)));
        row(inside)
    };
    let sum = || pair(vec![number("1"), infix(Symbol::Plus), half()]);
    assert_eq!(after(63, vec![sum()]), None);
    assert_eq!(after(64, vec![sum()]), Some(TooLarge::Depth));
    // The next one ends the operand that the brackets are.
    let two = vec![sum(), infix(Symbol::Plus), half()];
    assert_eq!(after(63, two), None);
    let next = vec![pair(vec![number("1")]), infix(Symbol::Plus), half()];
    assert_eq!(after(64, next), None);
    // Without brackets a row in a row changes nothing, also where only one
    // of its ends is a bracket or both are of one side.
    let flat = || vec![number("1"), infix(Symbol::Plus), half()];
    let closing = vec![sign(Operator::closing(Symbol::RightBracket))];
    let opening = vec![sign(Operator::opening(Symbol::LeftBracket))];
    for ends in [
        [vec![], vec![]],
        [closing.clone(), vec![]],
        [closing.clone(), closing],
        [opening.clone(), vec![]],
        [opening.clone(), opening],
    ] {
        let [first, last] = ends;
        let line = row([first, flat(), last].concat());
        assert_eq!(after(64, vec![line.clone()]), None, "{line:?}");
    }
    // A brace is one with the table after it, and nothing else is.
    let table = table(1, vec![number("1")]);
    let brace = sign(Operator::opening(Symbol::LeftBrace));
    let bracket = sign(Operator::opening(Symbol::LeftBracket));
    for (first, inside) in [(brace, number("1")), (bracket, table)] {
        let line = row(vec![first, inside, infix(Symbol::Plus), half()]);
        assert_eq!(after(64, vec![line.clone()]), None, "{line:?}");
    }
}

#[test]
fn a_bracket_without_a_partner_is_no_level() {
    let deepest = || nested(64, number("1"), |node| fraction(node, number("1")));
    // With a source, as one that is typed.
    let typed = |sign| {
        let items = Fragment::new(NodeId::new(0), 0..1).unwrap();
        Node::new(NodeKind::Operator(sign), Origin::Fragment(items)).unwrap()
    };
    let open = || typed(Operator::opening(Symbol::LeftBracket));
    let close = || typed(Operator::closing(Symbol::RightBracket));
    // One that stays as high as it is, one that grows, one in a row of its
    // own, and a pair that ends before the fraction.
    let alone = typed(Operator::prefix(Symbol::LeftBracket));
    assert_eq!(refusal(row(vec![alone, deepest()])), None);
    assert_eq!(refusal(row(vec![open(), deepest()])), None);
    let inner = row(vec![open(), number("1")]);
    let sum = vec![inner, infix(Symbol::Plus), deepest()];
    assert_eq!(refusal(row(sum)), None);
    let sum = vec![open(), number("1"), close(), infix(Symbol::Plus), deepest()];
    assert_eq!(refusal(row(sum)), None);
    let pair = row(vec![open(), deepest(), close()]);
    assert_eq!(refusal(pair), Some(TooLarge::Depth));
}

#[test]
fn each_limit_says_what_it_is() {
    let limits = [
        TooLarge::Nodes,
        TooLarge::Glyphs,
        TooLarge::Depth,
        TooLarge::Size,
    ];
    let messages = limits.map(|why| why.to_string());
    assert_eq!(
        messages,
        [
            "the formula has more than 8192 nodes",
            "the formula has more than 65536 glyphs",
            "the formula nests deeper than 64 levels",
            "the formula reaches 2^18 pixels",
        ]
    );
}

/// A font whose every length is `length`, with ink from there on, but for
/// the advance width of its glyphs. Each glyph has a taller one and parts,
/// which touch and do not overlap.
struct Extreme {
    length: i32,
    advance: i32,
}

impl MathMetrics for Extreme {
    fn units_per_em(&self, _font: u8) -> u16 {
        // A font without units counts as one with a single unit.
        0
    }

    fn constant(&self, _constant: MathConstant) -> i32 {
        self.length
    }

    fn x_height(&self) -> i32 {
        self.length
    }

    fn glyph(&self, _c: char, _level: u8) -> MathGlyph {
        MathGlyph {
            font: 0,
            id: 1,
            missing: false,
        }
    }

    fn advance(&self, _glyph: MathGlyph) -> i32 {
        self.advance
    }

    fn italics_correction(&self, _glyph: MathGlyph) -> i32 {
        self.length
    }

    fn kern(&self, _glyph: MathGlyph, _corner: Corner, _height: i32) -> i32 {
        self.length
    }

    fn variants(&self, glyph: MathGlyph, out: &mut Vec<Variant>) {
        out.clear();
        out.push(Variant {
            glyph,
            advance: self.length,
        });
    }

    fn assembly(&self, glyph: MathGlyph, out: &mut Vec<Part>) {
        out.clear();
        out.extend([false, true].map(|extender| Part {
            glyph,
            start: 0,
            end: 0,
            advance: self.length,
            extender,
        }));
    }

    fn min_connector_overlap(&self) -> i32 {
        self.length
    }

    fn ink(&mut self, _glyph: MathGlyph, _size: Fx) -> Rect {
        let at = Fx::from_units(self.length);
        let size = Size::new(Fx::MAX, Fx::MAX).unwrap();
        Rect::new(Point::new(at, at), size)
    }
}

/// The largest coordinate, 2^18 pixels.
const MOST: i64 = 1 << 24;

/// Checks that no number in the text of `boxes` is larger than the largest
/// coordinate.
fn check_numbers(boxes: &MathBoxes) {
    let text = boxes.text();
    for word in text.split_whitespace() {
        if let Ok(number) = word.parse::<i64>() {
            assert!((-MOST..=MOST).contains(&number), "{number} in {text}");
        }
    }
}

#[test]
fn every_coordinate_is_cut_to_the_largest() {
    let formula = || {
        let inner = row(vec![name("a"), infix(Symbol::Plus)]);
        let sum = row(vec![inner, text("a b")]);
        let missing = node(NodeKind::Hole(HoleKind::MissingOperator));
        let quotient = fraction(sum, fraction(number("12"), missing));
        let inside = brackets(vec![root_of(bars(vec![quotient]), name("n"))]);
        let scripts = both(power(inside, name("ab")), name("a"), name("b"));
        let dots = node(NodeKind::Ellipsis(Ellipsis::new(1, Elided::Terms)));
        let marked = mark(row(vec![dots, node(NodeKind::Badge("a".into()))]));
        let conditions = vec![scripts, marked];
        cases(vec![node(NodeKind::ConditionList(conditions)), text("a")])
    };
    let lengths = [i32::MIN, -1, 0, 1, 1 << 20, i32::MAX];
    let mut assembled = 0;
    for (length, advance) in lengths
        .into_iter()
        .flat_map(|length| [(length, length), (length, 1)])
    {
        for size in [Fx::MIN, Fx::ZERO, Fx::from_units(1024), Fx::MAX] {
            let sizes = MathSizes::new([size; 3]);
            let mut font = Extreme { length, advance };
            let boxes = lay_out(formula(), sizes, &mut font).unwrap();
            assembled += assemblies(&boxes).len();
            check_numbers(&boxes);
            let text = boxes.text();
            // Nothing starts to the left of the formula or ends before it
            // starts, and the formula holds the box of every node.
            let whole = i64::from(boxes.size().width().units());
            for index in 0..formula().count() {
                let Place { x, width, .. } = place(&boxes, index);
                assert!(x >= 0 && width >= 0, "{length} {size:?} {text}");
                let end = i64::from(x + width).min(MOST);
                assert!(end <= whole, "{length} {size:?} {text}");
            }
        }
    }
    // Signs that are made of parts are among them.
    assert!(assembled >= 40, "{assembled}");
    // Many columns and many rows add up to more than an i32 holds.
    let digits = |columns| table(columns, vec![number("1"); 200]);
    for (length, columns) in lengths
        .into_iter()
        .flat_map(|length| [(length, 1), (length, 200)])
    {
        let advance = i32::MAX;
        let mut font = Extreme { length, advance };
        let sizes = MathSizes::new([Fx::MAX; 3]);
        check_numbers(&lay_out(digits(columns), sizes, &mut font).unwrap());
    }
    // The sizes are cut as well.
    let sizes = MathSizes::new([Fx::MIN, Fx::ZERO, Fx::MAX]);
    let units = |sizes: MathSizes| [0, 1, 2].map(|level| sizes.at(level).units());
    assert_eq!(units(sizes), [1, 1, 1 << 24]);
    // So are the scripts, 70 and 55 percent of the size after the cut.
    let sizes = MathSizes::scaled(Fx::MAX, &Font::default());
    assert_eq!(units(sizes), [1 << 24, 11_744_051, 9_227_469]);
}

#[test]
fn every_answer_is_cut_to_the_largest() {
    let items = |block, items| Fragment::new(NodeId::new(block), items).unwrap();
    let shown =
        |kind, block, range| Node::new(kind, Origin::Fragment(items(block, range))).unwrap();
    let template = |kind, id| Node::new(kind, Origin::Template(NodeId::new(id))).unwrap();
    let digit = |block| shown(NodeKind::Number("1".into()), block, 0..1);
    let plus = |at| {
        shown(
            NodeKind::Operator(Operator::infix(Symbol::Plus)),
            0,
            at..at + 1,
        )
    };
    // `sqrt(1) +37+1/1`, where the root and the fraction are templates.
    let quotient = NodeKind::Fraction {
        numerator: digit(4),
        denominator: digit(5),
    };
    let nodes = vec![
        template(NodeKind::SquareRoot(digit(2)), 1),
        shown(NodeKind::Text(" ".into()), 0, 1..2),
        plus(2),
        shown(NodeKind::Number("37".into()), 0, 3..5),
        plus(5),
        template(quotient, 3),
    ];
    let formula = shown(NodeKind::Row(nodes), 0, 0..7);
    let lengths = [i32::MIN, -1, 0, 1, 1 << 20, i32::MAX];
    for (length, advance) in lengths
        .into_iter()
        .flat_map(|length| [(length, length), (length, 1), (length, i32::MAX)])
    {
        let mut font = Extreme { length, advance };
        let sizes = MathSizes::new([Fx::MAX; 3]);
        let boxes = lay_out(formula.clone(), sizes, &mut font).unwrap();
        let check = |rect: Rect| {
            let (corner, size) = (rect.origin(), rect.size());
            let starts = [corner.x, corner.y].map(|start| i64::from(start.units()));
            let lengths = [size.width(), size.height()].map(|long| i64::from(long.units()));
            for (start, long) in starts.into_iter().zip(lengths) {
                assert!(
                    (-MOST..=MOST).contains(&start),
                    "{length} {advance} {rect:?}"
                );
                let end = start + long;
                assert!((-MOST..=MOST).contains(&end), "{length} {advance} {rect:?}");
            }
        };
        for (block, count) in [(0, 7), (2, 1), (4, 1), (5, 1)] {
            for index in 0..=count {
                let block = NodeId::new(block);
                check(boxes.caret(Position { block, index }).unwrap());
            }
            for index in 0..count {
                let selected = items(block, index..index + 1);
                let found = boxes.selection(selected);
                assert_eq!(found.len(), 1);
                found.into_iter().for_each(check);
                let of_node = boxes.boxes_of(&Origin::Fragment(selected));
                of_node.into_iter().for_each(check);
            }
        }
        for id in [1, 3] {
            let found = boxes.boxes_of(&Origin::Template(NodeId::new(id)));
            assert_eq!(found.len(), 1);
            found.into_iter().for_each(check);
        }
    }
}

#[test]
fn the_ink_of_a_script_is_where_the_script_is_drawn() {
    // The ink of both digits is 2^18 pixels below their baselines, and the
    // superscript is moved up as far as anything is.
    let most = 1 << 24;
    let mut font = Extreme {
        length: i32::MAX,
        advance: 1,
    };
    let sizes = MathSizes::new([Fx::from_units(1024); 3]);
    let boxes = lay_out(power(number("1"), number("2")), sizes, &mut font).unwrap();
    assert_eq!(place(&boxes, 0).ink, [0, most]);
    assert_eq!(place(&boxes, 2).ink, [-most, most]);
}

#[test]
fn a_row_holds_an_item_that_ends_after_the_last_one() {
    // Two glyphs of 640 each that lean back by 6400, and one more.
    let mut font = Extreme {
        length: -100,
        advance: 10,
    };
    let sizes = MathSizes::new([Fx::from_units(64); 3]);
    let line = row(vec![text("ab"), infix(Symbol::Application), name("c")]);
    let boxes = lay_out(line, sizes, &mut font).unwrap();
    assert_eq!([1, 3].map(|index| place(&boxes, index).x), [0, 0]);
    assert_eq!(place(&boxes, 0).width, 1280);
    // The formula is no narrower than the row, though its last glyph leans
    // back.
    assert_eq!(boxes.size().width(), Fx::from_units(1280));

    // The last one starts before the first one of its own row, which holds
    // both. A fraction does not lean, and it is as wide as its parts and 8 on
    // each side.
    let line = row(vec![text("ab"), infix(Symbol::Application), name("c")]);
    let half = fraction(number("1"), number("2"));
    let boxes = lay_out(row(vec![half, line]), sizes, &mut font).unwrap();
    let across = [1, 4, 5, 7].map(|index| {
        let Place { x, width, .. } = place(&boxes, index);
        (x, width)
    });
    assert_eq!(across, [(0, 656), (0, 1936), (656, 1280), (0, 640)]);
}

#[test]
fn a_length_is_rounded_to_the_nearest_unit_with_ties_up() {
    use crate::sizes::{fx, pixels_up};
    // The examples of `docs/architecture.md`.
    assert_eq!(fx(530, 1024, 1000), 543);
    assert_eq!(fx(1, 500, 1000), 1);
    assert_eq!(fx(-1, 500, 1000), 0);
    assert_eq!(fx(i64::from(i32::MAX), 1 << 24, 1), 1 << 24);
    assert_eq!(fx(i64::from(i32::MIN), 1 << 24, 1), -(1 << 24));
    let pixels = [-65, -64, -63, 0, 1, 64, 65].map(pixels_up);
    assert_eq!(pixels, [-64, -64, 0, 0, 64, 64, 128]);
}

#[test]
fn each_part_of_a_formula_counts_its_bytes() {
    let bytes = |root: &Node| set(root.clone()).bytes();
    // A digit is something to draw, in what the node draws and in the formula,
    // and starts somewhere.
    let digit = 64 + 40 + 4;
    let one = number("1");
    assert_eq!(bytes(&one), 320 + digit);
    assert_eq!(bytes(&number("12")), 320 + 2 * digit);
    // Two numbers in a row are three nodes, and a fraction draws a line as well.
    let two = [one.clone(), number("2")];
    let beside = bytes(&row(two.to_vec()));
    assert_eq!(beside, 3 * 320 + 2 * digit);
    let [above, below] = two;
    assert_eq!(bytes(&fraction(above, below)), beside + 64 + 40);
    // In a number that was typed there are places for a cursor: before it, after
    // it, and one for all of those inside it.
    let typed = |digits: &str| {
        let items = Fragment::new(NodeId::new(0), 0..digits.len()).unwrap();
        Node::new(NodeKind::Number(digits.into()), Origin::Fragment(items)).unwrap()
    };
    assert_eq!(bytes(&typed("1")), bytes(&one) + 2 * 96);
    assert_eq!(bytes(&typed("123")), 320 + 3 * digit + 3 * 96);

    // Of a sum that is broken the lines are counted as well.
    let sum = PresentationTree::new(sum_of_two());
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1000), &font);
    let mut in_width = |width| {
        let set = crate::fit(&[&sum], sizes, Fx::from_units(width), &mut font, &[]).unwrap();
        (set.formulas[0].breaks(), set.formulas[0].bytes())
    };
    let (none, whole) = in_width(1 << 20);
    let (one, broken) = in_width(1_200);
    assert_eq!((none, one, broken), (0, 1, whole + 2 * 64));
}

/// The sum of two numbers.
fn sum_of_two() -> Node {
    row(vec![number("1"), infix(Symbol::Plus), number("2")])
}
