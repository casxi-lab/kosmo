use super::*;
use crate::NodeId;
use crate::presentation::MAX_LEVELS;
use crate::test_notation;

/// The block of the lines here.
const BLOCK: NodeId = NodeId::new(3);

/// What `make` makes of `text`, which may be longer than a line of input.
fn from_text(text: &str, make: impl Fn(&Items<'_>) -> PresentationTree) -> PresentationTree {
    let items: Vec<Item> = text.chars().map(Item::Char).collect();
    make(&Items::of_characters(BLOCK, &items))
}

fn read(text: &str, start: Start) -> PresentationTree {
    from_text(text, |items| PresentationTree::of_line(items, start))
}

/// The subtree in one line: what a leaf draws or what a node is, the items of
/// its origin, if it has one, and its children in reading order.
fn dump(node: &Node) -> String {
    let what = match node.kind() {
        NodeKind::Number(digits) => digits.clone(),
        NodeKind::Identifier(name) => name.drawn().to_owned(),
        NodeKind::Operator(sign) => sign.drawn().to_owned(),
        NodeKind::Text(text) => format!("{text:?}"),
        NodeKind::Fraction { .. } => "frac".to_owned(),
        NodeKind::SquareRoot(_) => "sqrt".to_owned(),
        NodeKind::NthRoot { .. } => "root".to_owned(),
        NodeKind::Superscript { .. } => "sup".to_owned(),
        other => other.name().to_lowercase(),
    };
    let origin = match node.origin() {
        Origin::Fragment(part) => {
            assert_eq!(part.block(), BLOCK);
            format!(":{}..{}", part.start(), part.end())
        }
        Origin::Template(id) => format!(":template {}", id.get()),
        Origin::Frame => String::new(),
    };
    let children: Vec<String> = node.children().map(dump).collect();
    let children = match children.as_slice() {
        [] => String::new(),
        children => format!("[{}]", children.join(" ")),
    };
    what + &origin + &children
}

/// Reads each line and compares its tree with the one that is written beside
/// it.
fn are_drawn(start: Start, lines: &[(&str, &str)]) {
    for &(line, tree) in lines {
        assert_eq!(dump(read(line, start).root()), tree, "{line}");
    }
}

#[test]
fn a_fraction_is_drawn_for_a_division_only() {
    are_drawn(
        Start::Input,
        &[
            ("1/2", "frac:0..3[1:0..1 2:2..3]"),
            (
                "a*b^(-1)",
                "row:0..8[a:0..1 ⋅:1..2 sup:2..8[b:2..3 row:4..8[−:5..6 1:6..7]]]",
            ),
        ],
    );
}

#[test]
fn a_superscript_is_drawn_for_a_power_only() {
    are_drawn(
        Start::Input,
        &[
            ("x^2", "sup:0..3[x:0..1 2:2..3]"),
            (
                "exp(x)",
                "row:0..6[exp:0..3 row:3..6[(:3..4 x:4..5 ):5..6]]",
            ),
        ],
    );
}

#[test]
fn a_square_root_is_drawn_for_sqrt_only() {
    are_drawn(
        Start::Input,
        &[
            ("sqrt(x)", "sqrt:0..7[x:5..6]"),
            (
                "x^(1/2)",
                "sup:0..7[x:0..1 row:2..7[frac:3..6[1:3..4 2:5..6]]]",
            ),
            (
                "sqrtx(2)",
                "row:0..8[sqrtx:0..5 row:5..8[(:5..6 2:6..7 ):7..8]]",
            ),
        ],
    );
}

#[test]
fn a_root_with_a_degree_is_drawn_for_rootn_only() {
    are_drawn(
        Start::Input,
        &[
            // The degree comes first in reading order.
            ("rootn(x, 3)", "root:0..11[3:9..10 x:6..7]"),
            (
                "root(x, 1)",
                "row:0..10[root:0..4 row:4..10[(:4..5 x:5..6 ,:6..7 1:8..9 ):9..10]]",
            ),
        ],
    );
}

#[test]
fn bars_are_drawn_for_abs_only() {
    are_drawn(
        Start::Input,
        &[
            ("abs(x - 1)", "row:0..10[| x:4..5 −:6..7 1:8..9 |]"),
            (
                "absx(x)",
                "row:0..7[absx:0..4 row:4..7[(:4..5 x:5..6 ):6..7]]",
            ),
        ],
    );
}

#[test]
fn a_table_is_drawn_for_piecewise_only() {
    are_drawn(
        Start::Input,
        &[
            // The value stands before its condition.
            (
                "piecewise(x > 0, x, -x)",
                "row:0..23[{ table[x:17..18 row:10..15[x:10..11 >:12..13 0:14..15] \
                 row:20..22[−:20..21 x:21..22] \"otherwise\"]]",
            ),
            // One in the place of the last value is a table of its own.
            (
                "piecewise(true, 1, piecewise(false, 2, x))",
                "row:0..42[{ table[1:16..17 true:10..14 row:19..41[{ table[2:36..37 \
                 false:29..34 x:39..40 \"otherwise\"]] \"otherwise\"]]",
            ),
            // Without brackets it is a name like any other.
            (
                "piecewise + 1",
                "row:0..13[piecewise:0..9 +:10..11 1:12..13]",
            ),
            (
                "piecewises(x)",
                "row:0..13[piecewises:0..10 row:10..13[(:10..11 x:11..12 ):12..13]]",
            ),
        ],
    );
}

#[test]
fn the_terms_of_a_sum_and_the_factors_of_a_product_stand_in_one_row() {
    are_drawn(
        Start::Input,
        &[
            (
                "a+2*x*y-b",
                "row:0..9[a:0..1 +:1..2 row:2..7[2:2..3 ⋅:3..4 x:4..5 ⋅:5..6 y:6..7] \
                 −:7..8 b:8..9]",
            ),
            // The brackets hold a sum of their own.
            (
                "a-(b+c)",
                "row:0..7[a:0..1 −:1..2 row:2..7[(:2..3 b:3..4 +:4..5 c:5..6 ):6..7]]",
            ),
            (
                "(a+b)+c",
                "row:0..7[row:0..5[(:0..1 a:1..2 +:2..3 b:3..4 ):4..5] +:5..6 c:6..7]",
            ),
            ("-x+1", "row:0..4[row:0..2[−:0..1 x:1..2] +:2..3 1:3..4]"),
            ("--x", "row:0..3[−:0..1 row:1..3[−:1..2 x:2..3]]"),
            // Beside a sign, a minus sign and a function keep a node of their
            // own.
            ("-x*y", "row:0..4[row:0..2[−:0..1 x:1..2] ⋅:2..3 y:3..4]"),
            ("1--x", "row:0..4[1:0..1 −:1..2 row:2..4[−:2..3 x:3..4]]"),
            (
                "f(x)+1",
                "row:0..6[row:0..4[f:0..1 row:1..4[(:1..2 x:2..3 ):3..4]] +:4..5 1:5..6]",
            ),
            (
                "f(x)*2",
                "row:0..6[row:0..4[f:0..1 row:1..4[(:1..2 x:2..3 ):3..4]] ⋅:4..5 2:5..6]",
            ),
            (
                "a*b/c*d",
                "row:0..7[frac:0..5[row:0..3[a:0..1 ⋅:1..2 b:2..3] c:4..5] ⋅:5..6 d:6..7]",
            ),
            (
                "substitute(x, x = 2)",
                "row:0..20[substitute:0..10 row:10..20[(:10..11 x:11..12 ,:12..13 \
                 row:14..19[x:14..15 =:16..17 2:18..19] ):19..20]]",
            ),
        ],
    );
}

#[test]
fn a_fraction_and_a_superscript_drop_one_pair_of_brackets() {
    are_drawn(
        Start::Input,
        &[
            // The origin still includes the brackets.
            (
                "(x + 1)/(-x)",
                "frac:0..12[row:0..7[x:1..2 +:3..4 1:5..6] row:8..12[−:9..10 x:10..11]]",
            ),
            (
                "((x))/(y)",
                "frac:0..9[row:0..5[row:1..4[(:1..2 x:2..3 ):3..4]] row:6..9[y:7..8]]",
            ),
            (
                "x^((y))",
                "sup:0..7[x:0..1 row:2..7[row:3..6[(:3..4 y:4..5 ):5..6]]]",
            ),
            // None are added where the line has none.
            ("1/-x", "frac:0..4[1:0..1 row:2..4[−:2..3 x:3..4]]"),
            // A single node keeps its own items, and the row has the brackets.
            ("(x)/2", "frac:0..5[row:0..3[x:1..2] 2:4..5]"),
            ("2^(x)", "sup:0..5[2:0..1 row:2..5[x:3..4]]"),
            (
                "((x))/2",
                "frac:0..7[row:0..5[row:1..4[(:1..2 x:2..3 ):3..4]] 2:6..7]",
            ),
            // Not around a part of a numerator, a base or a radicand.
            (
                "(a)*(b)/c",
                "frac:0..9[row:0..7[row:0..3[(:0..1 a:1..2 ):2..3] ⋅:3..4 \
                 row:4..7[(:4..5 b:5..6 ):6..7]] c:8..9]",
            ),
            ("(x)^2", "sup:0..5[row:0..3[(:0..1 x:1..2 ):2..3] 2:4..5]"),
            ("sqrt((x))", "sqrt:0..9[row:5..8[(:5..6 x:6..7 ):7..8]]"),
        ],
    );
}

#[test]
fn a_piecewise_base_gets_brackets_that_have_its_origin() {
    are_drawn(
        Start::Input,
        &[
            (
                "piecewise(true, 1, x)^2",
                "sup:0..23[row:0..21[( row[{ table[1:16..17 true:10..14 x:19..20 \
                 \"otherwise\"]] )] 2:22..23]",
            ),
            // Typed brackets need no others, and still hold one row.
            (
                "(piecewise(true, 1, x))^2",
                "sup:0..25[row:0..23[(:0..1 row:1..22[{ table[1:17..18 true:11..15 \
                 x:20..21 \"otherwise\"]] ):22..23] 2:24..25]",
            ),
            ("abs(x)^2", "sup:0..8[row:0..6[| x:4..5 |] 2:7..8]"),
            // A fraction and a superscript have the brackets that are typed.
            (
                "(1/2)^x",
                "sup:0..7[row:0..5[(:0..1 frac:1..4[1:1..2 2:3..4] ):4..5] x:6..7]",
            ),
            (
                "(x^2)^3",
                "sup:0..7[row:0..5[(:0..1 sup:1..4[x:1..2 2:3..4] ):4..5] 3:6..7]",
            ),
        ],
    );
}

#[test]
fn signs_and_constants_change_their_characters_and_nothing_else() {
    are_drawn(
        Start::Input,
        &[(
            "2*x - pi",
            "row:0..8[row:0..3[2:0..1 ⋅:1..2 x:2..3] −:4..5 π:6..8]",
        )],
    );
    for (typed, drawn) in [
        ("==", "="),
        ("!=", "≠"),
        ("<", "<"),
        ("<=", "≤"),
        (">", ">"),
        (">=", "≥"),
    ] {
        let end = 2 + typed.len();
        are_drawn(
            Start::Condition,
            &[(
                &format!("x {typed} 1"),
                &format!(
                    "row:0..{}[x:0..1 {drawn}:2..{end} 1:{}..{}]",
                    end + 2,
                    end + 1,
                    end + 2
                ),
            )],
        );
    }
}

#[test]
fn connectives_stand_between_their_operands() {
    are_drawn(
        Start::Condition,
        &[
            // An `or` in an `and` gets brackets. Each sign is at a comma.
            (
                "and(or(a == 0, b == 0), c == 0)",
                "row:0..31[row:4..22[( row:7..13[a:7..8 =:9..11 0:12..13] ∨:13..14 \
                 row:15..21[b:15..16 =:17..19 0:20..21] )] ∧:22..23 \
                 row:24..30[c:24..25 =:26..28 0:29..30]]",
            ),
            (
                "or(x < 1, true)",
                "row:0..15[row:3..8[x:3..4 <:5..6 1:7..8] ∨:8..9 true:10..14]",
            ),
            // ¬ is at the name, and a comparison gets brackets.
            (
                "not(x > 0)",
                "row:0..10[¬:0..3 row:4..9[( x:4..5 >:6..7 0:8..9 )]]",
            ),
            (
                "not(and(true, false))",
                "row:0..21[¬:0..3 row:4..20[( true:8..12 ∧:12..13 false:14..19 )]]",
            ),
            (
                "not(not(true))",
                "row:0..14[¬:0..3 row:4..13[¬:4..7 true:8..12]]",
            ),
            (
                "not(is_real(x))",
                "row:0..15[¬:0..3 row:4..14[is_real:4..11 row:11..14[(:11..12 x:12..13 \
                 ):13..14]]]",
            ),
            // Without brackets they are names like any other.
            ("and > 0", "row:0..7[and:0..3 >:4..5 0:6..7]"),
            (
                "is_real(x)",
                "row:0..10[is_real:0..7 row:7..10[(:7..8 x:8..9 ):9..10]]",
            ),
        ],
    );
}

#[test]
fn a_line_that_is_not_complete_is_one_text() {
    let is_text = |line: &str, start: Start| {
        let tree = read(line, start);
        assert_eq!(tree.root().kind(), &NodeKind::Text(line.to_owned()));
        assert_eq!(tree.root().count(), 1);
        let all = Fragment::between(BLOCK, 0, line.chars().count());
        assert_eq!(tree.root().origin(), Origin::Fragment(all));
        assert_eq!(tree, from_text(line, PresentationTree::of_text));
    };
    for line in [
        "", " ", "1/", "2x", "(x", "sqrt()", "x $ y", "1.2.3", "x > 0",
    ] {
        is_text(line, Start::Input);
    }
    // `and` is a function of conditions only.
    is_text("and(x, y)", Start::Input);
    is_text("x", Start::Condition);
    is_text("x\u{202e}é", Start::Input);
}

#[test]
fn a_line_with_a_template_is_one_text() {
    // The line is complete: x/2 as a fraction that is a template.
    let line = test_notation::read("1+{x|2}");
    let tree = PresentationTree::of_line(&line.items(), Start::Input);
    let text = NodeKind::Text("1+\u{fffd}".to_owned());
    assert_eq!(tree.root().kind(), &text);
}

#[test]
fn spaces_belong_to_the_node_around_them() {
    are_drawn(
        Start::Input,
        &[
            ("a  +b", "row:0..5[a:0..1 +:3..4 b:4..5]"),
            // The root has those around the whole formula.
            (" x ", "row:0..3[x:1..2]"),
            (" x ^ 2 ", "row:0..7[sup:1..6[x:1..2 2:5..6]]"),
            (" a+b", "row:0..4[row:1..4[a:1..2 +:2..3 b:3..4]]"),
            ("x^( y )", "sup:0..7[x:0..1 row:2..7[y:4..5]]"),
            // Between a function and its brackets, that of the call has it.
            ("f (x)", "row:0..5[f:0..1 row:2..5[(:2..3 x:3..4 ):4..5]]"),
        ],
    );
}

#[test]
fn every_start_symbol_has_its_formulas() {
    are_drawn(
        Start::RealSet,
        &[
            ("reals()", "row:0..7[reals:0..5 row:5..7[(:5..6 ):6..7]]"),
            (
                "union(Ioi(1/2))",
                "row:0..15[union:0..5 row:5..15[(:5..6 Ioi:6..9 \
                 row:9..14[(:9..10 frac:10..13[1:10..11 2:12..13] ):13..14] ):14..15]]",
            ),
        ],
    );
    are_drawn(
        Start::NumberField,
        &[(
            "field(x^2, 1)",
            "row:0..13[field:0..5 row:5..13[(:5..6 sup:6..9[x:6..7 2:8..9] ,:9..10 \
             1:11..12 ):12..13]]",
        )],
    );
    are_drawn(
        Start::Binding,
        &[("x = 2", "row:0..5[x:0..1 =:2..3 2:4..5]")],
    );
    let element = "field_element(field(x, 0), -a)";
    let tree = read(element, Start::FieldElement);
    assert_eq!(tree.linear_text(), element);
    assert_eq!(tree.root().children().count(), 2);
}

#[test]
fn a_tree_has_at_most_as_many_nodes_as_a_display_text_has_bytes() {
    assert_eq!(MAX_NODES, 65_536);
    // Every 1 and every + is a node, and the row around them.
    let sum = |ones: usize| vec!["1"; ones].join("+");
    let most = MAX_NODES / 2;
    let fits = read(&sum(most), Start::Input);
    assert_eq!(fits.root().count(), MAX_NODES);
    assert_eq!(fits.root().levels(), 2);
    // The space makes one node more: the row of the whole line.
    let over = read(&format!(" {}", sum(most)), Start::Input);
    assert!(matches!(over.root().kind(), NodeKind::Text(_)));
    assert_eq!(over.root().count(), 1);
}

#[test]
fn a_formula_nests_as_deep_as_a_tree_may() {
    // One level for each root, and one for the 1.
    let roots = |count: usize| format!("{}1{}", "sqrt(".repeat(count), ")".repeat(count));
    let deepest = read(&roots(MAX_LEVELS - 1), Start::Input);
    assert_eq!(deepest.root().levels(), MAX_LEVELS);
    let deeper = read(&roots(MAX_LEVELS), Start::Input);
    assert!(matches!(deeper.root().kind(), NodeKind::Text(_)));
}
